//! Random well-typed programs compared on both backends (ADR 0055, M3-18 / #68). Each seed gives one program from
//! `random/gen.rs`; it must pass `kachel check --json`, and `kachel run --backend=both` must agree on it (ADR 0040).
//! The default suite runs `DEFAULT_SEEDS` seeds; `KACHEL_RANDOM_SEEDS=N` (and `KACHEL_RANDOM_FROM=S`) runs N seeds
//! in the ignored test `many_seeds`, meant for `--release`. `KACHEL_RANDOM_PRINT=SEED` prints one program.

mod common;

#[path = "random/gen.rs"]
mod gen;

use std::path::PathBuf;
use std::process::Output;

/// The seeds of the default suite.
const DEFAULT_SEEDS: u64 = 64;

/// What went wrong with one seed.
#[derive(Debug, PartialEq)]
enum Kind {
    /// The generator wrote a program that `kachel check` rejects: a generator bug.
    Check,
    /// The interpreter and the JIT differ (E0018).
    Mismatch,
    /// The JIT refuses a construct of the program (E0017).
    JitRefused,
    /// A heap object is alive at exit (exit 70, ADR 0054).
    Leak,
    /// A Rust panic inside `kachel`: an internal error.
    RustPanic,
    /// Any other exit code.
    UnexpectedExit,
}

/// The scratch directory of a seed: `main.kl` is the program.
fn seed_dir(seed: u64) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("random").join(seed.to_string())
}

/// Writes the program of `seed` to its scratch directory and returns the path of `main.kl`.
fn write_program(seed: u64, source: &str) -> PathBuf {
    let dir = seed_dir(seed);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program file");
    path
}

/// `kachel check --json` must report no diagnostic.
fn check(path: &std::path::Path) -> Result<(), String> {
    let out = common::kachel().args(["check", "--json"]).arg(path).output().expect("kachel runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let json: serde_json::Value = serde_json::from_str(&stdout).map_err(|e| format!("check output is not JSON: {e}: {stdout}"))?;
    let diagnostics = json["diagnostics"].as_array().map(Vec::len).unwrap_or(0);
    if diagnostics == 0 {
        Ok(())
    } else {
        Err(stdout.into_owned())
    }
}

/// Classifies the output of `kachel run --backend=both`; `None` when the run is fine (exit 0, or 101 for a panic that
/// both backends agree on).
fn judge(out: &Output) -> Option<Kind> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let text = format!("{stdout}{stderr}");
    if stderr.contains("panicked at") {
        return Some(Kind::RustPanic);
    }
    if stderr.contains("kachel: internal error") || out.status.code() == Some(70) {
        return Some(Kind::Leak);
    }
    match out.status.code() {
        Some(0) | Some(101) => None,
        _ if text.contains("E0018") => Some(Kind::Mismatch),
        _ if text.contains("E0017") => Some(Kind::JitRefused),
        _ => Some(Kind::UnexpectedExit),
    }
}

/// Runs one seed through the whole check; `Err` names the kind and the output.
fn run_seed(seed: u64) -> Result<(), (Kind, String)> {
    let program = gen::generate(seed);
    let path = write_program(seed, &program.source);
    if let Err(report) = check(&path) {
        return Err((Kind::Check, report));
    }
    let out = common::kachel()
        .args(["run", "--backend=both"])
        .arg(&path)
        .env("KACHEL_LEAK_CHECK", "1")
        .output()
        .expect("kachel runs");
    match judge(&out) {
        None => Ok(()),
        Some(kind) => Err((kind, format!("stdout:\n{}\nstderr:\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))),
    }
}

#[test]
fn default_seeds_check_and_agree() {
    let mut failures = Vec::new();
    for seed in 0..DEFAULT_SEEDS {
        if let Err((kind, report)) = run_seed(seed) {
            failures.push(format!("seed {seed}: {kind:?}\n{report}"));
        }
    }
    assert!(failures.is_empty(), "{} of {DEFAULT_SEEDS} seeds failed:\n{}", failures.len(), failures.join("\n"));
}

#[test]
#[ignore = "on demand: KACHEL_RANDOM_SEEDS=10000 cargo test --release -p kachel-cli --test random_programs -- --ignored"]
fn many_seeds() {
    if let Ok(seed) = std::env::var("KACHEL_RANDOM_PRINT") {
        let seed: u64 = seed.parse().expect("KACHEL_RANDOM_PRINT is a seed");
        print!("{}", gen::generate(seed).source);
        return;
    }
    let count: u64 = std::env::var("KACHEL_RANDOM_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(1000);
    let from: u64 = std::env::var("KACHEL_RANDOM_FROM").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut failures = Vec::new();
    for seed in from..from + count {
        if let Err((kind, report)) = run_seed(seed) {
            failures.push(format!("seed {seed}: {kind:?}\n{report}"));
        }
    }
    assert!(failures.is_empty(), "{} of {count} seeds failed:\n{}", failures.len(), failures.join("\n"));
}

/// The constructs the generator writes over the first 200 seeds (ADR 0055, point 2). Each construct has a test that
/// asserts it here, so a generator that stops writing one fails the suite.
fn covered() -> std::collections::BTreeSet<&'static str> {
    (0..200).flat_map(|seed| gen::generate(seed).constructs).collect()
}

#[test]
fn covers_records() {
    let covered = covered();
    for construct in ["record_literal", "record_field", "record_with"] {
        assert!(covered.contains(construct), "the generator never writes `{construct}` in 200 seeds");
    }
}

#[test]
fn covers_arrays_and_maps() {
    let covered = covered();
    for construct in [
        "array_literal",
        "array_append",
        "array_index",
        "array_len",
        "array_assign",
        "var",
        "map_new",
        "map_insert",
        "map_remove",
        "map_has",
        "map_get_or",
        "import",
    ] {
        assert!(covered.contains(construct), "the generator never writes `{construct}` in 200 seeds");
    }
}

#[test]
fn covers_functions_closures_and_option() {
    let covered = covered();
    for construct in [
        "fn_def",
        "fn_call",
        "lambda",
        "closure_call",
        "option_some",
        "option_none",
        "match_option",
        "try",
        "map_get",
    ] {
        assert!(covered.contains(construct), "the generator never writes `{construct}` in 200 seeds");
    }
}

#[test]
fn covers_recursion_and_loops() {
    let covered = covered();
    for construct in [
        "tail_recursion",
        "mutual_recursion",
        "while",
        "for_range",
        "for_array",
        "for_map",
        "if",
        "break",
        "continue",
    ] {
        assert!(covered.contains(construct), "the generator never writes `{construct}` in 200 seeds");
    }
}

#[test]
fn covers_enums_and_match() {
    let covered = covered();
    for construct in ["enum_def", "enum_payload", "enum_value", "match", "match_variant", "match_payload", "match_int", "match_guard"] {
        assert!(covered.contains(construct), "the generator never writes `{construct}` in 200 seeds");
    }
}
