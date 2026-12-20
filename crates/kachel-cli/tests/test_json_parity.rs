//! `kachel test --json` prints the same on the JIT as on the interpreter, except for the durations (ADR 0048). The program
//! has a passing, a failing and a panicking test; the panicking one prints first and calls a function whose stack the
//! JSON carries. Both backends run in a directory of their own, so the file names are the same.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAM: &str = r#"fn double(n: int): int
  n * 2
end

fn check(n: int)
  assert(double(n) == 4)
end

test "passes"
  print("ok")
  assert(double(2) == 4)
end

test "fails"
  check(3)
end

test "panics"
  print("before")
  let xs = [1, 2]
  print(xs[5])
end
"#;

/// The JSON of `kachel test --json` on `backend` (`--backend=interp` or `--backend=jit`) in `dir`, with its exit code.
fn test_json(dir: &Path, backend: &str) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(["test", "--json", backend])
        .current_dir(dir)
        .output()
        .expect("kachel runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// Every `"duration_ms": <number>` becomes `"duration_ms": 0`: the durations differ between two runs.
fn without_durations(json: &str) -> String {
    const KEY: &str = "\"duration_ms\": ";
    let mut out = String::with_capacity(json.len());
    let mut rest = json;
    while let Some(at) = rest.find(KEY) {
        let (head, tail) = rest.split_at(at + KEY.len());
        out.push_str(head);
        out.push('0');
        rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out.push_str(rest);
    out
}

#[test]
fn json_on_the_jit_equals_the_interpreters_except_durations() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("test_json_parity");
    fs::create_dir_all(&dir).expect("a scratch directory");
    fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");

    let (interp_code, interp) = test_json(&dir, "--backend=interp");
    let (jit_code, jit) = test_json(&dir, "--backend=jit");

    assert_eq!(interp_code, 1, "the failing and the panicking test make the run fail:\n{interp}");
    assert_eq!(jit_code, interp_code, "the exit codes differ");
    assert!(interp.contains("\"status\": \"pass\"") && interp.contains("\"status\": \"fail\""), "{interp}");
    assert!(interp.contains("\"code\": \"E0504\"") && interp.contains("\"code\": \"E0503\""), "{interp}");
    assert_eq!(without_durations(&jit), without_durations(&interp), "the JSON of the JIT differs from the interpreter's");
}
