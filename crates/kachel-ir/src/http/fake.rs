//! The fake of `std/http` (`--fake http=FILE`, ADR 0125, #342, #343): the answers of a JSON file, by method and address,
//! each after its `after_ms`. An address without an answer has no connection. A file that does not parse, or has a field it
//! does not know, is refused with its place. Several answers for the same method, address and body are given in turn: the
//! first request gets the first of them, the second the second, and the last one repeats.
//!
//! An optional `sent` makes an answer match only a request with exactly that body. An optional `address` is the address
//! the name has: an `http` request is checked against it (`home_network`); a name without one counts as at home.
//!
//! ```json
//! {"answers": [{"method": "GET", "url": "https://host/path", "status": 200, "headers": {"X-A": "1"}, "body": "text", "after_ms": 0},
//!              {"method": "POST", "url": "https://host/set", "sent": "on", "status": 200, "body": "ok"},
//!              {"method": "GET", "url": "http://light.test/x", "address": "192.168.1.20", "status": 200, "body": "ok"},
//!              {"method": "GET", "url": "https://host/slow", "problem": "TimedOut", "after_ms": 50}]}
//! ```

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use std::net::IpAddr;

use kachel_http::{home_network, shown, Method, PLAIN_HTTP};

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
    sent: Option<String>,
    #[serde(default)]
    address: Option<String>,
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
    method: Method,
    url: String,
    sent: Option<String>,
    address: Option<IpAddr>,
    outcome: Outcome,
    after_ms: i64,
}

/// The state of the fake: its answers, and the log of the requests it saw (method, address, names of the headers), in the
/// run and in `--fake-log` when it gave a file.
pub struct FakeHttp {
    answers: Vec<Answer>,
    /// How many requests each method, address and body has had: the turn of the next request among the answers for it.
    turns: HashMap<(Method, String, Option<String>), usize>,
    pub log: Vec<String>,
    pub log_file: Option<PathBuf>,
}

/// Reads a fake file. `dir` is the directory of the file: a relative `file` of an answer is read from there.
pub fn parse_fake_http(text: &str, dir: &Path) -> Result<FakeHttp, String> {
    let file: File = serde_json::from_str(text).map_err(|e| format!("the fake HTTP file: {e}"))?;
    let mut answers = Vec::new();
    for (index, entry) in file.answers.into_iter().enumerate() {
        let place = format!("the fake HTTP answer {}", index + 1);
        let method = match entry.method.as_str() {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "PATCH" => Method::Patch,
            "DELETE" => Method::Delete,
            other => return Err(format!("{place}: there is no method `{other}`")),
        };
        let address = match &entry.address {
            None => None,
            Some(text) => Some(text.parse::<IpAddr>().map_err(|_| format!("{place}: `address` is not an IP address"))?),
        };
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
        answers.push(Answer {
            method,
            url: kachel_http::encoded(&entry.url),
            sent: entry.sent,
            address,
            outcome,
            after_ms: entry.after_ms,
        });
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
    /// than the size limit is `TooLarge`; a body that is not UTF-8 is `NotText`. An `http` request to an address that is not
    /// at home is refused, as the client would refuse it.
    pub fn answer(&mut self, req: &Request) -> (Reply, i64) {
        let target = shown(&req.url);
        let names: Vec<&str> = req.headers.iter().map(|(name, _)| name.as_str()).collect();
        let mut line = format!("{} {target} headers: {}", req.method.as_str(), names.join(" "));
        if let Some(body) = &req.body {
            line.push_str(&format!(" sent: {}", body.len()));
        }
        if let Some(path) = &self.log_file {
            crate::fs::append_log(path, &line);
        }
        self.log.push(line);
        let matching: Vec<usize> = self
            .answers
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                a.method == req.method
                    && a.url == req.url
                    && a.sent.as_ref().is_none_or(|s| Some(s) == req.body.as_ref())
            })
            .map(|(index, _)| index)
            .collect();
        if matching.is_empty() {
            return (Reply::failed(Kind::NoConnection), 0);
        }
        let key = (req.method, req.url.clone(), req.body.clone());
        let turn = self.turns.entry(key).or_insert(0);
        let answer = &self.answers[matching[(*turn).min(matching.len() - 1)]];
        *turn += 1;
        if let (true, Some(ip)) = (req.url.to_ascii_lowercase().starts_with("http://"), answer.address) {
            if !home_network(ip) {
                return (Reply::refused(Kind::NotAllowed, PLAIN_HTTP), 0);
            }
        }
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
        let request = Request {
            method: Method::Get,
            method_known: true,
            body: None,
            url: "https://t.test/x".to_string(),
            headers: Vec::new(),
            time_ms: 1000,
            size: 1000,
        };
        let codes: Vec<i64> = (0..4).map(|_| fake.answer(&request).0.code).collect();
        assert_eq!(codes, vec![0, Kind::NotTrusted as i64, Kind::NotTrusted as i64, Kind::NotTrusted as i64]);
        let other = Request { method: Method::Get, body: None, url: "https://t.test/y".to_string(), ..request };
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
            let request = Request {
                method: Method::Get,
                method_known: true,
                body: None,
                url,
                headers: headers.clone(),
                time_ms: 1000,
                size: 1000,
            };
            let (reply, _) = fake.answer(&request);
            seen.push(format!("{reply:?}"));
        }
        let refused = Request {
            method: Method::Get,
            method_known: true,
            body: None,
            url: format!("http://h.test/?key={KEY}"),
            headers: headers.clone(),
            time_ms: 1000,
            size: 1000,
        };
        seen.push(format!("{:?}", kachel_http::check(&refused.url, &refused.headers)));
        seen.extend(fake.log.iter().cloned());
        for text in &seen {
            assert!(!text.contains(KEY), "the query is in {text}");
            assert!(!text.contains(TOKEN), "the header value is in {text}");
        }
        // The names of the headers and the address without its query are what the log says.
        assert!(fake.log.iter().any(|line| line.contains("X-Token") && line.contains("https://h.test/ok?...")));
    }

    fn request_of(method: Method, url: &str, body: Option<&str>) -> Request {
        Request {
            method,
            method_known: true,
            url: url.to_string(),
            headers: vec![("Content-Type".to_string(), "text/plain; charset=utf-8".to_string())],
            body: body.map(str::to_string),
            time_ms: 1000,
            size: 1000,
        }
    }

    /// A body is matched exactly when the entry says `sent`, and the log says its size, never its text.
    #[test]
    fn a_body_is_matched_exactly_and_logged_by_its_size() {
        let text = r#"{"answers": [
            {"method": "POST", "url": "https://h.test/set", "sent": "on", "status": 200, "body": "done", "after_ms": 0}]}"#;
        let mut fake = parse_fake_http(text, Path::new(".")).expect("the file parses");
        let (reply, _) = fake.answer(&request_of(Method::Post, "https://h.test/set", Some("on")));
        assert_eq!(reply.code, 0, "the body that the entry names is answered");
        let (reply, _) = fake.answer(&request_of(Method::Post, "https://h.test/set", Some("off")));
        assert_eq!(reply.code, Kind::NoConnection as i64, "another body has no answer");
        assert_eq!(fake.log[0], "POST https://h.test/set headers: Content-Type sent: 2");
        assert!(!fake.log.join("\n").contains("on\n"), "the body is not in the log");
    }

    /// The answers of a method are its own: a `GET` and a `PUT` of one address are two turns.
    #[test]
    fn turns_are_kept_per_method() {
        let text = r#"{"answers": [
            {"method": "GET", "url": "https://h.test/x", "status": 200, "body": "get", "after_ms": 0},
            {"method": "PUT", "url": "https://h.test/x", "status": 200, "body": "put", "after_ms": 0}]}"#;
        let mut fake = parse_fake_http(text, Path::new(".")).expect("the file parses");
        let put = request_of(Method::Put, "https://h.test/x", Some("a"));
        assert_eq!(fake.answer(&put).0.body, "put");
        let get = request_of(Method::Get, "https://h.test/x", None);
        assert_eq!(fake.answer(&get).0.body, "get", "the GET has its own first answer");
    }

    /// An `http` request to an address that is not at home is refused as the client would refuse it, with its rule; an
    /// address at home, and a name without one, are answered.
    #[test]
    fn the_address_of_an_http_name_is_checked_with_the_home_network() {
        let text = r#"{"answers": [
            {"method": "GET", "url": "http://far.test/x", "address": "8.8.8.8", "status": 200, "body": "far", "after_ms": 0},
            {"method": "GET", "url": "http://lamp.test/x", "address": "192.168.1.20", "status": 200, "body": "lamp", "after_ms": 0},
            {"method": "GET", "url": "http://name.test/x", "status": 200, "body": "name", "after_ms": 0}]}"#;
        let mut fake = parse_fake_http(text, Path::new(".")).expect("the file parses");
        let (reply, _) = fake.answer(&request_of(Method::Get, "http://far.test/x", None));
        assert_eq!(reply.code, Kind::NotAllowed as i64);
        assert_eq!(reply.text, PLAIN_HTTP);
        assert_eq!(fake.answer(&request_of(Method::Get, "http://lamp.test/x", None)).0.body, "lamp");
        assert_eq!(fake.answer(&request_of(Method::Get, "http://name.test/x", None)).0.body, "name");
    }

    /// The method and the address of an entry are checked when the file is read.
    #[test]
    fn a_method_or_an_address_that_is_not_known_is_refused_with_its_place() {
        let bad_method =
            r#"{"answers": [{"method": "PROPFIND", "url": "https://h.test/", "status": 200, "body": "x"}]}"#;
        let err = parse_fake_http(bad_method, Path::new(".")).err().expect("the method is refused");
        assert!(err.contains("the fake HTTP answer 1") && err.contains("PROPFIND"), "{err}");
        let bad_address = r#"{"answers": [{"method": "GET", "url": "http://h.test/", "address": "lamp", "status": 200, "body": "x"}]}"#;
        let err = parse_fake_http(bad_address, Path::new(".")).err().expect("the address is refused");
        assert!(err.contains("`address` is not an IP address"), "{err}");
    }
}
