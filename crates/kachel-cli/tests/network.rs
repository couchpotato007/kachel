//! The actions of `kachel/network` (#323, run b2) against a fake NetworkManager: the golden fake D-Bus (`--fake dbus=`) with
//! its fake log (`--fake-log`), on the fake clock (`--fake time=`). Each program acts at fixed times of the clock, so the order
//! is the same on both backends and nothing waits for real time. The fake log lists the calls that the package sent.

mod common;

use std::collections::BTreeMap;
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
    network.Invalid => "Invalid"
    network.Changed => "Changed"
    network.NoPlugin => "NoPlugin"
    network.NoProgram => "NoProgram"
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
    let (stdout, log, _) = run_full(name, program, dbus, backend, CLOCK);
    (stdout, log)
}

/// Like `run`, with the clock `clock` and the stderr of the run as well.
fn run_full(
    name: &str,
    program: &str,
    dbus: &Value,
    backend: Option<&str>,
    clock: &str,
) -> (String, Vec<String>, String) {
    let dir: PathBuf =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("network").join(format!("{name}-{}", backend.unwrap_or("jit")));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the scratch directory is made");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    fs::write(dir.join("dbus.json"), dbus.to_string()).expect("the fake D-Bus is written");
    fs::write(dir.join("clock.json"), clock).expect("the fake clock is written");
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
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        log.lines().map(str::to_string).collect(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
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

// The secret agent (ADR 0122): NetworkManager asks for a secret, and the answers and the sent calls are read from the fake log.

const AGENT: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const AGENT_MANAGER: &str = "/org/freedesktop/NetworkManager/AgentManager";
const AGENT_IF: &str = "org.freedesktop.NetworkManager.AgentManager";
const AGENT_OBJECT: &str = "org.freedesktop.NetworkManager.SecretAgent";
const WIFI_SECURITY: &str = "802-11-wireless-security";
const AC6: &str = "/org/freedesktop/NetworkManager/ActiveConnection/6";
const SET10: &str = "/org/freedesktop/NetworkManager/Settings/10";
/// The clocks of the run that waits 115 s: it ends at 114 s (no answer yet) and at 116 s (the answer has come).
const CLOCK_BEFORE: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:01:54Z"}"#;
const CLOCK_AFTER: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:01:56Z"}"#;

/// The fake NetworkManager of the agent tests: `world()`, with the agent manager and the unique name of NetworkManager (`:1.100`).
fn agent_world() -> Value {
    let mut dbus = world();
    dbus["services"][NM]["objects"][AGENT_MANAGER] = json!({AGENT_IF: {"methods": {
        "RegisterWithCapabilities": {"answer": []}, "Unregister": {"answer": []}}}});
    dbus["services"]["org.freedesktop.DBus"] = json!({"bus": "system", "objects": {
        "/org/freedesktop/DBus": {"org.freedesktop.DBus": {"methods": {"GetNameOwner": {"answer": [{"Str": ":1.100"}]}}}}}});
    dbus
}

/// A saved Wi-Fi connection with a key management and the flag of its `psk`. `ssid` is the SSID in base64.
fn secured(id: &str, ssid: &str, key_mgmt: &str, psk_flags: u32) -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "id"}, {"Variant": {"Str": id}}], [{"Str": "type"}, {"Variant": {"Str": "802-11-wireless"}}]]]}],
        [{"Str": "802-11-wireless"}, {"Dict": ["s", "v", [[{"Str": "ssid"}, {"Variant": {"Bytes": ssid}}]]]}],
        [{"Str": WIFI_SECURITY}, {"Dict": ["s", "v", [
            [{"Str": "key-mgmt"}, {"Variant": {"Str": key_mgmt}}], [{"Str": "psk-flags"}, {"Variant": {"UInt32": psk_flags}}]]]}]]]})
}

/// A saved enterprise connection with its EAP method (`peap`, `tls` or `leap`).
fn enterprise(id: &str, ssid: &str, eap: &str) -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "id"}, {"Variant": {"Str": id}}], [{"Str": "type"}, {"Variant": {"Str": "802-11-wireless"}}]]]}],
        [{"Str": "802-11-wireless"}, {"Dict": ["s", "v", [[{"Str": "ssid"}, {"Variant": {"Bytes": ssid}}]]]}],
        [{"Str": "802-1x"}, {"Dict": ["s", "v", [
            [{"Str": "eap"}, {"Variant": {"Array": ["s", [{"Str": eap}]]}}], [{"Str": "password-flags"}, {"Variant": {"UInt32": 0}}]]]}]]]})
}

/// A saved VPN named `Work` whose `data` holds the flags `flags` (name, text).
fn vpn_with_data(flags: &[(&str, &str)]) -> Value {
    let data: Vec<Value> = flags.iter().map(|(name, text)| json!([{"Str": name}, {"Str": text}])).collect();
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "vpn"}}], [{"Str": "id"}, {"Variant": {"Str": "Work"}}]]]}],
        [{"Str": "vpn"}, {"Dict": ["s", "v", [
            [{"Str": "service-type"}, {"Variant": {"Str": "x"}}],
            [{"Str": "data"}, {"Variant": {"Dict": ["s", "s", data]}}]]]}]]]})
}

/// A `GetSecrets` call of another program (the agent of NetworkManager), by `sender`, for `connection` at `path`.
fn secret_call(
    after_ms: u64,
    sender: &str,
    path: &str,
    setting: &str,
    hints: &[&str],
    flags: u32,
    connection: Value,
) -> Value {
    let hints: Vec<Value> = hints.iter().map(|h| json!({"Str": h})).collect();
    json!({"after_ms": after_ms, "call": {"bus": "system", "path": AGENT, "interface": AGENT_OBJECT,
        "method": "GetSecrets", "sender": sender,
        "args": [connection, {"Path": path}, {"Str": setting}, {"Array": ["s", hints]}, {"UInt32": flags}]}})
}

/// A `CancelGetSecrets` call of NetworkManager for `path` and `setting`.
fn cancel_call(after_ms: u64, path: &str, setting: &str) -> Value {
    json!({"after_ms": after_ms, "call": {"bus": "system", "path": AGENT, "interface": AGENT_OBJECT,
        "method": "CancelGetSecrets", "args": [{"Path": path}, {"Str": setting}]}})
}

/// A change of a property of an object that the fake announces (`set`).
fn set_property(after_ms: u64, path: &str, interface: &str, name: &str, value: Value) -> Value {
    json!({"after_ms": after_ms, "set": {"service": NM, "path": path, "interface": interface, "name": name, "value": value}})
}

/// The answers of the agent (`DbusReply` of `GetSecrets`) in the log, as their JSON objects.
fn agent_replies(log: &[String]) -> Vec<Value> {
    log.iter()
        .filter(|line| line.contains("\"DbusReply\"") && line.contains("\"method\":\"GetSecrets\""))
        .map(|line| serde_json::from_str::<Value>(line).expect("a log line is JSON")["DbusReply"].clone())
        .collect()
}

/// The short name of an answer's error (`NoSecrets`), or `ok` for an answer with values.
fn answer_name(reply: &Value) -> String {
    match reply["error"]["name"].as_str() {
        Some(name) => name.rsplit('.').next().unwrap_or(name).to_string(),
        None => "ok".to_string(),
    }
}

fn answer_names(log: &[String]) -> Vec<String> {
    agent_replies(log).iter().map(answer_name).collect()
}

/// The sent calls of the fake log of one method, as JSON objects (`DbusCall`).
fn sent_calls(log: &[String], method: &str) -> Vec<Value> {
    sent(log, method)
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).expect("a log line is JSON")["DbusCall"].clone())
        .collect()
}

/// The sent calls of one method on one object path.
fn sent_calls_at(log: &[String], method: &str, path: &str) -> Vec<Value> {
    sent_calls(log, method).into_iter().filter(|call| call["path"] == path).collect()
}

/// Checks a run with the agent on both backends: the output is `expected`, and `log_check` passes on the fake log, and the
/// run writes no warning of the runtime about a second answer (W0023).
fn check_agent(name: &str, body: &str, dbus: &Value, expected: &str, log_check: impl Fn(&[String])) {
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log, stderr) = run_full(name, &program, dbus, backend, CLOCK);
        assert_eq!(stdout, expected, "{name} ({}): the output", backend.unwrap_or("jit"));
        assert!(!stderr.contains("W0023"), "{name}: a second answer was sent: {stderr}");
        log_check(&log);
    }
}

const SHOW_LEAVES_OPEN: &str = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
end
"#;

#[test]
fn nm_leaving_ends_the_open_question_and_the_waiting_ones_without_showing_them() {
    // Point 1: three questions, the first open. NetworkManager leaves: all three end, and the handler runs for the first only.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(110, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("B", "Qg==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(120, ":1.100", SET10, WIFI_SECURITY, &[], 1, secured("C", "Qw==", "wpa-psk", 0)));
    event(&mut dbus, json!({"after_ms": 200, "stop": NM}));
    check_agent("nm_leaves_three", &body, &dbus, "question 1 A\n", |log| {
        assert_eq!(answer_names(log), ["NoSecrets", "NoSecrets", "NoSecrets"], "every call ends once: {log:?}");
    });
}

#[test]
fn stop_questions_ends_the_open_question_and_the_waiting_ones_without_showing_them() {
    // Point 1, second case: the same three questions, and `stop_questions` instead of NetworkManager leaving.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n  time.after(200ms, fn() network.stop_questions() end)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(110, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("B", "Qg==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(120, ":1.100", SET10, WIFI_SECURITY, &[], 1, secured("C", "Qw==", "wpa-psk", 0)));
    check_agent("stop_three", &body, &dbus, "question 1 A\n", |log| {
        assert_eq!(
            answer_names(log),
            ["UserCanceled", "UserCanceled", "UserCanceled"],
            "every call ends once: {log:?}"
        );
    });
}

#[test]
fn the_callback_of_an_answer_runs_before_the_next_question_is_shown() {
    // Point 2: the dialog of A closes itself in the callback of its answer; B, which waits, is shown after that.
    let body = r#"
fn answer_a(id: int)
  network.answer(id, ["made-up-secret-7Q"], network.Save, fn(r) print("callback {outcome(r)}") end)
end

fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  if q.subject == "A" then
    time.after(300ms, fn() answer_a(q.id) end)
  end
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(150, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("B", "Qg==", "wpa-psk", 0)));
    check_agent("callback_order", body, &dbus, "question 1 A\ncallback ok\nquestion 2 B\n", |log| {
        assert_eq!(answer_names(log), ["ok"], "only A is answered: {log:?}");
    });
}

#[test]
fn a_registration_accepted_after_stop_questions_is_undone_once_and_changes_nothing() {
    // Point 3: the registration is answered after `stop_questions`. Its acceptance is undone by one `Unregister`, and the
    // program is not registered.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n  time.after(10ms, fn() network.stop_questions() end)\n  time.after(100ms, fn() print(\"registered {{network.answers_questions()}}\") end)\nend\n");
    let mut dbus = agent_world();
    reply(&mut dbus, AGENT_MANAGER, AGENT_IF, "RegisterWithCapabilities", json!({"answer": [], "after_ms": 50}));
    check_agent("late_registration", &body, &dbus, "registered false\n", |log| {
        assert_eq!(sent_calls(log, "Unregister").len(), 1, "exactly one Unregister: {log:?}");
    });
}

#[test]
fn a_note_waits_while_its_connection_is_not_activated_and_is_sent_once_when_it_is() {
    // Point 4, the states: a choice "ask every time" is noted; state 1 and state 3 send nothing; state 2 sends one `Update` with
    // psk-flags 2, and a second activation sends no other one.
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    dbus["services"][NM]["objects"][ROOT][NM]["properties"]["ActiveConnections"] =
        json!({"Array": ["o", [{"Path": AC6}]]});
    dbus["services"][NM]["objects"][AC6] =
        json!({ACTIVE: {"properties": {"Connection": {"Path": SET6}, "State": {"UInt32": 1}}}});
    reply(&mut dbus, SET6, SETTINGS_CONN, "Update", json!({"answer": []}));
    reply(
        &mut dbus,
        SET6,
        SETTINGS_CONN,
        "GetSettings",
        json!({"answer": [secured("Home", "SG9tZQ==", "wpa-psk", 0)]}),
    );
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("Home", "SG9tZQ==", "wpa-psk", 0)),
    );
    event(&mut dbus, set_property(200, AC6, ACTIVE, "State", json!({"UInt32": 3})));
    event(&mut dbus, set_property(300, AC6, ACTIVE, "State", json!({"UInt32": 2})));
    event(&mut dbus, set_property(400, AC6, ACTIVE, "State", json!({"UInt32": 3})));
    event(&mut dbus, set_property(500, AC6, ACTIVE, "State", json!({"UInt32": 2})));
    check_agent("note_states", body, &dbus, "question 1 Home\nanswer ok\n", |log| {
        let updates = sent_calls(log, "Update");
        assert_eq!(updates.len(), 1, "exactly one Update: {log:?}");
        let text = updates[0].to_string();
        assert!(text.contains("psk-flags"), "the flag is set: {text}");
        assert!(text.contains("\"UInt32\":2"), "the flag is 2 (ask every time): {text}");
        assert!(!text.contains("made-up-secret-7Q"), "no secret in the Update: {text}");
        assert_eq!(
            sent_calls_at(log, "GetSettings", SET6).len(),
            1,
            "the settings of the connection are read once: {log:?}"
        );
    });
}

#[test]
fn a_note_is_set_when_its_active_connection_vanishes_without_a_state_four() {
    // Point 4, the vanished connection: NetworkManager drops the active connection from its list, and no state 4 comes.
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    dbus["services"][NM]["objects"][ROOT][NM]["properties"]["ActiveConnections"] =
        json!({"Array": ["o", [{"Path": AC6}]]});
    dbus["services"][NM]["objects"][AC6] =
        json!({ACTIVE: {"properties": {"Connection": {"Path": SET6}, "State": {"UInt32": 2}}}});
    reply(&mut dbus, SET6, SETTINGS_CONN, "Update", json!({"answer": []}));
    reply(
        &mut dbus,
        SET6,
        SETTINGS_CONN,
        "GetSettings",
        json!({"answer": [secured("Home", "SG9tZQ==", "wpa-psk", 0)]}),
    );
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("Home", "SG9tZQ==", "wpa-psk", 0)),
    );
    event(&mut dbus, set_property(300, ROOT, NM, "ActiveConnections", json!({"Array": ["o", []]})));
    check_agent("note_vanished", body, &dbus, "question 1 Home\nanswer ok\n", |log| {
        assert_eq!(sent_calls(log, "Update").len(), 1, "exactly one Update: {log:?}");
        assert_eq!(
            sent_calls_at(log, "GetSettings", SET6).len(),
            1,
            "exactly one GetSettings of the connection: {log:?}"
        );
    });
}

#[test]
fn a_choice_that_equals_the_flags_sends_no_update() {
    // Point 4: the request has psk-flags 2 already, and the choice is "ask every time": no note, no `Update`.
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    dbus["services"][NM]["objects"][ROOT][NM]["properties"]["ActiveConnections"] =
        json!({"Array": ["o", [{"Path": AC6}]]});
    dbus["services"][NM]["objects"][AC6] =
        json!({ACTIVE: {"properties": {"Connection": {"Path": SET6}, "State": {"UInt32": 1}}}});
    reply(&mut dbus, SET6, SETTINGS_CONN, "Update", json!({"answer": []}));
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("Home", "SG9tZQ==", "wpa-psk", 2)),
    );
    event(&mut dbus, set_property(300, AC6, ACTIVE, "State", json!({"UInt32": 2})));
    check_agent("note_equal", body, &dbus, "question 1 Home\nanswer ok\n", |log| {
        assert!(sent_calls(log, "Update").is_empty(), "no Update: {log:?}");
        assert!(sent_calls_at(log, "GetSettings", SET6).is_empty(), "no settings of the connection are read: {log:?}");
    });
}

#[test]
fn a_vpn_choice_sets_the_flag_of_its_data_to_2() {
    // Point 4, a VPN: its `password-flags` in `data` is the text "2" after the activation.
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-vpn-9Z"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    reply(
        &mut dbus,
        SET9,
        SETTINGS_CONN,
        "GetSettings",
        json!({"answer": [vpn_with_data(&[("password-flags", "0")])]}),
    );
    reply(&mut dbus, SET9, SETTINGS_CONN, "Update", json!({"answer": []}));
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET9, "vpn", &["password"], 1, vpn_with_data(&[("password-flags", "0")])),
    );
    event(&mut dbus, set_property(300, AC9, ACTIVE, "State", json!({"UInt32": 3})));
    event(&mut dbus, set_property(400, AC9, ACTIVE, "State", json!({"UInt32": 2})));
    check_agent("note_vpn", body, &dbus, "question 1 Work\nanswer ok\n", |log| {
        let updates = sent_calls(log, "Update");
        assert_eq!(updates.len(), 1, "exactly one Update: {log:?}");
        let text = updates[0].to_string();
        assert!(text.contains("[{\"Str\":\"password-flags\"},{\"Str\":\"2\"}]"), "the data flag is the text 2: {text}");
        assert!(!text.contains("made-up-vpn-9Z"), "no secret in the Update: {text}");
    });
}

#[test]
fn a_second_start_answers_the_open_question_once_with_user_canceled() {
    // Point 6: `start` again while a question is open. Its call is answered once, with `UserCanceled`, and no warning of a
    // second answer is written.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n  time.after(100ms, fn() network.start() end)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(50, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    check_agent("second_start", &body, &dbus, "question 1 A\n", |log| {
        assert_eq!(answer_names(log), ["UserCanceled"], "the open call is answered once: {log:?}");
    });
}

#[test]
fn the_sent_answers_are_checked_from_the_fake_log() {
    // Point 7, the refusals: another sender, flags 0, WEP, LEAP (each `NoSecrets` or `PermissionDenied`); nothing is shown.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(50, ":1.200", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(60, ":1.100", SET5, WIFI_SECURITY, &[], 0, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(70, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("W", "Vw==", "none", 0)));
    event(&mut dbus, secret_call(80, ":1.100", SET10, "802-1x", &[], 1, enterprise("L", "TA==", "leap")));
    check_agent("refusals", &body, &dbus, "", |log| {
        assert_eq!(
            answer_names(log),
            ["PermissionDenied", "NoSecrets", "NoSecrets", "NoSecrets"],
            "the replies: {log:?}"
        );
    });
}

#[test]
fn a_refusal_is_answered_with_user_canceled() {
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.refuse(q.id)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    check_agent("refused", body, &dbus, "question 1 A\n", |log| {
        assert_eq!(answer_names(log), ["UserCanceled"], "the replies: {log:?}");
    });
}

#[test]
fn a_cancel_of_networkmanager_ends_the_open_question_with_agent_canceled() {
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(50, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, cancel_call(200, SET5, WIFI_SECURITY));
    check_agent("nm_cancel", &body, &dbus, "question 1 A\n", |log| {
        assert_eq!(answer_names(log), ["AgentCanceled"], "the replies: {log:?}");
    });
}

#[test]
fn the_same_connection_asked_again_cancels_the_old_call() {
    // The old call gets `AgentCanceled`; the new one takes its place and is shown.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(50, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    check_agent("asked_again", &body, &dbus, "question 1 A\nquestion 2 A\n", |log| {
        assert_eq!(answer_names(log), ["AgentCanceled"], "the old call is answered once: {log:?}");
    });
}

#[test]
fn an_unanswered_question_ends_with_no_secrets_after_115_seconds() {
    // The question arrives at 0.1 s and is kept open; NetworkManager gets `NoSecrets` at 115.1 s, and nothing before.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log, _) = run_full("timeout_115_before", &program, &dbus, backend, CLOCK_BEFORE);
        assert_eq!(stdout, "question 1 A\n", "the output before 115 s: {}", backend.unwrap_or("jit"));
        assert!(answer_names(&log).is_empty(), "no reply before 115 s: {log:?}");
        let (stdout, log, _) = run_full("timeout_115_after", &program, &dbus, backend, CLOCK_AFTER);
        assert_eq!(stdout, "question 1 A\n", "the output after 115 s: {}", backend.unwrap_or("jit"));
        assert_eq!(answer_names(&log), ["NoSecrets"], "the reply after 115 s: {log:?}");
    }
}

#[test]
fn a_wifi_answer_sends_exactly_the_secret_of_the_dialog() {
    // Point 7: the dictionary that NetworkManager gets: `{802-11-wireless-security: {psk: value}}`, one answer per call.
    let body = r#"
fn show(q: network.Question)
  network.answer(q.id, ["made-up-secret-7Q"], network.Save, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    check_agent("wifi_answer", body, &dbus, "answer ok\n", |log| {
        let replies = agent_replies(log);
        assert_eq!(replies.len(), 1, "one answer: {log:?}");
        assert_eq!(
            replies[0]["values"],
            json!([{"Dict": ["s", "a{sv}", [[{"Str": WIFI_SECURITY}, {"Dict": ["s", "v", [
            [{"Str": "psk"}, {"Variant": {"Str": "made-up-secret-7Q"}}]]]}]]]}]),
            "the dictionary: {log:?}"
        );
    });
}

#[test]
fn a_vpn_answer_sends_both_fields_of_the_secrets() {
    // Point 7: a VPN with two fields answers `{vpn: {secrets: {password, otp}}}`, in the order of the hints.
    let body = r#"
fn show(q: network.Question)
  network.answer(q.id, ["made-up-a", "made-up-b"], network.Save, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET9, "vpn", &["password", "otp"], 1, vpn_with_data(&[("password-flags", "0")])),
    );
    check_agent("vpn_answer", body, &dbus, "answer ok\n", |log| {
        let replies = agent_replies(log);
        assert_eq!(replies.len(), 1, "one answer: {log:?}");
        assert_eq!(
            replies[0]["values"],
            json!([{"Dict": ["s", "a{sv}", [[{"Str": "vpn"}, {"Dict": ["s", "v", [
            [{"Str": "secrets"}, {"Variant": {"Dict": ["s", "s", [
                [{"Str": "password"}, {"Str": "made-up-a"}], [{"Str": "otp"}, {"Str": "made-up-b"}]]]}}]]]}]]]}]),
            "the dictionary: {log:?}"
        );
    });
}

#[test]
fn a_question_during_a_join_of_the_same_network_is_no_secrets() {
    // Point 8: a join of `Shop` is in progress; NetworkManager's question for `Shop` gets `NoSecrets`, no handler runs, and the
    // join goes on.
    let body = format!("{SHOW_LEAVES_OPEN}\nfn joining_text(j: Option[string]): string\n  match j\n    Some(name) => \"joining {{name}}\"\n    None => \"joining none\"\n  end\nend\n\npub fn main()\n  network.start()\n  network.on_question(show)\n  network.join(\"Shop\", \"password1\", fn(r) print(\"join {{outcome(r)}}\") end)\n  time.after(40ms, fn() print(joining_text(network.joining())) end)\nend\n");
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(30, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("Shop", "U2hvcA==", "wpa-psk", 0)));
    check_agent("join_question", &body, &dbus, "joining Shop\njoin ok\n", |log| {
        assert_eq!(answer_names(log), ["NoSecrets"], "the reply: {log:?}");
    });
}

#[test]
fn a_short_password_and_a_wrong_count_are_refused_and_the_question_stays_open() {
    // Point 8: a PSK of 7 characters and two values for one field are refused with `Password`; the question is still open and a
    // right answer works.
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["short77"], network.Save, fn(r) print("answer {outcome(r)}") end)
  network.answer(q.id, ["a", "b"], network.Save, fn(r) print("answer {outcome(r)}") end)
  network.answer(q.id, ["made-up-secret-7Q"], network.Save, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    event(&mut dbus, secret_call(100, ":1.100", SET5, WIFI_SECURITY, &[], 1, secured("A", "QQ==", "wpa-psk", 0)));
    check_agent("password_refused", body, &dbus, "question 1 A\nanswer err Password [the password needs at least 8 characters]\nanswer err Password [the answer has 2 values, and the question asks for 1]\nanswer ok\n", |log| {
        assert_eq!(answer_names(log), ["ok"], "one answer reaches NetworkManager: {log:?}");
    });
}

/// A registration that NetworkManager refuses, as it does for a second agent of the same program (`AlreadyRegistered`).
fn refuse_registration(dbus: &mut Value) {
    reply(
        dbus,
        AGENT_MANAGER,
        AGENT_IF,
        "RegisterWithCapabilities",
        json!({"error": {
        "name": "org.freedesktop.NetworkManager.AgentManager.AlreadyRegistered", "message": "already registered"}}),
    );
}

#[test]
fn a_registration_refused_twice_is_not_tried_a_third_time() {
    // Run b, B0 point 1: the first refusal sends `Unregister` and one more registration; its refusal is final. The agent is
    // not accepted, and no third `RegisterWithCapabilities` goes out.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n  time.after(200ms, fn() print(\"accepted {{network.answers_questions()}}\") end)\nend\n");
    let mut dbus = agent_world();
    refuse_registration(&mut dbus);
    check_agent("refused_twice", &body, &dbus, "accepted false\n", |log| {
        assert_eq!(sent_calls(log, "RegisterWithCapabilities").len(), 2, "two registrations: {log:?}");
        assert_eq!(sent_calls(log, "Unregister").len(), 1, "one Unregister between them: {log:?}");
    });
}

#[test]
fn a_stop_between_the_unregister_and_the_second_registration_sends_no_further_registration() {
    // Run b, B0 point 1: `stop_questions` while the `Unregister` of a refused registration is answered. The answer changes
    // nothing: one registration was sent, and none follows.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n  time.after(50ms, fn() network.stop_questions() end)\n  time.after(200ms, fn() print(\"accepted {{network.answers_questions()}}\") end)\nend\n");
    let mut dbus = agent_world();
    refuse_registration(&mut dbus);
    reply(&mut dbus, AGENT_MANAGER, AGENT_IF, "Unregister", json!({"answer": [], "after_ms": 100}));
    check_agent("stop_before_retry", &body, &dbus, "accepted false\n", |log| {
        assert_eq!(sent_calls(log, "RegisterWithCapabilities").len(), 1, "no second registration: {log:?}");
    });
}

#[test]
fn a_note_is_dropped_when_networkmanager_has_left_and_is_not_sent_when_it_comes_back() {
    // Run b, B0 point 2: a note waits for a connection that is not activated (state 1). NetworkManager leaves and comes back
    // with the same path in state 2: no settings are read and no `Update` is sent.
    let body = r#"
fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

pub fn main()
  network.start()
  network.on_question(show)
end
"#;
    let mut dbus = agent_world();
    dbus["services"][NM]["objects"][ROOT][NM]["properties"]["ActiveConnections"] =
        json!({"Array": ["o", [{"Path": AC6}]]});
    dbus["services"][NM]["objects"][AC6] =
        json!({ACTIVE: {"properties": {"Connection": {"Path": SET6}, "State": {"UInt32": 1}}}});
    reply(&mut dbus, SET6, SETTINGS_CONN, "Update", json!({"answer": []}));
    reply(
        &mut dbus,
        SET6,
        SETTINGS_CONN,
        "GetSettings",
        json!({"answer": [secured("Home", "SG9tZQ==", "wpa-psk", 0)]}),
    );
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET6, WIFI_SECURITY, &[], 1, secured("Home", "SG9tZQ==", "wpa-psk", 0)),
    );
    event(&mut dbus, json!({"after_ms": 200, "stop": NM}));
    event(&mut dbus, json!({"after_ms": 300, "start": NM}));
    event(&mut dbus, set_property(400, AC6, ACTIVE, "State", json!({"UInt32": 2})));
    check_agent("note_left", body, &dbus, "question 1 Home\nanswer ok\n", |log| {
        assert!(sent_calls(log, "Update").is_empty(), "no Update after NetworkManager came back: {log:?}");
        assert!(sent_calls_at(log, "GetSettings", SET6).is_empty(), "the note's connection is not read: {log:?}");
    });
}

// Profiles (#325, ADR 0121): a saved connection read as a profile and written back as a whole.

/// The saved wired connection that the profile tests change.
const PROFILE_AT: &str = "/org/freedesktop/NetworkManager/Settings/7";

/// A dictionary value of `a{sv}` (its entries are `[key, value]` pairs).
fn dict_v(entries: Vec<Value>) -> Value {
    json!({"Dict": ["s", "v", entries]})
}

fn entry(key: &str, value: Value) -> Value {
    json!([{"Str": key}, value])
}

fn var(value: Value) -> Value {
    json!({"Variant": value})
}

fn strs(items: &[&str]) -> Value {
    let items: Vec<Value> = items.iter().map(|s| json!({"Str": s})).collect();
    json!({"Array": ["s", items]})
}

/// The settings of the wired connection: IPv4 manual with a labelled address, a gateway, DNS, a search domain, a route
/// with a table and metric, an ignored automatic DNS, an unknown key, the old fields of NetworkManager, an unknown
/// setting, and no IPv6 setting.
fn wired_settings() -> Value {
    let address = dict_v(vec![
        entry("address", var(json!({"Str": "192.168.1.5"}))),
        entry("prefix", var(json!({"UInt32": 24}))),
        entry("label", var(json!({"Str": "lan"}))),
    ]);
    let route = dict_v(vec![
        entry("dest", var(json!({"Str": "10.0.0.0"}))),
        entry("prefix", var(json!({"UInt32": 8}))),
        entry("next-hop", var(json!({"Str": "192.168.1.1"}))),
        entry("metric", var(json!({"UInt32": 100}))),
        entry("table", var(json!({"UInt32": 254}))),
    ]);
    let ipv4 = dict_v(vec![
        entry("method", var(json!({"Str": "manual"}))),
        entry("address-data", var(json!({"Array": ["a{sv}", [address]]}))),
        entry("gateway", var(json!({"Str": "192.168.1.1"}))),
        entry("dns-data", var(strs(&["1.1.1.1"]))),
        entry("dns-search", var(strs(&["example.com"]))),
        entry("route-data", var(json!({"Array": ["a{sv}", [route]]}))),
        entry("ignore-auto-dns", var(json!({"Bool": true}))),
        entry("x-keep", var(json!({"Str": "keep"}))),
        entry("addresses", var(strs(&["old"]))),
        entry("address-labels", var(strs(&["old"]))),
        entry("routes", var(strs(&["old"]))),
        entry("dns", var(strs(&["old"]))),
    ]);
    let connection = dict_v(vec![
        entry("type", var(json!({"Str": "802-3-ethernet"}))),
        entry("id", var(json!({"Str": "Cable"}))),
        entry("permissions", var(strs(&["user:dev"]))),
    ]);
    json!({"Dict": ["s", "a{sv}", [
        entry("connection", connection),
        entry("802-3-ethernet", dict_v(vec![entry("mtu", var(json!({"UInt32": 1400})))])),
        entry("ipv4", ipv4),
        entry("proxy", dict_v(vec![entry("method", var(json!({"UInt32": 0})))])),
    ]]})
}

/// The permissions that NetworkManager gives: `system` and `own`, each `yes`, `auth` or `no`.
fn permissions(system: &str, own: &str) -> Value {
    json!({"Dict": ["s", "s", [
        [{"Str": "org.freedesktop.NetworkManager.settings.modify.system"}, {"Str": system}],
        [{"Str": "org.freedesktop.NetworkManager.settings.modify.own"}, {"Str": own}]]]})
}

/// The world of the profile tests: the wired connection with `settings`, its flags, the permissions, and an `Update` that
/// answers `update` (the whole `{"answer": ..}` or `{"error": ..}`).
fn profile_world(settings: Value, flags: u64, perms: Value, update: Value) -> Value {
    let mut dbus = world();
    dbus["services"][NM]["objects"][PROFILE_AT] = json!({SETTINGS_CONN: {
        "properties": {"Flags": {"UInt32": flags}},
        "methods": {"GetSettings": {"answer": [settings]}, "Update": update}}});
    reply(&mut dbus, ROOT, NM, "GetPermissions", json!({"answer": [perms]}));
    dbus
}

/// The functions that the profile programs share: the texts of an access and of a profile's IPv4 addresses.
const PROFILE_FUNCS: &str = r#"
fn access_text(a: network.Access): string
  match a
    network.MayChange => "MayChange"
    network.AsksAdmin => "AsksAdmin"
    network.ReadOnly(r) => "ReadOnly [{r}]"
  end
end

fn read_text(r: Result[network.Profile, network.Problem]): string
  match r
    Ok(p) => "read {access_text(p.access)}"
    Err(e) => "read err {kind_text(e.kind)} [{e.text}]"
  end
end
"#;

/// The `Update` calls of the log, each one's argument (the settings, `a{sa{sv}}`).
fn update_args(log: &[String]) -> Vec<Value> {
    sent(log, "Update")
        .iter()
        .map(|line| {
            let call: Value = serde_json::from_str(line).expect("the log line is JSON");
            call["DbusCall"]["args"][0].clone()
        })
        .collect()
}

/// The entries of a dictionary as a map from the key to the value.
fn entries_of(dict: &Value) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    if let Some(list) = dict["Dict"][2].as_array() {
        for pair in list {
            if let Some(key) = pair[0]["Str"].as_str() {
                map.insert(key.to_string(), pair[1].clone());
            }
        }
    }
    map
}

/// One setting of an `Update`, as its entries.
fn setting_of(update: &Value, name: &str) -> BTreeMap<String, Value> {
    let top = entries_of(update);
    entries_of(top.get(name).unwrap_or_else(|| panic!("the setting {name} is written: {update}")))
}

/// The text of a value that is a `Str`, inside a `Variant` or not.
fn text_of(v: &Value) -> String {
    v["Variant"]["Str"].as_str().or_else(|| v["Str"].as_str()).unwrap_or("").to_string()
}

/// Runs `body` (the program after the header and the profile functions) on both backends: its stdout is `expected`, and
/// `log_check` passes on the fake log.
fn check_profile(name: &str, body: &str, dbus: &Value, expected: &str, log_check: impl Fn(&[String])) {
    let program = format!("{HEADER}{PROFILE_FUNCS}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run(name, &program, dbus, backend);
        assert_eq!(stdout, expected, "{name} ({}): the output", backend.unwrap_or("jit"));
        log_check(&log);
    }
}

/// The profile program: it reads the profile, changes it with `edit` (a function of the profile) and saves it.
fn edit_program(edit: &str) -> String {
    format!(
        r#"
{edit}

pub fn main()
  network.start()
  time.after(10ms, fn() network.read_profile("{PROFILE_AT}", fn(r) on_read(r) end) end)
end

fn on_read(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.save_profile(edit(p), fn(s) print("save {{outcome(s)}}") end)
    Err(e) => print(read_text(Err(e)))
  end
end
"#
    )
}

#[test]
fn an_update_writes_the_new_fields_and_drops_the_old_ones() {
    // The old fields (`addresses`, `address-labels`, `routes`, `dns`) are never written; the new ones are.
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254", dns = ["9.9.9.9"]}}
end"#,
    );
    let dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": []}));
    check_profile("profile_update_fields", &body, &dbus, "save ok\n", |log| {
        let updates = update_args(log);
        assert_eq!(updates.len(), 1, "one Update: {log:?}");
        let ipv4 = setting_of(&updates[0], "ipv4");
        for old in ["addresses", "address-labels", "routes", "dns"] {
            assert!(!ipv4.contains_key(old), "the old field {old} is not written: {ipv4:?}");
        }
        assert_eq!(text_of(&ipv4["gateway"]), "192.168.1.254", "the gateway is written");
        assert_eq!(ipv4["dns-data"], var(strs(&["9.9.9.9"])), "the DNS servers are written in dns-data");
    });
}

#[test]
fn unknown_keys_labels_tables_and_settings_stay_with_their_types() {
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end"#,
    );
    let dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": []}));
    let original = wired_settings();
    check_profile("profile_unknown_stay", &body, &dbus, "save ok\n", |log| {
        let updates = update_args(log);
        let update = &updates[0];
        let ipv4 = setting_of(update, "ipv4");
        assert_eq!(ipv4["x-keep"], json!({"Variant": {"Str": "keep"}}), "an unknown key stays");
        let before = setting_of(&original, "ipv4");
        assert_eq!(ipv4["address-data"], before["address-data"], "the address with its label stays as it was");
        assert_eq!(ipv4["route-data"], before["route-data"], "the route with its table and metric stays as it was");
        assert_eq!(
            setting_of(update, "connection"),
            setting_of(&original, "connection"),
            "the connection setting stays"
        );
        assert_eq!(setting_of(update, "proxy"), setting_of(&original, "proxy"), "an unknown setting stays");
        assert!(
            !entries_of(update).contains_key("ipv6"),
            "an IPv6 setting that was missing and is unchanged is not written"
        );
    });
}

#[test]
fn a_change_of_only_dns_changes_nothing_else() {
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with dns = ["9.9.9.9", "8.8.8.8"]}}
end"#,
    );
    let dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": []}));
    let original = wired_settings();
    check_profile("profile_only_dns", &body, &dbus, "save ok\n", |log| {
        let updates = update_args(log);
        let before = entries_of(&original);
        let after = entries_of(&updates[0]);
        assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>(), "the same settings");
        for name in ["connection", "802-3-ethernet", "proxy"] {
            assert_eq!(after[name], before[name], "{name} stays");
        }
        let (old4, new4) = (setting_of(&original, "ipv4"), setting_of(&updates[0], "ipv4"));
        for (key, value) in &old4 {
            if ["addresses", "address-labels", "routes", "dns", "dns-data"].contains(&key.as_str()) {
                continue;
            }
            assert_eq!(new4.get(key), Some(value), "the IPv4 field {key} stays");
        }
        assert_eq!(new4["dns-data"], var(strs(&["9.9.9.9", "8.8.8.8"])), "the DNS servers are the new ones");
    });
}

#[test]
fn a_save_with_a_fault_a_changed_one_or_no_change_sends_no_update() {
    // Invalid (the mask 40), then unchanged (Ok, no Update), then changed meanwhile (a stamp that is not the connection's).
    let body = r#"
fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with addresses = [{address = "192.168.1.5", prefix = 40}]}}
end

pub fn main()
  network.start()
  time.after(10ms, fn() network.read_profile("PATH", fn(r) start_cases(r) end) end)
end

fn start_cases(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.save_profile(edit(p), fn(s) invalid_done(s, p) end)
    Err(e) => print(read_text(Err(e)))
  end
end

fn invalid_done(s: Result[(), network.Problem], p: network.Profile)
  print("invalid {outcome(s)}")
  network.save_profile(p, fn(t) unchanged_done(t, p) end)
end

fn unchanged_done(t: Result[(), network.Problem], p: network.Profile)
  print("unchanged {outcome(t)}")
  let other = {p with stamp = "changed elsewhere", ipv4 = {p.ipv4 with gateway = "10.1.1.1"}}
  network.save_profile(other, fn(u) print("changed {outcome(u)}") end)
end
"#
    .replace("PATH", PROFILE_AT);
    let dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": []}));
    let expected = "invalid err Invalid [IPv4 address 1: the mask 40 is not between 1 and 32]\nunchanged ok\nchanged err Changed [another program changed the connection meanwhile]\n";
    check_profile("profile_no_update_cases", &body, &dbus, expected, |log| {
        assert!(update_args(log).is_empty(), "no Update for an invalid, an unchanged or a changed profile: {log:?}");
    });
}

/// The wired connection with its permissions replaced by `names` (`connection.permissions`).
fn with_permissions(mut settings: Value, names: &[&str]) -> Value {
    let top = settings["Dict"][2].as_array_mut().expect("the settings are a list");
    for pair in top.iter_mut() {
        if pair[0]["Str"] == "connection" {
            let entries = pair[1]["Dict"][2].as_array_mut().expect("the connection is a list");
            for item in entries.iter_mut() {
                if item[0]["Str"] == "permissions" {
                    item[1] = var(strs(names));
                }
            }
        }
    }
    settings
}

#[test]
fn a_read_only_profile_is_refused_before_any_call() {
    // Flag 8 (external): the profile is read-only with its reason; the save is `NotAllowed` and no `Update` is sent.
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end"#,
    );
    let dbus = profile_world(wired_settings(), 8, permissions("yes", "yes"), json!({"answer": []}));
    check_profile(
        "profile_read_only",
        &body,
        &dbus,
        "save err NotAllowed [another program made this connection]\n",
        |log| {
            assert!(update_args(log).is_empty(), "no Update for a read-only profile: {log:?}");
        },
    );
}

#[test]
fn a_refused_update_is_the_refusal_of_the_call_and_asks_admin_is_not_allowed() {
    // NetworkManager refuses the `Update`: `Refused`; for a connection that asks for an administrator it is `NotAllowed`.
    let refused =
        json!({"error": {"name": "org.freedesktop.NetworkManager.Settings.InvalidProperty", "message": "not allowed"}});
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end"#,
    );
    let dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), refused.clone());
    check_profile("profile_refused", &body, &dbus, "save err Refused [the connection refused: not allowed]\n", |log| {
        assert_eq!(update_args(log).len(), 1, "the Update is sent once: {log:?}");
    });
    let dbus = profile_world(wired_settings(), 0, permissions("auth", "auth"), refused);
    check_profile(
        "profile_refused_admin",
        &body,
        &dbus,
        "save err NotAllowed [the connection refused: not allowed]\n",
        |log| {
            assert_eq!(update_args(log).len(), 1, "the Update is sent once: {log:?}");
        },
    );
}

#[test]
fn nm_leaving_during_a_save_ends_it_with_missing_once() {
    // The `Update` is still open when NetworkManager leaves: the save ends with `Missing` once; its answer never comes.
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end"#,
    );
    let mut dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": [], "after_ms": 50}));
    event(&mut dbus, json!({"after_ms": 30, "stop": NM}));
    check_profile("profile_nm_leaves", &body, &dbus, "save err Missing [NetworkManager is not on the bus]\n", |log| {
        assert_eq!(update_args(log).len(), 1, "the Update was sent before NetworkManager left: {log:?}")
    });
}

#[test]
fn a_second_save_of_a_connection_while_one_is_open_is_canceled_at_once() {
    let body = r#"
fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end

pub fn main()
  network.start()
  time.after(10ms, fn() network.read_profile("PATH", fn(r) start_saves(r) end) end)
end

fn start_saves(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => two_saves(edit(p))
    Err(e) => print(read_text(Err(e)))
  end
end

fn two_saves(p: network.Profile)
  network.save_profile(p, fn(s) print("first {outcome(s)}") end)
  time.after(20ms, fn() network.save_profile(p, fn(t) print("second {outcome(t)}") end) end)
end
"#
    .replace("PATH", PROFILE_AT);
    let dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": [], "after_ms": 50}));
    check_profile(
        "profile_two_saves",
        &body,
        &dbus,
        "second err Canceled [another save of this connection is open]\nfirst ok\n",
        |log| assert_eq!(update_args(log).len(), 1, "one Update: {log:?}"),
    );
}

#[test]
fn the_permission_of_own_counts_for_one_permission_and_system_otherwise() {
    // `own` counts when the connection has exactly one permission; with more, `system` is the one that counts.
    let read = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() network.read_profile("PATH", fn(r) print(read_text(r)) end) end)
end
"#
    .replace("PATH", PROFILE_AT);
    let one = with_permissions(wired_settings(), &["user:dev"]);
    let two = with_permissions(wired_settings(), &["user:dev", "user:root"]);
    let cases = [
        (one.clone(), permissions("no", "yes"), "read MayChange\n"),
        (one.clone(), permissions("yes", "no"), "read ReadOnly [only an administrator may change this connection]\n"),
        (two.clone(), permissions("no", "yes"), "read ReadOnly [only an administrator may change this connection]\n"),
        (two, permissions("auth", "yes"), "read AsksAdmin\n"),
    ];
    for (settings, perms, expected) in cases {
        let dbus = profile_world(settings, 0, perms, json!({"answer": []}));
        check_profile("profile_permission", &read, &dbus, expected, |log| {
            assert!(update_args(log).is_empty(), "reading sends no Update: {log:?}");
        });
    }
}

#[test]
fn profile_on_gives_the_connection_that_is_active_on_an_adapter() {
    let body = r#"
pub fn main()
  network.start()
  time.after(10ms, fn() print("wired [{network.profile_on("DEV2")}]") end)
  time.after(20ms, fn() print("wifi [{network.profile_on("DEV1")}]") end)
end
"#
    .replace("DEV2", DEV2)
    .replace("DEV1", DEV1);
    let mut dbus = world();
    dbus["services"][NM]["objects"][DEV2][DEVICE]["properties"]["ActiveConnection"] = json!({"Path": AC9});
    check("profile_on", &body, &dbus, &format!("wired [{SET9}]\nwifi []\n"), |_| {});
}

#[test]
fn a_missing_ipv6_setting_is_written_when_changed_and_an_mtu_of_zero_drops_the_key() {
    let body = r#"
fn edit(p: network.Profile): network.Profile
  {p with ipv6 = {p.ipv6 with method = network.Manual, addresses = [{address = "fd00::5", prefix = 64}]}, mtu = Some(0)}
end

pub fn main()
  network.start()
  time.after(10ms, fn() network.read_profile("PATH", fn(r) on_read(r) end) end)
end

fn on_read(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.save_profile(edit(p), fn(s) print("save {outcome(s)}") end)
    Err(e) => print(read_text(Err(e)))
  end
end
"#
    .replace("PATH", PROFILE_AT);
    let mut settings = wired_settings();
    let top = settings["Dict"][2].as_array_mut().expect("the settings are a list");
    top.retain(|pair| pair[0]["Str"] != "ipv4");
    let dbus = profile_world(settings, 0, permissions("yes", "yes"), json!({"answer": []}));
    check_profile("profile_ipv6_mtu", &body, &dbus, "save ok\n", |log| {
        let updates = update_args(log);
        assert_eq!(updates.len(), 1, "one Update: {log:?}");
        let ipv6 = setting_of(&updates[0], "ipv6");
        assert_eq!(text_of(&ipv6["method"]), "manual", "the IPv6 method is written");
        let addresses = &ipv6["address-data"]["Variant"]["Array"][1][0];
        assert_eq!(addresses["Dict"][2][0][1]["Variant"]["Str"], "fd00::5", "the IPv6 address: {addresses}");
        assert!(!setting_of(&updates[0], "802-3-ethernet").contains_key("mtu"), "an MTU of 0 drops the key");
    });
}

#[test]
fn a_save_that_has_ended_writes_nothing_when_its_settings_come_late() {
    // The save reads the settings (answered after 40 ms); NetworkManager leaves at 60 ms, while the read of the save is
    // open, and comes back at 80 ms. The save ended with `Missing` at 60 ms: the late answer (90 ms) writes nothing.
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end"#,
    );
    let mut dbus = profile_world(wired_settings(), 0, permissions("yes", "yes"), json!({"answer": []}));
    dbus["services"][NM]["objects"][PROFILE_AT][SETTINGS_CONN]["methods"]["GetSettings"]["after_ms"] = json!(40);
    event(&mut dbus, json!({"after_ms": 60, "stop": NM}));
    event(&mut dbus, json!({"after_ms": 80, "start": NM}));
    check_profile(
        "profile_late_settings",
        &body,
        &dbus,
        "save err Missing [NetworkManager is not on the bus]\n",
        |log| assert!(update_args(log).is_empty(), "no Update after the save has ended: {log:?}"),
    );
}

/// The wired connection whose IPv4 `dns-data` is `texts` (as NetworkManager wrote them).
fn with_dns_data(mut settings: Value, texts: &[&str]) -> Value {
    let top = settings["Dict"][2].as_array_mut().expect("the settings are a list");
    for pair in top.iter_mut() {
        if pair[0]["Str"] == "ipv4" {
            let entries = pair[1]["Dict"][2].as_array_mut().expect("the IPv4 setting is a list");
            for item in entries.iter_mut() {
                if item[0]["Str"] == "dns-data" {
                    item[1] = var(strs(texts));
                }
            }
        }
    }
    settings
}

#[test]
fn a_save_that_changes_only_the_mtu_keeps_a_dns_entry_that_was_read() {
    // The entry `dns+tls://1.1.1.1` is what NetworkManager wrote: the profile had it when it was read, so it is no fault,
    // and the `Update` keeps it unchanged.
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with mtu = Some(1300)}
end"#,
    );
    let settings = with_dns_data(wired_settings(), &["dns+tls://1.1.1.1"]);
    let dbus = profile_world(settings, 0, permissions("yes", "yes"), json!({"answer": []}));
    check_profile("profile_read_dns_kept", &body, &dbus, "save ok\n", |log| {
        let updates = update_args(log);
        assert_eq!(updates.len(), 1, "one Update: {log:?}");
        let ipv4 = setting_of(&updates[0], "ipv4");
        assert_eq!(ipv4["dns-data"], var(strs(&["dns+tls://1.1.1.1"])), "the DNS entry that was read stays");
        assert_eq!(
            setting_of(&updates[0], "802-3-ethernet")["mtu"],
            var(json!({"UInt32": 1300})),
            "the MTU is written"
        );
    });
}

#[test]
fn an_old_networkmanager_keeps_its_dns_field_when_only_the_mtu_changes() {
    // Before 1.42 NetworkManager writes only `dns`, no `dns-data`. The profile has no DNS entries (it reads `dns-data`),
    // so the field `dns` stays in the written dictionary: the DNS servers are not lost.
    let body = edit_program(
        r#"fn edit(p: network.Profile): network.Profile
  {p with mtu = Some(1300)}
end"#,
    );
    let mut settings = wired_settings();
    let top = settings["Dict"][2].as_array_mut().expect("the settings are a list");
    for pair in top.iter_mut() {
        if pair[0]["Str"] == "ipv4" {
            let entries = pair[1]["Dict"][2].as_array_mut().expect("the IPv4 setting is a list");
            entries.retain(|item| item[0]["Str"] != "dns-data");
            for item in entries.iter_mut() {
                if item[0]["Str"] == "dns" {
                    item[1] = var(strs(&["1.1.1.1"]));
                }
            }
        }
    }
    let dbus = profile_world(settings, 0, permissions("yes", "yes"), json!({"answer": []}));
    check_profile("profile_old_dns", &body, &dbus, "save ok\n", |log| {
        let updates = update_args(log);
        assert_eq!(updates.len(), 1, "one Update: {log:?}");
        let ipv4 = setting_of(&updates[0], "ipv4");
        assert_eq!(ipv4.get("dns"), Some(&var(strs(&["1.1.1.1"]))), "the old DNS field stays: {ipv4:?}");
        assert!(!ipv4.contains_key("dns-data"), "no new DNS field is invented: {ipv4:?}");
    });
}

// The trials of `try_profile` (#326, ADR 0122): the calls that change the connection, in order, on the fake. The cable
// (`DEV2`) is active with `SET6`; its settings hold a known change and keys that the package does not know.

const SET6_AT: &str = "/org/freedesktop/NetworkManager/Settings/6";
const CP: &str = "/org/freedesktop/NetworkManager/Checkpoint/1";
/// The clock of the trials: 30 s, so a trial runs out and the program can look after it.
const TRIAL_CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:30Z"}"#;
/// The methods that change a connection or its checkpoints.
const CHANGES: [&str; 6] =
    ["CheckpointCreate", "CheckpointDestroy", "CheckpointRollback", "Update", "Reapply", "ActivateConnection"];

/// The settings of the cable `SET6`: a manual IPv4 with a gateway, an unknown IPv4 key of type uint, an unknown setting.
fn cable_settings() -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "802-3-ethernet"}}],
            [{"Str": "id"}, {"Variant": {"Str": "Cable"}}]]]}],
        [{"Str": "ipv4"}, {"Dict": ["s", "v", [
            [{"Str": "method"}, {"Variant": {"Str": "manual"}}],
            [{"Str": "address-data"}, {"Variant": {"Array": ["a{sv}", [{"Dict": ["s", "v", [
                [{"Str": "address"}, {"Variant": {"Str": "192.168.1.5"}}],
                [{"Str": "prefix"}, {"Variant": {"UInt32": 24}}]]]}]]}}],
            [{"Str": "gateway"}, {"Variant": {"Str": "192.168.1.1"}}],
            [{"Str": "route-metric"}, {"Variant": {"UInt32": 7}}]]]}],
        [{"Str": "x-extra"}, {"Dict": ["s", "v", [[{"Str": "flag"}, {"Variant": {"Bool": true}}]]]}]]]})
}

/// The fake of a trial: the cable is active with `SET6`, the permission of a checkpoint is `permission`, and every method
/// answers with success at once, except where a test changes it.
fn trial_world(permission: &str) -> Value {
    let mut w = world();
    w["services"][NM]["objects"][DEV2][DEVICE]["properties"]["ActiveConnection"] = json!({"Path": AC6});
    w["services"][NM]["objects"][AC6] = json!({ACTIVE: {"properties": {"Connection": {"Path": SET6_AT}, "Id": {"Str": "Cable"}, "State": {"UInt32": 2}}}});
    w["services"][NM]["objects"][SET6_AT] = json!({SETTINGS_CONN: {"methods": {
        "GetSettings": {"answer": [cable_settings()]}, "Update": {"answer": []}}}});
    reply(
        &mut w,
        ROOT,
        NM,
        "GetPermissions",
        json!({"answer": [{"Dict": ["s", "s", [
        [{"Str": "org.freedesktop.NetworkManager.settings.modify.system"}, {"Str": "yes"}],
        [{"Str": "org.freedesktop.NetworkManager.checkpoint-rollback"}, {"Str": permission}]]]}]}),
    );
    reply(&mut w, ROOT, NM, "CheckpointCreate", json!({"answer": [{"Path": CP}]}));
    reply(&mut w, ROOT, NM, "CheckpointDestroy", json!({"answer": []}));
    reply(&mut w, ROOT, NM, "CheckpointRollback", json!({"answer": [{"Dict": ["s", "u", []]}]}));
    reply(&mut w, DEV2, DEVICE, "Reapply", json!({"answer": []}));
    w
}

/// The functions of a trial program: the trial's state, a change of the gateway, and the outcome of each step.
const TRIAL_FUNCS: &str = r#"
fn left(): string
  match network.trial()
    Some(t) => "{t.left} {t.survives}"
    None => "none"
  end
end

fn changed(p: network.Profile): network.Profile
  {p with ipv4 = {p.ipv4 with gateway = "192.168.1.254"}}
end

fn applied(label: string, r: Result[(), network.Problem])
  print("{label} {outcome(r)} left {left()}")
end

fn tried(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.try_profile(changed(p), fn(r2) applied("apply", r2) end)
    Err(e) => print("read err {e.text}")
  end
end

fn again(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.try_profile(changed(p), fn(r2) print("try {outcome(r2)}") end)
    Err(e) => print("read err {e.text}")
  end
end

fn saved_during(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.save_profile(changed(p), fn(r2) print("save {outcome(r2)}") end)
    Err(e) => print("read err {e.text}")
  end
end

fn problem_text(): string
  match network.trial_problem()
    Some(p) => "{kind_text(p.kind)} [{p.text}]"
    None => "none"
  end
end
"#;

/// A trial program: it reads the cable and tries a change at once; `main_body` is the rest of `main`.
fn trial_program(main_body: &str) -> String {
    format!(
        "{HEADER}{TRIAL_FUNCS}\npub fn main()\n  network.start()\n  time.after(10ms, fn() network.read_profile(\"{SET6_AT}\", fn(r) tried(r) end) end)\n{main_body}\nend\n"
    )
}

/// The change methods the package sent, in order.
fn changes_sent(log: &[String]) -> Vec<String> {
    log.iter()
        .filter(|line| line.contains("\"DbusCall\""))
        .filter_map(|line| {
            CHANGES.iter().find(|m| line.contains(&format!("\"method\":\"{m}\""))).map(|m| m.to_string())
        })
        .collect()
}

/// The args of the `n`th call of `method`, as JSON.
fn args_of(log: &[String], method: &str, n: usize) -> Value {
    let line = log
        .iter()
        .filter(|line| line.contains(&format!("\"method\":\"{method}\"")))
        .nth(n)
        .unwrap_or_else(|| panic!("no call {n} of {method}: {log:?}"));
    let json: Value = serde_json::from_str(line).expect("the call is JSON");
    json["DbusCall"]["args"].clone()
}

/// Runs a trial program on both backends: its stdout is `expected`, and `log_check` passes on each fake log.
fn check_trial(name: &str, main_body: &str, dbus: &Value, expected: &str, log_check: impl Fn(&[String])) {
    let program = trial_program(main_body);
    for backend in [None, Some("interp")] {
        let (stdout, log, _) = run_full(name, &program, dbus, backend, TRIAL_CLOCK);
        assert_eq!(stdout, expected, "{name} ({}): the output", backend.unwrap_or("jit"));
        log_check(&log);
    }
}

const MAIN_KEEP: &str = r#"  time.after(3500ms, fn() print("at 3.5 s left {left()}") end)
  time.after(4s, fn() network.keep_trial(fn(r) print("keep {outcome(r)}") end) end)
  time.after(5s, fn() print("after {left()}") end)"#;

const MAIN_TAKE_BACK: &str = r#"  time.after(3500ms, fn() print("at 3.5 s left {left()}") end)
  time.after(4s, fn() network.take_back(fn(r) print("take back {outcome(r)}") end) end)
  time.after(5s, fn() print("after {left()}") end)"#;

const MAIN_RUN_OUT: &str = r#"  time.after(3500ms, fn() print("at 3.5 s left {left()}") end)
  time.after(20s, fn() print("after {left()}") end)"#;

#[test]
fn a_trial_with_a_checkpoint_is_kept_by_destroying_it() {
    // With `yes` the checkpoint of the cable is made with 15 s and 0, then the settings are written and applied.
    check_trial(
        "trial_keep_yes",
        MAIN_KEEP,
        &trial_world("yes"),
        "apply ok left 15 true\nat 3.5 s left 12 true\nkeep ok\nafter none\n",
        |log| {
            assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply", "CheckpointDestroy"], "{log:?}");
            assert_eq!(
                args_of(log, "CheckpointCreate", 0),
                json!([{"Array": ["o", [{"Path": DEV2}]]}, {"UInt32": 15}, {"UInt32": 0}])
            );
        },
    );
}

#[test]
fn a_trial_with_a_checkpoint_is_taken_back_by_rolling_it_back() {
    check_trial(
        "trial_take_yes",
        MAIN_TAKE_BACK,
        &trial_world("yes"),
        "apply ok left 15 true\nat 3.5 s left 12 true\ntake back ok\nafter none\n",
        |log| {
            assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply", "CheckpointRollback"], "{log:?}");
        },
    );
}

#[test]
fn a_trial_with_a_checkpoint_that_runs_out_sends_nothing_more() {
    check_trial(
        "trial_out_yes",
        MAIN_RUN_OUT,
        &trial_world("yes"),
        "apply ok left 15 true\nat 3.5 s left 12 true\nafter none\n",
        |log| {
            assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply"], "{log:?}");
        },
    );
}

#[test]
fn a_trial_without_a_checkpoint_keeps_the_old_settings_and_keeps_nothing_sent() {
    // With `auth` there is no checkpoint: the change is an `Update` and a `Reapply`, and a keep sends nothing.
    check_trial(
        "trial_keep_auth",
        MAIN_KEEP,
        &trial_world("auth"),
        "apply ok left 15 false\nat 3.5 s left 12 false\nkeep ok\nafter none\n",
        |log| {
            assert_eq!(changes_sent(log), ["Update", "Reapply"], "{log:?}");
        },
    );
}

#[test]
fn a_take_back_without_a_checkpoint_writes_the_old_settings_back_with_every_unknown_key() {
    check_trial(
        "trial_take_auth",
        MAIN_TAKE_BACK,
        &trial_world("auth"),
        "apply ok left 15 false\nat 3.5 s left 12 false\ntake back ok\nafter none\n",
        |log| {
            assert_eq!(changes_sent(log), ["Update", "Reapply", "Update", "Reapply"], "{log:?}");
            // The second `Update` is the settings as NetworkManager gave them, unknown keys and types included.
            assert_eq!(args_of(log, "Update", 1)[0], cable_settings(), "the old settings");
        },
    );
}

#[test]
fn a_trial_without_a_checkpoint_that_runs_out_writes_the_old_settings_back() {
    check_trial(
        "trial_out_auth",
        MAIN_RUN_OUT,
        &trial_world("auth"),
        "apply ok left 15 false\nat 3.5 s left 12 false\nafter none\n",
        |log| {
            assert_eq!(changes_sent(log), ["Update", "Reapply", "Update", "Reapply"], "{log:?}");
        },
    );
}

#[test]
fn a_refused_update_destroys_the_checkpoint_and_applies_nothing() {
    let mut dbus = trial_world("yes");
    reply(
        &mut dbus,
        SET6_AT,
        SETTINGS_CONN,
        "Update",
        json!({"error": {"name": "org.freedesktop.NetworkManager.Settings.Failed", "message": "not written"}}),
    );
    check_trial("trial_update_refused", MAIN_KEEP, &dbus, "apply err Refused [the connection refused: not written] left none\nat 3.5 s left none\nkeep err NotFound [no trial is open]\nafter none\n", |log| {
        assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "CheckpointDestroy"], "{log:?}");
    });
}

#[test]
fn a_refused_reapply_activates_the_connection_and_a_refused_activation_rolls_back() {
    let mut dbus = trial_world("yes");
    reply(
        &mut dbus,
        DEV2,
        DEVICE,
        "Reapply",
        json!({"error": {"name": "org.freedesktop.NetworkManager.Failed", "message": "cannot reapply"}}),
    );
    check_trial(
        "trial_reapply_refused",
        MAIN_KEEP,
        &dbus,
        "apply ok left 15 true\nat 3.5 s left 12 true\nkeep ok\nafter none\n",
        |log| {
            assert_eq!(
                changes_sent(log),
                ["CheckpointCreate", "Update", "Reapply", "ActivateConnection", "CheckpointDestroy"],
                "{log:?}"
            );
        },
    );
    reply(
        &mut dbus,
        ROOT,
        NM,
        "ActivateConnection",
        json!({"error": {"name": "org.freedesktop.NetworkManager.Failed", "message": "no activation"}}),
    );
    check_trial("trial_activate_refused", MAIN_KEEP, &dbus, "apply err Refused [the connection refused: no activation] left none\nat 3.5 s left none\nkeep err NotFound [no trial is open]\nafter none\n", |log| {
        assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply", "ActivateConnection", "CheckpointRollback"], "{log:?}");
    });
}

#[test]
fn a_rollback_that_does_not_roll_back_is_a_problem_of_the_trial() {
    let mut dbus = trial_world("yes");
    reply(
        &mut dbus,
        ROOT,
        NM,
        "CheckpointRollback",
        json!({"answer": [{"Dict": ["s", "u", [[{"Str": "/org/freedesktop/NetworkManager/Devices/2"}, {"UInt32": 1}]]]}]}),
    );
    let main = r#"  time.after(3500ms, fn() print("at 3.5 s left {left()}") end)
  time.after(4s, fn() network.take_back(fn(r) print("take back {outcome(r)}") end) end)
  time.after(5s, fn() print("problem {problem_text()}") end)"#;
    check_trial("trial_rollback_fault", main, &dbus, "apply ok left 15 true\nat 3.5 s left 12 true\ntake back err Refused [the checkpoint was not rolled back]\nproblem Refused [the checkpoint was not rolled back]\n", |log| {
        assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply", "CheckpointRollback"], "{log:?}");
    });
}

#[test]
fn a_second_trial_and_a_save_of_the_same_connection_during_a_trial_are_canceled_and_send_nothing() {
    let main = r#"  time.after(2s, fn() network.read_profile("/org/freedesktop/NetworkManager/Settings/6", fn(r) again(r) end) end)
  time.after(2500ms, fn() network.read_profile("/org/freedesktop/NetworkManager/Settings/6", fn(r) saved_during(r) end) end)
  time.after(4s, fn() network.keep_trial(fn(r) print("keep {outcome(r)}") end) end)"#;
    check_trial("trial_canceled", main, &trial_world("yes"),
        "apply ok left 15 true\ntry err Canceled [another trial is open: keep or take back the change first]\nsave err Canceled [a trial of this connection is open: keep or take it back first]\nkeep ok\n", |log| {
        assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply", "CheckpointDestroy"], "{log:?}");
    });
}

#[test]
fn a_change_that_does_not_apply_and_whose_way_back_fails_keeps_the_way_back_problem() {
    // The apply is refused (Reapply, then ActivateConnection), so the change is undone: the rollback is refused too, and the
    // trial keeps that problem for the program (`trial_problem`), next to the refusal of the try.
    let mut dbus = trial_world("yes");
    reply(
        &mut dbus,
        DEV2,
        DEVICE,
        "Reapply",
        json!({"error": {"name": "org.freedesktop.NetworkManager.Failed", "message": "cannot reapply"}}),
    );
    reply(
        &mut dbus,
        ROOT,
        NM,
        "ActivateConnection",
        json!({"error": {"name": "org.freedesktop.NetworkManager.Failed", "message": "no activation"}}),
    );
    reply(
        &mut dbus,
        ROOT,
        NM,
        "CheckpointRollback",
        json!({"error": {"name": "org.freedesktop.NetworkManager.Failed", "message": "no rollback"}}),
    );
    let main = r#"  time.after(3500ms, fn() print("problem {problem_text()}") end)"#;
    check_trial("trial_undo_refused", main, &dbus, "apply err Refused [the connection refused: no activation] left none\nproblem Refused [the way back refused: no rollback]\n", |log| {
        assert_eq!(changes_sent(log), ["CheckpointCreate", "Update", "Reapply", "ActivateConnection", "CheckpointRollback"], "{log:?}");
    });
}

// Hidden and enterprise joins (#327, `network/enterprise.kl`): the arguments that NetworkManager is sent, read from the fake log.

/// The settings argument (a `a{sa{sv}}`) of each AddAndActivateConnection in the log, as JSON.
fn added_settings(log: &[String]) -> Vec<Value> {
    sent_calls(log, "AddAndActivateConnection").iter().map(|call| call["args"][0].clone()).collect()
}

/// The entries of one setting group of a settings argument, as a JSON object with the variants unwrapped.
fn group_of(settings: &Value, group: &str) -> Value {
    let pairs = settings["Dict"][2].as_array().expect("the groups are a list");
    let pair = pairs.iter().find(|p| p[0]["Str"] == group).unwrap_or_else(|| panic!("no group {group}: {settings}"));
    let mut out = serde_json::Map::new();
    for entry in pair[1]["Dict"][2].as_array().expect("the entries are a list") {
        out.insert(entry[0]["Str"].as_str().expect("a key").to_string(), entry[1]["Variant"].clone());
    }
    Value::Object(out)
}

/// A login of the test program: PEAP or TLS with the fields of `extra` (a record update of `network.login`).
fn login_body(name: &str, extra: &str, at_ms: u32) -> String {
    format!(
        "  time.after({at_ms}ms, fn() network.join_enterprise(\"\", \"Office\", {{network.login {extra}}}, fn(r) print(\"{name} {{outcome(r)}}\") end) end)\n"
    )
}

#[test]
fn enterprise_logins_send_the_settings_of_their_method_and_authority() {
    // PEAP with the system's authorities, TTLS without a check, TLS with a file and a domain. Each join is answered before the next.
    let body = format!(
        "pub fn main()\n  network.start()\n{}{}{}",
        login_body("peap", r#"with user = "anna", password = "secret1""#, 10),
        login_body(
            "ttls",
            r#"with method = network.Ttls, user = "anna", password = "secret1", anonymous = "anon", inner = network.Pap, authority = network.Unchecked, domain = "ignored""#,
            200
        ),
        login_body(
            "tls",
            r#"with method = network.Tls, user = "anna", certificate = "/etc/kachel/client.pem", private_key = "/etc/kachel/key.pem", key_password = "keypw", authority = network.File("/etc/kachel/ca.pem"), domain = "wifi.example""#,
            400
        ),
    ) + "end\n";
    let dbus = world();
    check("enterprise_login_settings", &body, &dbus, "peap ok\nttls ok\ntls ok\n", |log| {
        let calls = added_settings(log);
        assert_eq!(calls.len(), 3, "three joins are sent: {log:?}");
        let wireless = group_of(&calls[0], "802-11-wireless-security");
        assert_eq!(wireless, json!({"key-mgmt": {"Str": "wpa-eap"}}), "the key management of 802.1X");
        assert_eq!(
            group_of(&calls[0], "802-1x"),
            json!({
            "eap": {"Str": "peap"}, "identity": {"Str": "anna"}, "password": {"Str": "secret1"},
            "phase2-auth": {"Str": "mschapv2"}, "system-ca-certs": {"Bool": true}}),
            "PEAP with the system's authorities"
        );
        assert_eq!(
            group_of(&calls[1], "802-1x"),
            json!({
            "eap": {"Str": "ttls"}, "identity": {"Str": "anna"}, "anonymous-identity": {"Str": "anon"},
            "password": {"Str": "secret1"}, "phase2-auth": {"Str": "pap"}}),
            "TTLS without a check sends no certificate and no domain"
        );
        assert_eq!(
            group_of(&calls[2], "802-1x"),
            json!({
            "eap": {"Str": "tls"}, "identity": {"Str": "anna"},
            "client-cert": {"Bytes": "ZmlsZTovLy9ldGMva2FjaGVsL2NsaWVudC5wZW0A"},
            "private-key": {"Bytes": "ZmlsZTovLy9ldGMva2FjaGVsL2tleS5wZW0A"}, "private-key-password": {"Str": "keypw"},
            "ca-cert": {"Bytes": "ZmlsZTovLy9ldGMva2FjaGVsL2NhLnBlbQA="}, "domain-suffix-match": {"Str": "wifi.example"}}),
            "TLS with the authority of a file and its domain"
        );
        assert!(!log.iter().any(|l| l.contains("wpa-psk")), "no WPA-PSK is sent for 802.1X");
    });
}

#[test]
fn a_hidden_network_is_sent_with_its_name_and_the_root_as_access_point() {
    let body = r#"pub fn main()
  network.start()
  time.after(10ms, fn() network.join_hidden("", "Hidden", network.NoPassword, fn(r) print("open {outcome(r)}") end) end)
  time.after(200ms, fn() network.join_hidden("", "Hidden", network.WpaPassword("longpass1"), fn(r) print("wpa {outcome(r)}") end) end)
end
"#;
    let dbus = world();
    check("hidden_network_settings", body, &dbus, "open ok\nwpa ok\n", |log| {
        let calls = sent_calls(log, "AddAndActivateConnection");
        assert_eq!(calls.len(), 2, "{log:?}");
        assert!(
            calls.iter().all(|c| c["args"][2] == json!({"Path": "/"})),
            "the access point of a hidden network is /: {calls:?}"
        );
        let settings = added_settings(log);
        assert_eq!(
            group_of(&settings[0], "802-11-wireless"),
            json!({"ssid": {"Bytes": "SGlkZGVu"}, "hidden": {"Bool": true}})
        );
        assert!(settings[0]["Dict"][2].as_array().unwrap().len() == 1, "an open hidden network sends no security");
        assert_eq!(
            group_of(&settings[1], "802-11-wireless-security"),
            json!({"key-mgmt": {"Str": "wpa-psk"}, "psk": {"Str": "longpass1"}})
        );
    });
}

#[test]
fn a_second_enterprise_join_ends_the_unanswered_one_and_a_cancel_ends_the_second() {
    // The first join is unanswered when the second starts: it is Canceled, and its late answer deletes its connection (as `join`).
    let login = r#"{network.login with user = "anna", password = "secret1"}"#;
    let body = format!(
        "pub fn main()\n  network.start()\n\
         \x20 time.after(10ms, fn() network.join_enterprise(\"\", \"Office\", {login}, fn(r) print(\"first {{outcome(r)}}\") end) end)\n\
         \x20 time.after(20ms, fn() network.join_enterprise(\"\", \"Office\", {login}, fn(r) print(\"second {{outcome(r)}}\") end) end)\n\
         \x20 time.after(30ms, fn() network.cancel_join() end)\n\
         \x20 time.after(200ms, fn() print(\"joining {{network.joining()}}\") end)\n\
         end\n"
    );
    let dbus = world();
    check(
        "enterprise_join_replaced_and_cancelled",
        &body,
        &dbus,
        "first err Canceled []\nsecond err Canceled []\njoining None\n",
        |log| {
            assert_eq!(sent(log, "AddAndActivateConnection").len(), 2, "both joins are sent: {log:?}");
            assert_eq!(sent(log, "Delete").len(), 2, "both late answers delete their connection: {log:?}");
        },
    );
}

#[test]
fn a_secret_asked_for_an_enterprise_join_is_refused_without_a_question() {
    // ADR 0122: a join of this package answers no question, for 802.1X as for a WPA-PSK join.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n\
        \x20 time.after(10ms, fn() network.join_enterprise(\"\", \"Office\", {{network.login with user = \"anna\", password = \"secret1\"}}, fn(r) print(\"enterprise {{outcome(r)}}\") end) end)\n\
        end\n");
    let mut dbus = agent_world();
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET5, "802-1x", &["password"], 1, secured("A", "T2ZmaWNl", "wpa-eap", 0)),
    );
    check_agent("enterprise_join_asks_no_question", &body, &dbus, "enterprise ok\n", |log| {
        assert_eq!(answer_names(log), ["NoSecrets"], "the join's secret is refused: {log:?}");
    });
}

#[test]
fn a_secret_of_another_connection_is_still_asked_during_an_enterprise_join() {
    // The control of the test above: the same join, but the secret is for a connection that is not the join's (SET6), so the
    // question reaches the handler. Without it, the refusal above could come from anywhere.
    let body = format!("{SHOW_LEAVES_OPEN}\npub fn main()\n  network.start()\n  network.on_question(show)\n\
        \x20 time.after(10ms, fn() network.join_enterprise(\"\", \"Office\", {{network.login with user = \"anna\", password = \"secret1\"}}, fn(r) print(\"enterprise {{outcome(r)}}\") end) end)\n\
        end\n");
    let mut dbus = agent_world();
    event(
        &mut dbus,
        secret_call(100, ":1.100", SET6, "802-1x", &["password"], 1, secured("B", "U2hvcA==", "wpa-eap", 0)),
    );
    check_agent("enterprise_join_other_question", &body, &dbus, "enterprise ok\nquestion 1 Shop\n", |log| {
        assert!(answer_names(log).is_empty(), "the other question stays open, unanswered: {log:?}");
    });
}

// The other settings of a connection (#333): each kind of `connect_with`, the password, and the changes of a saved cable.

const SET7: &str = "/org/freedesktop/NetworkManager/Settings/7";
const SPOT_SET: &str = "/org/freedesktop/NetworkManager/Settings/10";
const AC7: &str = "/org/freedesktop/NetworkManager/ActiveConnection/7";
const CHECKPOINT: &str = "/org/freedesktop/NetworkManager/Checkpoint/1";
const AC_NEW: &str = "/org/freedesktop/NetworkManager/ActiveConnection/5";
/// The uuid of our hotspot (`spot_uuid` of `hotspot.kl`).
const SPOT_UUID: &str = "6b2d1c3a-5f7e-4a9b-8c0d-1e2f3a4b5c6d";
/// A password that must never be printed, nor shown, though it is sent.
const SECRET: &str = "correct horse battery";

/// A saved cable `Cable` with automatic addresses.
fn cable_saved() -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "802-3-ethernet"}}],
            [{"Str": "id"}, {"Variant": {"Str": "Cable"}}]]]}],
        [{"Str": "ipv4"}, {"Dict": ["s", "v", [[{"Str": "method"}, {"Variant": {"Str": "auto"}}]]]}]]]})
}

/// Our hotspot: its uuid, its id `Kachel hotspot` and its name `Kachel` as the SSID, in access point mode.
fn hotspot_settings() -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "802-11-wireless"}}],
            [{"Str": "id"}, {"Variant": {"Str": "Kachel hotspot"}}],
            [{"Str": "uuid"}, {"Variant": {"Str": SPOT_UUID}}]]]}],
        [{"Str": "802-11-wireless"}, {"Dict": ["s", "v", [
            [{"Str": "ssid"}, {"Variant": {"Bytes": "S2FjaGVs"}}],
            [{"Str": "mode"}, {"Variant": {"Str": "ap"}}]]]}]]]})
}

/// A saved Wi-Fi network: its id `Home 2`, its SSID `Shop`, a WPA-PSK key whose flags are `psk_flags` (1 agent-owned, 2 ask each time).
fn secured_settings(psk_flags: u32) -> Value {
    json!({"Dict": ["s", "a{sv}", [
        [{"Str": "connection"}, {"Dict": ["s", "v", [
            [{"Str": "type"}, {"Variant": {"Str": "802-11-wireless"}}],
            [{"Str": "id"}, {"Variant": {"Str": "Home 2"}}]]]}],
        [{"Str": "802-11-wireless"}, {"Dict": ["s", "v", [
            [{"Str": "ssid"}, {"Variant": {"Bytes": "U2hvcA=="}}]]]}],
        [{"Str": "802-11-wireless-security"}, {"Dict": ["s", "v", [
            [{"Str": "key-mgmt"}, {"Variant": {"Str": "wpa-psk"}}],
            [{"Str": "psk-flags"}, {"Variant": {"UInt32": psk_flags}}]]]}]]]})
}

/// The fake of the settings tests: `world()` with a cable `Cable` active on `eth0`, our hotspot, a Wi-Fi network `Shop` and the
/// VPN `Work` saved and listed; the adapter `wlan0` can be an access point, and the permission `wifi.share.protected` is `yes`.
fn settings_world() -> Value {
    let mut w = world();
    w["services"][NM]["objects"][ROOT][NM]["properties"]["ActiveConnections"] =
        json!({"Array": ["o", [{"Path": AC9}, {"Path": AC7}]]});
    w["services"][NM]["objects"][ROOT][NM]["methods"]["GetPermissions"] = json!({"answer": [{"Dict": ["s", "s", [
        [{"Str": "org.freedesktop.NetworkManager.wifi.share.protected"}, {"Str": "yes"}],
        [{"Str": "org.freedesktop.NetworkManager.checkpoint-rollback"}, {"Str": "yes"}]]]}]});
    w["services"][NM]["objects"][ROOT][NM]["methods"]["CheckpointCreate"] = json!({"answer": [{"Path": CHECKPOINT}]});
    w["services"][NM]["objects"][ROOT][NM]["methods"]["CheckpointDestroy"] = json!({"answer": []});
    w["services"][NM]["objects"][DEV2][DEVICE]["properties"]["ActiveConnection"] = json!({"Path": AC7});
    w["services"][NM]["objects"][DEV1][WIRELESS]["properties"]["WirelessCapabilities"] = json!({"UInt32": 96});
    w["services"][NM]["objects"][SETTINGS_AT][SETTINGS]["properties"]["Connections"] =
        json!({"Array": ["o", [{"Path": SET5}, {"Path": SET7}, {"Path": SET9}, {"Path": SPOT_SET}]]});
    w["services"][NM]["objects"][SET5][SETTINGS_CONN]["methods"]["Update"] = json!({"answer": []});
    w["services"][NM]["objects"][SET5][SETTINGS_CONN]["methods"]["GetSettings"] =
        json!({"answer": [secured_settings(0)]});
    w["services"][NM]["objects"][SET7] = json!({SETTINGS_CONN: {"methods": {
        "GetSettings": {"answer": [cable_saved()]}, "Update": {"answer": []}, "Delete": {"answer": []}}}});
    w["services"][NM]["objects"][SPOT_SET] = json!({SETTINGS_CONN: {"methods": {
        "GetSettings": {"answer": [hotspot_settings()]}, "Delete": {"answer": []}}}});
    w["services"][NM]["objects"][AC7] = json!({ACTIVE: {"properties": {
        "Connection": {"Path": SET7}, "Id": {"Str": "Cable"}, "State": {"UInt32": 2}}}});
    w
}

/// The fake's answers of an activation of the given path, and the path of the activation it gives.
fn activation_reply(w: &mut Value, answer: Value) {
    reply(w, ROOT, NM, "ActivateConnection", answer);
}

/// The lines of the fake log of `ActivateConnection` that name `conn` (the settings path).
fn activations_of(log: &[String], conn: &str) -> Vec<String> {
    sent(log, "ActivateConnection").into_iter().filter(|line| line.contains(conn)).collect()
}

#[test]
fn connect_with_sends_a_wifi_and_a_cable_to_their_adapter_and_a_vpn_to_its_path() {
    let body = r#"
pub fn main()
  network.start()
  time.after(100ms, fn() network.connect_with("/org/freedesktop/NetworkManager/Settings/5", "/org/freedesktop/NetworkManager/Devices/1", fn(r) print("wifi {outcome(r)}") end) end)
  time.after(200ms, fn() network.connect_with("/org/freedesktop/NetworkManager/Settings/7", "/org/freedesktop/NetworkManager/Devices/2", fn(r) print("cable {outcome(r)}") end) end)
  time.after(300ms, fn() network.connect_with("/org/freedesktop/NetworkManager/Settings/9", "", fn(r) print("vpn {outcome(r)}") end) end)
end
"#;
    let program = format!("{HEADER}{body}");
    let expected = "wifi ok\ncable ok\nvpn ok\n";
    for backend in [None, Some("interp")] {
        let (stdout, log) = run("connect_kinds", &program, &settings_world(), backend);
        assert_eq!(stdout, expected, "the outcomes ({})", backend.unwrap_or("jit"));
        assert_eq!(activations_of(&log, SET5).len(), 1, "a Wi-Fi network is activated once");
        assert!(activations_of(&log, SET5)[0].contains(DEV1), "the Wi-Fi network goes to its adapter");
        assert!(activations_of(&log, SET7)[0].contains(DEV2), "the cable goes to its adapter");
        let vpn = activations_of(&log, SET9);
        assert_eq!(vpn.len(), 1, "the VPN is activated once");
        assert!(vpn[0].contains("\"args\""), "the VPN is sent with its arguments");
        assert!(!vpn[0].contains(DEV1) && !vpn[0].contains(DEV2), "a VPN ignores the adapter: its device is the root");
    }
}

#[test]
fn connect_with_our_hotspot_is_a_hotspot_action_with_its_checks() {
    let mut w = settings_world();
    // The activation of the hotspot is refused by NetworkManager: a hotspot's failure is said as one (`the hotspot ...`).
    activation_reply(
        &mut w,
        json!({"error": {"name": "org.freedesktop.NetworkManager.Error.Failed", "message": "no radio"}}),
    );
    let body = r#"
pub fn main()
  network.start()
  time.after(100ms, fn() network.connect_with("/org/freedesktop/NetworkManager/Settings/10", "/org/freedesktop/NetworkManager/Devices/1", fn(r) print("spot {outcome(r)}") end) end)
end
"#;
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run("connect_spot_refused", &program, &w, backend);
        assert_eq!(
            stdout,
            "spot err Refused [the hotspot refused: no radio]\n",
            "the hotspot's failure ({})",
            backend.unwrap_or("jit")
        );
        assert_eq!(activations_of(&log, SPOT_SET).len(), 1, "the hotspot is activated on its adapter");
    }
}

#[test]
fn a_second_connect_of_our_hotspot_while_the_first_is_unanswered_is_refused_as_starting() {
    let mut w = settings_world();
    activation_reply(&mut w, json!({"answer": [{"Path": AC_NEW}], "after_ms": 100}));
    let body = r#"
pub fn main()
  network.start()
  time.after(100ms, fn() both_spot() end)
end

fn both_spot()
  network.connect_with("/org/freedesktop/NetworkManager/Settings/10", "/org/freedesktop/NetworkManager/Devices/1", fn(r) print("first {outcome(r)}") end)
  network.connect_with("/org/freedesktop/NetworkManager/Settings/10", "/org/freedesktop/NetworkManager/Devices/1", fn(r) print("second {outcome(r)}") end)
end
"#;
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run("connect_spot_twice", &program, &w, backend);
        assert_eq!(
            stdout,
            "second err Refused [the hotspot is already starting]\nfirst ok\n",
            "the second press is refused at once, the first answers ({})",
            backend.unwrap_or("jit")
        );
        assert_eq!(activations_of(&log, SPOT_SET).len(), 1, "the second press sends no call");
    }
}

#[test]
fn a_second_connect_of_a_wifi_network_while_the_first_is_unanswered_cancels_the_first() {
    let mut w = settings_world();
    activation_reply(&mut w, json!({"answer": [{"Path": AC_NEW}], "after_ms": 100}));
    let body = r#"
pub fn main()
  network.start()
  time.after(100ms, fn() both_wifi() end)
end

fn both_wifi()
  network.connect_with("/org/freedesktop/NetworkManager/Settings/5", "/org/freedesktop/NetworkManager/Devices/1", fn(r) print("first {outcome(r)}") end)
  network.connect_with("/org/freedesktop/NetworkManager/Settings/5", "/org/freedesktop/NetworkManager/Devices/1", fn(r) print("second {outcome(r)}") end)
end
"#;
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, _log) = run("connect_wifi_twice", &program, &w, backend);
        assert_eq!(
            stdout,
            "first err Canceled []\nsecond ok\n",
            "a press on the same adapter replaces the open one ({})",
            backend.unwrap_or("jit")
        );
    }
}

#[test]
fn a_password_is_written_with_flags_0_and_is_in_no_output() {
    let mut w = settings_world();
    reply(&mut w, SET5, SETTINGS_CONN, "GetSettings", json!({"answer": [secured_settings(2)]}));
    let body = format!(
        r#"
pub fn main()
  network.start()
  network.set_password("/org/freedesktop/NetworkManager/Settings/5", "{SECRET}", fn(r) print("password {{outcome(r)}}") end)
end
"#
    );
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log, stderr) = run_full("password_flags", &program, &w, backend, CLOCK);
        assert_eq!(stdout, "password ok\n", "the password is set ({})", backend.unwrap_or("jit"));
        assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET), "the password is in no output");
        let update = sent(&log, "Update");
        assert_eq!(update.len(), 1, "one Update is sent");
        assert!(update[0].contains(SECRET), "the password is sent to NetworkManager");
        assert!(
            update[0].contains(r#"[{"Str":"psk-flags"},{"Variant":{"UInt32":0}}]"#),
            "the flags are 0, so NetworkManager stores it: {}",
            update[0]
        );
    }
}

#[test]
fn a_short_password_is_refused_before_any_call_and_names_bytes() {
    let body = r#"
pub fn main()
  network.start()
  network.set_password("/org/freedesktop/NetworkManager/Settings/5", "short", fn(r) print("password {outcome(r)}") end)
end
"#;
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run("password_short", &program, &settings_world(), backend);
        assert_eq!(stdout, "password err Invalid [the password needs 8 to 63 bytes]\n", "{}", backend.unwrap_or("jit"));
        assert!(sent(&log, "Update").is_empty(), "no Update is sent");
    }
}

#[test]
fn a_save_while_a_password_is_read_is_canceled_and_the_password_is_written_once() {
    let body = format!(
        r#"
pub fn main()
  network.start()
  network.read_profile("/org/freedesktop/NetworkManager/Settings/7", fn(r) got(r) end)
end

fn got(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => both(p)
    Err(e) => print("read {{e.text}}")
  end
end

fn both(p: network.Profile)
  network.set_password("/org/freedesktop/NetworkManager/Settings/5", "{SECRET}", fn(r) print("password {{outcome(r)}}") end)
  network.save_profile({{p with name = "Cable 2"}}, fn(r) print("save {{outcome(r)}}") end)
end

"#
    );
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run("save_during_password", &program, &settings_world(), backend);
        assert_eq!(
            stdout,
            "save err Canceled [another change of connections is open]\npassword ok\n",
            "the save is refused while the password's read is open ({})",
            backend.unwrap_or("jit")
        );
        assert_eq!(sent(&log, "Update").len(), 1, "only the password is written");
    }
}

#[test]
fn connections_name_the_id_and_show_the_active_ones() {
    let body = r#"
pub fn main()
  network.start()
  time.after(100ms, fn() list() end)
end

fn list()
  for c in network.connections() do
    print("{c.name} {kind_name(c.kind)} {c.active}")
  end
end

fn kind_name(k: network.ConnKind): string
  match k
    network.ConnCable => "cable"
    network.ConnWifi => "wifi"
    network.ConnHotspot => "hotspot"
    network.ConnVpn => "vpn"
  end
end
"#;
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, _log) = run("connections_list", &program, &settings_world(), backend);
        assert_eq!(
            stdout,
            "Home 2 wifi false\nCable cable true\nWork vpn true\nKachel hotspot hotspot false\n",
            "the id is the name, and an active connection is active ({})",
            backend.unwrap_or("jit")
        );
    }
}

#[test]
fn a_name_change_of_an_active_cable_is_saved_without_a_trial_and_a_hardware_change_starts_one() {
    let body = r#"
pub fn main()
  network.start()
  time.after(100ms, fn() network.read_profile("/org/freedesktop/NetworkManager/Settings/7", fn(r) got(r) end) end)
end

fn got(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => name_change(p)
    Err(e) => print("read {e.text}")
  end
end

fn name_change(p: network.Profile)
  network.try_profile({p with name = "Cable 2"}, fn(r) name_done(p, r) end)
  print("name trial open {network.trial_open()}")
end

fn name_done(p: network.Profile, r: Result[(), network.Problem])
  print("name {outcome(r)}")
  network.try_profile({p with hardware = Some(network.Random)}, fn(s) hardware_done(s) end)
  print("hardware trial open {network.trial_open()}")
end

fn hardware_done(r: Result[(), network.Problem])
  print("hardware {outcome(r)}")
end

"#;
    let program = format!("{HEADER}{body}");
    for backend in [None, Some("interp")] {
        let (stdout, log) = run("cable_changes", &program, &settings_world(), backend);
        assert_eq!(
            stdout,
            "name trial open false\nname ok\nhardware trial open true\nhardware ok\n",
            "the outcomes ({})",
            backend.unwrap_or("jit")
        );
        assert_eq!(sent(&log, "CheckpointCreate").len(), 1, "only the hardware change starts a checkpoint");
        assert_eq!(sent(&log, "Update").len(), 2, "both changes are written");
    }
}
