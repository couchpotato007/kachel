//! `kachel bench --json` (ADR 0056): the shape of SPEC 11.3, checked on a program whose times vary. The golden cases of
//! `tests/golden/bench` check the exact text with the timings masked.
mod common;

use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// `kachel bench --json ARGS` run in the fixture directory of `tests/golden/bench/json_format`; its parsed stdout.
fn bench_json(args: &[&str]) -> Value {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/bench/json_format");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .env("XDG_STATE_HOME", common::fresh_state_home())
        .arg("bench")
        .arg("--json")
        .args(args)
        .current_dir(&dir)
        .output()
        .expect("kachel starts");
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("the output is one JSON document")
}

#[test]
fn both_backends_report_one_entry_each_with_the_spec_keys() {
    let value = bench_json(&["--runs", "3", "--backend", "both", "tiny.kl"]);
    let benches = value["benches"].as_array().expect("benches is an array");
    assert_eq!(benches.len(), 2, "one entry per backend");
    for (entry, backend) in benches.iter().zip(["jit", "interp"]) {
        assert_eq!(entry["name"], "tiny");
        assert_eq!(entry["backend"], backend);
        assert_eq!(entry["runs"], 3);
        assert!(entry["compile_ms"].as_f64().is_some_and(|ms| ms >= 0.0), "compile_ms is a number");
        let min = entry["run_ms"]["min"].as_f64().expect("run_ms.min is a number");
        let median = entry["run_ms"]["median"].as_f64().expect("run_ms.median is a number");
        assert!(0.0 <= min && min <= median, "min {min} is at most the median {median}");
    }
}

#[test]
fn compile_only_runs_nothing_and_reports_null_run_times() {
    let value = bench_json(&["--compile-only", "--backend", "jit", "tiny.kl"]);
    let entry = &value["benches"][0];
    assert_eq!(entry["runs"], 0);
    assert!(entry["run_ms"].is_null(), "run_ms is null");
    assert!(entry["compile_ms"].as_f64().is_some(), "compile_ms is a number");
}

/// ADR 0035 point 11: the sample bar compiles in under 150 ms. The default suite asserts it with a generous margin (a
/// debug build of `kachel` on a noisy machine); the release number is in `docs/STATUS.md`.
#[test]
fn the_sample_bar_compiles_well_within_its_budget() {
    let bar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .env("XDG_STATE_HOME", common::fresh_state_home())
        .args(["bench", "--json", "--compile-only", "--backend", "jit"])
        .arg(&bar)
        .output()
        .expect("kachel starts");
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let value: Value = serde_json::from_slice(&output.stdout).expect("the output is one JSON document");
    let ms = value["benches"][0]["compile_ms"].as_f64().expect("compile_ms is a number");
    println!("sample bar compile: {ms:.1} ms");
    assert!(ms < 1500.0, "the sample bar compiled in {ms} ms (budget 150 ms, asserted with a 10x margin)");
}
