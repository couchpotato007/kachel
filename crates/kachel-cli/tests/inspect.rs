//! The inspector of a headless shell, driven through `kachel inspect` (SPEC 11.2, ADR 0031). A shell runs in the background
//! and is killed when a test ends, also when the test fails; every wait has a timeout. Each test runs on both backends
//! (ADR 0049).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{flag, BACKENDS};

const KACHEL: &str = env!("CARGO_BIN_EXE_kachel");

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
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        let socket = dir.join("s.sock");
        let err = dir.join("shell.err");
        let child = Command::new(KACHEL)
            .current_dir(dir)
            .args(["run", "--headless", "--inspect-socket"])
            .arg(&socket)
            .arg(flag(backend))
            .args(extra)
            .arg("main.kl")
            .stdout(Stdio::null())
            .stderr(fs::File::create(&err).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut shell = Shell { child, socket, err };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !shell.socket.exists() {
            if let Ok(Some(status)) = shell.child.try_wait() {
                panic!("the shell exited before it opened its socket ({status})");
            }
            assert!(Instant::now() < deadline, "the shell did not open its socket within 30 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        shell
    }

    /// `kachel inspect --socket SOCKET ARGS`.
    fn inspect(&self, args: &[&str]) -> Output {
        Command::new(KACHEL)
            .arg("inspect")
            .arg("--socket")
            .arg(&self.socket)
            .args(args)
            .output()
            .expect("kachel inspect runs")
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
  Button {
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
  Button { text = "go", on_click = fn() count = count + 1 end }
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
  Button {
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
        let advanced = shell.inspect(&["time.advance", "ms=1000"]);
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
