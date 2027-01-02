//! `--fake-log` records the actions of the fake niri service, one JSON line per action (ADR 0027). An action called from a
//! handler is recorded in the order of the calls. Each test runs on both backends (ADR 0049).

mod common;

use std::fs;
use std::path::PathBuf;

use common::{WithBackend, BACKENDS, PROGRAM_BACKENDS};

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
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_spawn_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), "import \"kachel/niri\"\n\npub fn main()\n  niri.spawn([\"foot\"])\nend\n")
            .expect("the program is written");
        fs::write(dir.join("fake.json"), FAKE).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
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
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_log_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
        fs::write(dir.join("fake.json"), FAKE).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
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
    for backend in PROGRAM_BACKENDS {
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
                .args(["run"])
                .with_backend(backend)
                .args(["--fake", "niri=fake.json", "main.kl"])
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

/// Two monitors: DP-1 (1920x1080 at 0,0, no VRR) and DP-2 (2560x1440 at 1920,0, VRR supported).
const MONITORS: &str = r#"{
  "outputs": {
    "DP-1": {"name": "DP-1", "make": "Acme", "model": "One", "serial": null, "physical_size": null,
      "modes": [{"width": 1920, "height": 1080, "refresh_rate": 60000, "is_preferred": true}],
      "current_mode": 0, "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
      "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}},
    "DP-2": {"name": "DP-2", "make": "Acme", "model": "Two", "serial": null, "physical_size": null,
      "modes": [{"width": 2560, "height": 1440, "refresh_rate": 60000, "is_preferred": true}],
      "current_mode": 0, "is_custom_mode": false, "vrr_supported": true, "vrr_enabled": false,
      "logical": {"x": 1920, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "transform": "Normal"}}
  },
  "workspaces": [],
  "windows": [],
  "events": []
}"#;

/// Five calls of `change_monitor`; each callback prints its answer. The first two are accepted, the third names a
/// monitor that is not connected, the fourth asks for VRR on DP-1 (refused), and the fifth applies its first scale and
/// refuses the second.
const CHANGES: &str = r#"import "kachel/niri"

fn told(label: string): fn(Result[(), string]) -> ()
  fn(r: Result[(), string])
    match r
      Ok(_) => print("{label}: ok")
      Err(e) => print("{label}: {e}")
    end
  end
end

pub fn main()
  niri.change_monitor("DP-1", [niri.SetScale(1.5)], told("a"))
  niri.change_monitor("DP-2", [niri.SetTransform(niri.Rotated90), niri.SetScale(1.25)], told("b"))
  niri.change_monitor("NOPE", [niri.TurnOff], told("c"))
  niri.change_monitor("DP-1", [niri.SetVrr(true)], told("d"))
  niri.change_monitor("DP-1", [niri.SetScale(2.0), niri.SetScale(20.0)], told("e"))
end
"#;

#[test]
fn a_change_of_a_monitor_is_logged_once_per_accepted_change_and_not_when_refused() {
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_change_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), CHANGES).expect("the program is written");
        fs::write(dir.join("fake.json"), MONITORS).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let answers = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            answers,
            "a: ok\nb: ok\nc: niri: no monitor `NOPE` is connected\n\
             d: niri: `DP-1` has no variable refresh rate\ne: niri: the scale 20 is not between 0.1 and 10\n",
            "{backend}: each callback gets its answer"
        );
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(
            recorded,
            concat!(
                "{\"Output\":{\"output\":\"DP-1\",\"action\":{\"Scale\":{\"scale\":{\"Specific\":1.5}}}}}\n",
                "{\"Output\":{\"output\":\"DP-2\",\"action\":{\"Transform\":{\"transform\":\"90\"}}}}\n",
                "{\"Output\":{\"output\":\"DP-2\",\"action\":{\"Scale\":{\"scale\":{\"Specific\":1.25}}}}}\n",
                "{\"Output\":{\"output\":\"DP-1\",\"action\":{\"Scale\":{\"scale\":{\"Specific\":2.0}}}}}\n",
            ),
            "{backend}: one line per accepted change, none for the refused ones"
        );
    }
}

/// Two changes: the first is of DP-2, which the fake file refuses; the second is of DP-1, which it does not.
const REFUSED: &str = r#"import "kachel/niri"

fn told(label: string): fn(Result[(), string]) -> ()
  fn(r: Result[(), string])
    match r
      Ok(_) => print("{label}: ok")
      Err(e) => print("{label}: {e}")
    end
  end
end

pub fn main()
  niri.change_monitor("DP-2", [niri.SetScale(1.25), niri.SetVrr(true)], told("a"))
  niri.change_monitor("DP-1", [niri.SetScale(1.5)], told("b"))
end
"#;

#[test]
fn a_refused_monitor_answers_with_its_reason_and_another_monitor_still_changes() {
    // The file of `MONITORS` with a `refuse` entry for DP-2 (ADR 0094): the changes of DP-2 are refused, those of DP-1
    // are not.
    let file = MONITORS.replacen("\"workspaces\": [],", "\"refuse\": {\"DP-2\": \"no\"},\n  \"workspaces\": [],", 1);
    assert!(file.contains("\"refuse\""), "the file has the refusal");
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_refused_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), REFUSED).expect("the program is written");
        fs::write(dir.join("fake.json"), &file).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let answers = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            answers, "a: niri: the change was refused: no\nb: ok\n",
            "{backend}: the refused callback gets the reason, the other one ok"
        );
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(
            recorded, "{\"Output\":{\"output\":\"DP-1\",\"action\":{\"Scale\":{\"scale\":{\"Specific\":1.5}}}}}\n",
            "{backend}: no line for the refused change, the line of the accepted one"
        );
    }
}

const TOKEN_PROGRAM: &str = r#"import "kachel/shell"
import "std/time"

pub fn main()
  shell.activation_token(fn(t) print("main") end)
  time.after(10ms, fn() shell.activation_token(fn(t) print("later") end) end)
end
"#;

/// Outside an input handler an activation token is none, now or in a `time.after` callback, and each answer is one line
/// of the fake log beside the actions, in order (ADR 0103, point 5 and its Details). Each test runs on both backends
/// (ADR 0049).
#[test]
fn an_activation_token_answer_outside_input_is_a_null_line_of_the_log() {
    for backend in BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_token_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("main.kl"), TOKEN_PROGRAM).expect("the program is written");
        fs::write(dir.join("fake.json"), FAKE).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(
            recorded, "{\"ActivationToken\":{\"token\":null}}\n{\"ActivationToken\":{\"token\":null}}\n",
            "{backend}: both answers are logged, in order"
        );
    }
}

/// `niri.power_off_monitors()` is an action without arguments: called from a handler it is logged once, as niri's own
/// `PowerOffMonitors {}` (#312, ADR 0118). Each test runs on both backends (ADR 0049).
#[test]
fn a_power_off_of_the_monitors_is_logged_as_niri_sees_it() {
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_power_off_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(
            dir.join("main.kl"),
            "import \"kachel/niri\"\nimport \"std/time\"\n\npub fn main()\n  time.after(10ms, fn() niri.power_off_monitors() end)\nend\n",
        )
        .expect("the program is written");
        fs::write(dir.join("fake.json"), FAKE).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(recorded, "{\"PowerOffMonitors\":{}}\n", "{backend}: the action is logged once");
    }
}

#[test]
fn a_layout_switch_is_logged_when_it_is_sent_and_a_refused_index_is_not() {
    for backend in PROGRAM_BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("niri_fake_layout_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        // Layout 1 exists and is sent; layout 7 does not, so niri is not asked for it and the log has no line for it.
        let program = r#"import "kachel/niri"
import "std/time"

pub fn main()
  time.after(10ms, fn()
    niri.switch_keyboard_layout(1, fn(r) print("one") end)
    niri.switch_keyboard_layout(7, fn(r) print("seven") end)
  end)
end
"#;
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        let fake = FAKE.replace(
            "\"events\": []",
            r#""keyboard_layouts": {"names": ["English (US)", "German"], "current_idx": 0}, "events": []"#,
        );
        fs::write(dir.join("fake.json"), fake).expect("the fake is written");
        let log = dir.join("actions.jsonl");
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert_eq!(
            recorded, "{\"SwitchLayout\":{\"layout\":{\"Index\":1}}}\n",
            "{backend}: the sent switch is logged, the refused one is not"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout, "one\nseven\n", "{backend}: both callbacks run, in order");
    }
}
