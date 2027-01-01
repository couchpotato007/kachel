//! The VPNs of `kachel/network` (#329) against the golden fake D-Bus (`--fake dbus=`) with its fake log. The fake log lists
//! the calls that the package sent, so the kept secrets are checked there; stdout and stderr must hold no key, and no key is
//! ever in a problem text. The keys are made up.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::kachel;
use serde_json::{json, Value};

const NM: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const SETTINGS_AT: &str = "/org/freedesktop/NetworkManager/Settings";
/// The stored WireGuard connection `WgKept`, and the connection that an add gets.
const SET_KEPT: &str = "/org/freedesktop/NetworkManager/Settings/7";
const SET_NEW: &str = "/org/freedesktop/NetworkManager/Settings/9";
const NM_IF: &str = "org.freedesktop.NetworkManager";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_CONN: &str = "org.freedesktop.NetworkManager.Settings.Connection";

/// Made-up keys: a private key and a preshared key of the stored connection, and the public key of its peer.
const PRIVATE: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=";
const PRESHARED: &str = "ICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8=";
const PEER: &str = "q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s=";
/// A key of a file that is added, and a key of a file that is wrong.
const FILE_KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const WRONG_KEY: &str = "WRONG-KEY-NOT-BASE64-AT-ALL-0123456789";

/// The clock of every program: the programs act within the first three seconds.
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:03Z"}"#;

const HEADER: &str = r#"import "kachel/network"
import "std/time"

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn added(r: Result[string, network.Problem]): string
  match r
    Ok(path) => "ok {path}"
    Err(p) => "err {p.text}"
  end
end

fn read_then_save()
  network.read_wireguard("/org/freedesktop/NetworkManager/Settings/7", fn(r) saved(r) end)
end

fn saved(r: Result[network.WireGuard, network.Problem])
  match r
    Ok(w) => network.save_wireguard("/org/freedesktop/NetworkManager/Settings/7", {w with port = 51821}, fn(r2) print("save {outcome(r2)}") end)
    Err(p) => print("read {p.text}")
  end
end
"#;

fn s(x: &str) -> Value {
    json!({"Str": x})
}
fn u(x: u32) -> Value {
    json!({"UInt32": x})
}
fn var(x: Value) -> Value {
    json!({"Variant": x})
}

/// A dictionary `a{sv}` from (key, value) items, each value wrapped as a variant.
fn dict(items: Vec<(&str, Value)>) -> Value {
    let items: Vec<Value> = items.into_iter().map(|(k, v)| json!([{"Str": k}, var(v)])).collect();
    json!({"Dict": ["s", "v", items]})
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

/// The stored WireGuard connection `WgKept`: one peer with an endpoint and a preshared key (`GetSecrets` gives that one).
fn kept_settings() -> Value {
    let peer = dict(vec![
        ("public-key", s(PEER)),
        ("endpoint", s("vpn.example.org:51820")),
        ("allowed-ips", json!({"Array": ["s", [s("10.0.0.0/8")]]})),
        ("persistent-keepalive", u(25)),
    ]);
    settings(vec![
        (
            "connection",
            vec![
                ("id", s("WgKept")),
                ("uuid", s("9f1c2d3e-4a5b-4c6d-8e7f-001122334455")),
                ("type", s("wireguard")),
                ("interface-name", s("wgkept")),
            ],
        ),
        (
            "wireguard",
            vec![
                ("listen-port", u(51820)),
                ("private-key-flags", u(1)),
                ("peers", json!({"Array": ["a{sv}", [peer]]})),
            ],
        ),
        (
            "ipv4",
            vec![
                ("method", s("manual")),
                (
                    "address-data",
                    json!({"Array": ["a{sv}", [dict(vec![("address", s("10.8.0.2")), ("prefix", u(24))])]]}),
                ),
            ],
        ),
        ("ipv6", vec![("method", s("ignore"))]),
    ])
}

/// The secrets of `WgKept`: its private key, and the preshared key of its peer.
fn kept_secrets() -> Value {
    let peer = dict(vec![("public-key", s(PEER)), ("preshared-key", s(PRESHARED))]);
    settings(vec![("wireguard", vec![("private-key", s(PRIVATE)), ("peers", json!({"Array": ["a{sv}", [peer]]}))])])
}

/// The fake NetworkManager: `WgKept` is saved, an add gets `SET_NEW`, and nothing is active.
fn world() -> Value {
    json!({"services": {NM: {"bus": "system", "objects": {
        ROOT: {NM_IF: {"properties": {"Devices": {"Array": ["o", []]}, "ActiveConnections": {"Array": ["o", []]}},
            "methods": {}}},
        SETTINGS_AT: {SETTINGS: {"properties": {"Connections": {"Array": ["o", [{"Path": SET_KEPT}]]}},
            "methods": {"AddConnection": {"answer": [{"Path": SET_NEW}]}}}},
        SET_KEPT: {SETTINGS_CONN: {"methods": {"GetSettings": {"answer": [kept_settings()]},
            "GetSecrets": {"answer": [kept_secrets()]}, "Update": {"answer": []}}}},
    }}}, "events": []})
}

/// Runs `body` (the rest of `main`, after the header) against the fake NetworkManager, with the files `files` in its directory:
/// its stdout, its stderr and the fake log.
fn run(name: &str, body: &str, files: &[(&str, &str)]) -> (String, String, Vec<String>) {
    run_with(name, body, files, &world())
}

/// As `run`, against the fake NetworkManager `fake`.
fn run_with(name: &str, body: &str, files: &[(&str, &str)], fake: &Value) -> (String, String, Vec<String>) {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("network_vpn").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the scratch directory is made");
    let main = format!("{HEADER}pub fn main()\n  network.start()\n{body}end\n");
    fs::write(dir.join("main.kl"), main).expect("the program is written");
    fs::write(dir.join("dbus.json"), fake.to_string()).expect("the fake D-Bus is written");
    fs::write(dir.join("clock.json"), CLOCK).expect("the fake clock is written");
    for (file, text) in files {
        fs::write(dir.join(file), text).expect("the file is written");
    }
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

/// The args of the calls of `method` that the package sent, one JSON value each.
fn args_of(log: &[String], method: &str) -> Vec<String> {
    log.iter()
        .filter(|line| line.contains(&format!("\"method\":\"{method}\"")))
        .map(|line| {
            let json: Value = serde_json::from_str(line).expect("the call is JSON");
            json["DbusCall"]["args"].to_string()
        })
        .collect()
}

#[test]
fn a_save_sends_the_kept_secrets_and_prints_none() {
    let body = "  time.after(10ms, fn() read_then_save() end)\n";
    let (stdout, stderr, log) = run("kept_secrets", body, &[]);
    assert!(stdout.contains("save ok"), "the save is accepted: {stdout} {stderr}");
    assert!(!stdout.contains(PRIVATE) && !stdout.contains(PRESHARED), "no key in stdout: {stdout}");
    assert!(!stderr.contains(PRIVATE) && !stderr.contains(PRESHARED), "no key in stderr: {stderr}");
    let updates = args_of(&log, "Update");
    assert_eq!(updates.len(), 1, "one Update: {log:?}");
    assert!(updates[0].contains(PRIVATE), "the kept private key is sent with the change");
    assert!(updates[0].contains(PRESHARED), "the kept preshared key is sent with the change");
    assert!(!log.iter().any(|l| l.contains("\"method\":\"AddConnection\"")), "no add in a save");
}

#[test]
fn a_wrong_key_in_a_file_is_in_no_output_and_a_right_one_is_sent_only() {
    let wrong = format!("[Interface]\nPrivateKey = {WRONG_KEY}\nAddress = 10.9.0.2/24\n");
    let right = format!("[Interface]\nPrivateKey = {FILE_KEY}\nAddress = 10.9.0.2/24\n[Peer]\nPublicKey = {PEER}\n");
    let body = "  time.after(10ms, fn() network.import_wireguard(\"/proc/self/cwd/wrong.conf\", fn(r) print(\"wrong {added(r)}\") \
        network.import_wireguard(\"/proc/self/cwd/good.conf\", fn(r2) print(\"good {added(r2)}\") end) end) end)\n";
    let (stdout, stderr, log) = run("wrong_key", body, &[("wrong.conf", &wrong), ("good.conf", &right)]);
    assert!(stdout.contains("wrong err line 2: PrivateKey"), "the wrong key is refused at its line: {stdout}");
    assert!(stdout.contains("good ok"), "the right key is added: {stdout} {stderr}");
    for key in [WRONG_KEY, FILE_KEY] {
        assert!(!stdout.contains(key) && !stderr.contains(key), "no key in the output: {stdout} {stderr}");
    }
    let adds = args_of(&log, "AddConnection");
    assert_eq!(adds.len(), 1, "only the right file is added: {log:?}");
    assert!(adds[0].contains(FILE_KEY), "the right key is sent with the add");
    assert!(!log.iter().any(|l| l.contains(WRONG_KEY)), "the wrong key is sent nowhere");
}

#[test]
fn a_file_named_like_a_saved_connection_is_refused_and_nothing_is_added() {
    let file = format!("[Interface]\nPrivateKey = {FILE_KEY}\nAddress = 10.9.0.2/24\n");
    let body = "  time.after(1s, fn() network.import_wireguard(\"/proc/self/cwd/WgKept.conf\", fn(r) print(\"again {added(r)}\") end) end)\n";
    let (stdout, stderr, log) = run("same_name", body, &[("WgKept.conf", &file)]);
    assert!(
        stdout.contains("again err the connection WgKept exists already"),
        "refused by its name: {stdout} {stderr}"
    );
    assert!(args_of(&log, "AddConnection").is_empty(), "nothing is added: {log:?}");
}

/// The program that calls `ImportOpenVpn` of the service `org.kachel.Nmcli` with the file `vpn.ovpn` of its directory, and
/// prints the answer: `ok`, or `err` with the error's name and message.
const IMPORT_PROGRAM: &str = r#"import "kachel/dbus"
import "std/time"

fn target(): dbus.Target
  {bus = dbus.System, service = "org.kachel.Nmcli", path = "/", interface = "org.kachel.Nmcli"}
end

fn show(r: Result[[dbus.Value], dbus.Error])
  match r
    Ok(_) => print("ok")
    Err(e) => print("err {e.name} {e.message}")
  end
end

pub fn main()
  time.after(10ms, fn() dbus.call(target(), "ImportOpenVpn", [dbus.Str("/proc/self/cwd/vpn.ovpn")], fn(r) show(r) end) end)
end
"#;

/// Runs the import program in a directory of its own, with `nmcli` in PATH as a stub that writes the marker file `started`.
/// Returns its output, and whether the stub started.
fn import_run(name: &str, extra: &[&str], system_bus: &str) -> (std::process::Output, bool) {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("network_vpn").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("stub")).expect("the stub directory is made");
    fs::write(dir.join("main.kl"), IMPORT_PROGRAM).expect("the program is written");
    fs::write(dir.join("vpn.ovpn"), "client\n").expect("the file is written");
    fs::write(dir.join("dbus.json"), r#"{"services": {}, "events": []}"#).expect("the fake D-Bus is written");
    let stub = dir.join("stub").join("nmcli");
    let marker = dir.join("started");
    let body = format!(
        "#!/bin/sh\n: > '{}'\necho \"Connection 'vpn' (7c1d2e3f-0a1b-4c2d-8e3f-112233445566) successfully added.\"\n",
        marker.display()
    );
    fs::write(&stub, body).expect("the stub is written");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("the stub is executable");
    // The stub works with this PATH: without this check a broken stub would pass for one that was not started.
    let control = Command::new("nmcli").env("PATH", dir.join("stub")).output().expect("the stub starts");
    assert!(control.status.success() && marker.exists(), "the stub writes its marker: {control:?}");
    fs::remove_file(&marker).expect("the marker is removed");
    let mut args = vec!["run"];
    args.extend_from_slice(extra);
    args.push("main.kl");
    let output = common::kachel()
        .current_dir(&dir)
        .args(&args)
        .env("PATH", dir.join("stub"))
        .env("DBUS_SYSTEM_BUS_ADDRESS", system_bus)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output()
        .expect("kachel runs");
    (output, marker.exists())
}

#[test]
fn a_fake_bus_never_starts_nmcli() {
    let (output, started) =
        import_run("fake", &["--fake", "dbus=dbus.json", "--fake-log", "network.log"], common::NO_BUS);
    assert!(output.status.success(), "the run ends: {}", String::from_utf8_lossy(&output.stderr));
    assert!(!started, "nmcli is not started by a fake bus");
}

#[test]
fn a_run_without_a_bus_never_starts_nmcli() {
    let (output, started) = import_run("no_bus", &[], common::NO_BUS);
    assert!(output.status.success(), "the run ends: {}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("err "), "the call is refused: {:?}", output);
    assert!(!started, "nmcli is not started without a bus");
}

#[test]
fn a_headless_run_on_a_real_bus_refuses_the_import_and_never_starts_nmcli() {
    let bus = common::bus::PrivateBus::start();
    let (output, started) = import_run("headless_real", &["--real", "dbus", "--headless"], &bus.address);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "the run ends: {}", String::from_utf8_lossy(&output.stderr));
    assert!(
        stdout.contains("err org.freedesktop.DBus.Error.Disconnected") && stdout.contains("headless"),
        "refused: {stdout}"
    );
    assert!(!started, "nmcli is not started in a headless run");
}

/// The one way that starts nmcli: a run on the desktop with a system bus. The bus is a private one and PATH has only the stub.
#[test]
fn a_run_on_the_desktop_with_a_system_bus_starts_nmcli() {
    let bus = common::bus::PrivateBus::start();
    let (output, started) = import_run("desktop", &[], &bus.address);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n", "{output:?}");
    assert!(started, "the stub is started");
}

const SET_CORP: &str = "/org/freedesktop/NetworkManager/Settings/6";

/// A fake NetworkManager with the OpenVPN connection `Corp` saved, whose activation answers `activate`, and the fake nmcli
/// service whose `ImportOpenVpn` answers `import`.
fn vpn_world(import: Value, activate: Value) -> Value {
    let corp = settings(vec![
        (
            "connection",
            vec![("id", s("Corp")), ("uuid", s("3a4b5c6d-7e8f-4a1b-8c2d-9e0f1a2b3c4d")), ("type", s("vpn"))],
        ),
        ("vpn", vec![("service-type", s("org.freedesktop.NetworkManager.openvpn"))]),
    ]);
    json!({"services": {
        NM: {"bus": "system", "objects": {
            ROOT: {NM_IF: {"properties": {"Devices": {"Array": ["o", []]}, "ActiveConnections": {"Array": ["o", []]}},
                "methods": {"ActivateConnection": activate}}},
            SETTINGS_AT: {SETTINGS: {"properties": {"Connections": {"Array": ["o", [{"Path": SET_CORP}]]}},
                "methods": {"GetConnectionByUuid": {"answer": [{"Path": SET_CORP}]}}}},
            SET_CORP: {SETTINGS_CONN: {"methods": {"GetSettings": {"answer": [corp]}}}},
        }},
        "org.kachel.Nmcli": {"bus": "system", "objects": {
            "/": {"org.kachel.Nmcli": {"methods": {"ImportOpenVpn": import}}}}},
    }, "events": []})
}

fn answer(uuid: &str) -> Value {
    json!({"answer": [s(uuid)]})
}

fn error(name: &str, message: &str) -> Value {
    json!({"error": {"name": name, "message": message}})
}

const PLUGIN_TEXT: &str = "the OpenVPN plugin of NetworkManager is not installed (networkmanager-openvpn)";

#[test]
fn an_import_names_a_missing_plugin_a_missing_nmcli_and_a_refused_file() {
    let body = "  time.after(10ms, fn() network.import_vpn(\"/proc/self/cwd/corp.ovpn\", fn(r) print(\"import {added(r)}\") end) end)\n";
    let cases = [
        (error("org.kachel.Nmcli.NoPlugin", "the plugin is missing"), PLUGIN_TEXT.to_string()),
        (error("org.kachel.Nmcli.NoProgram", "not found"), "nmcli is not installed".to_string()),
        (
            error("org.kachel.Nmcli.Failed", "the path must be an absolute path of an existing file"),
            "the path must be an absolute path of an existing file".to_string(),
        ),
    ];
    for (i, (import, text)) in cases.into_iter().enumerate() {
        let fake = vpn_world(import, answer("unused"));
        let (stdout, stderr, _) = run_with(&format!("import_refused_{i}"), body, &[], &fake);
        assert!(stdout.contains(&format!("import err {text}")), "the refusal {i} has its text: {stdout} {stderr}");
    }
}

#[test]
fn an_activation_of_a_vpn_whose_plugin_is_missing_is_no_plugin_named_by_the_plugin() {
    let activate = error(
        "org.freedesktop.NetworkManager.UnknownDevice",
        "The VPN service 'org.freedesktop.NetworkManager.openvpn' was not installed.",
    );
    let fake = vpn_world(answer("unused"), activate);
    let body = "  time.after(10ms, fn() network.set_vpn(\"/org/freedesktop/NetworkManager/Settings/6\", true, fn(r) print(\"set {outcome(r)}\") end) end)\n";
    let (stdout, stderr, _) = run_with("set_no_plugin", body, &[], &fake);
    assert!(
        stdout.contains("set err the openvpn plugin of NetworkManager is not installed (networkmanager-openvpn)"),
        "named by the plugin: {stdout} {stderr}"
    );
}
