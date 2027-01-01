//! Registry coverage: every code needs an explain text and a golden test that mentions it.

use kachel_diag::registry::{missing_coverage, CodeInfo, CODES, RETIRED};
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
    // A measurement thread panics: no golden case makes one panic. The drop guard is a unit test of its file.
    ("W0034", "crates/kachel-ir/src/system/service.rs"),
    // The kernel's uevent socket cannot be opened (a container that forbids it); the sandbox of the tests has it, so no golden shows it.
    ("W0027", "crates/kachel-ir/src/brightness/service.rs"),
    // The system refuses a thread (its limit): no golden or test can make it refuse one.
    ("W0033", "crates/kachel-ir/src/keyboard/service.rs"),
    // The compositor offers no idle protocol: a golden run has no display, so only the nested niri test `tests/idle.rs` shows the
    // warning (KACHEL_IDLE_PROTOCOL=none).
    ("W0031", "crates/kachel-ir/src/idle/service.rs"),
    // The compositor offers no data-control protocol and no display can be opened in the golden runs; the nested niri tests of
    // tests/clipboard.rs show the warning (KACHEL_CLIPBOARD_PROTOCOL=none) and are the covering tests.
    ("W0028", "crates/kachel-ir/src/clipboard/service.rs"),
    // A second `screen` of a lock: only a program of the user runs it twice, and `kachel lock` takes no program before #308. The
    // unit test `the_second_claim_of_a_run_is_refused` (crates/kachel-ir/src/lock.rs) shows the warning.
    ("W0029", "crates/kachel-ir/src/services.rs"),
    // A picture of a surface that shows the real clipboard: only a display has one. The nested niri test
    // `the_real_clipboard_content_is_in_no_answer_of_the_inspector_but_call` (tests/clipboard.rs) shows the refusal.
    ("E0050", "crates/kachel-ui/src/inspect.rs"),
    // inotify cannot watch a directory (watch limit, permissions); git cannot store a mode-000 directory.
    ("W0010", "crates/kachel-ir/src/watch.rs"),
    // A directory that exists but cannot be listed; git cannot store its permissions.
    ("E0023", "crates/kachel-cli/src/lib.rs"),
    // A leak of a heap object: no program that is correct shows it (the leak check unit test in leak.rs).
    ("E0026", "crates/kachel-cli/src/leak.rs"),
    // `kachel lock` on a display: `ready()` refuses here, and a run that is not refused locks the session, so no golden of the
    // command can show E0519. Covered by `the_released_lock_on_a_nested_niri_refuses_with_e0519_and_locks_nothing` in
    // `tests/nested_niri.rs` (#307): the released `kachel lock` on the nested niri, without PAM's helper.
    ("E0519", "crates/kachel-cli/src/lock_cmd.rs"),
    // The compositor has no session lock or another program holds it: only a compositor of the test shows it. Covered by
    // `a_second_lock_is_refused_while_one_holds_on_a_nested_niri` (kachel-lock-test/tests/lock.rs).
    ("E0520", "crates/kachel-wayland/src/lock.rs"),
    // The cross check runs only with `KACHEL_JIT_CROSS_CHECK` and fails only when aarch64 code generation breaks.
    ("W0012", "crates/kachel-jit/src/lower.rs"),
    // The library is missing: no checked-in golden can show it (the devshell has PipeWire). The covering test is
    // `a_missing_library_leaves_the_listing_empty` in crates/kachel-ir/tests/audio_pipewire.rs (ADR 0113, #287).
    ("W0026", "crates/kachel-ir/src/audio/thread.rs"),
    // The perf map cannot be written when `/tmp` is not writable or the disk is full.
    ("W0013", "crates/kachel-jit/src/lower.rs"),
    // Only a shell on a display refuses to resize a window (ADR 0099): the headless backend resizes them all.
    ("E0042", "crates/kachel-ui/src/inspect.rs"),
    // Only a shell on a display refuses the clipboard methods (ADR 0101, #255, point 13): a headless run keeps its own
    // clipboard.
    ("E0043", "crates/kachel-ui/src/inspect.rs"),
];

#[test]
fn environment_only_codes_are_explained_and_emitted_where_named() {
    for (code, file) in ENVIRONMENT_ONLY {
        let info = CODES.iter().find(|i| i.code == *code).unwrap_or_else(|| panic!("{code} is registered"));
        assert!(!info.explain.trim().is_empty(), "{code} has an explain text");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file);
        let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {file}: {e}"));
        let emitted = source.contains(&format!("[{code}]")) || source.contains(&format!("diagnostic(\"{code}\""));
        assert!(emitted, "{file} emits {code}");
    }
}

#[test]
fn registry_check_reports_codes_without_explain_or_golden_test() {
    let fake = [
        CodeInfo { code: "E9001", title: "fake without explain", explain: "" },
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

/// `eprint!`/`eprintln!` calls that print a text which already carries its code, by file (relative to the workspace root)
/// and a snippet of the line. Keep it short: a new message gets its code at the call instead.
const CODED_ELSEWHERE: &[(&str, &str)] = &[
    // The reports print `"code": ...` (JSON) or `[EXXXX]` (text) themselves.
    ("crates/kachel-cli/src/lib.rs", "report_to_json(&report)"),
    ("crates/kachel-cli/src/lib.rs", "report_to_text(&report)"),
    ("crates/kachel-ui/src/reload.rs", "report_to_json(&report)"),
    ("crates/kachel-ui/src/reload.rs", "report_to_text(&report)"),
    // A panic prints `panic[CODE]` in its text and JSON form.
    ("crates/kachel-cli/src/lib.rs", "panic_text(panic, json)"),
    // The leak check's message already starts with E0026 (`leak_message`).
    ("crates/kachel-cli/src/lib.rs", "eprintln!(\"{message}\")"),
    // The sink of the run log writes the text its callers give (`stderr_text`); each caller is checked at its own call.
    ("crates/kachel-ir/src/log.rs", "eprint!(\"{text}\")"),
    // The inspector prints the code the server or the client gave (`failure.code`, or the code in `error.data.code`).
    ("crates/kachel-cli/src/inspect.rs", "failure.code"),
    ("crates/kachel-cli/src/inspect.rs", "error[{code}]"),
    // `kachel call` prints the code of its failure, which every constructor of `Failure` gives (`fail`, or the code of the shell).
    ("crates/kachel-cli/src/call.rs", "failure.code"),
    // A report prints the diagnostics that carry their codes: the stderr of a change (`eprint_report`).
    ("crates/kachel-cli/src/lib.rs", "logged_eprintln!(\"{}\", report_to_json(report))"),
    ("crates/kachel-cli/src/lib.rs", "logged_eprint!(\"{}\", report_to_text(report))"),
    // The test signal of a change (`KACHEL_CHANGE_LOG` is set): not a diagnostic, printed to no one but the tests of the change.
    ("crates/kachel-cli/src/lib.rs", "logged_eprintln!(\"{CHANGED_SIGNAL}\")"),
    // The test signal of a display lock (`KACHEL_LOCK_LOG=1`): the time to `locked`, printed to no one but the tests of the lock.
    ("crates/kachel-cli/src/lock_cmd.rs", "eprintln!(\"lock: locked after"),
    // The test signal of the LockedHint (`KACHEL_LOCK_LOG=1`): a failure of the hint, which changes nothing of the lock.
    ("crates/kachel-ir/src/dbus/hint.rs", "eprintln!(\"lock: LockedHint"),
];

fn rust_sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries {
        let path = entry.expect("readable directory entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_stderr_message_carries_a_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    for krate in fs::read_dir(root.join("crates")).expect("the crates directory") {
        rust_sources(&krate.expect("readable directory entry").path().join("src"), &mut sources);
    }
    let mut uncoded = Vec::new();
    for file in sources {
        let rel = file.strip_prefix(&root).expect("inside the workspace").to_string_lossy().replace('\\', "/");
        let source = fs::read_to_string(&file).expect("readable source file");
        let lines: Vec<&str> = source.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.contains("eprintln!(") && !line.contains("eprint!(") {
                continue;
            }
            // The code may sit on the line of the call or on one of the two lines after it (a wrapped call).
            let window = lines[i..(i + 3).min(lines.len())].join("\n");
            let coded = ["[E0", "[W0", "[E1", "[E2"].iter().any(|code| window.contains(code));
            let allowed = CODED_ELSEWHERE.iter().any(|(f, snippet)| *f == rel && line.contains(snippet));
            if !coded && !allowed {
                uncoded.push(format!("{rel}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(uncoded.is_empty(), "stderr messages without a code:\n{}", uncoded.join("\n"));
}

#[test]
fn retired_codes_are_not_registered_again() {
    for code in RETIRED {
        assert!(CODES.iter().all(|info| info.code != *code), "{code} is retired and must not be registered");
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    for krate in fs::read_dir(root.join("crates")).expect("the crates directory") {
        rust_sources(&krate.expect("readable directory entry").path().join("src"), &mut sources);
    }
    let mut reused = Vec::new();
    for file in sources {
        let rel = file.strip_prefix(&root).expect("inside the workspace").to_string_lossy().replace('\\', "/");
        if rel == "crates/kachel-diag/src/registry.rs" {
            continue;
        }
        let source = fs::read_to_string(&file).expect("readable source file");
        for code in RETIRED {
            if source.contains(&format!("\"{code}\"")) {
                reused.push(format!("{rel}: {code}"));
            }
        }
    }
    assert!(reused.is_empty(), "retired codes used again:\n{}", reused.join("\n"));
}
