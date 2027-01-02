//! The hotspot of `kachel/network` (#328) against the golden fake D-Bus (`--fake dbus=`) with its fake log. Each program acts
//! at fixed times of the fake clock. The fake log lists the calls that the package sent; the password is checked in the output
//! and the errors, never in the log (the log is what was sent to NetworkManager).

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::kachel;
use serde_json::{json, Value};

const NM: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const SETTINGS_AT: &str = "/org/freedesktop/NetworkManager/Settings";
/// The Wi-Fi adapters wlan0 and wlan1.
const DEV0: &str = "/org/freedesktop/NetworkManager/Devices/2";
const DEV1: &str = "/org/freedesktop/NetworkManager/Devices/3";
/// The connection of the hotspot as the package made it (its uuid), the user's Wi-Fi `Home`, and a connection that is added.
const SET_OURS: &str = "/org/freedesktop/NetworkManager/Settings/9";
const SET_HOME: &str = "/org/freedesktop/NetworkManager/Settings/10";
const SET_NEW: &str = "/org/freedesktop/NetworkManager/Settings/11";
/// The active connections: the one an add gets, the user's `Home` and our hotspot that is on.
const AC_NEW: &str = "/org/freedesktop/NetworkManager/ActiveConnection/2";
const AC_HOME: &str = "/org/freedesktop/NetworkManager/ActiveConnection/5";
const AC_OURS: &str = "/org/freedesktop/NetworkManager/ActiveConnection/7";
const OURS_UUID: &str = "6b2d1c3a-5f7e-4a9b-8c0d-1e2f3a4b5c6d";
const OTHER_UUID: &str = "11111111-2222-4333-8444-555555555555";
const PASSWORD: &str = "made-up-pass-42";
const NM_IF: &str = "org.freedesktop.NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_CONN: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const PROPS: &str = "org.freedesktop.DBus.Properties";

/// The clock of every program: the programs act within the first three seconds.
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:03Z"}"#;

/// The text every program starts with: the name of the package and the text of an outcome.
const HEADER: &str = r#"import "kachel/network"
import "std/time"

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn ability_text(a: network.HotspotAbility): string
  match a
    network.Able => "able"
    network.EndsWifi(name) => "ends {name}"
    network.Unable(reason) => "unable {reason}"
  end
end

fn show_hotspot()
  match network.hotspot()
    Some(h) => print("hotspot {h.name}")
    None => print("hotspot none")
  end
end
"#;

fn s(x: &str) -> Value {
    json!({"Str": x})
}
fn u(x: u32) -> Value {
    json!({"UInt32": x})
}
fn b(x: bool) -> Value {
    json!({"Bool": x})
}
fn p(x: &str) -> Value {
    json!({"Path": x})
}
fn var(x: Value) -> Value {
    json!({"Variant": x})
}

/// A settings dictionary (`a{sa{sv}}`) from groups of (key, value) items.
fn settings(groups: Vec<(&str, Vec<(&str, Value)>)>) -> Value {
    let groups: Vec<Value> = groups
        .into_iter()
        .map(|(group, items)| {
            let items: Vec<Value> = items.into_iter().map(|(k, v)| json!([{"Str": k}, var(v)])).collect();
            json!([{"Str": group}, {"Dict": ["s", "v", items]}])
        })
        .collect();
    json!({"Dict": ["s", "a{sv}", groups]})
}

/// Our hotspot as NetworkManager has it: `id` is the name it was given, `uuid` makes it ours.
fn ours(id: &str, uuid: &str) -> Value {
    settings(vec![
        (
            "connection",
            vec![
                ("id", s(id)),
                ("uuid", s(uuid)),
                ("type", s("802-11-wireless")),
                ("interface-name", s("wlan0")),
                ("autoconnect", b(false)),
                ("timestamp", u(5)),
            ],
        ),
        (
            "802-11-wireless",
            vec![
                ("ssid", json!({"Bytes": "S2FjaGVs"})),
                ("mode", s("ap")),
                ("band", s("bg")),
                ("security", s("802-11-wireless-security")),
            ],
        ),
        ("802-11-wireless-security", vec![("key-mgmt", s("wpa-psk"))]),
        ("ipv4", vec![("method", s("shared"))]),
        ("ipv6", vec![("method", s("ignore"))]),
    ])
}

/// The user's Wi-Fi `Home`.
fn home() -> Value {
    settings(vec![
        ("connection", vec![("id", s("Home")), ("type", s("802-11-wireless")), ("timestamp", u(3))]),
        ("802-11-wireless", vec![("ssid", json!({"Bytes": "SG9tZQ=="}))]),
    ])
}

/// What wlan0 is doing at the start.
#[derive(Clone, Copy, PartialEq)]
enum Wlan0 {
    /// Idle.
    Idle,
    /// The user's Wi-Fi `Home` is active (and up).
    Home,
    /// Our hotspot is on (access point mode, up).
    Ours,
}

fn perms(permission: &str) -> Value {
    json!({"Dict": ["s", "s", [
        [{"Str": "org.freedesktop.NetworkManager.wifi.share.protected"}, {"Str": permission}],
        [{"Str": "org.freedesktop.NetworkManager.wifi.share.open"}, {"Str": "yes"}]]]})
}

fn wifi_device(iface: &str, active: &str, mode: u32) -> Value {
    json!({
        DEVICE: {"properties": {"DeviceType": u(2), "Interface": s(iface), "State": u(if active == "/" { 30 } else { 100 }),
            "ActiveConnection": p(active)}, "methods": {"Disconnect": {"answer": []}}},
        WIRELESS: {"properties": {"WirelessCapabilities": u(1888), "Mode": u(mode), "ActiveAccessPoint": p("/")}},
    })
}

/// The fake NetworkManager: `ours` is our saved hotspot (none when it is not saved), `wlan0` what the first adapter does,
/// and `permission` the answer of `GetPermissions`. Every method answers with success at once, except where a test changes it.
fn world(ours_settings: Option<Value>, wlan0: Wlan0, permission: &str) -> Value {
    let (active0, mode0) = match wlan0 {
        Wlan0::Idle => ("/", 2),
        Wlan0::Home => (AC_HOME, 2),
        Wlan0::Ours => (AC_OURS, 3),
    };
    let mut connections = vec![p(SET_HOME)];
    let mut objects = serde_json::Map::new();
    if ours_settings.is_some() {
        connections.insert(0, p(SET_OURS));
    }
    objects.insert(
        ROOT.into(),
        json!({
        NM_IF: {"properties": {"WirelessEnabled": b(true), "WirelessHardwareEnabled": b(true),
            "Devices": {"Array": ["o", [p(DEV0), p(DEV1)]]}, "ActiveConnections": {"Array": ["o", []]},
            "PrimaryConnectionType": s("")},
          "methods": {"GetPermissions": {"answer": [perms(permission)]},
            "AddAndActivateConnection": {"answer": [p(SET_NEW), p(AC_NEW)], "after_ms": 50},
            "ActivateConnection": {"answer": [p(AC_NEW)], "after_ms": 10},
            "DeactivateConnection": {"answer": []}}},
        PROPS: {"methods": {"Set": {"answer": []}}}}),
    );
    objects
        .insert(SETTINGS_AT.into(), json!({SETTINGS: {"properties": {"Connections": {"Array": ["o", connections]}}}}));
    let ours_conn = ours_settings.clone().unwrap_or(Value::Null);
    if ours_settings.is_some() {
        objects.insert(
            SET_OURS.into(),
            json!({SETTINGS_CONN: {"methods": {"GetSettings": {"answer": [ours_conn]},
            "Update": {"answer": []}, "Delete": {"answer": []}}}}),
        );
    }
    objects.insert(
        SET_HOME.into(),
        json!({SETTINGS_CONN: {"methods": {"GetSettings": {"answer": [home()]},
        "Update": {"answer": []}, "Delete": {"answer": []}}}}),
    );
    objects.insert(
        SET_NEW.into(),
        json!({SETTINGS_CONN: {"methods": {"GetSettings": {"answer": [ours("Kachel", OURS_UUID)]},
        "Update": {"answer": []}, "Delete": {"answer": []}}}}),
    );
    objects.insert(DEV0.into(), wifi_device("wlan0", active0, mode0));
    objects.insert(DEV1.into(), wifi_device("wlan1", "/", 2));
    objects.insert(
        AC_HOME.into(),
        json!({ACTIVE: {"properties": {"Connection": p(SET_HOME), "Id": s("Home"), "State": u(2)}}}),
    );
    objects.insert(
        AC_NEW.into(),
        json!({ACTIVE: {"properties": {"Connection": p(SET_NEW), "Id": s("Kachel"), "State": u(2)}}}),
    );
    if wlan0 == Wlan0::Ours {
        objects.insert(
            AC_OURS.into(),
            json!({ACTIVE: {"properties": {"Connection": p(SET_OURS), "Id": s("Kachel hotspot"),
            "State": u(2)}}}),
        );
    }
    json!({"services": {NM: {"bus": "system", "objects": Value::Object(objects)}}, "events": []})
}

/// Sets the answer of a method of the fake (`reply` is the whole answer: `{"answer": ..}`, `{"hangs": true}` or `{"error": ..}`).
fn reply(world: &mut Value, path: &str, interface: &str, method: &str, answer: Value) {
    world["services"][NM]["objects"][path][interface]["methods"][method] = answer;
}

/// Runs `body` (the `main` of the program, after the header) against `dbus`: its stdout, its stderr and the fake log.
fn run(name: &str, body: &str, dbus: &Value) -> (String, String, Vec<String>) {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("network_hotspot").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the scratch directory is made");
    fs::write(dir.join("main.kl"), format!("{HEADER}{body}")).expect("the program is written");
    fs::write(dir.join("dbus.json"), dbus.to_string()).expect("the fake D-Bus is written");
    fs::write(dir.join("clock.json"), CLOCK).expect("the fake clock is written");
    let output = kachel()
        .current_dir(&dir)
        .args(["run", "--fake", "time=clock.json", "--fake", "dbus=dbus.json", "--fake-log", "network.log", "main.kl"])
        .output()
        .expect("kachel runs");
    assert!(output.status.success(), "{name}: kachel run failed: {}", String::from_utf8_lossy(&output.stderr));
    let log = fs::read_to_string(dir.join("network.log")).unwrap_or_default();
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        log.lines().map(str::to_string).collect(),
    )
}

/// The fake log lines of one method that the package sent.
fn sent(log: &[String], method: &str) -> Vec<String> {
    log.iter().filter(|line| line.contains(&format!("\"method\":\"{method}\""))).cloned().collect()
}

/// The args of the `n`th call of `method`, as JSON.
fn args_of(log: &[String], method: &str, n: usize) -> Value {
    let line = sent(log, method).into_iter().nth(n).unwrap_or_else(|| panic!("no call {n} of {method}: {log:?}"));
    let json: Value = serde_json::from_str(&line).expect("the call is JSON");
    json["DbusCall"]["args"].clone()
}

/// The settings of an `Update` or `AddAndActivateConnection` argument: group name, then key to value (unwrapped from `v`).
fn settings_of(args: &Value, n: usize) -> BTreeMap<String, BTreeMap<String, Value>> {
    let dict = &args[n];
    let groups = dict["Dict"][2].as_array().expect("the settings are a dictionary");
    groups
        .iter()
        .map(|group| {
            let name = group[0]["Str"].as_str().expect("a group name").to_string();
            let items = group[1]["Dict"][2]
                .as_array()
                .expect("a group is a dictionary")
                .iter()
                .map(|kv| (kv[0]["Str"].as_str().expect("a key").to_string(), kv[1]["Variant"].clone()))
                .collect();
            (name, items)
        })
        .collect()
}

/// A program that starts, and runs `body` as its `main`.
fn main_with(body: &str) -> String {
    format!("pub fn main()\n  network.start()\n{body}end\n")
}

#[test]
fn close_while_the_update_is_unanswered_deactivates_nothing_of_the_user() {
    // The saved hotspot gets a password, so its `Update` is sent and does not answer. The user's Wi-Fi `Home` is active on the
    // same adapter: closing the hotspot must not deactivate it (no DeactivateConnection), and the close is answered `Ok`.
    let mut dbus = world(Some(ours("Kachel hotspot", OURS_UUID)), Wlan0::Home, "yes");
    reply(&mut dbus, SET_OURS, SETTINGS_CONN, "Update", json!({"hangs": true}));
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Ghz2}, fn(r) print("open {outcome(r)}") end) end)
  time.after(500ms, fn() network.close_hotspot(fn(r) print("close {outcome(r)}") end) end)
"#;
    let (stdout, _, log) = run("close_during_update", &main_with(body), &dbus);
    assert!(sent(&log, "Update").len() == 1, "the Update is sent and does not answer: {log:?}");
    assert!(sent(&log, "DeactivateConnection").is_empty(), "nothing is deactivated: {log:?}");
    assert!(stdout.contains("close ok"), "the close is answered ok: {stdout}");
}

#[test]
fn close_of_a_starting_hotspot_deactivates_its_own_connection_and_never_disconnects_the_device() {
    // The hotspot is added and activated, and is still starting when it is closed. Its connection is deactivated and deleted
    // (DeactivateConnection of the active path, Delete of the new connection). Device.Disconnect would block autoconnect.
    let dbus = world(None, Wlan0::Idle, "yes");
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Any}, fn(r) print("open {outcome(r)}") end) end)
  time.after(500ms, fn() network.close_hotspot(fn(r) print("close {outcome(r)}") end) end)
"#;
    let (stdout, _, log) = run("close_starting", &main_with(body), &dbus);
    assert!(sent(&log, "Disconnect").is_empty(), "the device is not disconnected: {log:?}");
    let deactivated = sent(&log, "DeactivateConnection");
    assert!(deactivated.iter().any(|l| l.contains(AC_NEW)), "its active connection is deactivated: {log:?}");
    assert!(sent(&log, "Delete").iter().any(|l| l.contains(SET_NEW)), "its new connection is deleted: {log:?}");
    assert!(stdout.contains("close ok"), "the close is answered ok: {stdout}");
}

#[test]
fn a_reload_while_a_hotspot_starts_deletes_its_connection_and_deactivates_it() {
    let dbus = world(None, Wlan0::Idle, "yes");
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Any}, fn(r) print("open {outcome(r)}") end) end)
  time.after(500ms, fn() network.start() end)
"#;
    let (_, _, log) = run("reload_starting", &main_with(body), &dbus);
    assert!(sent(&log, "Disconnect").is_empty(), "the device is not disconnected: {log:?}");
    assert!(
        sent(&log, "DeactivateConnection").iter().any(|l| l.contains(AC_NEW)),
        "the new hotspot is deactivated: {log:?}"
    );
    assert!(sent(&log, "Delete").iter().any(|l| l.contains(SET_NEW)), "the new connection is deleted: {log:?}");
}

#[test]
fn a_reload_does_not_touch_a_hotspot_that_is_on() {
    let dbus = world(Some(ours("Kachel hotspot", OURS_UUID)), Wlan0::Ours, "yes");
    let body = "  time.after(200ms, fn() network.start() end)\n";
    let (_, _, log) = run("reload_on", &main_with(body), &dbus);
    assert!(sent(&log, "DeactivateConnection").is_empty(), "the hotspot that is on stays on: {log:?}");
    assert!(sent(&log, "Delete").is_empty(), "nothing is deleted: {log:?}");
}

#[test]
fn a_hotspot_that_starts_on_one_adapter_refuses_an_open_on_another() {
    // No hotspot is saved yet: the first one starts on wlan0 (its work is open), so one on wlan1 is refused.
    let dbus = world(None, Wlan0::Idle, "yes");
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Any}, fn(r) print("first {outcome(r)}") end) end)
  time.after(300ms, fn() network.open_hotspot("/org/freedesktop/NetworkManager/Devices/3", {name = "Other", password = "made-up-pass-42", band = network.Any}, fn(r) print("second {outcome(r)}") end) end)
"#;
    let (stdout, _, log) = run("elsewhere_starting", &main_with(body), &dbus);
    assert!(
        stdout.contains("second err the hotspot runs on wlan0: close it first"),
        "the second open is refused: {stdout}"
    );
    assert_eq!(sent(&log, "AddAndActivateConnection").len(), 1, "only the first hotspot is added: {log:?}");
}

/// Opens a hotspot with `password` on the first adapter, and returns the output and the fake log.
fn open_with_password(name: &str, password: &str) -> (String, Vec<String>) {
    let dbus = world(None, Wlan0::Idle, "yes");
    let body = format!(
        "  time.after(100ms, fn() network.open_hotspot(\"\", {{name = \"Kachel\", password = \"{password}\", band = network.Any}}, fn(r) print(\"open {{outcome(r)}}\") end) end)\n"
    );
    let (stdout, _, log) = run(name, &main_with(&body), &dbus);
    (stdout, log)
}

#[test]
fn a_password_of_six_characters_of_two_bytes_is_long_enough() {
    // Twelve bytes: the password is 8 to 63 bytes (NetworkManager counts bytes), so it is accepted.
    let (stdout, log) = open_with_password("password_12_bytes", "ääääää");
    assert!(!stdout.contains("err"), "the password is accepted: {stdout}");
    assert_eq!(sent(&log, "AddAndActivateConnection").len(), 1, "the hotspot is added: {log:?}");
}

#[test]
fn a_password_of_sixty_four_bytes_is_too_long() {
    // 32 characters of two bytes: 64 bytes, more than the 63 NetworkManager takes, so it is refused before any call.
    let password = "ä".repeat(32);
    let (stdout, log) = open_with_password("password_64_bytes", &password);
    assert!(stdout.contains("open err the password needs 8 to 63 bytes"), "the password is refused: {stdout}");
    assert!(sent(&log, "AddAndActivateConnection").is_empty(), "nothing is sent: {log:?}");
}

#[test]
fn a_renamed_hotspot_stays_ours_and_the_update_keeps_its_name() {
    let dbus = world(Some(ours("Kachel renamed", OURS_UUID)), Wlan0::Idle, "yes");
    let body = r#"  time.after(50ms, fn() show_hotspot() end)
  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Ghz2}, fn(r) print("open {outcome(r)}") end) end)
"#;
    let (stdout, _, log) = run("renamed", &main_with(body), &dbus);
    assert!(stdout.contains("hotspot Kachel"), "the renamed hotspot is ours: {stdout}");
    let update = settings_of(&args_of(&log, "Update", 0), 0);
    assert_eq!(update["connection"]["id"], s("Kachel renamed"), "the name is kept: {update:?}");
    assert_eq!(update["connection"]["uuid"], s(OURS_UUID), "the uuid is kept: {update:?}");
}

#[test]
fn a_copy_of_the_hotspot_is_not_ours() {
    // A copy has the name of the hotspot but another uuid: it is not shown as ours, and an open adds a new connection.
    let dbus = world(Some(ours("Kachel hotspot", OTHER_UUID)), Wlan0::Idle, "yes");
    let body = r#"  time.after(50ms, fn() show_hotspot() end)
  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Ghz2}, fn(r) print("open {outcome(r)}") end) end)
"#;
    let (stdout, _, log) = run("copy", &main_with(body), &dbus);
    assert!(stdout.contains("hotspot none"), "the copy is not a hotspot of ours: {stdout}");
    assert!(sent(&log, "Update").is_empty(), "the copy is not written: {log:?}");
    assert_eq!(sent(&log, "AddAndActivateConnection").len(), 1, "a new connection is added: {log:?}");
}

#[test]
fn an_update_keeps_unknown_keys_and_writes_no_old_address_fields() {
    let mut saved = ours("Kachel hotspot", OURS_UUID);
    // Keys the package does not know, and the old address fields of an IPv4 setting.
    saved["Dict"][2].as_array_mut().expect("the groups").push(json!([{"Str": "proxy"}, {"Dict": ["s", "v", [
        [{"Str": "method"}, {"Variant": {"Str": "none"}}]]]}]));
    let dbus = world(Some(saved), Wlan0::Idle, "yes");
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Ghz2}, fn(r) print("open {outcome(r)}") end) end)
"#;
    let (_, _, log) = run("update_keys", &main_with(body), &dbus);
    let update = settings_of(&args_of(&log, "Update", 0), 0);
    assert_eq!(update["proxy"]["method"], s("none"), "an unknown group is kept: {update:?}");
    assert_eq!(update["connection"]["autoconnect"], b(false), "the connection keeps its keys: {update:?}");
    assert_eq!(update["ipv4"]["method"], s("shared"), "the address method is shared: {update:?}");
    for old in ["addresses", "address-data", "routes", "dns", "gateway"] {
        assert!(!update["ipv4"].contains_key(old), "the old field {old} is not written: {update:?}");
    }
}

#[test]
fn an_unchanged_hotspot_without_a_password_sends_no_update() {
    let dbus = world(Some(ours("Kachel hotspot", OURS_UUID)), Wlan0::Idle, "yes");
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "", band = network.Ghz2}, fn(r) print("open {outcome(r)}") end) end)
"#;
    let (_, _, log) = run("unchanged", &main_with(body), &dbus);
    assert!(sent(&log, "Update").is_empty(), "the same settings are not written: {log:?}");
    assert_eq!(sent(&log, "ActivateConnection").len(), 1, "the hotspot is activated: {log:?}");
}

#[test]
fn the_password_is_in_no_output_and_no_error() {
    let mut dbus = world(None, Wlan0::Idle, "yes");
    reply(
        &mut dbus,
        ROOT,
        NM_IF,
        "AddAndActivateConnection",
        json!({"error": {
        "name": "org.freedesktop.NetworkManager.Failed", "message": "not allowed"}}),
    );
    let body = r#"  time.after(100ms, fn() network.open_hotspot("", {name = "Kachel", password = "made-up-pass-42", band = network.Any}, fn(r) print("open {outcome(r)}") end) end)
"#;
    let (stdout, stderr, log) = run("no_secret", &main_with(body), &dbus);
    assert!(stdout.contains("open err"), "the open is refused: {stdout}");
    assert!(!stdout.contains(PASSWORD) && !stderr.contains(PASSWORD), "no output has the password: {stdout} {stderr}");
    assert!(log.iter().any(|l| l.contains(PASSWORD)), "the password was sent to NetworkManager: {log:?}");
}

#[test]
fn a_refused_permission_is_unable_with_its_reason() {
    let dbus = world(None, Wlan0::Idle, "no");
    let body = "  time.after(100ms, fn() print(ability_text(network.hotspot_ability(\"\"))) end)\n";
    let (stdout, _, _) = run("permission_no", &main_with(body), &dbus);
    assert_eq!(stdout.trim(), "unable this user may not share a connection", "the ability: {stdout}");
}

#[test]
fn a_saved_hotspot_in_range_is_not_a_known_network() {
    let mut dbus = world(Some(ours("Kachel hotspot", OURS_UUID)), Wlan0::Idle, "yes");
    // An access point in range with the name of the hotspot.
    let ap = "/org/freedesktop/NetworkManager/AccessPoints/3";
    dbus["services"][NM]["objects"][ap] = json!({"org.freedesktop.NetworkManager.AccessPoint": {"properties": {
        "Ssid": json!({"Bytes": "S2FjaGVs"}), "Strength": {"Byte": 70}, "Flags": u(1), "WpaFlags": u(0), "RsnFlags": u(256)}}});
    dbus["services"][NM]["objects"][DEV0][WIRELESS]["properties"]["AccessPoints"] = json!({"Array": ["o", [p(ap)]]});
    let body = r#"  time.after(100ms, fn() print_networks() end)
"#;
    let helper = r#"fn print_networks()
  for n in network.networks() do
    print("{n.name} known {n.known}")
  end
end
"#;
    let program = format!("{helper}{}", main_with(body));
    let (stdout, _, _) = run("known", &program, &dbus);
    assert!(stdout.contains("Kachel known false"), "the hotspot is not a known network: {stdout}");
}
