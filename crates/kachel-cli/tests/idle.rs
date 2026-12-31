//! `kachel/idle` on a nested niri (ADR 0118, #311): the compositor's idle notifications on a display. A program with
//! `idle.longer_than(1s)` and `idle.longer_than(2s)` is idle after its time and wakes at an input (a pointer motion of the headless
//! sway; see `move_pointer`). A hot reload while idle stays idle. Without `ext-idle-notify-v1` (`KACHEL_IDLE_PROTOCOL=none`) the warning W0031
//! is given once and nothing is idle. A client's idle inhibitor keeps the source false until it is destroyed.
//!
//! Nothing is proven by a sleep, except the checks that nothing happens: a time that has passed without an idle state is shown
//! by a later idle state that is reached.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

mod common;

use common::lavapipe_icd;
use common::nested::*;
use common::wayland::{try_inspect, wait_for, Process, Toplevels, VirtualPointer, KACHEL};
use serde_json::Value as Json;

/// The program: a text for each time. The comment is changed by the reload test, so that the program is edited.
fn program(version: u32) -> String {
    format!(
        r#"import "kachel/shell"
import "kachel/idle"

pub fn main()
  shell.window(Panel {{}})
end

fn word(now_idle: bool): string
  if now_idle then "idle" else "active" end
end

component Panel()
  Column {{ align = Stretch,
    Text {{ id = "one", text = "1s {{word(idle.longer_than(1s))}}" }},
    Text {{ id = "two", text = "2s {{word(idle.longer_than(2s))}}" }},
  }}
end

-- version {version}
"#
    )
}

/// Writes the program in `dir` and returns the directory.
fn app(dir: &Path, version: u32) -> PathBuf {
    fs::create_dir_all(dir).expect("the program directory is created");
    fs::write(dir.join("main.kl"), program(version)).expect("the program is written");
    dir.to_path_buf()
}

/// Runs the program in `dir` on the setup, with the environment `env`. Waits until the inspector answers.
fn run_app(setup: &NestedNiri, dir: &Path, env: &[(&str, &str)]) -> (PathBuf, Process) {
    let socket = dir.join("inspect.sock");
    let mut command = setup.command(KACHEL);
    command
        .arg("run")
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(dir)
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .stdout(Stdio::null())
        .stderr(fs::File::create(dir.join("kachel.err")).expect("the stderr log is created"));
    for (name, value) in env {
        command.env(name, value);
    }
    let child = command.spawn().expect("kachel runs");
    wait_for("the inspector to answer", || try_inspect(&socket, &["tree"]).is_some());
    (socket, Process(child))
}

/// The whole tree of the program, as text: the texts of its nodes are looked for in it.
fn tree(socket: &Path) -> String {
    try_inspect(socket, &["tree"]).unwrap_or(Json::Null).to_string()
}

/// Whether the tree shows the text `text` (a whole text of a node).
fn shows(socket: &Path, text: &str) -> bool {
    tree(socket).contains(&format!("\"text\":\"{text}\""))
}

/// The number of `reload.status` generations of the run.
fn generation(socket: &Path) -> u64 {
    try_inspect(socket, &["reload.status"]).and_then(|status| status["generation"].as_u64()).unwrap_or(0)
}

/// Moves the pointer on the nested niri with a virtual pointer of its display (as the nested tests of the bar do). Its motion
/// is the input; the last move is the time of the input, and it is returned.
fn move_pointer(setup: &NestedNiri) -> Instant {
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    pointer.move_to(400, 300, OUTPUT_SIZE);
    pointer.flush();
    sleep(Duration::from_millis(200));
    let last = Instant::now();
    pointer.move_to(410, 310, OUTPUT_SIZE);
    pointer.flush();
    last
}

#[test]
fn a_program_is_idle_after_its_time_and_wakes_at_an_input_on_the_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("idle_wake");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), 1);
    let (socket, _run) = run_app(&setup, &program, &[]);

    wait_for("both times to be active at the start", || shows(&socket, "1s active") && shows(&socket, "2s active"));
    wait_for("the time of 1 s to be idle", || shows(&socket, "1s idle"));
    wait_for("the time of 2 s to be idle", || shows(&socket, "2s idle"));

    // An input wakes both: the texts are active at once, and the 1 s time is idle again after its time.
    let input = move_pointer(&setup);
    wait_for("the input to wake the 1 s time and the 2 s time", || {
        shows(&socket, "1s active") && shows(&socket, "2s active")
    });
    wait_for("the 1 s time to be idle again", || shows(&socket, "1s idle"));
    let idled = input.elapsed();
    assert!(idled < Duration::from_secs(4), "the 1 s time is idle {idled:?} after the input");
    remove_test_dir(&dir);
}

#[test]
fn a_hot_reload_while_idle_stays_idle_on_the_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("idle_reload");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), 1);
    let (socket, _run) = run_app(&setup, &program, &[]);
    wait_for("the time of 2 s to be idle", || shows(&socket, "2s idle"));

    let before = generation(&socket);
    fs::write(program.join("main.kl"), self::program(2)).expect("the edit is written");
    wait_for("the reload to run", || generation(&socket) != before);
    assert!(shows(&socket, "2s idle"), "the reload keeps the idle state of the 2 s time");
    remove_test_dir(&dir);
}

#[test]
fn without_the_idle_protocol_the_run_warns_once_and_nothing_is_idle() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("idle_none");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), 1);
    let (socket, _run) = run_app(&setup, &program, &[("KACHEL_IDLE_PROTOCOL", "none")]);

    wait_for("the warning", || {
        fs::read_to_string(program.join("kachel.err")).is_ok_and(|log| log.contains("warning[W0031]"))
    });
    // The 2 s time has passed twice over: nothing is idle, and the warning is given once.
    sleep(Duration::from_secs(3));
    assert!(shows(&socket, "1s active") && shows(&socket, "2s active"), "nothing is idle without the protocol");
    let log = fs::read_to_string(program.join("kachel.err")).unwrap_or_default();
    assert_eq!(log.matches("warning[W0031]").count(), 1, "the warning is given once: {log}");
    assert!(log.contains("kachel/idle cannot tell when the user is idle: KACHEL_IDLE_PROTOCOL=none"), "{log}");
    remove_test_dir(&dir);
}

#[test]
fn an_idle_inhibitor_keeps_the_source_false_until_it_is_destroyed() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("idle_inhibit");
    let setup = NestedNiri::start(&dir);
    let mut client = Toplevels::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    let window = client.open("idle-inhibitor");
    let inhibitor = client.inhibit_idle(window);
    client.roundtrip();

    let program = app(&dir.join("app"), 1);
    let (socket, _run) = run_app(&setup, &program, &[]);
    wait_for("the program to start", || shows(&socket, "2s active"));
    sleep(Duration::from_secs(3));
    assert!(shows(&socket, "2s active"), "the inhibitor keeps the session awake");

    inhibitor.destroy();
    client.roundtrip();
    wait_for("the 2 s time to be idle once the inhibitor is gone", || shows(&socket, "2s idle"));
    remove_test_dir(&dir);
}
