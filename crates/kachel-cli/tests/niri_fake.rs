//! `--fake-log` records the actions of the fake niri service, one JSON line per action (ADR 0027). An action called from a
//! handler is recorded in the order of the calls. Each test runs on both backends (ADR 0049).

mod common;

use std::fs;
use std::path::PathBuf;

use common::{flag, BACKENDS};

const PROGRAM: &str = r#"import "kachel/niri"
import "std/time"

pub fn main()
  time.after(10ms, fn()
    niri.focus_workspace(3)
    niri.focus_window(2)
  end)
end
"#;

const FAKE: &str = r#"{
  "outputs": {},
  "workspaces": [
    {"id": 3, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null}
  ],
  "windows": [],
  "events": []
}"#;

#[test]
fn a_spawn_is_recorded_by_the_fake_with_its_argv() {
    for backend in BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_spawn_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), "import \"kachel/niri\"\n\npub fn main()\n  niri.spawn([\"foot\"])\nend\n")
            .expect("the program is written");
        fs::write(dir.join("fake.json"), FAKE).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run", &flag(backend), "--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(recorded, "{\"Spawn\":{\"command\":[\"foot\"]}}\n", "{backend}: the spawn is logged");
    }
}

#[test]
fn an_action_called_from_a_handler_is_recorded_by_the_fake() {
    for backend in BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_log_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
        fs::write(dir.join("fake.json"), FAKE).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run", &flag(backend), "--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(
            recorded, "{\"FocusWorkspace\":{\"reference\":{\"Id\":3}}}\n{\"FocusWindow\":{\"id\":2}}\n",
            "{backend}: the actions of the handler"
        );
    }
}

/// A script entry of the fake niri has exactly one of `event`, `plug` and `unplug` (ADR 0094). The other shapes are
/// refused with E0513, which names the entry's error and is printed on stdout.
#[test]
fn a_script_entry_needs_exactly_one_of_event_plug_and_unplug() {
    let entries = [
        ("none", r#"{"after_ms": 10}"#),
        ("two", r#"{"after_ms": 10, "event": {"WindowClosed": {"id": 1}}, "unplug": "DP-1"}"#),
    ];
    for backend in BACKENDS {
        for (name, entry) in entries {
            let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_entry_{name}_{backend}"));
            fs::create_dir_all(&dir).expect("a directory");
            fs::write(
                dir.join("main.kl"),
                "import \"kachel/niri\"\n\npub fn main()\n  print(show(len(niri.workspaces)))\nend\n",
            )
            .expect("the program is written");
            fs::write(
                dir.join("fake.json"),
                format!(r#"{{"outputs": {{}}, "workspaces": [], "windows": [], "events": [{entry}]}}"#),
            )
            .expect("the fake is written");
            let output = common::kachel()
                .args(["run", &flag(backend), "--fake", "niri=fake.json", "main.kl"])
                .current_dir(&dir)
                .output()
                .expect("kachel runs");
            // The diagnostics of a run go to stdout (see `fake_niri_bad`).
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(!output.status.success(), "{backend}: a {name} entry is refused: {stdout}");
            assert!(stdout.contains("error[E0513]"), "{backend}: {name}: the error is E0513: {stdout}");
            assert!(
                stdout.contains("an entry of `events` needs exactly one of `event`, `plug` and `unplug`"),
                "{backend}: {name}: the message names the shape: {stdout}"
            );
        }
    }
}
