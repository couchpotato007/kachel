//! The inspector of a headless shell, driven through `kachel inspect` (SPEC 11.2, ADR 0031). A shell runs in the background
//! and is killed when a test ends, also when the test fails; every wait has a timeout. Each test runs on both backends
//! (ADR 0049).

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};
use std::time::{Duration, Instant};

use common::{WithBackend, BACKENDS};

/// A scratch directory of one test. Its name is short: a Unix socket path has a length limit.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kt-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// A headless shell of `program` on `backend` in the background, with its inspector socket in `dir`. Its stderr goes to
/// `dir/shell.err`. The shell is killed and reaped on drop.
struct Shell {
    child: Child,
    socket: PathBuf,
    err: PathBuf,
}

impl Shell {
    fn start(dir: &Path, program: &str, backend: &str) -> Shell {
        Shell::start_with(dir, program, backend, &[])
    }

    /// As `start`, with extra arguments for `kachel run` (before the program).
    fn start_with(dir: &Path, program: &str, backend: &str, extra: &[&str]) -> Shell {
        Shell::start_env(dir, program, backend, extra, &[])
    }

    /// As `start_with`, with the variables `env` set. `KACHEL_FRAME_LOG` is removed first, so a test sees it only when it
    /// sets it (#126).
    fn start_env(dir: &Path, program: &str, backend: &str, extra: &[&str], env: &[(&str, &str)]) -> Shell {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        let socket = dir.join("s.sock");
        let err = dir.join("shell.err");
        let child = common::kachel()
            .current_dir(dir)
            .env_remove("KACHEL_FRAME_LOG")
            .envs(env.iter().copied())
            .args(["run", "--headless", "--inspect-socket"])
            .arg(&socket)
            .with_backend(backend)
            .args(extra)
            .arg("main.kl")
            .stdout(Stdio::null())
            .stderr(fs::File::create(&err).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut shell = Shell { child, socket, err };
        // The file is there before `listen`: only a connection shows that the shell answers.
        common::wait_for_connection(&shell.socket, Duration::from_secs(30), || {
            if let Ok(Some(status)) = shell.child.try_wait() {
                panic!("the shell exited before it opened its socket ({status})");
            }
        });
        shell
    }

    /// `kachel inspect --socket SOCKET ARGS`.
    fn inspect(&self, args: &[&str]) -> Output {
        common::kachel()
            .arg("inspect")
            .arg("--socket")
            .arg(&self.socket)
            .args(args)
            .output()
            .expect("kachel inspect runs")
    }

    /// `kachel inspect` with a stdout pipe whose reader has already closed.
    fn inspect_with_closed_stdout(&self, args: &[&str]) -> Output {
        let mut child = common::kachel()
            .arg("inspect")
            .arg("--socket")
            .arg(&self.socket)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("kachel inspect runs");
        drop(child.stdout.take());
        child.wait_with_output().expect("kachel inspect exits")
    }

    fn stderr(&self) -> String {
        fs::read_to_string(&self.err).unwrap_or_default()
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A button whose handler writes its state and then panics: the write is undone, the panic is reported, and the shell goes on
/// (ADR 0009, ADR 0031).
const PANICKING: &str = r#"import "kachel/shell"

component Counter()
  state count = 0
  Text {
    text = "boom",
    on_click = fn()
      count = count + 1
      panic("boom")
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Counter {})
end
"#;

/// One button at the top left of the bar, whose handler counts its clicks.
const COUNTING: &str = r#"import "kachel/shell"

component Counter()
  state count = 0
  Text { text = "go", on_click = fn() count = count + 1 end }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Counter {})
end
"#;

#[test]
fn a_panicking_handler_leaves_state_unchanged_and_the_shell_running() {
    for backend in BACKENDS {
        let dir = scratch(&format!("panic-{backend}"));
        let shell = Shell::start(&dir, PANICKING, backend);

        let before = stdout(&shell.inspect(&["state.get", "path=Counter"]));
        assert!(before.contains("state count = 0"), "{backend}: before the click: {before}");

        let clicked = shell.inspect(&["click", "surface=bar-HEADLESS-1", "node=0/0"]);
        assert!(!clicked.status.success(), "{backend}: a panic is an error of the request");
        assert!(stderr_of(&clicked).contains("boom"), "{backend}: the panic is in the error: {}", stderr_of(&clicked));

        let after = stdout(&shell.inspect(&["state.get", "path=Counter"]));
        assert_eq!(before, after, "{backend}: the write of the panicking handler is undone");

        let tree = shell.inspect(&["tree"]);
        assert!(tree.status.success(), "{backend}: the shell still answers: {}", stderr_of(&tree));
        assert!(stdout(&tree).contains("surface bar-HEADLESS-1"), "{backend}: {}", stdout(&tree));

        assert!(shell.stderr().contains("boom"), "{backend}: the panic is reported on stderr: {}", shell.stderr());
    }
}

/// A computed picture whose file is a FIFO that nothing writes at first (M7-12): the worker reads it and waits, and the
/// shell goes on. The click counts the handler's runs in the state of `Host`.
const HELD_PICTURE: &str = r#"import "kachel/shell"

component Host()
  state path = "held.png"
  state clicks = 0
  Box {
    width = 200px, height = 40px,
    on_click = fn() clicks = clicks + 1 end,
    paint = [Image(path)],
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Host {})
end
"#;

/// The 1 x 1 PNG that is written into the FIFO.
const PICTURE_BYTES: &[u8] = include_bytes!("../../../tests/golden/check/image_file/ok.png");
/// A 48 x 32 JPEG, the picture the FIFO of `WAITING_PICTURES` gets.
const PICTURE_JPEG: &[u8] = include_bytes!("../../../tests/golden/inspect/large_pictures/small.jpg");

/// M7-12: a picture that is held up in its read (a FIFO that nothing writes) does not hold up the inspector or a
/// handler. A click runs its handler and changes the state while the picture says `loading`; writing the file into the
/// FIFO makes the picture `ready`, and nothing is reported on stderr.
#[test]
fn a_held_up_picture_does_not_hold_up_the_inspector_or_a_handler() {
    for backend in BACKENDS {
        let dir = scratch(&format!("held-{backend}"));
        let fifo = dir.join("held.png");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
        assert!(made.success(), "{backend}: the FIFO is made");
        let shell = Shell::start(&dir, HELD_PICTURE, backend);

        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(tree.contains("\"state\":\"loading\""), "{backend}: the picture waits for its file: {tree}");

        let hit = shell.inspect(&["click", "surface=bar-HEADLESS-1", "x=1", "y=1"]);
        assert!(hit.status.success(), "{backend}: {}", stderr_of(&hit));
        assert!(!stdout(&hit).contains("nothing"), "{backend}: the click hits the box: {}", stdout(&hit));
        let state = stdout(&shell.inspect(&["state.get", "path=Host"]));
        assert!(state.contains("state clicks = 1"), "{backend}: the handler ran while the picture loads: {state}");
        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(tree.contains("\"state\":\"loading\""), "{backend}: still loading after the click: {tree}");

        // The worker is reading the FIFO now: writing the file lets it finish.
        let mut file = fs::OpenOptions::new().write(true).open(&fifo).expect("the worker reads the FIFO");
        file.write_all(PICTURE_BYTES).expect("the picture is written");
        drop(file);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let tree = stdout(&shell.inspect(&["tree", "--json"]));
            if tree.contains("\"state\":\"ready\"") {
                break;
            }
            assert!(Instant::now() < deadline, "{backend}: the picture is ready once its file is written: {tree}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!shell.stderr().contains("W0017"), "{backend}: a picture that is shown is not reported");
    }
}

/// A computed picture that is a FIFO nothing writes at first, with an `on_load` that counts its calls in the state of
/// `Host` (M10, ADR 0091).
const HELD_ON_LOAD: &str = r#"import "kachel/shell"

component Host()
  state path = "held.png"
  state loads = 0
  Box {
    width = 200px, height = 40px,
    paint = [Image(path)],
    on_load = fn(r) loads = loads + 1 end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Host {})
end
"#;

/// M10, ADR 0091: an `on_load` handler is not called while its picture is read, and it is called once the picture is
/// ready (a FIFO written by the test). The handler runs on the real clock, and nothing is reported on stderr.
#[test]
fn an_on_load_handler_waits_for_its_picture_to_be_read() {
    for backend in BACKENDS {
        let dir = scratch(&format!("on-load-{backend}"));
        let fifo = dir.join("held.png");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
        assert!(made.success(), "{backend}: the FIFO is made");
        let shell = Shell::start(&dir, HELD_ON_LOAD, backend);

        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(tree.contains("\"state\":\"loading\""), "{backend}: the picture waits for its file: {tree}");
        let state = stdout(&shell.inspect(&["state.get", "path=Host"]));
        assert!(state.contains("state loads = 0"), "{backend}: the handler is not called while loading: {state}");

        // The worker is reading the FIFO now: writing the file lets it finish, and the handler is called.
        let mut file = fs::OpenOptions::new().write(true).open(&fifo).expect("the worker reads the FIFO");
        file.write_all(PICTURE_BYTES).expect("the picture is written");
        drop(file);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let state = stdout(&shell.inspect(&["state.get", "path=Host"]));
            if state.contains("state loads = 1") {
                break;
            }
            assert!(Instant::now() < deadline, "{backend}: the handler is called once the picture is ready: {state}");
            std::thread::sleep(Duration::from_millis(50));
        }
        let state = stdout(&shell.inspect(&["state.get", "path=Host"]));
        assert!(state.contains("state loads = 1"), "{backend}: the handler is called once, not again: {state}");
        assert!(!shell.stderr().contains("W0017"), "{backend}: a picture that is shown is not reported");
    }
}

/// A source of `kachel/material` whose picture is a FIFO that nothing writes at first (ADR 0092). `go` closes the
/// branch that holds the source.
const HELD_SOURCE: &str = r#"import "kachel/material"
import "kachel/shell"

fn say(r: Result[material.Scheme, string]): string
  match r
    Ok(s) => "{s.light.primary} {s.dark.primary}"
    Err(e) => "err: {e}"
  end
end

fn see(path: string): string
  match material.from_picture(path, material.TonalSpot)
    Pending => "pending"
    Done(r) => say(r)
  end
end

component Held()
  Text { id = "held", text = see("held.png") }
end

component Host()
  state open = true
  Column {
    Text { id = "go", text = "close", on_click = fn() open = false end },
    if open then Held {} end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Host {})
end
"#;

/// The 16 x 16 PNG of one color (#6750a4) that the FIFO of the sources gets: the golden case
/// `inspect/material_picture`.
const SOLID_PNG: &[u8] = include_bytes!("../../../tests/golden/inspect/material_picture/solid.png");

/// The scheme of `SOLID_PNG` in TonalSpot, light and dark.
const SCHEME_OF_PICTURE: &str = "#65558f #cfbdfe";

/// M10, ADR 0092: a source of `kachel/material` is `Pending` while its picture is held up, and shows its scheme once
/// the file is written; the inspector answers meanwhile.
#[test]
fn a_source_of_a_held_up_picture_is_pending_until_its_file_is_written() {
    for backend in BACKENDS {
        let dir = scratch(&format!("held-source-{backend}"));
        let fifo = dir.join("held.png");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
        assert!(made.success(), "{backend}: the FIFO is made");
        let shell = Shell::start(&dir, HELD_SOURCE, backend);

        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(tree.contains("\"text\":\"pending\""), "{backend}: the source is pending: {tree}");

        let mut file = fs::OpenOptions::new().write(true).open(&fifo).expect("the worker reads the FIFO");
        file.write_all(SOLID_PNG).expect("the picture is written");
        drop(file);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let tree = stdout(&shell.inspect(&["tree", "--json"]));
            if tree.contains(SCHEME_OF_PICTURE) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{backend}: the source shows its scheme once the file is written: {tree}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!shell.stderr().contains("E0"), "{backend}: no error is reported: {}", shell.stderr());
    }
}

/// M10, ADR 0092: a wait does not end while a picture of a source is held up, and gives up with E0035 meanwhile. Once
/// the file is written the wait answers.
#[test]
fn a_wait_does_not_end_while_a_picture_of_a_source_is_held_up() {
    for backend in BACKENDS {
        let dir = scratch(&format!("held-wait-{backend}"));
        let fifo = dir.join("held.png");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
        assert!(made.success(), "{backend}: the FIFO is made");
        let shell = Shell::start(&dir, HELD_SOURCE, backend);

        let waited = shell.inspect(&["wait", "timeout=300"]);
        assert!(!waited.status.success(), "{backend}: a held picture keeps the shell busy");
        assert!(stderr_of(&waited).contains("E0035"), "{backend}: {}", stderr_of(&waited));

        let mut file = fs::OpenOptions::new().write(true).open(&fifo).expect("the worker reads the FIFO");
        file.write_all(SOLID_PNG).expect("the picture is written");
        drop(file);
        let waited = shell.inspect(&["wait", "timeout=5000"]);
        assert!(
            waited.status.success(),
            "{backend}: the wait answers once the file is written: {}",
            stderr_of(&waited)
        );
        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(tree.contains(SCHEME_OF_PICTURE), "{backend}: the scheme is there: {tree}");
    }
}

/// M10, ADR 0092: a source whose component leaves while its picture is held up leaves nothing behind: nothing waits for
/// the picture any more, and the shell goes on. The component owns the source (SPEC 9.1), not the branch it is in.
#[test]
fn a_source_whose_component_leaves_before_its_picture_answers_leaves_nothing_behind() {
    for backend in BACKENDS {
        let dir = scratch(&format!("held-closed-{backend}"));
        let fifo = dir.join("held.png");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
        assert!(made.success(), "{backend}: the FIFO is made");
        let shell = Shell::start(&dir, HELD_SOURCE, backend);
        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(tree.contains("\"text\":\"pending\""), "{backend}: the source is pending: {tree}");

        let clicked = shell.inspect(&["click", "surface=bar-HEADLESS-1", "node=0/0/0"]);
        assert!(clicked.status.success(), "{backend}: {}", stderr_of(&clicked));
        let tree = stdout(&shell.inspect(&["tree", "--json"]));
        assert!(!tree.contains("\"id\":\"held\""), "{backend}: the component is gone: {tree}");
        let waited = shell.inspect(&["wait", "timeout=5000"]);
        assert!(waited.status.success(), "{backend}: nothing waits for the closed source: {}", stderr_of(&waited));
    }
}

/// Four pictures of one FIFO and a shader, in a bar on the real clock (ADR 0091). `fade`, `grow` and `other` have a
/// picture of their own and wait for it; `plain` has only a child with one, so it glides at once. `same` is the shader
/// of `grow`.
const WAITING_PICTURES: &str = r#"import "kachel/shell"

fn same(input, p: {amount: float})
  input.content(input.pos) * p.amount
end

let held = "held.jpg"

component Bar()
  state show_it = true
  Row { gap = 4px,
    if show_it then
      Box { id = "fade", width = 60px, height = 30px, paint = [Image(held)], opacity = 1.0 ~ Ease(400ms),
        starting = { opacity = 0.0 }, exiting = { opacity = 0.0 } }
    end,
    Box { id = "grow", width = 60px ~ Ease(400ms), height = 30px, paint = [Image(held)],
      effect = Shader(same, {amount = 1.0}), starting = { width = 0px } },
    Box { id = "plain", width = 60px, height = 30px, paint = [Fill(#ff0000)], opacity = 1.0 ~ Ease(400ms),
      starting = { opacity = 0.0 },
      Box { id = "inner", width = 10px, height = 10px, paint = [Image(held)] } },
    Box { id = "other", width = 60px, height = 30px, paint = [Image(held)], opacity = 1.0 ~ Ease(400ms),
      starting = { opacity = 0.5, paint = [Fill(#00ff00)] } },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
end
"#;

/// The node with the id `id` in a tree of `kachel inspect tree --json`, if there is one.
fn find_node<'a>(value: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("id").and_then(serde_json::Value::as_str) == Some(id) && map.contains_key("computed") {
                return Some(value);
            }
            map.values().find_map(|child| find_node(child, id))
        }
        serde_json::Value::Array(items) => items.iter().find_map(|child| find_node(child, id)),
        _ => None,
    }
}

/// The node `id` of the shell's tree, if it is there.
fn node_in_tree(shell: &Shell, id: &str) -> Option<serde_json::Value> {
    let tree: serde_json::Value = serde_json::from_str(&stdout(&shell.inspect(&["tree", "--json"]))).expect("JSON");
    find_node(&tree, id).cloned()
}

fn waits_for_picture(node: &serde_json::Value) -> bool {
    node.get("waits_for_picture").and_then(serde_json::Value::as_bool).unwrap_or(false)
}

fn opacity_of(node: &serde_json::Value) -> f64 {
    node["computed"]["opacity"].as_f64().expect("the node has an opacity")
}

fn width_of(node: &serde_json::Value) -> f64 {
    node["bounds"]["w"].as_f64().expect("the node has a width")
}

#[test]
fn a_starting_glide_waits_for_its_loading_picture_and_the_waiting_nodes_are_shown_so() {
    for backend in BACKENDS {
        let dir = scratch(&format!("waiting-{backend}"));
        let fifo = dir.join("held.jpg");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
        assert!(made.success(), "{backend}: the FIFO is made");
        let shell = Shell::start(&dir, WAITING_PICTURES, backend);
        std::thread::sleep(Duration::from_millis(600));

        // The FIFO is not written, so the pictures are still loading: the glides wait, and the nodes show their
        // `starting` values.
        let fade = node_in_tree(&shell, "fade").expect("fade is in the tree");
        assert!(waits_for_picture(&fade), "{backend}: fade waits: {fade}");
        assert_eq!(opacity_of(&fade), 0.0, "{backend}: fade shows its starting opacity: {fade}");
        assert!(fade["animations"].as_array().is_none_or(Vec::is_empty), "{backend}: no glide runs: {fade}");
        assert!(
            fade["modifiers"].to_string().contains("starting"),
            "{backend}: the starting modifier is active: {fade}"
        );

        let grow = node_in_tree(&shell, "grow").expect("grow is in the tree");
        assert!(waits_for_picture(&grow), "{backend}: grow waits: {grow}");
        assert_eq!(width_of(&grow), 0.0, "{backend}: grow is as wide as its starting width: {grow}");

        let plain = node_in_tree(&shell, "plain").expect("plain is in the tree");
        assert!(!waits_for_picture(&plain), "{backend}: plain has no picture of its own: {plain}");
        assert_eq!(opacity_of(&plain), 1.0, "{backend}: plain glided to its opacity: {plain}");

        let other = node_in_tree(&shell, "other").expect("other is in the tree");
        assert!(waits_for_picture(&other), "{backend}: other waits: {other}");
        assert_eq!(opacity_of(&other), 0.5, "{backend}: other shows its starting opacity: {other}");

        // Nothing is ready, so the wait gives up (E0035): a waiting node is not idle.
        let waited = shell.inspect(&["wait", "timeout=500"]);
        assert!(!waited.status.success(), "{backend}: a waiting picture keeps the shell busy");
        assert!(stderr_of(&waited).contains("E0035"), "{backend}: {}", stderr_of(&waited));

        // A waiting node that leaves runs its `exiting` block and is gone after its time, without an error.
        let hidden = shell.inspect(&["state.set", "path=Bar", "name=show_it", "value=false"]);
        assert!(hidden.status.success(), "{backend}: {}", stderr_of(&hidden));
        std::thread::sleep(Duration::from_millis(600));
        assert!(node_in_tree(&shell, "fade").is_none(), "{backend}: fade is gone after its exit");
        let log = shell.stderr();
        assert!(!log.contains("error") && !log.contains("panicked"), "{backend}: no error on stderr: {log}");

        // The FIFO is written: `grow` and `other` stop waiting and end at their own values.
        let mut file = fs::OpenOptions::new().write(true).open(&fifo).expect("the worker reads the FIFO");
        file.write_all(PICTURE_JPEG).expect("the picture is written");
        drop(file);
        let deadline = Instant::now() + Duration::from_secs(10);
        while ["grow", "other"].iter().any(|id| node_in_tree(&shell, id).is_some_and(|node| waits_for_picture(&node))) {
            assert!(Instant::now() < deadline, "{backend}: the pictures are ready once their file is written");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(600));
        let grow = node_in_tree(&shell, "grow").expect("grow is in the tree");
        assert_eq!(width_of(&grow), 60.0, "{backend}: grow ends at its own width: {grow}");
        let other = node_in_tree(&shell, "other").expect("other is in the tree");
        assert_eq!(opacity_of(&other), 1.0, "{backend}: other ends at its own opacity: {other}");
    }
}

#[test]
fn an_inspector_exits_cleanly_when_its_stdout_pipe_is_closed() {
    for backend in BACKENDS {
        let dir = scratch(&format!("closed-stdout-{backend}"));
        let shell = Shell::start(&dir, COUNTING, backend);

        for args in [&["tree"][..], &["--json", "tree"][..]] {
            let output = shell.inspect_with_closed_stdout(args);
            assert!(output.status.success(), "{backend}: {args:?}: {}", stderr_of(&output));
            assert!(!stderr_of(&output).contains("panicked at"), "{backend}: {args:?}: {}", stderr_of(&output));
        }
    }
}

#[test]
fn a_click_at_a_point_runs_the_handler_under_it() {
    for backend in BACKENDS {
        let dir = scratch(&format!("click-{backend}"));
        let shell = Shell::start(&dir, COUNTING, backend);

        let hit = shell.inspect(&["click", "surface=bar-HEADLESS-1", "x=1", "y=1"]);
        assert!(hit.status.success(), "{backend}: {}", stderr_of(&hit));
        assert_eq!(stdout(&hit), "clicked 0/0\n", "{backend}");

        // The button is the root of the bar and fills it, so a point below the bar hits nothing.
        let miss = shell.inspect(&["click", "surface=bar-HEADLESS-1", "x=1", "y=100"]);
        assert_eq!(stdout(&miss), "clicked nothing\n", "{backend}");

        let state = stdout(&shell.inspect(&["state.get", "path=Counter"]));
        assert!(state.contains("state count = 1"), "{backend}: one click counted: {state}");
    }
}

/// A button in a component whose handler schedules a timer that writes the state of that component. The component is
/// removed before the timer fires, so the timer writes a released cell (ADR 0024): the shell must go on.
const TIMER_AFTER_REMOVAL: &str = r#"import "kachel/shell"
import "std/time"

component Counter()
  state n = 0
  Text {
    text = "go",
    on_click = fn() time.after(500ms, fn() n = n + 1 end) end,
  }
end

component Host()
  state show = true
  Column {
    if show then Counter {} else Text { text = "gone" } end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Host {})
end
"#;

#[test]
fn a_timer_that_writes_the_state_of_a_removed_component_does_not_crash() {
    for backend in BACKENDS {
        let dir = scratch(&format!("timer-{backend}"));
        fs::write(dir.join("clock.json"), r#"{"start": "2026-12-19T12:34:00Z", "tz": "Europe/Berlin"}"#)
            .expect("the clock is written");
        let shell = Shell::start_with(&dir, TIMER_AFTER_REMOVAL, backend, &["--fake", "time=clock.json"]);

        let clicked = shell.inspect(&["click", "surface=bar-HEADLESS-1", "x=1", "y=1"]);
        assert!(clicked.status.success(), "{backend}: {}", stderr_of(&clicked));
        let hidden = shell.inspect(&["state.set", "path=Host", "name=show", "value=false"]);
        assert!(hidden.status.success(), "{backend}: {}", stderr_of(&hidden));
        let advanced = shell.inspect(&["clock.advance", "by=1000"]);
        assert!(advanced.status.success(), "{backend}: {}", stderr_of(&advanced));

        let tree = shell.inspect(&["tree"]);
        assert!(tree.status.success(), "{backend}: the shell still answers: {}", stderr_of(&tree));
        assert!(stdout(&tree).contains("gone"), "{backend}: the component is removed: {}", stdout(&tree));
        assert!(!shell.stderr().contains("panic"), "{backend}: no panic: {}", shell.stderr());
    }
}

/// A bar whose root is an element, `Row { Counter {} }`, not an instance: the instance below it is still a component with a
/// path (ADR 0030).
const ELEMENT_ROOT: &str = r#"import "kachel/shell"

component Counter()
  state count = 3
  Text { text = show(count) }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Row { Counter {} })
end
"#;

#[test]
fn a_component_below_an_element_root_of_a_bar_has_a_path() {
    for backend in BACKENDS {
        let dir = scratch(&format!("element-{backend}"));
        let shell = Shell::start(&dir, ELEMENT_ROOT, backend);

        let state = shell.inspect(&["state.get", "path=Counter"]);
        assert!(state.status.success(), "{backend}: the component has a path: {}", stderr_of(&state));
        assert!(stdout(&state).contains("state count = 3"), "{backend}: {}", stdout(&state));
    }
}

/// A button that fades to its hover colour over 200 ms (ADR 0067), for a `wait` on a real clock (#122).
const HOVER_FADE: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  Text { text = "fade", padding = 8px, paint = [Fill(p.slate_700)] ~ Ease(200ms), hover = { paint = [Fill(p.sky_500)] } }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A clock text read every 10 ms: a timer is always due, so the shell never becomes idle on a real clock either (#122).
const LOOPING_CLOCK: &str = r#"import "kachel/shell"
import "std/time"

component Bar({output})
  Text { text = time.format(time.now(10ms), "%3f") }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {output = "HEADLESS-1"})
end
"#;

#[test]
fn a_wait_on_a_real_clock_answers_once_the_transition_has_ended() {
    for backend in BACKENDS {
        let dir = scratch(&format!("wait-real-{backend}"));
        let shell = Shell::start(&dir, HOVER_FADE, backend);
        let hovered = shell.inspect(&["pointer", "surface=bar-HEADLESS-1", "x=20", "y=20", "action=move"]);
        assert!(hovered.status.success(), "{backend}: {}", stderr_of(&hovered));

        let started = Instant::now();
        let waited = shell.inspect(&["--json", "wait"]);
        let elapsed = started.elapsed();
        assert!(waited.status.success(), "{backend}: {}", stderr_of(&waited));
        assert!(elapsed < Duration::from_secs(2), "{backend}: the wait answers within 2 s, took {elapsed:?}");

        let tree = stdout(&shell.inspect(&["--json", "tree", "surface=bar-HEADLESS-1"]));
        assert!(!tree.contains("\"animations\""), "{backend}: nothing animates after the wait: {tree}");
    }
}

#[test]
fn a_wait_on_a_real_clock_gives_up_with_e0035_after_its_timeout() {
    for backend in BACKENDS {
        let dir = scratch(&format!("wait-busy-{backend}"));
        let shell = Shell::start(&dir, LOOPING_CLOCK, backend);

        let started = Instant::now();
        let waited = shell.inspect(&["wait", "timeout=300"]);
        let elapsed = started.elapsed();
        assert!(!waited.status.success(), "{backend}: a busy shell does not become idle");
        assert!(stderr_of(&waited).contains("E0035"), "{backend}: {}", stderr_of(&waited));
        assert!(elapsed < Duration::from_secs(5), "{backend}: the wait gives up near its timeout, took {elapsed:?}");

        // A request on another connection is answered while a wait is parked (#122): the wait is not run in the loop.
        let socket = shell.socket.clone();
        let parked = std::thread::spawn(move || {
            common::kachel()
                .arg("inspect")
                .arg("--socket")
                .arg(&socket)
                .args(["wait", "timeout=1500"])
                .output()
                .expect("kachel inspect runs")
        });
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        let tree = shell.inspect(&["tree"]);
        assert!(tree.status.success(), "{backend}: {}", stderr_of(&tree));
        assert!(started.elapsed() < Duration::from_secs(1), "{backend}: the tree is answered while the wait is parked");
        let parked = parked.join().expect("the parked wait returns");
        assert!(stderr_of(&parked).contains("E0035"), "{backend}: {}", stderr_of(&parked));
    }
}

/// The clock of a headless shell that does not move by itself: `clock.advance` moves it (ADR 0031).
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:05Z"}"#;

/// A button that opens a panel which slides in and out (#120): the program of the frame log test (#126).
const SLIDING_PANEL: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  Row { padding = 4px,
    Box {
      Text { text = "panel", on_click = fn() open = not open end },
    },
    if open then
      Panel { position = TopRight, margin = 4px,
        padding = 16px, translate_y = 0px ~ Ease(200ms), opacity = 1.0 ~ Ease(200ms), paint = [Fill(p.slate_700)],
        starting = { opacity = 0.0, translate_y = -8px },
        exiting = { opacity = 0.0, translate_y = -8px },
        Text { text = "sliding" } },
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// The lines of the frame log at `log`, each parsed as JSON (#126).
fn frame_lines(log: &Path, backend: &str) -> Vec<serde_json::Value> {
    let text = fs::read_to_string(log).unwrap_or_default();
    text.lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("{backend}: a frame line is JSON ({e}): {line}"))
        })
        .collect()
}

/// Whether a frame line presented the surface `name` (#126).
fn presents(line: &serde_json::Value, name: &str) -> bool {
    line["surfaces"].as_array().is_some_and(|surfaces| surfaces.iter().any(|surface| surface["name"] == name))
}

#[test]
fn the_frame_log_names_the_sliding_panel_and_adds_no_line_while_nothing_moves() {
    for backend in BACKENDS {
        let dir = scratch(&format!("flog-{backend}"));
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock file is written");
        let log = dir.join("frames.jsonl");
        let log_path = log.to_str().expect("a UTF-8 path");
        let shell = Shell::start_env(
            &dir,
            SLIDING_PANEL,
            backend,
            &["--fake", "time=clock.json"],
            &[("KACHEL_FRAME_LOG", log_path)],
        );

        let clicked = shell.inspect(&["click", "surface=bar-HEADLESS-1", "node=0/0/0/0"]);
        assert!(clicked.status.success(), "{backend}: {}", stderr_of(&clicked));
        let advanced = shell.inspect(&["clock.advance", "by=100"]);
        assert!(advanced.status.success(), "{backend}: {}", stderr_of(&advanced));

        let lines = frame_lines(&log, backend);
        assert!(!lines.is_empty(), "{backend}: the slide writes frames to the log");
        for line in &lines {
            assert!(line["t"].is_i64(), "{backend}: t is an integer: {line}");
            assert!(line["wall_us"].is_f64() && line["cpu_us"].is_f64(), "{backend}: the timings are numbers: {line}");
            assert!(line["surfaces"].is_array(), "{backend}: surfaces is a list: {line}");
            let (present, cpu) = (line["present_us"].as_f64(), line["cpu_us"].as_f64());
            assert!(
                present.is_some_and(|p| p >= 0.0 && p <= cpu.unwrap_or(0.0)),
                "{backend}: present_us is part of cpu_us: {line}"
            );
            for surface in line["surfaces"].as_array().into_iter().flatten() {
                assert!(
                    surface["presented"].is_boolean(),
                    "{backend}: each surface says whether it was presented: {line}"
                );
                assert!(
                    matches!(surface["texture"].as_str(), Some("none" | "drawn" | "moved")),
                    "{backend}: each surface says how its panel was drawn as a texture: {line}"
                );
            }
        }
        assert!(lines.iter().any(|line| presents(line, "panel-1")), "{backend}: a frame of the slide names panel-1");
        // The panel moves as a texture (M7-05): the first frame of the slide draws it, the frames after it move it.
        let textures: Vec<&str> = lines
            .iter()
            .flat_map(|line| line["surfaces"].as_array().into_iter().flatten())
            .filter(|surface| surface["name"] == "panel-1")
            .filter_map(|surface| surface["texture"].as_str())
            .collect();
        assert_eq!(textures.first(), Some(&"drawn"), "{backend}: the slide draws the panel first: {textures:?}");
        assert!(textures.contains(&"moved"), "{backend}: the slide moves the texture: {textures:?}");

        // Let the slide end: then nothing animates, and a second advance writes no line.
        assert!(shell.inspect(&["clock.advance", "by=1000"]).status.success(), "{backend}: the clock advances");
        let settled = frame_lines(&log, backend).len();
        assert!(shell.inspect(&["clock.advance", "by=1000"]).status.success(), "{backend}: the clock advances");
        assert_eq!(
            frame_lines(&log, backend).len(),
            settled,
            "{backend}: an advance with nothing animating adds no line"
        );
    }
}

/// A bar whose clock ticks, and whose `open` text opens a panel of two texts: the program of the node count test (#142).
const TICKING: &str = r#"import "kachel/shell"
import "std/time"

component Bar({output})
  state open = false
  Row { padding = 4px,
    Text { text = time.format(time.now(1s), "%H:%M:%S") },
    Text { text = "open", on_click = fn() open = not open end },
    Text { text = "two" },
    Text { text = "three" },
    if open then
      Panel { position = TopRight, padding = 8px, Text { text = "a" }, Text { text = "b" } },
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// The `nodes` that the frame line gives the surface `name`, None when the line does not name it (#142).
fn nodes_of(line: &serde_json::Value, name: &str) -> Option<u64> {
    line["surfaces"].as_array()?.iter().find(|surface| surface["name"] == name)?["nodes"].as_u64()
}

#[test]
fn the_frame_log_counts_the_nodes_that_changed() {
    for backend in BACKENDS {
        let dir = scratch(&format!("flog-nodes-{backend}"));
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock file is written");
        let log = dir.join("frames.jsonl");
        let log_path = log.to_str().expect("a UTF-8 path");
        let shell =
            Shell::start_env(&dir, TICKING, backend, &["--fake", "time=clock.json"], &[("KACHEL_FRAME_LOG", log_path)]);

        // The socket opens before the first frame is drawn. A request is answered after it, so its line is in the log then.
        assert!(shell.inspect(&["tree"]).status.success(), "{backend}: the first frame is drawn");

        // The clock ticks: the text of the time is the one node that changed.
        let before = frame_lines(&log, backend).len();
        assert!(shell.inspect(&["clock.advance", "by=1000"]).status.success(), "{backend}: the clock advances");
        let lines = frame_lines(&log, backend);
        let first = lines.get(before).unwrap_or_else(|| panic!("{backend}: the tick writes a frame"));
        assert_eq!(nodes_of(first, "bar-HEADLESS-1"), Some(1), "{backend}: the time text changed: {first}");

        // The click opens the panel: the bar changed no node, and the panel has its three nodes.
        let before = lines.len();
        let clicked = shell.inspect(&["click", "surface=bar-HEADLESS-1", "node=0/0/1"]);
        assert!(clicked.status.success(), "{backend}: {}", stderr_of(&clicked));
        let lines = frame_lines(&log, backend);
        let opened = lines[before..]
            .iter()
            .find(|line| presents(line, "panel-1"))
            .unwrap_or_else(|| panic!("{backend}: the click opens panel-1 in a frame"));
        assert_eq!(nodes_of(opened, "bar-HEADLESS-1"), Some(0), "{backend}: the bar changed no node: {opened}");
        assert_eq!(nodes_of(opened, "panel-1"), Some(3), "{backend}: the panel has three nodes: {opened}");

        // The next tick changes the bar's time again, and the panel changes nothing.
        let before = lines.len();
        assert!(shell.inspect(&["clock.advance", "by=1000"]).status.success(), "{backend}: the clock advances");
        let lines = frame_lines(&log, backend);
        let ticked = lines.get(before).unwrap_or_else(|| panic!("{backend}: the tick writes a frame"));
        assert_eq!(nodes_of(ticked, "bar-HEADLESS-1"), Some(1), "{backend}: the time text changed: {ticked}");
        assert_eq!(nodes_of(ticked, "panel-1"), Some(0), "{backend}: the panel changed no node: {ticked}");
    }
}

#[test]
fn without_the_variable_no_frame_log_is_written() {
    for backend in BACKENDS {
        let dir = scratch(&format!("flog-off-{backend}"));
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock file is written");
        let shell = Shell::start_with(&dir, SLIDING_PANEL, backend, &["--fake", "time=clock.json"]);

        let clicked = shell.inspect(&["click", "surface=bar-HEADLESS-1", "node=0/0/0/0"]);
        assert!(clicked.status.success(), "{backend}: {}", stderr_of(&clicked));
        assert!(shell.inspect(&["clock.advance", "by=100"]).status.success(), "{backend}: the clock advances");

        assert!(!dir.join("frames.jsonl").exists(), "{backend}: no frame log without KACHEL_FRAME_LOG");
        assert!(!shell.stderr().contains("W0016"), "{backend}: no W0016 without the variable: {}", shell.stderr());
    }
}
