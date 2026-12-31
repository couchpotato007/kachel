//! `kachel annotate` round trip (ticket M1-10): every run case of the golden corpus whose exit code is 0 is copied to
//! `CARGO_TARGET_TMPDIR`, annotated, checked again, dry-run again (nothing left to annotate) and run again with the
//! golden output (a case with a `steps` file is not run again: the golden harness drives it). All failing
//! cases are reported together. The writing mode is tested on a copy here too, since a golden case cannot show a file change.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

const RUN_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/run");

fn kachel(dir: &Path, args: &[&str]) -> Output {
    common::kachel().args(args).current_dir(dir).output().expect("kachel runs")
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
        // A case may link to a package of an example (`run/bar_network_*`): the link is followed, and its files are copied.
        if entry.path().is_dir() {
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

/// The check half of the round trip for `target` in `work`: `check` is clean before and after `annotate`, and a
/// second `annotate` finds nothing to write. Appends the problems found to `problems`; returns false when
/// `annotate` itself fails.
fn annotate_and_check(work: &Path, target: &str, problems: &mut Vec<String>) -> bool {
    let before = kachel(work, &["check", target]);
    let before_text = String::from_utf8_lossy(&before.stdout).into_owned();

    let annotated = kachel(work, &["annotate", target]);
    if exit_code(&annotated) != 0 {
        problems.push(format!(
            "annotate exits {}: {}",
            exit_code(&annotated),
            String::from_utf8_lossy(&annotated.stdout)
        ));
        return false;
    }

    let after = kachel(work, &["check", target]);
    let after_text = String::from_utf8_lossy(&after.stdout).into_owned();
    if exit_code(&after) != 0 || after_text != before_text {
        problems.push(format!("check after annotate differs:\n{after_text}\n--- before:\n{before_text}"));
    }

    let dry = kachel(work, &["annotate", "--dry-run", "--json", target]);
    let functions = serde_json::from_slice::<serde_json::Value>(&dry.stdout).ok().and_then(|v| v["functions"].as_u64());
    if functions != Some(0) {
        problems.push(format!("annotate --dry-run --json after annotating reports {:?} functions", functions));
    }
    true
}

/// Runs the case's own command in `work`, so that its flags (such as `--fake time=FILE`) apply as in the golden run.
fn run_case(case: &Path, work: &Path) -> Output {
    let run_cmd = fs::read_to_string(case.join("cmd")).expect("a case has a cmd file");
    // The run gets the case's `env` file, as in the golden harness (a case may name a socket that does not exist).
    let mut command = common::kachel();
    command.args(run_cmd.split_whitespace()).current_dir(work);
    common::case_env(&mut command, work);
    command.output().expect("kachel runs")
}

/// Runs the round trip for one case; returns the problems found (empty when it holds).
fn round_trip(case: &Path) -> Vec<String> {
    let name = case.file_name().expect("a case has a name").to_string_lossy().into_owned();
    let work = copy_case(case, &name);
    let target = target_of(&work);
    let mut problems = Vec::new();
    // A case with steps runs until the golden harness, which drives it over its socket, ends it: here only the check half.
    if case.join("steps").is_file() {
        annotate_and_check(&work, &target, &mut problems);
        return problems;
    }
    // A case with expectations has no full output (ADR 0080): there the program before `annotate` says what is expected.
    let want_out = if case.join("expect").is_file() {
        String::from_utf8_lossy(&run_case(case, &work).stdout).into_owned()
    } else {
        expected(case, "stdout", "")
    };
    if !annotate_and_check(&work, &target, &mut problems) {
        return problems;
    }

    let run = run_case(case, &work);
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
    assert!(failures.is_empty(), "{} annotate round trip(s) failed:\n\n{}", failures.len(), failures.join("\n\n"));
}

/// One function that has a signature (`fib`) and one that lacks it (`main`).
const FIB: &str = "fn fib(n: int): int
  if n < 2 then
    return n
  end
  fib(n - 1) + fib(n - 2)
end

pub fn main()
  print(fib(10))
end
";

/// A fresh directory of the test's own with `FIB` as `fib.kl`.
fn fib_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("annotate_roundtrip").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create the test directory");
    fs::write(dir.join("fib.kl"), FIB).expect("write fib.kl");
    dir
}

/// `--dry-run` changes no file: the copy's bytes are the same afterwards.
#[test]
fn dry_run_changes_nothing() {
    let work = fib_dir("dry_run_changes_nothing");
    let target = "fib.kl";
    let before = fs::read(work.join(target)).expect("the case file");
    let out = kachel(&work, &["annotate", "--dry-run", target]);
    assert_eq!(exit_code(&out), 0, "dry run exits 0");
    assert!(String::from_utf8_lossy(&out.stdout).contains("would annotate"), "a text list is printed");
    assert_eq!(fs::read(work.join(target)).expect("the case file"), before, "dry run changes no file");
}

/// The writing mode writes the inferred signatures and reports the counts.
#[test]
fn writing_mode_annotates_the_file() {
    let work = fib_dir("writing_mode_annotates_the_file");
    let target = "fib.kl";
    let out = kachel(&work, &["annotate", target]);
    assert_eq!(exit_code(&out), 0, "annotate exits 0");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "annotated 1 functions in 1 files\n");
    let text = fs::read_to_string(work.join(target)).expect("the case file");
    assert!(text.contains(": ()"), "the unit return type is written: {text}");
}

/// Source cases for components (ticket #82): each is written as `case.kl` and goes through the check half of the
/// round trip. `annotate` must leave a component header without a return type and write only valid source.
const COMPONENT_CASES: &[(&str, &str)] = &[
    ("no_props", "component Hello()\n  Text { text = \"hi\" }\nend\n"),
    ("typed_props", "component Hello({text}: {text: string})\n  Text { text }\nend\n"),
    ("untyped_props", "component Hello({text})\n  Text { text }\nend\n"),
    (
        "props_defaults",
        "component Label({text = \"default\", color = #00ff00, size = 20px})\n  Text { text, color = color, size = size }\nend\n",
    ),
    (
        "props_default_none",
        "component Opt({v = None})\n  Column { match v\n    Some(_) => Text { text = \"some\" }\n    None => Text { text = \"none\" }\n  end, }\nend\n",
    ),
    ("props_default_int", "component Sized({size = 12})\n  Text { text = \"{size}\" }\nend\n"),
    (
        "destructured_props",
        "component Pair({left, right = \"r\"})\n  Row { Text { text = left }, Text { text = right } }\nend\n",
    ),
    (
        "state_and_derived",
        "component Counter({start = 0})\n  state count = start\n  derived doubled = count * 2\n  Column {\n    Text { text = \"{count} x 2 = {doubled}\" },\n    Text { text = \"up\", on_click = fn() count = count + 1 end },\n  }\nend\n",
    ),
    (
        "control_flow_children",
        "component Tabs({names = [\"a\", \"b\"], on = 1})\n  Row { gap = 4px,\n    if on == 1 then\n      Text { text = \"first\" },\n    else\n      Text { text = \"other\" },\n    end,\n    for n in names key n do\n      Text { text = n },\n    end,\n    match on\n      1 => Text { text = \"one\" }\n      _ => Text { text = \"more\" }\n    end,\n  }\nend\n",
    ),
    (
        "calls_component",
        "component Hello({text})\n  Text { text }\nend\n\ncomponent Outer()\n  Column { Hello { text = \"a\" }, Hello { text = \"b\" } }\nend\n",
    ),
    (
        "functions_and_components",
        "fn double(x)\n  x * 2\nend\n\ncomponent Doubled({n = 1})\n  let d = double(n)\n  Text { text = \"{d}\" }\nend\n",
    ),
    (
        "body_locals_and_lambdas",
        "component Locals()\n  let k = fn(y) y + 1 end\n  let n = k(2)\n  var c = 0\n  Text { text = \"{n} {c}\" }\nend\n",
    ),
];

/// Every component case: `check` is clean after `annotate`, a second `annotate` writes nothing, and no component
/// header gets a return type (`): T` after the parameter list).
#[test]
fn component_cases_check_after_annotate() {
    let mut failures = Vec::new();
    for (name, source) in COMPONENT_CASES {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("annotate_components").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create case directory");
        fs::write(dir.join("case.kl"), source).expect("write case");
        let mut problems = Vec::new();
        if annotate_and_check(&dir, "case.kl", &mut problems) {
            let text = fs::read_to_string(dir.join("case.kl")).expect("the case file");
            for line in text.lines().filter(|l| l.starts_with("component ")) {
                if line.contains("): ") {
                    problems.push(format!("a component header got a return type: {line}"));
                }
            }
        }
        if !problems.is_empty() {
            failures.push(format!("case {name}:\n  {}", problems.join("\n  ")));
        }
    }
    assert!(failures.is_empty(), "{} component case(s) failed:\n\n{}", failures.len(), failures.join("\n\n"));
}
