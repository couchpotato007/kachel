//! The benchmarks against their C references (ADR 0056, point 5). On demand only, in release:
//! `nix develop -c cargo test --release -p kachel-cli --test bench_compare -- --ignored --nocapture`.
//!
//! It builds each `bench/NAME/ref.c` with `cc -O2`, runs `kachel bench bench --backend both --json --runs 5` and each C
//! binary 5 times, checks that the checksums agree, and prints a table. The reference of fib is also built with `cc -O1`
//! (ADR 0057, 83-B findings): gcc keeps both recursive calls at `-O1`, as the Kachel program does, so its ratio is the
//! goal's measure for fib. It asserts nothing about the times: the container has 2 cores and its timings are noisy. Both
//! sides time the run inside the process: `run_ms` of Kachel, and the time each reference prints on stderr.
mod common;

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RUNS: usize = 5;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The benchmark directories of `bench/`, sorted by name: those with a `ref.c`.
fn benchmarks() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(repo_root().join("bench"))
        .expect("bench/ exists")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("ref.c").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Builds the C reference of `name` with `cc -O<level>`, in the cargo target directory (on disk).
fn build_reference(name: &str, level: u8) -> PathBuf {
    let binary = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ref-{name}-O{level}"));
    let source = repo_root().join("bench").join(name).join("ref.c");
    let status = Command::new("cc")
        .arg(format!("-O{level}"))
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .arg("-lm")
        .status()
        .expect("cc starts");
    assert!(status.success(), "cc -O{level} failed for {name}");
    binary
}

/// The stdout of the last of `RUNS` runs, and the time of each run in milliseconds. Each reference times its own run
/// and prints the time on stderr (as the Kachel run is timed inside the process), so the process start is not counted.
fn timed_c_runs(binary: &Path) -> (String, Vec<f64>) {
    let mut stdout = String::new();
    let mut times = Vec::new();
    for _ in 0..RUNS {
        let output = Command::new(binary).output().expect("the C binary starts");
        assert!(output.status.success(), "{} failed", binary.display());
        let stderr = String::from_utf8_lossy(&output.stderr);
        let ms: f64 = stderr
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("{} prints its time on stderr: {stderr:?}", binary.display()));
        times.push(ms);
        stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    }
    (stdout, times)
}

/// The minimum and the median of the times.
fn min_and_median(times: &[f64]) -> (f64, f64) {
    let mut sorted = times.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let median = if n % 2 == 1 { sorted[n / 2] } else { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 };
    (sorted[0], median)
}

/// The output of `kachel run --backend=jit` of the program of `name`: the checksum the C reference must print too.
fn kachel_checksum(name: &str) -> String {
    let program = repo_root().join("bench").join(name).join("main.kl");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .arg("run")
        .arg("--backend=jit")
        .arg(&program)
        .output()
        .expect("kachel starts");
    assert!(output.status.success(), "kachel run failed for {name}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
#[ignore]
fn kachel_benchmarks_against_their_c_references() {
    let names = benchmarks();
    assert!(!names.is_empty(), "bench/ has benchmarks with a ref.c");

    let bench = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .args(["bench", "bench", "--backend", "both", "--json", "--runs", "5"])
        .current_dir(repo_root())
        .output()
        .expect("kachel starts");
    assert!(bench.status.success(), "kachel bench failed: {}", String::from_utf8_lossy(&bench.stderr));
    let json: Value = serde_json::from_slice(&bench.stdout).expect("kachel bench prints JSON");
    let entries = json["benches"].as_array().expect("benches is an array");

    println!(
        "{:<8} {:<8} {:>11} {:>11} {:>11} {:>11} {:>8}",
        "program", "backend", "compile ms", "min ms", "median ms", "C med ms", "ratio"
    );
    for name in &names {
        // fib is also measured against `-O1`, the level at which its C code keeps both calls (ADR 0057, 83-B findings).
        let levels: &[u8] = if name.as_str() == "fib" { &[2, 1] } else { &[2] };
        let checksum = kachel_checksum(name);
        let mut c_medians = Vec::new();
        for &level in levels {
            let binary = build_reference(name, level);
            let (c_stdout, c_times) = timed_c_runs(&binary);
            let (_, c_median) = min_and_median(&c_times);
            assert_eq!(checksum, c_stdout, "the checksum of {name} differs from its C reference");
            c_medians.push((level, c_median));
        }

        for entry in entries.iter().filter(|entry| entry["name"] == name.as_str()) {
            let backend = entry["backend"].as_str().unwrap_or("?");
            let compile_ms = entry["compile_ms"].as_f64().unwrap_or(f64::NAN);
            let min = entry["run_ms"]["min"].as_f64().unwrap_or(f64::NAN);
            let median = entry["run_ms"]["median"].as_f64().unwrap_or(f64::NAN);
            // The ratio of each reference: the JIT's median over the C median of that level.
            for &(level, c_median) in &c_medians {
                println!(
                    "{name:<8} {backend:<8} {compile_ms:>11.3} {min:>11.3} {median:>11.3} {c_median:>11.3} {:>7.2}x (C -O{level})",
                    median / c_median
                );
            }
        }
        for &(level, c_median) in &c_medians {
            println!("{name:<8} {:<8} {:>11} {:>11} {:>11.3}", format!("C -O{level}"), "-", "-", c_median);
        }
    }
}
