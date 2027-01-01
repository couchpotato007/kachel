//! The actions of `kachel/network` (#323, run b2) against a fake NetworkManager: the golden fake D-Bus (`--fake dbus=`) with
//! its fake log (`--fake-log`), on the fake clock (`--fake time=`). Each program acts at fixed times of the clock, so the order
//! is the same on both backends and nothing waits for real time. The fake log lists the calls that the package sent.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::kachel;
use serde_json::{json, Value};

const NM: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const SETTINGS_AT: &str = "/org/freedesktop/NetworkManager/Settings";
/// The Wi-Fi adapter (wlan0) and the cable (eth0).
const DEV1: &str = "/org/freedesktop/NetworkManager/Devices/1";
const DEV2: &str = "/org/freedesktop/NetworkManager/Devices/2";
/// Access points: `Shop` (WPA-PSK) and `Office` (enterprise, not supported).
const AP1: &str = "/org/freedesktop/NetworkManager/AccessPoints/1";
const AP2: &str = "/org/freedesktop/NetworkManager/AccessPoints/2";
/// Saved connections: two Wi-Fi ones named `Shop`, and a VPN named `Work`.
const SET5: &str = "/org/freedesktop/NetworkManager/Settings/5";
const SET6: &str = "/org/freedesktop/NetworkManager/Settings/6";
const SET9: &str = "/org/freedesktop/NetworkManager/Settings/9";
/// Active connections: the one a join gets, and the one the VPN gets.
const AC5: &str = "/org/freedesktop/NetworkManager/ActiveConnection/5";
const AC9: &str = "/org/freedesktop/NetworkManager/ActiveConnection/9";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP_IF: &str = "org.freedesktop.NetworkManager.AccessPoint";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_CONN: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const PROPS: &str = "org.freedesktop.DBus.Properties";

/// The clock of every program.
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:03Z"}"#;

/// The text every program starts with: the kinds, an outcome and an issue as one line.
const HEADER: &str = r#"import "kachel/network"
import "std/time"

fn kind_text(k: network.Kind): string
  match k
    network.Missing => "Missing"
    network.NotAllowed => "NotAllowed"
    network.TimedOut => "TimedOut"
    network.Refused => "Refused"
    network.NoAdapter => "NoAdapter"
    network.NotFound => "NotFound"
    network.Password => "Password"
    network.Unsupported => "Unsupported"
    network.Canceled => "Canceled"
  end
end

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {kind_text(p.kind)} [{p.text}]"
  end
end

fn issue_text(i: Option[network.Issue]): string
  match i
    Some(x) => "issue {x.subject} {x.adapter} {kind_text(x.problem.kind)} [{x.problem.text}]"
    None => "issue none"
  end
end
"#;

/// A saved Wi-Fi connection named `Shop` (its SSID `Shop`, as bytes in a variant).
fn wifi_settings() -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "802-11-wireless"}}],
            [{"Str": "id"}, {"Variant": {"Str": "Shop"}}]]]}],
        [{"Str": "802-11-wireless"}, {"Dict": ["s", "v", [
            [{"Str": "ssid"}, {"Variant": {"Bytes": "U2hvcA=="}}]]]}]]]})
}

/// A saved VPN named `Work`.
fn vpn_settings() -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "vpn"}}],
            [{"Str": "id"}, {"Variant": {"Str": "Work"}}]]]}]]]})
}

/// The fake NetworkManager of every test: a Wi-Fi adapter (idle, with `Shop` and `Office` around), a cable (idle), two saved
/// Wi-Fi connections named `Shop` that are not listed, a VPN named `Work` that is listed and active. Every method answers
/// with success at once, except where a test changes it.
fn world() -> Value {
    json!({"services": {NM: {"bus": "system", "objects": {
        ROOT: {
            NM: {"properties": {
                "WirelessEnabled": {"Bool": true},
                "WirelessHardwareEnabled": {"Bool": true},
                "Devices": {"Array": ["o", [{"Path": DEV1}, {"Path": DEV2}]]},
                "ActiveConnections": {"Array": ["o", [{"Path": AC9}]]},
                "PrimaryConnectionType": {"Str": ""}},
              "methods": {
                "AddAndActivateConnection": {"answer": [{"Path": SET5}, {"Path": AC5}], "after_ms": 50},
                "ActivateConnection": {"answer": [{"Path": AC9}], "after_ms": 10},
                "DeactivateConnection": {"answer": []}}},
            PROPS: {"methods": {"Set": {"answer": []}}}},
        DEV1: {
            DEVICE: {"properties": {
                "DeviceType": {"UInt32": 2}, "State": {"UInt32": 30}, "ActiveConnection": {"Path": "/"},
                "Interface": {"Str": "wlan0"}, "HwAddress": {"Str": "02:00:00:00:00:01"}},
              "methods": {"Disconnect": {"answer": []}}},
            WIRELESS: {"properties": {
                "AccessPoints": {"Array": ["o", [{"Path": AP1}, {"Path": AP2}]]},
                "ActiveAccessPoint": {"Path": "/"}},
              "methods": {"RequestScan": {"answer": []}}}},
        DEV2: {
            DEVICE: {"properties": {
                "DeviceType": {"UInt32": 1}, "State": {"UInt32": 30}, "ActiveConnection": {"Path": "/"},
                "Interface": {"Str": "eth0"}, "HwAddress": {"Str": "02:00:00:00:00:02"}},
              "methods": {"Disconnect": {"answer": []}}}},
        AP1: {AP_IF: {"properties": {"Ssid": {"Bytes": "U2hvcA=="}, "Strength": {"Byte": 60}, "Flags": {"UInt32": 1},
            "WpaFlags": {"UInt32": 0}, "RsnFlags": {"UInt32": 256}}}},
        AP2: {AP_IF: {"properties": {"Ssid": {"Bytes": "T2ZmaWNl"}, "Strength": {"Byte": 50}, "Flags": {"UInt32": 1},
            "WpaFlags": {"UInt32": 512}, "RsnFlags": {"UInt32": 0}}}},
        SETTINGS_AT: {SETTINGS: {"properties": {"Connections": {"Array": ["o", [{"Path": SET9}]]}}}},
        SET5: {SETTINGS_CONN: {"methods": {"Delete": {"answer": []}, "GetSettings": {"answer": [wifi_settings()]}}}},
        SET6: {SETTINGS_CONN: {"methods": {"Delete": {"answer": []}, "GetSettings": {"answer": [wifi_settings()]}}}},
        SET9: {SETTINGS_CONN: {"methods": {"Delete": {"answer": []}, "GetSettings": {"answer": [vpn_settings()]}}}},
        AC9: {ACTIVE: {"properties": {"Connection": {"Path": SET9}, "Id": {"Str": "Work"}, "State": {"UInt32": 2}}}}
    }}}, "events": []})
}

/// Sets the answer of a method of the fake NetworkManager: `reply` is the whole `{"answer": ..}` (and maybe `after_ms`).
fn reply(world: &mut Value, path: &str, interface: &str, method: &str, answer: Value) {
    world["services"][NM]["objects"][path][interface]["methods"][method] = answer;
}

/// Adds an event to the fake NetworkManager.
fn event(world: &mut Value, event: Value) {
    world["events"].as_array_mut().expect("the events are a list").push(event);
}

/// Runs `program` against `dbus` on one backend (`None` is the JIT, the default): its stdout, and the lines of the fake log.
fn run(name: &str, program: &str, dbus: &Value, backend: Option<&str>) -> (String, Vec<String>) {
    let dir: PathBuf =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("network").join(format!("{name}-{}", backend.unwrap_or("jit")));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the scratch directory is made");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    fs::write(dir.join("dbus.json"), dbus.to_string()).expect("the fake D-Bus is written");
    fs::write(dir.join("clock.json"), CLOCK).expect("the fake clock is written");
    let mut command = kachel();
    command.current_dir(&dir).args([
        "run",
        "--fake",
        "time=clock.json",
        "--fake",
        "dbus=dbus.json",
        "--fake-log",
        "network.log",
    ]);
    if let Some(backend) = backend {
        command.arg(format!("--backend={backend}"));
    }
    let output = command.arg("main.kl").output().expect("kachel runs");
    assert!(
        output.status.success(),
        "{name} ({}): kachel run failed: {}",
        backend.unwrap_or("jit"),
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fs::read_to_string(dir.join("network.log")).unwrap_or_default();
    (String::from_utf8_lossy(&output.stdout).into_owned(), log.lines().map(str::to_string).collect())
}

/// The fake log lines of one method that the package sent (`"method":"NAME"`).
fn sent(log: &[String], method: &str) -> Vec<String> {
    log.iter().filter(|line| line.contains(&format!("\"method\":\"{method}\""))).cloned().collect()
}

/// Checks a program on both backends: its stdout is `expected`, and `log_check` passes on the fake log.
fn check(name: &str, body: &str, dbus: &Value, expected: &str, log_check: impl Fn(&[String])) {
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run(name, &program, dbus, backend);
        assert_eq!(stdout, expected, "{name} ({}): the output", backend.unwrap_or("jit"));
        log_check(&log);
    }
}

#[test]
fn a_join_cancelled_by_a_disconnect_starts_a_disconnect_that_gets_its_answer() {
    // F1 and F2: the callback of the cancelled join starts a disconnect of the same adapter. The disconnect that started
    // later ends the first one (`first`, cancelled), and its own answer comes back to it.
    let body = r#"
state again = false

fn on_join(r: Result[(), network.Problem])
  print("join {outcome(r)}")
  match r
    Ok(_) => ()
    Err(p) => restart(p)
  end
end

fn restart(p: network.Problem)
  if kind_text(p.kind) == "Canceled" and not again then
    again = true
    network.disconnect(fn(r) print("again {outcome(r)}") end)
  end
end

pub fn main()
  network.start()
  time.after(10ms, fn() network.join("Shop", "password1", fn(r) on_join(r) end) end)
  time.after(20ms, fn() network.disconnect(fn(r) print("first {outcome(r)}") end) end)
end
"#;
    let mut dbus = world();
    reply(&mut dbus, DEV1, DEVICE, "Disconnect", json!({"answer": [], "after_ms": 100}));
    check("cancelled_join_disconnect", body, &dbus, "join err Canceled []\nfirst err Canceled []\nagain ok\n", |log| {
        assert_eq!(sent(log, "Disconnect").len(), 2, "two disconnects are sent: {log:?}");
        let deletes = sent(log, "Delete");
        assert_eq!(deletes.len(), 1, "the late join is undone once: {log:?}");
        assert!(deletes[0].contains(SET5), "the new connection of the join: {deletes:?}");
    });
}

#[test]
fn a_join_cancelled_by_cancel_join_starts_an_action_on_another_adapter_that_is_answered() {
    let body = r#"
fn on_join(r: Result[(), network.Problem])
  print("join {outcome(r)}")
  match r
    Ok(_) => ()
    Err(p) => start_wired(p)
  end
end

fn start_wired(p: network.Problem)
  if kind_text(p.kind) == "Canceled" then
    network.disconnect_on("/org/freedesktop/NetworkManager/Devices/2", fn(r) print("wired {outcome(r)}") end)
  end
end

pub fn main()
  network.start()
  time.after(10ms, fn() network.join("Shop", "password1", fn(r) on_join(r) end) end)
  time.after(20ms, fn() network.cancel_join() end)
end
"#;
    check("cancelled_join_other_adapter", body, &world(), "join err Canceled []\nwired ok\n", |log| {
        let disconnects = sent(log, "Disconnect");
        assert_eq!(disconnects.len(), 1, "one disconnect, of the cable: {log:?}");
        assert!(disconnects[0].contains(DEV2), "the cable is disconnected: {disconnects:?}");
    });
}

#[test]
fn nm_leaving_while_a_join_is_open_ends_the_join_once_with_missing() {
    // F3: no saved connection changes when NetworkManager leaves the bus, so the package watches its presence.
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.join("Shop", "password1", fn(r) print("join {outcome(r)}") end) end)
  time.after(100ms, fn() print("available {network.available()}") end)
end
"#;
    // No saved connection: then only the presence of NetworkManager can tell that it left.
    let mut dbus = world();
    dbus["services"][NM]["objects"][SETTINGS_AT][SETTINGS]["properties"]["Connections"] = json!({"Array": ["o", []]});
    event(&mut dbus, json!({"after_ms": 40, "stop": NM}));
    check(
        "nm_leaves_with_a_join_open",
        body,
        &dbus,
        "join err Missing [NetworkManager is not on the bus]\navailable false\n",
        |_| {},
    );
}

#[test]
fn cancel_join_leaves_an_open_disconnect_alone() {
    // F4: `cancel_join` ends an open join only.
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.disconnect(fn(r) print("disconnect {outcome(r)}") end) end)
  time.after(20ms, fn() network.cancel_join() end)
end
"#;
    let mut dbus = world();
    reply(&mut dbus, DEV1, DEVICE, "Disconnect", json!({"answer": [], "after_ms": 100}));
    check("cancel_join_keeps_disconnect", body, &dbus, "disconnect ok\n", |log| {
        assert_eq!(sent(log, "Disconnect").len(), 1, "one disconnect: {log:?}");
    });
}

#[test]
fn a_refused_disconnect_names_its_adapter_and_a_refused_switch_names_wi_fi() {
    // F6: a cable says its interface name; Wi-Fi says Wi-Fi.
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.disconnect_on("/org/freedesktop/NetworkManager/Devices/2", fn(r) print("wired {outcome(r)}") end) end)
  time.after(20ms, fn() network.disconnect(fn(r) print("wifi {outcome(r)}") end) end)
  time.after(30ms, fn() network.set_wifi(false, fn(r) print("switch {outcome(r)}") end) end)
end
"#;
    let refused = json!({"error": {"name": "org.freedesktop.NetworkManager.Failed", "message": "not allowed"}});
    let mut dbus = world();
    reply(&mut dbus, DEV1, DEVICE, "Disconnect", refused.clone());
    reply(&mut dbus, DEV2, DEVICE, "Disconnect", refused.clone());
    reply(&mut dbus, ROOT, PROPS, "Set", refused);
    check(
        "refused_texts",
        body,
        &dbus,
        "wired err Refused [eth0 refused: not allowed]\nwifi err Refused [Wi-Fi refused: not allowed]\nswitch err Refused [Wi-Fi refused: not allowed]\n",
        |_| {},
    );
}

#[test]
fn the_checks_send_no_call_and_a_scan_goes_to_the_wi_fi_adapter_only() {
    // F8: a check that fails sends nothing; a scan of a cable sends nothing.
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.join("Shop", "short", fn(r) print("short {outcome(r)}") end) end)
  time.after(20ms, fn() network.join_on("/org/freedesktop/NetworkManager/Devices/2", "Shop", "password1", fn(r) print("wired join {outcome(r)}") end) end)
  time.after(30ms, fn() network.connect_on("/org/freedesktop/NetworkManager/Devices/2", "Shop", fn(r) print("wired connect {outcome(r)}") end) end)
  time.after(40ms, fn() network.connect("Unknown", fn(r) print("unknown {outcome(r)}") end) end)
  time.after(50ms, fn() network.join("Office", "password1", fn(r) print("office {outcome(r)}") end) end)
  time.after(60ms, fn() network.scan_on("/org/freedesktop/NetworkManager/Devices/2") end)
  time.after(70ms, fn() network.scan() end)
  time.after(80ms, fn() print("done") end)
end
"#;
    check(
        "checks_send_no_call",
        body,
        &world(),
        "short err Password [the password needs at least 8 characters]\n\
         wired join err NoAdapter [no Wi-Fi adapter]\n\
         wired connect err NoAdapter [no Wi-Fi adapter]\n\
         unknown err NotFound [no saved network named Unknown]\n\
         office err Unsupported [needs a user name, which is not supported]\n\
         done\n",
        |log| {
            assert!(sent(log, "AddAndActivateConnection").is_empty(), "no join is sent: {log:?}");
            assert!(sent(log, "ActivateConnection").is_empty(), "no connection is sent: {log:?}");
            let scans = sent(log, "RequestScan");
            assert_eq!(scans.len(), 1, "one scan, of the Wi-Fi adapter: {log:?}");
            assert!(scans[0].contains(DEV1), "the scan goes to wlan0: {scans:?}");
        },
    );
}

#[test]
fn a_call_before_start_is_missing_and_sends_nothing() {
    let body = r#"
pub fn main()
  network.join("Shop", "password1", fn(r) print("before {outcome(r)}") end)
  network.start()
end
"#;
    check("before_start", body, &world(), "before err Missing [NetworkManager is not on the bus]\n", |log| {
        assert!(sent(log, "AddAndActivateConnection").is_empty(), "no join is sent: {log:?}");
    });
}

#[test]
fn forget_deletes_every_saved_connection_of_the_name() {
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.forget("Shop", fn(r) print("forget {outcome(r)}") end) end)
end
"#;
    let mut dbus = world();
    dbus["services"][NM]["objects"][SETTINGS_AT][SETTINGS]["properties"]["Connections"] =
        json!({"Array": ["o", [{"Path": SET5}, {"Path": SET6}]]});
    check("forget_two_saved", body, &dbus, "forget ok\n", |log| {
        let deletes = sent(log, "Delete");
        assert_eq!(deletes.len(), 2, "both saved connections are deleted: {log:?}");
        assert!(deletes[0].contains(SET5) && deletes[1].contains(SET6), "in order: {deletes:?}");
    });
}

/// The VPN `Work` fails with reason 9 (a password is needed) while it activates; then the issue of the VPN stays until the
/// next action on the VPN, and an action on the adapter does not clear it.
#[test]
fn a_vpn_failure_is_an_issue_of_the_vpn_until_the_next_action_on_it() {
    // F7.
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.set_vpn("/org/freedesktop/NetworkManager/Settings/9", true, fn(r) print("vpn on {outcome(r)}") end) end)
  time.after(40ms, fn() print(issue_text(network.issue())) end)
  time.after(45ms, fn() network.disconnect(fn(r) print("disconnect {outcome(r)}") end) end)
  time.after(60ms, fn() print(issue_text(network.issue())) end)
  time.after(70ms, fn() network.set_vpn("/org/freedesktop/NetworkManager/Settings/9", false, fn(r) print("vpn off {outcome(r)}") end) end)
  time.after(80ms, fn() print(issue_text(network.issue())) end)
end
"#;
    let mut dbus = world();
    event(
        &mut dbus,
        json!({"after_ms": 30, "signal": {"service": NM, "path": AC9, "interface": ACTIVE, "name": "StateChanged",
            "args": [{"UInt32": 4}, {"UInt32": 9}]}}),
    );
    check(
        "vpn_issue",
        body,
        &dbus,
        "vpn on ok\n\
         issue Work  Refused [needs a password, which cannot be asked for here]\n\
         disconnect ok\n\
         issue Work  Refused [needs a password, which cannot be asked for here]\n\
         vpn off ok\n\
         issue none\n",
        |log| {
            assert_eq!(sent(log, "DeactivateConnection").len(), 1, "the VPN is switched off once: {log:?}");
        },
    );
}

#[test]
fn an_action_on_a_vpn_does_not_end_a_join_of_an_adapter() {
    // F7: the VPN's action leaves the open join of the Wi-Fi adapter alone.
    let body = r#"
fn joining_text(j: Option[string]): string
  match j
    Some(name) => "joining {name}"
    None => "joining none"
  end
end

pub fn main()
  network.start()
  time.after(10ms, fn() network.join("Shop", "password1", fn(r) print("join {outcome(r)}") end) end)
  time.after(20ms, fn() network.set_vpn("/org/freedesktop/NetworkManager/Settings/9", true, fn(r) print("vpn on {outcome(r)}") end) end)
  time.after(40ms, fn() print(joining_text(network.joining())) end)
end
"#;
    check("vpn_keeps_join", body, &world(), "vpn on ok\njoining Shop\njoin ok\n", |_| {});
}
