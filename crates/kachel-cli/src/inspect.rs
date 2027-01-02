//! `kachel inspect [--socket PATH | --pid PID] METHOD [key=value ...] [--out FILE] [--json]` (SPEC 11.2, ADR 0031): the client
//! of the inspector socket of a running shell. Each `key=value` is a parameter: its value is JSON, or else a plain string.
//! Without `--socket` or `--pid` the only socket in the socket directory is used.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use crate::cli::InspectArgs;
use clap::error::ErrorKind;
use serde::Serialize;
use serde_json::{json, Map, Value as Json};

/// A failure of the client: its diagnostic code and message (E0011 to E0013, or the code the shell gave).
pub(crate) struct Failure {
    pub(crate) code: String,
    pub(crate) message: String,
}

pub(crate) fn fail(code: &str, message: String) -> Failure {
    Failure { code: code.to_string(), message }
}

pub fn inspect_command(args: InspectArgs) -> ExitCode {
    let json_out = args.json;
    let socket = args.socket;
    let pid = args.pid;
    let out = args.out;
    let mut method = None;
    let mut params = Map::new();
    // The text of `type` and `clipboard.set` is a string whatever it looks like: `text=5` types the five (ADR 0101,
    // points 10 and 13).
    let mut raw_text = None;
    for word in &args.words {
        match word.split_once('=') {
            Some((key, value)) => {
                if key == "text" {
                    raw_text = Some(value.to_string());
                }
                params.insert(key.to_string(), parse_value(value));
            }
            // `inspect backend change` is the method `backend.change` (ADR 0110).
            None if method.as_deref() == Some("backend") && word == "change" => {
                method = Some("backend.change".to_string())
            }
            None if method.is_none() => method = Some(word.to_string()),
            None => {
                let message = format!("`{word}` is a second METHOD: give one METHOD, and the parameters as key=value");
                return crate::cli::usage("inspect", ErrorKind::TooManyValues, message);
            }
        }
    }
    let Some(method) = method else {
        let message = "a METHOD is missing: `inspect METHOD [key=value ...]`";
        return crate::cli::usage("inspect", ErrorKind::MissingRequiredArgument, message);
    };
    if method == "type" || method == "clipboard.set" {
        if let Some(text) = raw_text {
            params.insert("text".to_string(), Json::String(text));
        }
    }
    // A `record` without a picture (`png=false`) or with `--json` (whose answer has the picture) needs no file (ADR
    // 0085, #187).
    let picture_out = method == "record" && !json_out && params.get("png") != Some(&Json::Bool(false));
    if (method == "screenshot" || picture_out) && out.is_none() {
        eprintln!("error[E0024]: `{method}` writes its PNG to a file: give it `--out FILE`");
        return ExitCode::from(1);
    }
    // A `wait` may run for its whole `timeout` before it answers (#122), so the read waits that long too. A `record` takes
    // its frames on a software renderer, which may need two minutes (ADR 0085).
    let patience = match method.as_str() {
        "wait" => params.get("timeout").and_then(Json::as_u64).unwrap_or(5_000),
        "record" => RECORD_PATIENCE_MS,
        _ => 0,
    };
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": Json::Object(params)});
    let answer = resolve_socket(socket, pid).and_then(|path| call(&path, &request, patience));
    let response = match answer {
        Ok(response) => response,
        Err(failure) => {
            eprintln!("error[{}]: {}", failure.code, failure.message);
            return ExitCode::from(1);
        }
    };
    if let Some(error) = response.get("error") {
        if json_out {
            let _ = write_stdout(&format!("{}\n", json!({"error": error})));
        } else {
            match error.pointer("/data/code").and_then(Json::as_str) {
                Some(code) => eprintln!("error[{code}]: {}", error["data"]["message"].as_str().unwrap_or("")),
                None => eprintln!("error[E0025]: {}", error["message"].as_str().unwrap_or("")),
            }
        }
        return ExitCode::from(1);
    }
    let result = response.get("result").cloned().unwrap_or(Json::Null);
    if json_out {
        return print_json(&result);
    }
    match show(&method, &result, out.as_deref()) {
        Ok(text) => write_stdout(&text),
        Err(failure) => {
            eprintln!("error[{}]: {}", failure.code, failure.message);
            ExitCode::from(1)
        }
    }
}

/// A parameter value: the JSON it is, or else the text itself.
fn parse_value(text: &str) -> Json {
    serde_json::from_str(text).unwrap_or_else(|_| Json::String(text.to_string()))
}

fn print_json(value: &impl Serialize) -> ExitCode {
    write_stdout(&format!("{}\n", serde_json::to_string(value).expect("a result is JSON")))
}

/// Writes inspector output without panicking when a downstream command closes its pipe early.
fn write_stdout(text: &str) -> ExitCode {
    match io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "error[E0013]: cannot write stdout: {error}");
            ExitCode::from(1)
        }
    }
}

/// The socket to talk to: the one named, the one of the process `pid`, or the only one in the socket directory (E0011 if
/// there is none, E0012 if there are several).
pub(crate) fn resolve_socket(socket: Option<PathBuf>, pid: Option<u32>) -> Result<PathBuf, Failure> {
    if let Some(path) = socket {
        return Ok(path);
    }
    let dir = kachel_ui::socket_dir();
    if let Some(pid) = pid {
        let path = dir.join(format!("{pid}.sock"));
        return if path.exists() {
            Ok(path)
        } else {
            Err(fail("E0011", format!("no inspector socket {}", path.display())))
        };
    }
    let mut found = live_sockets(&dir);
    match found.len() {
        0 => Err(fail(
            "E0011",
            format!("no inspector socket in {}: start a shell with `kachel run --headless`", dir.display()),
        )),
        1 => Ok(found.remove(0)),
        _ => {
            let names: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
            Err(fail(
                "E0012",
                format!("several inspector sockets ({}): name one with `--socket` or `--pid`", names.join(", ")),
            ))
        }
    }
}

/// The sockets of the directory `dir` whose shell is still running (ADR 0032). A shell that was killed leaves its socket
/// behind; such a socket is named by a pid that no process has, and it is skipped, so that it does not make the choice
/// ambiguous (E0012). Sorted by name.
pub(crate) fn live_sockets(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.extension().is_some_and(|ext| ext == "sock"))
                .filter(|path| {
                    let pid = path.file_stem().and_then(|stem| stem.to_str()).and_then(|stem| stem.parse::<u32>().ok());
                    // A socket whose name is not a pid is kept: only a known dead process makes a socket stale.
                    pid.is_none_or(|pid| Path::new(&format!("/proc/{pid}")).exists())
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// How long a `record` may take before its answer, in ms (ADR 0085): many frames on a software renderer.
pub(crate) const RECORD_PATIENCE_MS: u64 = 120_000;

/// Sends the request on the socket and reads the answer line, within 30 s and `patience` ms more (a `wait` answers after its
/// timeout, #122). A socket that does not answer is E0013.
pub(crate) fn call(path: &Path, request: &Json, patience: u64) -> Result<Json, Failure> {
    let refused = |e: std::io::Error| fail("E0013", format!("cannot talk to {}: {e}", path.display()));
    let mut stream = UnixStream::connect(path).map_err(refused)?;
    stream.set_read_timeout(Some(Duration::from_secs(30) + Duration::from_millis(patience))).map_err(refused)?;
    writeln!(stream, "{request}").map_err(refused)?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(refused)?;
    serde_json::from_str(&line).map_err(|e| fail("E0013", format!("the answer of {} is not JSON: {e}", path.display())))
}

/// The text the default output shows for a result (ADR 0031). A screenshot is written to `out`.
fn show(method: &str, result: &Json, out: Option<&Path>) -> Result<String, Failure> {
    Ok(match method {
        "tree" => {
            let mut text = String::new();
            for (name, scene) in result["surfaces"].as_object().into_iter().flatten() {
                text.push_str(&format!("surface {name}\n"));
                outline(&scene["root"], 1, &mut text);
            }
            text
        }
        "state.get" => {
            let mut text = String::new();
            for (group, label) in [("state", "state"), ("derived", "derived")] {
                for (name, value) in result[group].as_object().into_iter().flatten() {
                    text.push_str(&format!("{label} {name} = {value}\n"));
                }
            }
            text
        }
        "screenshot" => {
            let path = out.expect("the caller checked --out");
            let bytes = kachel_ui::unbase64(result["png"].as_str().unwrap_or(""))
                .ok_or_else(|| fail("E0013", "the screenshot is not base64".into()))?;
            fs::write(path, &bytes).map_err(|e| fail("E0013", format!("cannot write {}: {e}", path.display())))?;
            format!("wrote {} ({}x{})\n", path.display(), result["w"], result["h"])
        }
        "find" => {
            let mut text = String::new();
            for entry in result["matches"].as_array().into_iter().flatten() {
                let (surface, path, kind) = (&entry["surface"], &entry["path"], &entry["type"]);
                text.push_str(&format!(
                    "{} {} {}",
                    surface.as_str().unwrap_or(""),
                    path.as_str().unwrap_or(""),
                    kind.as_str().unwrap_or("")
                ));
                if let Some(id) = entry["id"].as_str() {
                    text.push_str(&format!(" id={id:?}"));
                }
                if let Some(content) = entry["text"].as_str() {
                    text.push_str(&format!(" text={content:?}"));
                }
                text.push('\n');
            }
            text
        }
        "click" => match result["clicked"].as_str() {
            Some(path) => format!("clicked {path}\n"),
            None => "clicked nothing\n".to_string(),
        },
        "state.set" => "ok\n".to_string(),
        "record" => film_text(result, out)?,
        "clock.advance" => format!("advanced {}\n", result["advanced"]),
        "type" => format!("text {}\ncursor {}\n", result["text"], result["cursor"]),
        "clipboard.get" => match result["text"].as_str() {
            Some(text) => format!("{text}\n"),
            None => "no text\n".to_string(),
        },
        "clipboard.set" => "set\n".to_string(),
        "clipboard.history" => clipboard_text(result),
        "lock.status" => lock_text(result),
        "backend" | "backend.change" => backend_text(result),
        "reload" | "reload.status" => reload_text(result),
        "fake.log" => result.as_array().into_iter().flatten().map(|action| format!("{action}\n")).collect(),
        // One line per entry: `out` or `err`, then the text (#122). `--json` also gives `seq`, `time` and `next`.
        "logs" => result["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                format!("{}: {}\n", entry["stream"].as_str().unwrap_or("?"), entry["text"].as_str().unwrap_or(""))
            })
            .collect(),
        _ => format!("{result}\n"),
    })
}

/// `lock.status` as text: whether a check runs, the refusals so far, and the text of the last refusal (`-` before one).
fn lock_text(result: &Json) -> String {
    let last = result["last"].as_str().unwrap_or("-");
    format!("checking {}\nrefusals {}\nlast {last}\n", result["checking"], result["refusals"])
}

/// `clipboard.history` as text: one line per entry, its id, kind and size, then its text (a text, as a JSON string, so that
/// a line stays one line) or its size in pixels (a picture). No entries give no line.
fn clipboard_text(result: &Json) -> String {
    result["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let what = match entry["kind"].as_str() {
                Some("text") => entry["text"].to_string(),
                _ => format!("{}x{}", entry["width"], entry["height"]),
            };
            format!("{} {} {} bytes {}\n", entry["id"], entry["kind"].as_str().unwrap_or(""), entry["size"], what)
        })
        .collect()
}

/// The text of `reload.status` (ADR 0031, #282, point 4): the generation, the state of the change, the instances it compiled
/// (`-` while none is known) and the time of the reload.
fn reload_text(result: &Json) -> String {
    let compiled = match &result["compiled"] {
        Json::Null => "-".to_string(),
        value => value.to_string(),
    };
    let mut line = format!(
        "generation {}, change {}, compiled {compiled}",
        result["generation"],
        result["change"].as_str().unwrap_or("none")
    );
    if let Some(ms) = result["ms"].as_u64() {
        line.push_str(&format!(", {ms} ms"));
    }
    if result["pending"] == true {
        line.push_str(", changes wait");
    }
    line.push('\n');
    line
}

/// The text of `backend` (ADR 0110): the engine the code runs on, the state of the change, the instances it compiled, and the
/// diagnostic of a change that was refused or failed.
fn backend_text(result: &Json) -> String {
    let mut line =
        format!("{} {}", result["running"].as_str().unwrap_or("?"), result["change"].as_str().unwrap_or("?"));
    if let Some(instances) = result["instances"].as_u64() {
        line.push_str(&format!(", {instances} instances"));
    }
    if let Some(code) = result["reason"]["code"].as_str() {
        line.push_str(&format!(" ({code}: {})", result["reason"]["message"].as_str().unwrap_or("")));
    }
    format!("{line}\n")
}

/// The text of a `record` (ADR 0085): the film strip is written to `out`, and one line tells its duration, frame times and
/// surfaces. Nothing that changed writes no file.
fn film_text(result: &Json, out: Option<&Path>) -> Result<String, Failure> {
    let course = course_text(result);
    if result["changed"].as_bool() == Some(false) {
        return Ok(format!("nothing changed\n{course}"));
    }
    let Some(path) = out else {
        return Ok(course);
    };
    let bytes = kachel_ui::unbase64(result["png"].as_str().unwrap_or(""))
        .ok_or_else(|| fail("E0013", "the film strip is not base64".into()))?;
    fs::write(path, &bytes).map_err(|e| fail("E0013", format!("cannot write {}: {e}", path.display())))?;
    let frames: Vec<String> = result["frames"].as_array().into_iter().flatten().map(|t| format!("{t}")).collect();
    let surfaces: Vec<&str> =
        result["surfaces"].as_array().into_iter().flatten().filter_map(|s| s["surface"].as_str()).collect();
    Ok(format!(
        "wrote {} ({}x{}): {} ms, frames at {} ms, changed: {}\n{course}",
        path.display(),
        result["w"],
        result["h"],
        result["duration"],
        frames.join(" "),
        surfaces.join(", ")
    ))
}

/// The course of a `record` as text (ADR 0085, #187): one line per element, `#id Type surface node: x 40 -> 164, ...
/// (0-208 ms)`, each value from its first to its last shown frame, or once when it is the same in all of them.
fn course_text(result: &Json) -> String {
    let mut text = String::new();
    for entry in result["course"].as_array().into_iter().flatten() {
        let id = entry["id"].as_str().map(|id| format!("#{id} ")).unwrap_or_default();
        let part = |name: &str| entry[name].as_str().unwrap_or("?");
        let node = format!("{id}{} {} {}", part("type"), part("surface"), part("node"));
        let changes: Vec<String> = entry["values"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, column)| {
                let shown: Vec<&Json> = column.as_array()?.iter().filter(|value| !value.is_null()).collect();
                let (first, last) = (shown.first()?, shown.last()?);
                if shown.iter().all(|value| value == first) {
                    return Some(format!("{name} {}", number_text(first)));
                }
                Some(format!("{name} {} -> {}", number_text(first), number_text(last)))
            })
            .collect();
        let span = format!("({}-{} ms)", entry["from"], entry["to"]);
        let head = if changes.is_empty() { span } else { format!("{} {span}", changes.join(", ")) };
        text.push_str(&format!("{node}: {head}\n"));
    }
    text
}

/// A value of the course as text: a whole number without decimals, anything else as JSON.
fn number_text(value: &Json) -> String {
    match value.as_f64() {
        Some(number) if number.fract() == 0.0 => format!("{number:.0}"),
        _ => value.to_string(),
    }
}

/// One line per node, indented by depth: `Type [x,y wxh] text=...` (the scene JSON of `kachel render`, ADR 0031).
fn outline(node: &Json, depth: usize, out: &mut String) {
    let b = &node["bounds"];
    out.push_str(&format!(
        "{}{} [{},{} {}x{}]",
        "  ".repeat(depth),
        node["type"].as_str().unwrap_or("?"),
        b["x"],
        b["y"],
        b["w"],
        b["h"]
    ));
    if let Some(text) = node["props"].get("text").and_then(Json::as_str) {
        out.push_str(&format!(" text={text:?}"));
    }
    out.push('\n');
    for child in node["children"].as_array().into_iter().flatten() {
        outline(child, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_of_a_dead_process_is_skipped() {
        let own = format!("{}.sock", std::process::id());
        let dir = std::env::temp_dir().join(format!("kachel-live-sockets-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a test directory");
        fs::write(dir.join("4000000000.sock"), "").expect("a stale socket");
        fs::write(dir.join(&own), "").expect("a live socket");
        let found = live_sockets(&dir);
        fs::remove_dir_all(&dir).expect("the test directory is removed");
        assert_eq!(found, vec![dir.join(&own)]);
    }

    #[test]
    fn the_course_is_one_line_per_element() {
        let result = json!({"course": [
            {"surface": "bar-DP-1", "node": "0/1", "id": "slider", "type": "Box", "from": 0, "to": 208,
             "values": {"x": [4, 54.5, 104], "y": [null, 8, 8]}},
            {"surface": "popup-1", "node": "0", "type": "Popup", "from": 0, "to": 192, "values": {}},
        ]});
        let expected = "#slider Box bar-DP-1 0/1: x 4 -> 104, y 8 (0-208 ms)\nPopup popup-1 0: (0-192 ms)\n";
        assert_eq!(course_text(&result), expected);
    }
}
