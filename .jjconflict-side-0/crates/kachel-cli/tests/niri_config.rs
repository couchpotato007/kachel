//! The files that `examples/bar` writes for niri are configurations that niri accepts (ADR 0095). The text is the one that the golden
//! case `inspect/bar_monitors_file` expects.

use std::path::Path;
use std::process::Command;

/// The JSON string that the golden case expects at `left`.
fn expected(case: &str, left: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/inspect").join(case).join("expect");
    let text = std::fs::read_to_string(&path).unwrap();
    let line =
        text.lines().find_map(|line| line.strip_prefix(left)?.strip_prefix(" = ")).expect("the case expects the text");
    serde_json::from_str(line).unwrap()
}

#[test]
fn niri_accepts_the_written_monitors() {
    if Command::new("niri").arg("--version").output().is_err() {
        eprintln!("skipped: `niri` is not on PATH, so nothing validates the configuration");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("niri_accepts_the_written_monitors");
    std::fs::create_dir_all(dir.join("kachel")).unwrap();
    let text = expected("bar_monitors_file", "step:b_files . [0].WriteFile.text");
    std::fs::write(dir.join("kachel/outputs.kdl"), text).unwrap();
    std::fs::write(dir.join("config.kdl"), "include optional=true \"kachel/outputs.kdl\"\n").unwrap();
    let out = Command::new("niri").arg("validate").arg("-c").arg(dir.join("config.kdl")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
