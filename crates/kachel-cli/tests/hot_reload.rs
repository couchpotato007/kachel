//! Hot reload of a headless shell (SPEC 10.6, ADR 0034), driven through its inspector socket. Each test copies its program into
//! its own scratch directory and edits the file there. The shell runs in the background and is killed when a test ends, also
//! when the test fails. Every wait has a timeout.
//!
//! The clock is held by `--inspect-socket`: a reload is due 100 ms after an edit on the fake clock, so each test advances the
//! clock with `time.advance` once the edit is seen (`reload.status` shows it pending).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value as Json};

const KACHEL: &str = env!("CARGO_BIN_EXE_kachel");
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:05Z"}"#;

/// A scratch directory of one test. Its name is short: a Unix socket path has a length limit.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kr-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// A bar on HEADLESS-1 whose root is `root`, the rest of the program being `body`.
fn bar(body: &str, root: &str) -> String {
    format!(
        r#"import "kachel/shell"

{body}
pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, {root})
end
"#
    )
}

/// A bar whose one text is `text`.
fn text_bar(text: &str) -> String {
    bar(&format!("component Bar()\n  Text {{ text = \"{text}\" }}\nend\n"), "Bar {}")
}

/// A headless shell of the program in `dir/main.kl`, in the background, with its inspector socket in `dir`. Killed on drop.
struct Shell {
    child: Child,
    socket: PathBuf,
    dir: PathBuf,
}

impl Shell {
    fn start(dir: &Path, program: &str) -> Shell {
        Shell::start_with(dir, program, &[])
    }

    /// As `start`, with the extra arguments of `kachel run` (before the path of the program).
    fn start_with(dir: &Path, program: &str, extra: &[&str]) -> Shell {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
        let socket = dir.join("s.sock");
        let child = Command::new(KACHEL)
            .current_dir(dir)
            .args(["run", "--headless", "--inspect-socket"])
            .arg(&socket)
            .args(["--fake", "time=clock.json"])
            .args(extra)
            .arg("main.kl")
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut shell = Shell {
            child,
            socket,
            dir: dir.to_path_buf(),
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while rpc(&shell.socket, "tree", json!({})).is_err() {
            if let Ok(Some(status)) = shell.child.try_wait() {
                panic!("the shell exited before it answered ({status})");
            }
            assert!(Instant::now() < deadline, "the shell did not answer within 30 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        shell
    }

    /// The result of a request. A reload closes the socket for a moment, so a request that cannot connect is retried for
    /// up to 20 s; an error of the shell is a panic.
    fn call(&self, method: &str, params: Json) -> Json {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match rpc(&self.socket, method, params.clone()) {
                Ok(answer) => {
                    assert!(answer.get("error").is_none(), "{method} failed: {answer}");
                    return answer["result"].clone();
                }
                Err(e) => {
                    assert!(Instant::now() < deadline, "{method} did not answer within 20 s: {e}");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    /// Replaces the program with `program` (the file is written in place, as an editor does).
    fn edit(&self, program: &str) {
        fs::write(self.dir.join("main.kl"), program).expect("the edit is written");
    }

    /// Waits until `condition` holds for the status of the reload (`reload.status`), for at most 10 s.
    fn wait_for(&self, condition: impl Fn() -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "{what} within 10 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until the edit is seen, advances the clock past the debounce, and waits for the reload to be done (ADR 0034).
    /// Returns the status of the reload.
    fn reload(&self) -> Json {
        let before = self.status()["generation"].as_u64().expect("a generation");
        self.wait_for(|| self.status()["pending"] == true, "the edit is seen");
        self.call("time.advance", json!({"ms": 100}));
        self.wait_for(|| self.status()["generation"].as_u64() != Some(before), "the reload runs");
        self.status()
    }

    /// Writes `program`, then reloads (see `reload`).
    fn reload_after(&self, program: &str) -> Json {
        self.edit(program);
        self.reload()
    }

    /// The value of the `state` `name` of the component at `path`, as JSON (`state.get`).
    fn state(&self, path: &str, name: &str) -> Json {
        self.call("state.get", json!({"path": path}))["state"][name].clone()
    }

    fn status(&self) -> Json {
        self.call("reload.status", json!({}))
    }

    /// The number of frames the bar on HEADLESS-1 has presented (the `frames` of its scene).
    fn frames(&self) -> u64 {
        self.call("tree", json!({}))["surfaces"]["bar-HEADLESS-1"]["frames"].as_u64().expect("the frames of the bar")
    }

    /// The texts of the `Text` nodes of the surfaces in the tree, in order.
    fn texts(&self) -> Vec<String> {
        let tree = self.call("tree", json!({}));
        let mut texts = Vec::new();
        for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
            collect_texts(&scene["root"], &mut texts);
        }
        texts
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn collect_texts(node: &Json, out: &mut Vec<String>) {
    if let Some(text) = node.pointer("/props/text").and_then(Json::as_str) {
        out.push(text.to_string());
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect_texts(child, out);
    }
}

/// One request on the socket: the response, or the reason the socket did not answer.
fn rpc(socket: &Path, method: &str, params: Json) -> Result<Json, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    writeln!(stream, "{request}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

#[test]
fn an_edit_of_a_text_shows_in_the_next_tree() {
    let dir = scratch("text");
    let shell = Shell::start(&dir, &text_bar("one"));
    assert_eq!(shell.texts(), vec!["one".to_string()]);

    shell.edit(&text_bar("two"));
    shell.reload();

    assert_eq!(shell.texts(), vec!["two".to_string()], "the next tree shows the edit");
}

/// A bar with a `Counter` (whose state line is `state`) and a text `label` below it.
fn counter_bar(label: &str, state: &str) -> String {
    bar(
        &format!(
            "component Counter()\n  {state}\n  Text {{ text = \"counter\" }}\nend\n\n\
             component Bar()\n  Column {{\n    Counter {{}},\n    Text {{ text = \"{label}\" }},\n  }}\nend\n"
        ),
        "Bar {}",
    )
}

#[test]
fn no_reload_keeps_the_running_version() {
    let dir = scratch("no_reload");
    let shell = Shell::start_with(&dir, &text_bar("one"), &["--no-reload"]);

    shell.edit(&text_bar("two"));
    // The edit is seen by the watch when the loop waits, and a clock advance would run the reload: with `--no-reload` it
    // does not run.
    std::thread::sleep(Duration::from_millis(200));
    shell.call("time.advance", json!({"ms": 1000}));

    let status = shell.status();
    assert_eq!(status["generation"], 1, "{status}");
    assert_eq!(status["pending"], false, "nothing is watched: {status}");
    assert_eq!(shell.texts(), vec!["one".to_string()], "the running version stays");
}

#[test]
fn a_bar_is_reused_across_a_reload() {
    let dir = scratch("bar_reuse");
    let shell = Shell::start(&dir, &text_bar("one"));
    let before = shell.frames();

    // The new program opens the bar on the same output again: it is the same surface, so its frames go on counting.
    shell.reload_after(&text_bar("two"));

    assert!(shell.frames() > before, "the bar was reopened: its frame count went on from {before}");
}

#[test]
fn a_state_survives_an_edit_elsewhere() {
    let dir = scratch("state_keeps");
    let shell = Shell::start(&dir, &counter_bar("one", "state count = 0"));
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&counter_bar("two", "state count = 0"));

    assert_eq!(shell.texts(), vec!["counter".to_string(), "two".to_string()], "the edit is shown");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}

#[test]
fn a_state_is_reset_when_its_type_changes() {
    let dir = scratch("state_resets");
    let shell = Shell::start(&dir, &counter_bar("one", "state count = 0"));
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&counter_bar("one", "state count = \"start\""));

    assert_eq!(shell.state("Bar/Counter", "count"), json!("start"), "the new type starts from its initializer");
}

#[test]
fn an_edit_with_a_type_error_keeps_the_old_tree_and_reports_the_diagnostic() {
    let dir = scratch("type_error");
    let shell = Shell::start(&dir, &text_bar("one"));

    // A text is a string: the number is a type error, so nothing is replaced.
    shell.edit(&bar("component Bar()\n  Text { text = 1 }\nend\n", "Bar {}"));
    shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
    shell.call("time.advance", json!({"ms": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");

    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    assert_eq!(status["pending"], false, "the check ran: {status}");
    let diagnostics = status["diagnostics"].as_array().expect("the diagnostics are a list");
    assert!(!diagnostics.is_empty(), "the error is reported: {status}");
    assert_eq!(diagnostics[0]["severity"], "error", "{status}");
    assert_eq!(shell.texts(), vec!["one".to_string()], "the old tree is still shown");

    // A fixed edit reloads, and the diagnostics of the failed check are gone.
    shell.reload_after(&text_bar("two"));
    let status = shell.status();
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["generation"], 2, "{status}");
    assert_eq!(shell.texts(), vec!["two".to_string()]);
}
