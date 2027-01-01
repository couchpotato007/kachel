//! The fake of `std/http` (`--fake http=FILE`, ADR 0125, #342): the answers of a JSON file, by address, each after its
//! `after_ms`. An address without an answer has no connection. A file that does not parse, or has a field it does not
//! know, is refused with its place. Several answers with the same address are given in turn: the first request gets the
//! first of them, the second the second, and the last one repeats. Only `GET` is answered so far.
//!
//! ```json
//! {"answers": [{"method": "GET", "url": "https://host/path", "status": 200, "headers": {"X-A": "1"}, "body": "text", "after_ms": 0},
//!              {"method": "GET", "url": "https://host/file", "status": 200, "file": "data.bin"},
//!              {"method": "GET", "url": "https://host/slow", "problem": "TimedOut", "after_ms": 50}]}
//! ```

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use kachel_http::shown;

use super::{Kind, Reply, Request};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    answers: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    method: String,
    url: String,
    #[serde(default)]
    status: Option<i64>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    problem: Option<String>,
    #[serde(default)]
    after_ms: i64,
}

enum Body {
    Text(String),
    File(PathBuf),
}

enum Outcome {
    Answer { status: i64, headers: Vec<(String, String)>, body: Body },
    Problem(Kind),
}

struct Answer {
    url: String,
    outcome: Outcome,
    after_ms: i64,
}

/// The state of the fake: its answers, and the log of the requests it saw (method, address, names of the headers), in the
/// run and in `--fake-log` when it gave a file.
pub struct FakeHttp {
    answers: Vec<Answer>,
    /// How many requests each address has had: the turn of the next request among the answers with that address.
    turns: HashMap<String, usize>,
    pub log: Vec<String>,
    pub log_file: Option<PathBuf>,
}

/// Reads a fake file. `dir` is the directory of the file: a relative `file` of an answer is read from there.
pub fn parse_fake_http(text: &str, dir: &Path) -> Result<FakeHttp, String> {
    let file: File = serde_json::from_str(text).map_err(|e| format!("the fake HTTP file: {e}"))?;
    let mut answers = Vec::new();
    for (index, entry) in file.answers.into_iter().enumerate() {
        let place = format!("the fake HTTP answer {}", index + 1);
        if entry.method != "GET" {
            return Err(format!("{place}: only GET is answered so far, not `{}`", entry.method));
        }
        if entry.after_ms < 0 {
            return Err(format!("{place}: `after_ms` is negative"));
        }
        let outcome = match (entry.problem, entry.status, entry.body, entry.file) {
            (Some(name), None, None, None) => Outcome::Problem(kind_named(&name, &place)?),
            (None, Some(status), body, file) => {
                if !(100..=599).contains(&status) {
                    return Err(format!("{place}: the status {status} is not an HTTP status"));
                }
                let body = match (body, file) {
                    (Some(text), None) => Body::Text(text),
                    (None, Some(path)) => Body::File(dir.join(path)),
                    _ => return Err(format!("{place}: an answer has either `body` or `file`")),
                };
                let headers =
                    entry.headers.into_iter().map(|(name, value)| (name.to_ascii_lowercase(), value)).collect();
                Outcome::Answer { status, headers, body }
            }
            _ => return Err(format!("{place}: an answer has either `problem` or `status` with `body` or `file`")),
        };
        answers.push(Answer { url: entry.url, outcome, after_ms: entry.after_ms });
    }
    Ok(FakeHttp { answers, turns: HashMap::new(), log: Vec::new(), log_file: None })
}

fn kind_named(name: &str, place: &str) -> Result<Kind, String> {
    Ok(match name {
        "Invalid" => Kind::Invalid,
        "NotAllowed" => Kind::NotAllowed,
        "NoConnection" => Kind::NoConnection,
        "NotTrusted" => Kind::NotTrusted,
        "TimedOut" => Kind::TimedOut,
        "TooLarge" => Kind::TooLarge,
        "NotText" => Kind::NotText,
        other => return Err(format!("{place}: there is no problem `{other}`")),
    })
}

impl FakeHttp {
    /// The answer to `req` and its time (ms). An answer later than the time limit is a timeout at the limit; a body larger
    /// than the size limit is `TooLarge`; a body that is not UTF-8 is `NotText`.
    pub fn answer(&mut self, req: &Request) -> (Reply, i64) {
        let target = shown(&req.url);
        let names: Vec<&str> = req.headers.iter().map(|(name, _)| name.as_str()).collect();
        let line = format!("GET {target} headers: {}", names.join(" "));
        if let Some(path) = &self.log_file {
            crate::fs::append_log(path, &line);
        }
        self.log.push(line);
        let matching: Vec<usize> =
            self.answers.iter().enumerate().filter(|(_, a)| a.url == req.url).map(|(index, _)| index).collect();
        if matching.is_empty() {
            return (Reply::failed(Kind::NoConnection), 0);
        }
        let turn = self.turns.entry(req.url.clone()).or_insert(0);
        let answer = &self.answers[matching[(*turn).min(matching.len() - 1)]];
        *turn += 1;
        if answer.after_ms > req.time_ms {
            return (Reply::failed(Kind::TimedOut), req.time_ms);
        }
        let reply = match &answer.outcome {
            Outcome::Problem(kind) => Reply::failed(*kind),
            Outcome::Answer { status, headers, body } => {
                let bytes = match body {
                    Body::Text(text) => Ok(text.clone().into_bytes()),
                    Body::File(path) => std::fs::read(path),
                };
                match bytes {
                    Err(_) => Reply::failed(Kind::NoConnection),
                    Ok(bytes) if bytes.len() as i64 > req.size => Reply::failed(Kind::TooLarge),
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Err(_) => Reply::failed(Kind::NotText),
                        Ok(body) => Reply {
                            code: 0,
                            status: *status,
                            names: headers.iter().map(|(n, _)| n.clone()).collect(),
                            values: headers.iter().map(|(_, v)| v.clone()).collect(),
                            body,
                            text: String::new(),
                        },
                    },
                }
            }
        };
        (reply, answer.after_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "SECRET-QUERY-KEY";
    const TOKEN: &str = "SECRET-HEADER-TOKEN";

    /// The log, and the answers of the fake for success, a problem and no answer, as text, hold no query and no header value;
    /// the refused request (`http`) holds none either.
    /// Answers with the same address are given in turn, and the last one repeats: "answered once, then no connection".
    #[test]
    fn answers_with_one_address_are_given_in_turn_and_the_last_repeats() {
        let text = r#"{"answers": [
            {"method": "GET", "url": "https://t.test/x", "status": 200, "body": "first", "after_ms": 0},
            {"method": "GET", "url": "https://t.test/y", "status": 200, "body": "other", "after_ms": 0},
            {"method": "GET", "url": "https://t.test/x", "problem": "NotTrusted"}]}"#;
        let mut fake = parse_fake_http(text, Path::new(".")).expect("the file parses");
        let request = Request { url: "https://t.test/x".to_string(), headers: Vec::new(), time_ms: 1000, size: 1000 };
        let codes: Vec<i64> = (0..4).map(|_| fake.answer(&request).0.code).collect();
        assert_eq!(codes, vec![0, Kind::NotTrusted as i64, Kind::NotTrusted as i64, Kind::NotTrusted as i64]);
        let other = Request { url: "https://t.test/y".to_string(), ..request };
        assert_eq!(fake.answer(&other).0.code, 0, "an address has its own turns");
    }

    #[test]
    fn a_secret_stays_out_of_the_log_and_the_answers() {
        let text = format!(
            r#"{{"answers": [
                {{"method": "GET", "url": "https://h.test/ok?key={KEY}", "status": 200, "body": "fine", "after_ms": 0}},
                {{"method": "GET", "url": "https://h.test/bad?key={KEY}", "problem": "NotTrusted"}}]}}"#
        );
        let mut fake = parse_fake_http(&text, Path::new(".")).expect("the file parses");
        let headers = vec![("X-Token".to_string(), TOKEN.to_string())];
        let mut seen = Vec::new();
        for url in [
            format!("https://h.test/ok?key={KEY}"),
            format!("https://h.test/bad?key={KEY}"),
            format!("https://h.test/none?key={KEY}"),
        ] {
            let request = Request { url, headers: headers.clone(), time_ms: 1000, size: 1000 };
            let (reply, _) = fake.answer(&request);
            seen.push(format!("{reply:?}"));
        }
        let refused =
            Request { url: format!("http://h.test/?key={KEY}"), headers: headers.clone(), time_ms: 1000, size: 1000 };
        seen.push(format!("{:?}", kachel_http::check(&refused.url, &refused.headers)));
        seen.extend(fake.log.iter().cloned());
        for text in &seen {
            assert!(!text.contains(KEY), "the query is in {text}");
            assert!(!text.contains(TOKEN), "the header value is in {text}");
        }
        // The names of the headers and the address without its query are what the log says.
        assert!(fake.log.iter().any(|line| line.contains("X-Token") && line.contains("https://h.test/ok?...")));
    }
}
