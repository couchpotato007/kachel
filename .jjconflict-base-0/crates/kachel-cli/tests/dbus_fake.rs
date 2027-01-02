//! `kachel/dbus` at the CLI seam (ADR 0102, #262): the fake D-Bus of `--fake dbus=FILE`, its log of `--fake-log`, the
//! flags `--real dbus` and the timing of a run whose calls are answered. Each test runs on both backends (ADR 0049)
//! where it runs a program.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{WithBackend, PROGRAM_BACKENDS};

/// The directory of the golden case `run/dbus`, which calls the D-Bus without a bus and answers each call at once.
fn golden_dbus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/run/dbus")
}

/// Fix 3 of part B2: an answered call leaves no timer behind, so a run whose calls are all answered ends at once. The
/// limit of a call is 10 s; a run that waits for it would take 10 s. The real clock is used, so the bound is the test's
/// own: below that limit, and far above what a start takes on a machine with other work (2.9 s seen).
#[test]
fn a_run_whose_calls_are_answered_does_not_wait_for_their_limit() {
    let start = Instant::now();
    let output = common::kachel().args(["run", "main.kl"]).current_dir(golden_dbus()).output().expect("kachel runs");
    let elapsed = start.elapsed();
    assert!(output.status.success(), "the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
    assert!(
        elapsed < Duration::from_secs(8),
        "the run took {elapsed:?}; the answered calls must not wait for their limit"
    );
}

/// A fresh directory for a test, with the program and the fake files written into it.
fn scratch(name: &str, backend: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dbus_fake_{name}_{backend}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    for (file, text) in files {
        fs::write(dir.join(file), text).expect("the file is written");
    }
    dir
}

/// A program that calls `Echo` on the session bus once, and prints the answer. The fake answers it.
const ONE_CALL: &str = r#"import "kachel/dbus"

fn show(result: Result[[dbus.Value], dbus.Error])
  match result
    Ok(values) => print("ok {len(values)}")
    Err(error) => print("{error.name}: {error.message}")
  end
end

pub fn main()
  dbus.call({bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"},
    "Echo", [dbus.Str("x")], fn(r) show(r) end)
end
"#;

/// A fake file with one service, whose `Echo` answers one string.
const FAKE: &str = r#"{"services": {"org.example.A": {"objects": {"/org/example/A": {"org.example.Iface": {"methods": {
  "Echo": {"answer": [{"Str": "x"}]}
}}}}}}}"#;

#[test]
fn the_fake_answers_a_call_and_logs_it_with_its_arguments() {
    for backend in PROGRAM_BACKENDS {
        let dir = scratch("answer", backend, &[("main.kl", ONE_CALL), ("fake.json", FAKE)]);
        let log = dir.join("actions.jsonl");
        // The log is appended to, so each test run starts from an empty one.
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "dbus=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "ok 1\n", "{backend}: the answer has one value");
        let recorded = fs::read_to_string(&log).expect("the log exists");
        let expected = "{\"DbusCall\":{\"bus\":\"session\",\"service\":\"org.example.A\",\"path\":\"/org/example/A\",\
                        \"interface\":\"org.example.Iface\",\"method\":\"Echo\",\"args\":[{\"Str\":\"x\"}]}}\n";
        assert_eq!(recorded, expected, "{backend}: the call is logged with its arguments");
    }
}

/// A program that calls `Quick` and asks for an activation token in one handler, outside any input: the log has the
/// call and the token's line, in that order (ADR 0103, point 5, and ADR 0102, point 5).
const CALL_AND_TOKEN: &str = r#"import "kachel/shell"
import "kachel/dbus"
import "std/time"

pub fn main()
  time.after(10ms, fn()
    dbus.call({bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"},
      "Quick", [], fn(r) print("answer") end)
    shell.activation_token(fn(t) print("token") end)
  end)
end
"#;

/// The fake D-Bus of `CALL_AND_TOKEN`: `Quick` answers one string.
const QUICK: &str = r#"{"services": {"org.example.A": {"objects": {"/org/example/A": {"org.example.Iface": {"methods": {
  "Quick": {"answer": [{"Str": "quick"}]}
}}}}}}}"#;

#[test]
fn the_log_of_a_fake_dbus_holds_the_calls_and_the_tokens_in_order() {
    for backend in PROGRAM_BACKENDS {
        let dir = scratch("tokens", backend, &[("main.kl", CALL_AND_TOKEN), ("fake.json", QUICK)]);
        let log = dir.join("actions.jsonl");
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "dbus=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "answer\ntoken\n", "{backend}: the handlers run");
        let recorded = fs::read_to_string(&log).expect("the log exists");
        let call = "{\"DbusCall\":{\"bus\":\"session\",\"service\":\"org.example.A\",\"path\":\"/org/example/A\",\
                    \"interface\":\"org.example.Iface\",\"method\":\"Quick\",\"args\":[]}}\n";
        assert_eq!(recorded, format!("{call}{{\"ActivationToken\":{{\"token\":null}}}}\n"), "{backend}: the order");
    }
}

/// A fake niri and a fake D-Bus write one log, in the order of the calls (ADR 0027, ADR 0102, point 5).
#[test]
fn a_fake_niri_and_a_fake_dbus_share_one_log_in_order() {
    const PROGRAM: &str = r#"import "kachel/niri"
import "kachel/dbus"
import "std/time"

pub fn main()
  time.after(10ms, fn()
    niri.focus_workspace(3)
    dbus.call({bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"},
      "Quick", [], fn(r) print("answer") end)
  end)
end
"#;
    const NIRI: &str = r#"{"outputs": {}, "workspaces": [
  {"id": 3, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null}
], "windows": [], "events": []}"#;
    for backend in PROGRAM_BACKENDS {
        let dir = scratch("niri_and_dbus", backend, &[("main.kl", PROGRAM), ("niri.json", NIRI), ("fake.json", QUICK)]);
        let log = dir.join("actions.jsonl");
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "niri=niri.json", "--fake", "dbus=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        let lines: Vec<&str> = recorded.lines().collect();
        assert_eq!(lines.len(), 2, "{backend}: two lines: {recorded}");
        assert_eq!(lines[0], "{\"FocusWorkspace\":{\"reference\":{\"Id\":3}}}", "{backend}: the niri action first");
        assert!(lines[1].starts_with("{\"DbusCall\":"), "{backend}: the call second: {}", lines[1]);
    }
}

/// `bytes_of` (#301): a text sent as `ay` goes out as its UTF-8 bytes. `ñ` is C3 B1, which the log writes in base64.
#[test]
fn bytes_of_sends_the_utf8_bytes_of_the_text_as_an_argument() {
    let program = r#"import "kachel/dbus"

pub fn main()
  dbus.call({bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"},
    "Echo", [dbus.Bytes(dbus.bytes_of("ñ"))], fn(r) print("answered") end)
end
"#;
    for backend in PROGRAM_BACKENDS {
        let dir = scratch("bytes_of", backend, &[("main.kl", program), ("fake.json", FAKE)]);
        let log = dir.join("actions.jsonl");
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "dbus=fake.json", "--fake-log", "actions.jsonl", "main.kl"])
            .current_dir(&dir)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "answered\n", "{backend}");
        let recorded = fs::read_to_string(&log).expect("the log exists");
        assert!(
            recorded.contains("\"args\":[{\"Bytes\":\"w7E=\"}]"),
            "{backend}: the UTF-8 bytes are sent: {recorded}"
        );
    }
}

/// The calls that the network package sends (#301), read from the fake's log of its golden case: the case runs as it is,
/// and its log goes to a file of the test directory, so that the case directory keeps no log to append to.
fn network_calls(case: &str, backend: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/run").join(case);
    let log = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{case}_{backend}.log"));
    let _ = fs::remove_file(&log);
    let output = common::kachel()
        .args(["run"])
        .with_backend(backend)
        .args(["--fake", "time=clock.json", "--fake", "dbus=dbus.json", "--fake-log"])
        .arg(&log)
        .arg("main.kl")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    assert!(output.status.success(), "{case} {backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
    fs::read_to_string(&log).expect("the log exists")
}

/// The lines of the log that call `method`.
fn calls_of<'a>(log: &'a str, method: &str) -> Vec<&'a str> {
    let wanted = format!("\"method\":\"{method}\"");
    log.lines().filter(|line| line.contains(&wanted)).collect()
}

/// The actions of the network package (#301, #323): each one is a call with its argument, in the order of the case.
#[test]
fn the_network_actions_send_their_calls() {
    for backend in PROGRAM_BACKENDS {
        let log = network_calls("network_calls", backend);
        let set = calls_of(&log, "Set");
        assert_eq!(set.len(), 1, "{backend}: one Set");
        assert!(set[0].contains("\"Bool\":false"), "{backend}: WirelessEnabled goes off: {}", set[0]);
        assert_eq!(calls_of(&log, "Disconnect").len(), 1, "{backend}: one Disconnect");
        let deletes = calls_of(&log, "Delete");
        assert_eq!(deletes.len(), 2, "{backend}: forget deletes both saved Home connections");
        assert!(deletes[0].contains("/Settings/1\"") && deletes[1].contains("/Settings/3\""), "{backend}: {deletes:?}");
        assert_eq!(calls_of(&log, "RequestScan").len(), 1, "{backend}: one scan");
        let activate = calls_of(&log, "ActivateConnection");
        assert_eq!(activate.len(), 1, "{backend}: one activation");
        assert!(activate[0].contains("/Settings/2\""), "{backend}: the VPN is activated: {}", activate[0]);
        let deactivate = calls_of(&log, "DeactivateConnection");
        assert_eq!(deactivate.len(), 1, "{backend}: one deactivation");
        assert!(deactivate[0].contains("/ActiveConnection/2\""), "{backend}: {}", deactivate[0]);
        assert_eq!(calls_of(&log, "GetSettings").len(), 4, "{backend}: three at the start, one after Updated");
    }
}

/// The failures of the package (#301): a refused Delete stops the forget, a refused scan is ignored, and the last call of a
/// VPN and of Wi-Fi are the ones of the case.
#[test]
fn the_network_failures_send_their_calls_and_stop_at_a_refusal() {
    for backend in PROGRAM_BACKENDS {
        let log = network_calls("network_failures", backend);
        let deletes = calls_of(&log, "Delete");
        assert_eq!(deletes.len(), 1, "{backend}: the refused first Delete stops the forget");
        assert!(deletes[0].contains("/Settings/1\""), "{backend}: {}", deletes[0]);
        assert_eq!(calls_of(&log, "RequestScan").len(), 1, "{backend}: the refused scan is one call");
        assert_eq!(calls_of(&log, "ActivateConnection").len(), 7, "{backend}: two VPN and five Wi-Fi activations");
        let deactivate = calls_of(&log, "DeactivateConnection");
        assert_eq!(deactivate.len(), 1, "{backend}: one deactivation");
        assert!(deactivate[0].contains("/ActiveConnection/4\""), "{backend}: {}", deactivate[0]);
        assert_eq!(calls_of(&log, "GetSettings").len(), 3, "{backend}: three at the start");
    }
}
