//! `kachel annotate` round trip (ticket M1-10): every run case of the golden corpus whose exit code is 0 is copied to
//! `CARGO_TARGET_TMPDIR`, annotated, checked again, dry-run again (nothing left to annotate) and run again with the
//! golden output. All failing cases are reported together. The writing mode is tested on a copy here too, since a
//! golden case cannot show a file change.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const RUN_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/run");

fn kachel(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("kachel runs")
}

fn exit_code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

/// A fresh copy of the case directory `src` under the test temporary directory.
fn copy_case(src: &Path, name: &str) -> PathBuf {
    let dst = Path::new(env!("CARGO_TARGET_TMPDIR")).join("annotate_roundtrip").join(name);
    let _ = fs::remove_dir_all(&dst);
    copy_dir(src, &dst);
    dst
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create copy directory");
    for entry in fs::read_dir(src).expect("read case directory") {
        let entry = entry.expect("directory entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy file");
        }
    }
}

/// The argument of the case's command that names its file or directory: the last word of `cmd`.
fn target_of(case: &Path) -> String {
    let cmd = fs::read_to_string(case.join("cmd")).expect("a case has a cmd file");
    cmd.split_whitespace().last().expect("cmd names a file or directory").to_string()
}

fn expected(case: &Path, name: &str, default: &str) -> String {
    fs::read_to_string(case.join(name)).unwrap_or_else(|_| default.to_string())
}

/// Every run case whose golden exit code is 0 (a missing `exit` file means 0, as in the golden harness).
fn successful_run_cases() -> Vec<PathBuf> {
    let mut cases: Vec<PathBuf> = fs::read_dir(RUN_ROOT)
        .expect("tests/golden/run exists")
        .map(|e| e.expect("directory entry").path())
        .filter(|p| p.join("cmd").is_file())
        .filter(|p| expected(p, "exit", "0").trim() == "0")
        .collect();
    cases.sort();
    cases
}

/// Runs the round trip for one case; returns the problems found (empty when it holds).
fn round_trip(case: &Path) -> Vec<String> {
    let name = case.file_name().expect("a case has a name").to_string_lossy().into_owned();
    let work = copy_case(case, &name);
    let target = target_of(&work);
    let mut problems = Vec::new();

    let before = kachel(&work, &["check", &target]);
    let before_text = String::from_utf8_lossy(&before.stdout).into_owned();

    let annotated = kachel(&work, &["annotate", &target]);
    if exit_code(&annotated) != 0 {
        problems.push(format!(
            "annotate exits {}: {}",
            exit_code(&annotated),
            String::from_utf8_lossy(&annotated.stdout)
        ));
        return problems;
    }

    let after = kachel(&work, &["check", &target]);
    let after_text = String::from_utf8_lossy(&after.stdout).into_owned();
    if exit_code(&after) != 0 || after_text != before_text {
        problems.push(format!("check after annotate differs:\n{after_text}\n--- before:\n{before_text}"));
    }

    let dry = kachel(&work, &["annotate", "--dry-run", "--json", &target]);
    let functions = serde_json::from_slice::<serde_json::Value>(&dry.stdout)
        .ok()
        .and_then(|v| v["functions"].as_u64());
    if functions != Some(0) {
        problems.push(format!(
            "annotate --dry-run --json after annotating reports {:?} functions",
            functions
        ));
    }

    // The case's own command runs the program, so that its flags (such as `--fake time=FILE`) apply as in the golden run.
    let run_cmd = fs::read_to_string(case.join("cmd")).expect("a case has a cmd file");
    let run_words: Vec<&str> = run_cmd.split_whitespace().collect();
    let run = kachel(&work, &run_words);
    let want_out = expected(case, "stdout", "");
    let want_exit: i32 = expected(case, "exit", "0").trim().parse().expect("a numeric exit file");
    let got_out = String::from_utf8_lossy(&run.stdout).into_owned();
    if got_out != want_out {
        problems.push(format!("run output differs:\n--- expected\n{want_out}--- actual\n{got_out}"));
    }
    if exit_code(&run) != want_exit {
        problems.push(format!("run exits {}, expected {want_exit}", exit_code(&run)));
    }
    problems
}

#[test]
fn annotated_run_cases_check_and_run_the_same() {
    let cases = successful_run_cases();
    assert!(!cases.is_empty(), "no run cases with exit code 0 under {RUN_ROOT}");
    let mut failures = Vec::new();
    for case in &cases {
        let problems = round_trip(case);
        if !problems.is_empty() {
            let name = case.file_name().expect("name").to_string_lossy().into_owned();
            failures.push(format!("case {name}:\n  {}", problems.join("\n  ")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} annotate round trip(s) failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// `--dry-run` changes no file: the copy's bytes are the same afterwards.
#[test]
fn dry_run_changes_nothing() {
    let case = Path::new(RUN_ROOT).join("fib");
    let work = copy_case(&case, "dry_run_changes_nothing");
    let target = target_of(&work);
    let before = fs::read(work.join(&target)).expect("the case file");
    let out = kachel(&work, &["annotate", "--dry-run", &target]);
    assert_eq!(exit_code(&out), 0, "dry run exits 0");
    assert!(String::from_utf8_lossy(&out.stdout).contains("would annotate"), "a text list is printed");
    assert_eq!(fs::read(work.join(&target)).expect("the case file"), before, "dry run changes no file");
}

/// The writing mode writes the inferred signatures and reports the counts.
#[test]
fn writing_mode_annotates_the_file() {
    let case = Path::new(RUN_ROOT).join("fib");
    let work = copy_case(&case, "writing_mode_annotates_the_file");
    let target = target_of(&work);
    let out = kachel(&work, &["annotate", &target]);
    assert_eq!(exit_code(&out), 0, "annotate exits 0");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "annotated 1 functions in 1 files\n");
    let text = fs::read_to_string(work.join(&target)).expect("the case file");
    assert!(text.contains(": ()"), "the unit return type is written: {text}");
}
