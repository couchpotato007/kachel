//! A shell that starts on the interpreter and changes to compiled code in place (ADR 0110, #277, part B1). Each test runs
//! `kachel run --headless` on a fake clock, so the run ends at the clock's `until`, and compares what it printed.
//!
//! `KACHEL_CHANGE_AT` picks the moment of the change in a test: `turn:N` changes at the start of iteration N, `never` runs no
//! compile at all, and unset changes as soon as the compile is ready.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value as Json};

/// The clock of a run: five seconds of fake time, so the timer below fires fifty times.
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:05Z"}"#;

/// A headless shell with a state, a timer that ticks every 100 ms and a handler that prints each tick.
const TICKER: &str = r#"import "kachel/shell"
import "std/time"

pub state ticks = 0

fn tick(n: int)
  ticks = ticks + 1
  print(ticks)
  time.after(100ms, fn() tick(n + 1) end)
end

component Bar()
  Text { text = "tick" }
end

pub fn main()
  tick(0)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The construct of `tests/golden/run/jit_fallback_let_captured`: the JIT refuses it, so the program falls back (ADR 0059).
const REFUSED: &str = r#"import "kachel/shell"
import "std/time"

fn refused(): int
  let pair_id = fn(x) x end
  let twice = fn() pair_id(1) end
  twice()
end

pub state ticks = 0

fn tick(n: int)
  ticks = ticks + 1
  print(ticks)
  time.after(100ms, fn() tick(n + 1) end)
end

component Bar()
  Text { text = "tick" }
end

pub fn main()
  tick(refused())
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// A scratch directory of the test `name` with the program in `main.kl` and the clock in `clock.json`.
fn scratch(name: &str, program: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kc-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
    dir
}

/// The result of one run: exit code, stdout and stderr.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Runs the shell of `dir` headless on a fake clock. `backend` is the `--backend` flag, or None for the default; `change` is
/// the value of `KACHEL_CHANGE_AT`, or None when it is unset; `extra` are more flags before the project.
fn run(dir: &Path, backend: Option<&str>, change: Option<&str>, extra: &[&str]) -> Run {
    run_with(dir, backend, change, extra, &[])
}

/// As `run`, with the environment entries `env` (for example a test fault of `KACHEL_JIT_FAULT`).
fn run_with(dir: &Path, backend: Option<&str>, change: Option<&str>, extra: &[&str], env: &[(&str, &str)]) -> Run {
    let mut command: Command = common::kachel();
    command.current_dir(dir).args(["run", "--headless", "--fake", "time=clock.json"]).args(extra);
    if let Some(backend) = backend {
        command.arg(backend);
    }
    command.env_remove("KACHEL_CHANGE_AT");
    command.env("KACHEL_CHANGE_LOG", "1");
    command.envs(env.iter().copied());
    if let Some(change) = change {
        command.env("KACHEL_CHANGE_AT", change);
    }
    let output = command.arg(".").output().expect("kachel runs");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// (a): the output of a run does not depend on when the change happens: the interpreter, the JIT and the change at
/// turns 1, 2 and 5, and with no compile, all print the same ticks and exit 0.
#[test]
fn the_output_is_the_same_for_every_moment_of_the_change() {
    let dir = scratch("moments", TICKER);
    let reference = run(&dir, Some("--backend=interp"), None, &[]);
    assert_eq!(reference.code, 0, "the interpreter runs: {}", reference.stderr);
    assert!(reference.stdout.starts_with("1\n2\n"), "the ticks are printed: {}", reference.stdout);
    let jit = run(&dir, Some("--backend=jit"), None, &[]);
    assert_eq!((jit.code, &jit.stdout), (0, &reference.stdout), "the JIT prints the same: {}", jit.stderr);
    for change in ["turn:1", "turn:2", "turn:5", "never"] {
        let got = run(&dir, None, Some(change), &[]);
        assert_eq!(got.code, 0, "{change}: the run exits 0: {}", got.stderr);
        assert_eq!(got.stdout, reference.stdout, "{change}: the output is the interpreter's");
        if change == "never" {
            assert!(!got.stderr.contains(CHANGED), "{change}: no change: {}", got.stderr);
        } else {
            assert!(got.stderr.contains(CHANGED), "{change}: the shell changed to compiled code: {}", got.stderr);
        }
    }
}

/// The line that a run prints on stderr when its shell changed to compiled code, with `KACHEL_CHANGE_LOG` set (a test
/// signal only: without that variable nothing of it is printed).
const CHANGED: &str = "kachel: the shell changed to compiled code";

/// (b): a construct the JIT refuses keeps the shell on the interpreter with W0011, once, in text and with `--json`. The
/// shell goes on and prints the same ticks as the interpreter.
#[test]
fn a_refused_construct_warns_once_and_the_shell_goes_on() {
    let dir = scratch("refused", REFUSED);
    let reference = run(&dir, Some("--backend=interp"), None, &[]);
    assert_eq!(reference.code, 0, "the interpreter runs: {}", reference.stderr);
    // At turn 1 the compile is waited for, so its refusal is seen in this short run (unset, a run that ends first may not see it).
    let text = run(&dir, None, Some("turn:1"), &[]);
    assert_eq!(text.code, 0, "the shell goes on: {}", text.stderr);
    assert_eq!(text.stdout, reference.stdout, "the output is the interpreter's");
    assert_eq!(text.stderr.matches("W0011").count(), 1, "W0011 once in text: {}", text.stderr);
    let json = run(&dir, None, Some("turn:1"), &["--json"]);
    assert_eq!(json.code, 0, "the shell goes on with --json: {}", json.stderr);
    assert_eq!(json.stdout, reference.stdout, "the output with --json is the interpreter's");
    assert_eq!(json.stderr.matches("\"W0011\"").count(), 1, "W0011 once in JSON: {}", json.stderr);
}

/// (c): a change that the check refuses (here by the test fault `unmatched_change`, as no value of the example programs lacks a
/// compiled counterpart) warns W0025 once, in text and with `--json`, names the function and the file, and the shell goes on on
/// the interpreter with the same output.
#[test]
fn a_change_the_check_refuses_warns_w0025_and_the_shell_goes_on() {
    let dir = scratch("unmatched", TICKER);
    let reference = run(&dir, Some("--backend=interp"), None, &[]);
    let fault = [("KACHEL_JIT_FAULT", "unmatched_change")];
    let text = run_with(&dir, None, Some("turn:1"), &[], &fault);
    assert_eq!(text.code, 0, "the shell goes on: {}", text.stderr);
    assert_eq!(text.stdout, reference.stdout, "the output is the interpreter's");
    assert_eq!(text.stderr.matches("W0025").count(), 1, "W0025 once in text: {}", text.stderr);
    assert!(text.stderr.contains("the shell stays on the interpreter: the test fault"), "{}", text.stderr);
    assert!(
        text.stderr.contains("(in `main`)") && text.stderr.contains("main.kl:"),
        "the function and the file: {}",
        text.stderr
    );
    assert!(!text.stderr.contains(CHANGED), "no change was applied: {}", text.stderr);
    let json = run_with(&dir, None, Some("turn:1"), &["--json"], &fault);
    assert_eq!(json.code, 0, "the shell goes on with --json: {}", json.stderr);
    assert_eq!(json.stdout, reference.stdout, "the output with --json is the interpreter's");
    assert_eq!(json.stderr.matches("\"W0025\"").count(), 1, "W0025 once in JSON: {}", json.stderr);
}

/// (e): a run that ends at once, while its compile may still run, ends (no hang) with its output, and prints no warning of the
/// change: a compile that is cancelled prints nothing (ADR 0110).
#[test]
fn a_run_that_ends_while_the_compile_runs_prints_no_change_warning() {
    let dir = scratch("ends-at-once", TICKER);
    fs::write(dir.join("clock.json"), r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:00Z"}"#)
        .expect("the clock");
    let reference = run(&dir, Some("--backend=interp"), None, &[]);
    let got = run(&dir, None, None, &[]);
    assert_eq!(got.code, 0, "the run ends: {}", got.stderr);
    assert_eq!(got.stdout, reference.stdout, "the output is the interpreter's");
    for code in ["W0025", "E0026", "W0011"] {
        assert!(!got.stderr.contains(code), "no {code} when the run ends first: {}", got.stderr);
    }
}

/// (f): a JIT panic in the compile of a running shell is E0026, as the JIT's bugs are reported, and the shell goes on on the
/// interpreter with the same output.
#[test]
fn a_jit_panic_in_the_compile_is_e0026_and_the_shell_goes_on() {
    let dir = scratch("compile-panic", TICKER);
    let reference = run(&dir, Some("--backend=interp"), None, &[]);
    let got = run_with(&dir, None, Some("turn:1"), &[], &[("KACHEL_JIT_FAULT", "panic_compile")]);
    assert_eq!(got.code, 0, "the shell goes on: {}", got.stderr);
    assert_eq!(got.stdout, reference.stdout, "the output is the interpreter's");
    assert_eq!(got.stderr.matches("E0026").count(), 1, "E0026 once: {}", got.stderr);
    assert!(!got.stderr.contains(CHANGED), "no change was applied: {}", got.stderr);
}

/// A bar with a component whose state holds a closure (`step`) and whose text uses it: `1:2` at the start.
const COUNTER: &str = r#"import "kachel/shell"

component Counter()
  state count = 1
  state step = fn(n: int) int n + 1 end
  Text { text = "{count}:{step(count)}" }
end

component Bar()
  Counter {}
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// `COUNTER` with one more word in its text: the reload that the tests of the state make.
const COUNTER_X: &str = r#"import "kachel/shell"

component Counter()
  state count = 1
  state step = fn(n: int) int n + 1 end
  Text { text = "{count}:{step(count)} x" }
end

component Bar()
  Counter {}
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// A headless shell on the inspector socket, as the hot reload tests run one, killed on drop. `change` is the value of
/// `KACHEL_CHANGE_AT`, or None when it is unset.
struct Live {
    child: Child,
    socket: PathBuf,
    dir: PathBuf,
}

impl Live {
    fn start(dir: &Path, program: &str, change: Option<&str>) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
        let socket = dir.join("s.sock");
        let mut command = common::kachel();
        command.current_dir(dir).env_remove("KACHEL_CHANGE_AT").env("KACHEL_CHANGE_LOG", "1");
        if let Some(change) = change {
            command.env("KACHEL_CHANGE_AT", change);
        }
        let child = command
            .args(["run", "--headless", "--inspect-socket"])
            .arg(&socket)
            .args(["--fake", "time=clock.json", "."])
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut live = Live { child, socket, dir: dir.to_path_buf() };
        let deadline = Instant::now() + Duration::from_secs(30);
        while rpc(&live.socket, "tree", json!({})).is_err() {
            if let Ok(Some(status)) = live.child.try_wait() {
                panic!("the shell exited before it answered ({status})");
            }
            assert!(Instant::now() < deadline, "the shell did not answer within 30 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        live.dir = dir.to_path_buf();
        live
    }

    /// The result of a request, retried for up to 20 s while the socket does not answer.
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

    /// Writes `program` in place, then waits for the reload and advances the clock past its debounce (as the hot reload
    /// tests do). Returns the status of the reload.
    fn reload_after(&self, program: &str) -> Json {
        let before = self.call("reload.status", json!({}))["generation"].as_u64().expect("a generation");
        fs::write(self.dir.join("main.kl"), program).expect("the edit is written");
        self.wait_for(|| self.call("reload.status", json!({}))["pending"] == true, "the edit is seen");
        self.call("clock.advance", json!({"by": 100}));
        self.wait_for(
            || self.call("reload.status", json!({}))["generation"].as_u64() != Some(before),
            "the reload runs",
        );
        self.call("reload.status", json!({}))
    }

    fn wait_for(&self, condition: impl Fn() -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "{what} within 10 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The texts of the `Text` nodes of the surfaces, in order.
    fn texts(&self) -> Vec<String> {
        let tree = self.call("tree", json!({}));
        let mut texts = Vec::new();
        for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
            collect_texts(&scene["root"], &mut texts);
        }
        texts
    }

    fn state(&self, path: &str, name: &str) -> Json {
        self.call("state.get", json!({"path": path}))["state"][name].clone()
    }

    fn stderr(&self) -> String {
        fs::read_to_string(self.dir.join("shell.err")).unwrap_or_default()
    }

    /// The `change` of the `backend` answer: the state of the change to compiled code of the shell.
    fn change(&self) -> String {
        self.call("backend", json!({}))["change"].as_str().expect("the change is a text").to_string()
    }

    /// A click on the node `id` of the bar, as the inspector sends it (`click`).
    fn click(&self, id: &str) {
        self.call("click", json!({"surface": "bar-HEADLESS-1", "node": format!("#{id}")}));
    }

    /// A pointer step on the bar at `(x, y)` with `action` (`move`, `down` or `up`), as the inspector sends it (`pointer`).
    fn pointer(&self, x: i64, y: i64, action: &str) {
        self.call("pointer", json!({"surface": "bar-HEADLESS-1", "x": x, "y": y, "action": action}));
    }

    /// The names of the open surfaces that start with `prefix`, in the order of the tree.
    fn surfaces_named(&self, prefix: &str) -> Vec<String> {
        let tree = self.call("tree", json!({}));
        let surfaces = tree["surfaces"].as_object().expect("the surfaces are an object");
        surfaces.keys().filter(|name| name.starts_with(prefix)).cloned().collect()
    }
}

impl Drop for Live {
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

/// (d): a closure that a state holds goes on after the change to compiled code, and after a reload that follows the change:
/// the state is kept, and the closure still runs (ADR 0110, "a reload AFTER the change must work").
#[test]
fn a_reload_after_the_change_keeps_the_state_and_its_closure() {
    let dir = scratch("reload-after", COUNTER);
    let live = Live::start(&dir, COUNTER, Some("turn:1"));
    live.wait_for(|| live.stderr().contains(CHANGED), "the change is applied");
    assert_eq!(live.texts(), vec!["1:2".to_string()], "the closure runs after the change");
    live.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 5}));
    assert_eq!(live.texts(), vec!["5:6".to_string()], "the closure runs on the compiled code");
    let status = live.reload_after(COUNTER_X);
    assert_eq!(status["generation"], 2, "the reload ran");
    assert_eq!(live.state("Bar/Counter", "count"), json!(5), "the state is kept");
    assert_eq!(live.texts(), vec!["5:6 x".to_string()], "the kept closure runs in the new generation");
    for code in ["E0026", "W0025"] {
        assert!(!live.stderr().contains(code), "no {code}: {}", live.stderr());
    }
}

/// (d): a reload while the compile may still run ends the compile without a change, and the next generation goes on with
/// the JIT as before. Whether the compile is still running at the reload depends on timing, so the test checks the outcome
/// only: the reload runs, the state is kept, and no error is printed.
#[test]
fn a_reload_during_the_compile_goes_on_without_error() {
    let dir = scratch("reload-during", COUNTER);
    let live = Live::start(&dir, COUNTER, None);
    let status = live.reload_after(COUNTER_X);
    assert_eq!(status["generation"], 2, "the reload ran");
    assert_eq!(live.texts(), vec!["1:2 x".to_string()], "the new program runs");
    for code in ["E0026", "W0025"] {
        assert!(!live.stderr().contains(code), "no {code}: {}", live.stderr());
    }
}

/// (g): the default shell (no `KACHEL_CHANGE_AT`) changes as soon as its compile is ready. The run must last long enough for
/// the compile to finish on its low-priority thread, also under the load of the parallel tests: ten minutes of fake time (6000
/// ticks), the interpreter's output as the
/// reference.
#[test]
fn the_default_shell_changes_to_compiled_code_in_a_long_run() {
    let dir = scratch("default-change", TICKER);
    fs::write(dir.join("clock.json"), r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:10:00Z"}"#)
        .expect("the clock");
    let reference = run(&dir, Some("--backend=interp"), None, &[]);
    assert_eq!(reference.code, 0, "the interpreter runs: {}", reference.stderr);
    let got = run(&dir, None, None, &[]);
    assert_eq!(got.code, 0, "the default run exits 0: {}", got.stderr);
    assert_eq!(got.stdout, reference.stdout, "the default run prints the interpreter's ticks");
    assert!(got.stderr.contains(CHANGED), "the default shell changed to compiled code: {}", got.stderr);
}

/// A bar whose text shows the second of the time from a source that refreshes every 100 ms (`time.now`, the `every` source):
/// the source goes on across the change, and it shows the new second after the clock moves.
const EVERY_BAR: &str = r#"import "kachel/shell"
import "std/time"

component Bar()
  Text { text = time.format(time.now(100ms), "%S") }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// (a, timers): an `every` source keeps refreshing across the change to compiled code (ADR 0110).
#[test]
fn an_every_source_goes_on_across_the_change() {
    let dir = scratch("every", EVERY_BAR);
    let live = Live::start(&dir, EVERY_BAR, Some("turn:2"));
    assert_eq!(live.texts(), vec!["00".to_string()], "the source shows the start of the clock");
    live.call("clock.advance", json!({"by": 1000}));
    live.wait_for(|| live.texts() == vec!["01".to_string()], "the source shows the second after 1 s");
    assert_eq!(live.change(), "done", "the shell changed to compiled code");
}

/// A bar with a text that counts its clicks in its state: each click is one step of the count.
const CLICKS_BAR: &str = r#"import "kachel/shell"

component Bar()
  state clicks = 0
  Text { id = "go", text = "go {clicks}", on_click = fn() clicks = clicks + 1 end }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// (c, input): a click before the change, one during it (the request that applies the change) and one after it are each
/// handled once. The change is asked for (`ask`), so the moment is exact.
#[test]
fn an_input_before_during_and_after_the_change_is_handled_once() {
    let dir = scratch("inputs", CLICKS_BAR);
    let live = Live::start(&dir, CLICKS_BAR, Some("ask"));
    assert_eq!(live.change(), "none", "before the ask the shell runs on the interpreter");
    live.click("go");
    assert_eq!(live.texts(), vec!["go 1".to_string()], "the click before the change is handled once");
    live.call("backend.change", json!({}));
    live.click("go");
    live.wait_for(|| live.change() == "done", "the change is applied");
    assert_eq!(live.texts(), vec!["go 2".to_string()], "the click during the change is handled once");
    live.click("go");
    assert_eq!(live.texts(), vec!["go 3".to_string()], "the click after the change is handled once");
    assert_eq!(live.change(), "done", "the shell stays on the compiled code");
}

/// (b, fs.watch): a source of a file follows the file across the change: its new text is shown after the change.
#[test]
fn fs_watch_follows_the_file_across_the_change() {
    let dir = scratch("watch", "");
    let note = dir.join("note.txt");
    fs::write(&note, "one").expect("the note is written");
    let program = format!(
        r#"import "kachel/shell"
import "std/fs"

fn text_of(value: Result[string, string]): string
  match value
    Ok(s) => s
    Err(e) => "missing"
  end
end

component Bar()
  Text {{ id = "note", text = text_of(fs.watch("{}")) }}
end

pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, Bar {{}})
end
"#,
        note.display()
    );
    let live = Live::start(&dir, &program, Some("turn:2"));
    live.wait_for(|| live.texts() == vec!["one".to_string()], "the file's text is shown");
    fs::write(&note, "two").expect("the note is written again");
    live.wait_for(|| live.texts() == vec!["two".to_string()], "the file's new text is shown");
    assert_eq!(live.change(), "done", "the shell changed to compiled code");
}

/// (b, a running process): the lines that a process prints after the change are read by its source, and the process goes on
/// running (its output is not held back by the change).
#[test]
fn a_running_process_prints_its_lines_across_the_change() {
    let program = r#"import "kachel/shell"
import "std/proc"

let command = ["sh", "-c", "sleep 0.3; echo one; echo two; sleep 30"]

component Bar()
  Text { text = "{len(proc.lines(command, proc.defaults, 10))}" }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;
    let dir = scratch("process", program);
    let live = Live::start(&dir, program, Some("turn:2"));
    assert_eq!(live.texts(), vec!["0".to_string()], "no line before the process prints");
    live.wait_for(|| live.texts() == vec!["2".to_string()], "both lines are read");
    assert_eq!(live.change(), "done", "the shell changed to compiled code");
}

/// A bar with a box that moves with its drag (`translate_x`, as the drag demo of the surfaces guide does), and a text that
/// names the phases the box is told, in order.
const DRAG_BAR: &str = r#"import "kachel/shell"

component Bar()
  state at = 0px
  state log = ""
  Column {
    Row { height = 60px,
      Box { id = "moving", width = 100px, height = 60px, translate_x = at,
        on_drag = fn(d)
          if d.phase == DragStart then log = log .. " start"
          elseif d.phase == DragEnd then log = log .. " end"
          elseif d.phase == DragCancel then log = log .. " cancel"
          else log = log .. " move"
          end
          at = d.dx
        end,
      },
    },
    Text { id = "log", text = log },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 130px}, Bar {})
end
"#;

/// (c, a held pointer): a drag that is held across the change is one drag: its start, the moves before and after the
/// change, and its end, each told once and in order. The change is asked for between two moves (`ask`).
#[test]
fn a_held_drag_goes_on_across_the_change() {
    let dir = scratch("drag", DRAG_BAR);
    let live = Live::start(&dir, DRAG_BAR, Some("ask"));
    live.pointer(50, 30, "move");
    live.pointer(50, 30, "down");
    live.pointer(54, 30, "move");
    assert_eq!(live.texts(), vec![" start".to_string()], "the drag starts 4 px from the press");
    live.call("backend.change", json!({}));
    live.pointer(60, 30, "move");
    live.wait_for(|| live.change() == "done", "the change is applied while the drag is held");
    live.pointer(70, 30, "move");
    live.pointer(70, 30, "up");
    assert_eq!(live.texts(), vec![" start move move end".to_string()], "the phases of one drag, in order");
    assert_eq!(live.change(), "done", "the shell stays on the compiled code");
}

/// A bar that opens a window with a note, and a window that the bar opens again: the note's window closes through its
/// `on_close` (the inspector's `window` close), and opens again after the change.
const WINDOW_BAR: &str = r#"import "kachel/shell"

state open = true

component Note()
  Window { title = "Note", width = 200px, height = 100px, on_close = fn() open = false end,
    Text { text = "note" },
  }
end

component Bar()
  Text { id = "toggle", text = "toggle", on_click = fn() open = true end }
end

component Notes()
  Column {
    if open then Note {} end,
  }
end

pub fn main()
  shell.window(Notes {})
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// (b, a window): a window closes through its `on_close` and opens again after the change to compiled code.
#[test]
fn a_window_closes_and_opens_again_after_the_change() {
    let dir = scratch("window", WINDOW_BAR);
    let live = Live::start(&dir, WINDOW_BAR, Some("turn:2"));
    live.wait_for(|| live.texts().contains(&"note".to_string()), "the note's window is open");
    let window = live.surfaces_named("window-");
    assert_eq!(window.len(), 1, "one window is open: {window:?}");
    live.call("window", json!({"surface": window[0], "action": "close"}));
    live.wait_for(|| !live.texts().contains(&"note".to_string()), "the window closes through on_close");
    live.click("toggle");
    live.wait_for(|| live.texts().contains(&"note".to_string()), "the window opens again");
    assert_eq!(live.change(), "done", "the shell changed to compiled code");
}

/// A bar with a box that slides with `translate_x` towards a state that a click sets (a spring, `Snappy`).
const ANIMATED_BAR: &str = r#"import "kachel/shell"

component Bar()
  state at = 0px
  Column {
    Box { id = "slide", width = 100px, height = 20px, translate_x = at ~ Snappy },
    Text { id = "go", text = "go", on_click = fn() at = 200px end },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {})
end
"#;

/// The `x` of the box `slide` in each frame of a `record` (the course of the recorded frames, as the inspector gives it).
fn slide_values(recorded: &Json) -> Vec<f64> {
    recorded["course"][0]["values"]["x"]
        .as_array()
        .expect("the course has the values of x")
        .iter()
        .map(|value| value.as_f64().expect("a value of x is a number"))
        .collect()
}

/// (d, an animation): a spring that a click starts goes on across the change to compiled code, and the painted position in
/// each recorded frame is the interpreter's: no frame jumps. The reference is the same run with no change (`never`).
#[test]
fn an_animation_across_the_change_has_no_jump() {
    let record = json!({"do": "pointer", "surface": "bar-HEADLESS-1", "x": 0, "y": 0, "action": "move", "frames": 6, "png": false});
    let reference_dir = scratch("animation_reference", ANIMATED_BAR);
    let reference = Live::start(&reference_dir, ANIMATED_BAR, Some("never"));
    reference.click("go");
    let expected = slide_values(&reference.call("record", record.clone()));

    let dir = scratch("animation", ANIMATED_BAR);
    let live = Live::start(&dir, ANIMATED_BAR, Some("ask"));
    live.click("go");
    let asked = live.call("backend.change", json!({}));
    assert_eq!(asked["change"], "none", "the change is asked for and happens in the recording");
    let got = slide_values(&live.call("record", record));
    assert_eq!(live.change(), "done", "the change happened while the spring ran");
    assert_eq!(expected.len(), 6, "six frames are recorded: {expected:?}");
    assert!(expected[1] > 1.0 && expected[1] < 199.0, "the spring is in motion in the second frame: {expected:?}");
    assert_eq!(got.len(), expected.len(), "the same frames: {got:?} against {expected:?}");
    for (frame, (actual, wanted)) in got.iter().zip(&expected).enumerate() {
        assert!((actual - wanted).abs() < 0.001, "frame {frame}: {actual} is not the interpreter's {wanted}");
    }
}
