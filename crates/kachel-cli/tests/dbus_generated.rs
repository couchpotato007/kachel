//! The packages that `kachel dbus` made from the XML descriptions of `tests/golden/run/dbus_generated/xml` are checked in
//! (#264). Each one is byte for byte what the generator makes now, passes `kachel check` without a diagnostic, and is not
//! changed by `kachel fmt`. The same XML gives the same bytes on every run. The serving packages (`--serve`, #265) are
//! checked the same way, beside the case that serves them (`run/dbus_generated_serve`), and that case's fake log holds
//! each answer and signal.

#[path = "common/mod.rs"]
mod common;

use common::{WithBackend, PROGRAM_BACKENDS};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/run/dbus_generated");
const SERVE_CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/run/dbus_generated_serve");

/// The serving packages: the XML of `xml/` made with `--serve`, and the package name each one is checked in under.
const SERVING: [(&str, &str); 2] =
    [("notifications", "notifications_server"), ("status_notifier_watcher", "status_notifier_watcher_server")];

fn xml_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(Path::new(CASE).join("xml"))
        .expect("the XML descriptions are there")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "xml"))
        .collect();
    files.sort();
    files
}

#[test]
fn every_checked_in_package_is_what_the_generator_makes_now() {
    let files = xml_files();
    assert_eq!(
        files.len(),
        6,
        "the six interfaces: MPRIS (two), notifications, StatusNotifierItem, dbusmenu and the watcher"
    );
    for xml in files {
        let name = xml.file_stem().expect("a name").to_string_lossy().to_string();
        let output = common::kachel().arg("dbus").arg(&xml).output().expect("kachel runs");
        assert!(output.status.success(), "`kachel dbus {name}`: {}", String::from_utf8_lossy(&output.stderr));
        let package = Path::new(CASE).join(&name).join(format!("{name}.kl"));
        let checked_in = fs::read(&package).unwrap_or_else(|e| panic!("{}: {e}", package.display()));
        assert!(
            output.stdout == checked_in,
            "{} is not what `kachel dbus` makes now: make it again (see {})",
            package.display(),
            xml.display()
        );
    }
    for (xml, name) in SERVING {
        let xml = Path::new(CASE).join("xml").join(format!("{xml}.xml"));
        let output = common::kachel().arg("dbus").arg(&xml).arg("--serve").output().expect("kachel runs");
        assert!(output.status.success(), "`kachel dbus --serve {name}`: {}", String::from_utf8_lossy(&output.stderr));
        let package = Path::new(SERVE_CASE).join(name).join(format!("{name}.kl"));
        let checked_in = fs::read(&package).unwrap_or_else(|e| panic!("{}: {e}", package.display()));
        assert!(output.stdout == checked_in, "{} is not what `kachel dbus --serve` makes now", package.display());
    }
}

#[test]
fn every_checked_in_package_checks_without_a_diagnostic_and_is_formatted() {
    let client = xml_files().into_iter().map(|xml| {
        let name = xml.file_stem().expect("a name").to_string_lossy().to_string();
        Path::new(CASE).join(&name)
    });
    let serving = SERVING.iter().map(|(_, name)| Path::new(SERVE_CASE).join(name));
    for package in client.chain(serving) {
        let name = package.file_name().expect("a name").to_string_lossy().to_string();
        let check = common::kachel().arg("check").arg(&package).output().expect("kachel runs");
        assert!(
            check.status.success() && check.stdout.is_empty(),
            "`kachel check {name}` has no diagnostic: {}{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
        let file = package.join(format!("{name}.kl"));
        let fmt = common::kachel().arg("fmt").arg("--check").arg(&file).output().expect("kachel runs");
        assert!(
            fmt.status.success(),
            "`kachel fmt --check {name}` changes nothing: {}",
            String::from_utf8_lossy(&fmt.stdout)
        );
    }
}

/// `--out` writes the same bytes as the printed package, over an old file; its directory must exist, else E0001.
#[test]
fn out_writes_the_package_over_an_old_file_and_prints_nothing() {
    let xml = Path::new(CASE).join("xml").join("notifications.xml");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dbus_out");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    let target = dir.join("notifications.kl");
    fs::write(&target, "old\n").expect("the old file is written");
    let output = common::kachel().arg("dbus").arg(&xml).arg("--out").arg(&target).output().expect("kachel runs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.stdout.is_empty(), "nothing is printed with --out");
    let checked_in =
        fs::read(Path::new(CASE).join("notifications").join("notifications.kl")).expect("the package is there");
    assert!(fs::read(&target).expect("the file is read") == checked_in, "the file is the package");

    let missing = dir.join("no_such_dir").join("notifications.kl");
    let output = common::kachel().arg("dbus").arg(&xml).arg("--out").arg(&missing).output().expect("kachel runs");
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(text.contains("E0001") && text.contains("does not exist"), "{text}");
}

/// `--interface` chooses one of several interfaces, a standard one too; the others leave no trace in the package.
#[test]
fn interface_chooses_one_of_several() {
    let xml = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dbus_choose.xml");
    let interfaces = ["org.example.A", "org.example.B", "org.freedesktop.DBus.Peer"]
        .map(|name| format!("<interface name=\"{name}\"><method name=\"Ping\"/></interface>"))
        .concat();
    fs::write(&xml, format!("<node>{interfaces}</node>")).expect("the description is written");
    for name in ["org.example.B", "org.freedesktop.DBus.Peer"] {
        let output = common::kachel().arg("dbus").arg(&xml).args(["--interface", name]).output().expect("kachel runs");
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(output.status.success(), "{text}");
        assert!(text.contains(&format!("from the interface {name}.")), "{text}");
        assert!(!text.contains("org.example.A"), "{text}");
    }
}

/// The serve case: the shell owns both names and serves them, and the fake's calls get their answers, which are in the
/// fake log: one value, several values, none, an error of a handler, a wrong argument (InvalidArgs), a property read
/// after a change, and the signals with and without an argument. Each backend (ADR 0049).
#[test]
fn the_serve_case_answers_each_call_and_sends_each_signal_in_the_fake_log() {
    // The serve case has no shell (no bar, no `kachel/shell`): it does not change, so it keeps the two flags.
    for backend in PROGRAM_BACKENDS {
        let log = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dbus_generated_serve_{backend}.jsonl"));
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .current_dir(SERVE_CASE)
            .arg("run")
            .with_backend(backend)
            .args(["--fake", "time=clock.json", "--fake", "dbus=dbus.json", "--fake-log"])
            .arg(&log)
            .arg("main.kl")
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: {}", String::from_utf8_lossy(&output.stderr));
        let lines: Vec<Value> = fs::read_to_string(&log)
            .expect("the fake log is written")
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line of the fake log is JSON"))
            .collect();

        let replies: Vec<&Value> = lines.iter().filter_map(|line| line.get("DbusReply")).collect();
        let answers: Vec<String> = replies
            .iter()
            .map(|reply| {
                let method = reply["method"].as_str().expect("a method");
                match (reply.get("values"), reply.get("error")) {
                    (Some(values), None) => format!("{method}: {} values", values.as_array().expect("a list").len()),
                    (None, Some(error)) => format!("{method}: error {}", error["name"].as_str().expect("a name")),
                    _ => panic!("{backend}: a reply has values or an error, not both or neither: {reply}"),
                }
            })
            .collect();
        assert_eq!(
            answers,
            [
                "GetCapabilities: 1 values",
                "GetServerInformation: 4 values",
                "Notify: 1 values",
                "CloseNotification: error org.freedesktop.Notifications.Error.NotFound",
                "CloseNotification: 0 values",
                "CloseNotification: error org.freedesktop.DBus.Error.InvalidArgs",
                "RegisterStatusNotifierItem: 0 values",
                "Get: 1 values",
                "Get: 1 values",
            ],
            "{backend}: the answers in order"
        );
        // The property read after the change sees the value that the program set, and the other one its default.
        let gets: Vec<Value> =
            replies.iter().filter(|reply| reply["method"] == "Get").map(|reply| reply["values"][0].clone()).collect();
        assert_eq!(
            gets,
            [
                json!({"Variant": {"Array": ["s", [{"Str": "org.kde.StatusNotifierItem-1"}]]}}),
                json!({"Variant": {"Bool": false}}),
            ],
            "{backend}: the values of the two reads"
        );

        let emitted: Vec<&str> =
            lines.iter().filter_map(|line| line.get("DbusEmit")).map(|e| e["name"].as_str().expect("a name")).collect();
        assert_eq!(
            emitted,
            ["PropertiesChanged", "StatusNotifierItemRegistered", "StatusNotifierHostRegistered", "NotificationClosed"],
            "{backend}: the signals in order"
        );
    }
}
