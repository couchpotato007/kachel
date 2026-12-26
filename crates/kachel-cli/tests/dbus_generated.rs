//! The packages that `kachel dbus` made from the XML descriptions of `tests/golden/run/dbus_generated/xml` are checked in
//! (#264). Each one is byte for byte what the generator makes now, passes `kachel check` without a diagnostic, and is not
//! changed by `kachel fmt`. The same XML gives the same bytes on every run.

#[path = "common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};

const CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/run/dbus_generated");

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
    assert_eq!(files.len(), 5, "the five interfaces: MPRIS (two), notifications, StatusNotifierItem and dbusmenu");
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
}

#[test]
fn every_checked_in_package_checks_without_a_diagnostic_and_is_formatted() {
    for xml in xml_files() {
        let name = xml.file_stem().expect("a name").to_string_lossy().to_string();
        let package = Path::new(CASE).join(&name);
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
