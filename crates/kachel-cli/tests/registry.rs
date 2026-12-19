//! Registry coverage: every code needs an explain text and a golden test that mentions it.

use kachel_diag::registry::{missing_coverage, CodeInfo, CODES};
use std::fs;
use std::path::Path;

const GOLDEN_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden");

/// The contents of every expected `stdout` and `stderr` file under the golden root.
fn golden_outputs(dir: &Path, out: &mut Vec<String>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("readable directory entry").path();
        if path.is_dir() {
            golden_outputs(&path, out);
        } else if matches!(path.file_name().and_then(|n| n.to_str()), Some("stdout" | "stderr")) {
            out.push(fs::read_to_string(&path).expect("readable expected output"));
        }
    }
}

#[test]
fn every_registered_code_has_explain_text_and_a_golden_test() {
    let mut golden = Vec::new();
    golden_outputs(Path::new(GOLDEN_ROOT), &mut golden);
    let mut missing = missing_coverage(CODES, &golden);
    missing.retain(|code| !ENVIRONMENT_ONLY.iter().any(|(c, _)| c == code));
    assert!(missing.is_empty(), "codes without explain text or golden test: {missing:?}");
}

/// Codes that only the environment can trigger (e.g. an OS limit), so no checked-in golden can show them. Each is
/// emitted in the named source file and covered by a Rust test there; its explain text is still required.
const ENVIRONMENT_ONLY: &[(&str, &str)] = &[
    // inotify cannot watch a directory (watch limit, permissions); git cannot store a mode-000 directory.
    ("W0010", "crates/kachel-ir/src/watch.rs"),
];

#[test]
fn environment_only_codes_are_explained_and_emitted_where_named() {
    for (code, file) in ENVIRONMENT_ONLY {
        let info = CODES.iter().find(|i| i.code == *code).unwrap_or_else(|| panic!("{code} is registered"));
        assert!(!info.explain.trim().is_empty(), "{code} has an explain text");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file);
        let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {file}: {e}"));
        assert!(source.contains(&format!("[{code}]")), "{file} emits {code}");
    }
}

#[test]
fn registry_check_reports_codes_without_explain_or_golden_test() {
    let fake = [
        CodeInfo {
            code: "E9001",
            title: "fake without explain",
            explain: "",
        },
        CodeInfo {
            code: "E9002",
            title: "fake without golden test",
            explain: "Explained, but never triggered by a golden test.",
        },
    ];
    let mut golden = Vec::new();
    golden_outputs(Path::new(GOLDEN_ROOT), &mut golden);
    assert_eq!(missing_coverage(&fake, &golden), vec!["E9001", "E9002"]);
}
