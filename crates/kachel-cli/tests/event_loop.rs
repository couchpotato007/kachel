//! The event loop with the sources of a shell (SPEC 9.1, ADR 0025): a source is owned by the component that opened it,
//! and when that component is destroyed its timer is removed with it. Each test runs on both backends (ADR 0049).

#[allow(dead_code)]
mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::{WithBackend, PROGRAM_BACKENDS};
use kachel_ir::{Clock, Fake, FnId, Program, Runtime};
use kachel_jit::{Compiled, JitEvaluator};
use kachel_sema::{analyze, Arg};
use kachel_ui::Tree;

/// A runtime of `program` on `backend` (`interp` or `jit`), whose output goes to `out`. The JIT runs the components of the
/// program as the session does (ADR 0049): their entries are compiled, and the session runs on them.
fn runtime_on<'a>(backend: &str, program: &'a Program, out: &'a mut Vec<u8>, clock: Clock) -> Runtime<'a> {
    match backend {
        "interp" => Runtime::new(program, out, clock).expect("a runtime"),
        "jit" => {
            let entries: Vec<FnId> = program.components.iter().map(|component| component.function).collect();
            let mono = kachel_ir::monomorphize(program, &entries);
            let compiled = Compiled::compile_session(&mono).expect("the components compile on the JIT");
            Runtime::with_evaluator(program, clock, None, move |state| {
                Box::new(JitEvaluator::new(compiled, program, out, state))
            })
            .expect("a runtime")
        }
        other => panic!("there is no backend {other}"),
    }
}

const PROGRAM: &str = r#"import "std/time"

component Ticker()
  Text { text = time.format(time.now(1s), "%S") }
end

component Host()
  state shown = true
  Column {
    if shown then
      Ticker {},
    end,
  }
end
"#;

#[test]
fn a_destroyed_component_takes_its_source_and_timer_with_it() {
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_sources_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program.components.iter().find(|c| c.name == "Host").expect("the program has Host");

        let clock = Clock::Fake(Fake { start: 0, until: 60_000, zone: None });
        let mut out = Vec::new();
        let mut runtime = runtime_on(backend, &program, &mut out, clock);
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        assert_eq!(tree.pending_timers(), 1, "{backend}: the source of Ticker has its timer");

        tree.set_state("Host", "shown", "false").expect("the state is set");
        assert_eq!(tree.pending_timers(), 0, "{backend}: destroying Ticker removed its timer");
    }
}

const LINES_PROGRAM: &str = r#"import "std/proc"

let command = ["sleep", "30"]

component Watcher()
  Text { text = "{len(proc.lines(command, proc.defaults, 1))}" }
end

component Host()
  state shown = true
  Column {
    if shown then
      Watcher {},
    end,
  }
end
"#;

#[test]
fn a_destroyed_component_kills_the_process_of_its_lines_source() {
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_procs_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, LINES_PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program.components.iter().find(|c| c.name == "Host").expect("the program has Host");

        let clock = Clock::Fake(Fake { start: 0, until: 60_000, zone: None });
        let mut out = Vec::new();
        let mut runtime = runtime_on(backend, &program, &mut out, clock);
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        assert_eq!(tree.open_procs(), 1, "{backend}: the source of Watcher has its process");

        tree.set_state("Host", "shown", "false").expect("the state is set");
        assert_eq!(tree.open_procs(), 0, "{backend}: destroying Watcher released its process");
    }
}

/// A program without a fake writes a real file below `fs.state_dir()` (ADR 0093). The run has its own `HOME` and
/// `XDG_STATE_HOME`, so no file of the real home is touched; the file has the text once the run has ended.
#[test]
fn a_write_without_a_fake_makes_the_real_file_in_the_state_directory() {
    for backend in PROGRAM_BACKENDS {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_fs_real_{backend}"));
        let _ = fs::remove_dir_all(&root);
        let (home, state) = (root.join("home"), root.join("state"));
        fs::create_dir_all(&home).expect("a home directory");
        fs::create_dir_all(&state).expect("a state directory");
        let file = root.join("main.kl");
        fs::write(&file, FS_REAL_PROGRAM).expect("the program is written");

        let output = common::kachel()
            .arg("run")
            .arg(format!("--backend={backend}"))
            .arg(&file)
            .env("HOME", &home)
            .env("XDG_STATE_HOME", &state)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run exits 0: {}", String::from_utf8_lossy(&output.stderr));
        let written =
            fs::read_to_string(state.join("demo/choice")).expect("the file is made below the state directory");
        assert_eq!(written, "real", "{backend}: the file has the text of the write");
    }
}

/// `--fake-log FILE` with `--fake fs=DIR` (ADR 0093): the writes go to the log as JSON lines, and `DIR` is not changed. The
/// log is new for the run, so it has only this run's lines.
#[test]
fn a_fake_fs_writes_to_the_fake_log_and_leaves_its_directory_alone() {
    for backend in PROGRAM_BACKENDS {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_fs_fake_{backend}"));
        let _ = fs::remove_dir_all(&root);
        let disk = root.join("disk");
        fs::create_dir_all(disk.join("home/user")).expect("the fake directory");
        fs::write(disk.join("home/user/kept"), "old").expect("a file of the fake directory");
        let file = root.join("main.kl");
        fs::write(&file, FS_FAKE_PROGRAM).expect("the program is written");
        let log = root.join("fs.log");

        let output = common::kachel()
            .arg("run")
            .arg(format!("--backend={backend}"))
            .arg("--fake")
            .arg(format!("fs={}", disk.display()))
            .arg("--fake-log")
            .arg(&log)
            .arg(&file)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run exits 0: {}", String::from_utf8_lossy(&output.stderr));
        let lines = fs::read_to_string(&log).expect("the fake log is written");
        assert_eq!(lines, "{\"WriteFile\":{\"path\":\"/home/user/note.txt\",\"text\":\"made\"}}\n", "{backend}");
        assert_eq!(fs::read_to_string(disk.join("home/user/kept")).expect("the file"), "old", "{backend}");
        assert!(!disk.join("home/user/note.txt").exists(), "{backend}: the write stays in memory");
    }
}

/// Writes a note in the home directory of the fake, and makes no window.
const FS_FAKE_PROGRAM: &str = r#"import "std/fs"

pub fn main()
  fs.write("~/note.txt", "made", fn(r) end)
end
"#;

/// Writes `real` below the state directory of the user, and makes no window: the run ends when the write is done.
const FS_REAL_PROGRAM: &str = r#"import "std/fs"

pub fn main()
  fs.write(fs.state_dir() .. "/demo/choice", "real", fn(r) end)
end
"#;

/// A program without components that prints a line and then waits for a timer of 3 s. The line is written before the run
/// waits (the output is flushed at the wait, not at the exit), so it is read long before the timer is due.
const FLUSHED: &str = r#"import "std/time"

pub fn main()
  print("started")
  time.after(3s, fn() print("late") end)
end
"#;

#[test]
fn a_program_without_a_shell_writes_its_line_before_it_waits_for_a_timer() {
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_flush_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), FLUSHED).expect("the program is written");
        let mut child = common::kachel()
            .args(["run", "main.kl"])
            .with_backend(backend)
            .current_dir(&dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("kachel runs");
        let stdout = child.stdout.take().expect("the stdout is piped");
        let (lines_tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if lines_tx.send((Instant::now(), line)).is_err() {
                    return;
                }
            }
        });
        let asked = Instant::now();
        let (at, line) = lines
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_else(|_| panic!("{backend}: the line is written while the timer is still to come"));
        assert_eq!(line, "started", "{backend}: the line of the program");
        assert!(at.duration_since(asked) < Duration::from_millis(1500), "{backend}: read long before the timer");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        assert!(lines.try_iter().all(|(_, line)| line != "late"), "{backend}: the timer did not fire yet");
    }
}
