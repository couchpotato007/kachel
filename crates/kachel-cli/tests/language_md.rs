//! Checks the code blocks of `docs/LANGUAGE.md`, so the reference cannot drift from the compiler.
//! The convention is written at the top of that file. Each checked block is written to its own file
//! under `CARGO_TARGET_TMPDIR` and run with the `kachel` binary; all failing blocks are reported. A `kachel run`
//! block runs on the default backend (the JIT, ADR 0059) and on the interpreter, which must print the same (ADR 0048).
//! A `kachel run fake=NAME` block also gets `--fake NAME=FILE`, where FILE is the nearest preceding `json fake=NAME` block.

mod common;

use std::fs;
use std::path::Path;

const LANGUAGE_MD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/LANGUAGE.md");

/// One fenced code block: its opening line (1-based), its info string and its body.
struct Block {
    line: usize,
    info: String,
    body: String,
}

impl Block {}

fn blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        let Some(info) = line.strip_prefix("```") else {
            continue;
        };
        let mut body = String::new();
        for (_, body_line) in lines.by_ref() {
            if body_line.trim_end() == "```" {
                break;
            }
            body.push_str(body_line);
            body.push('\n');
        }
        blocks.push(Block { line: index + 1, info: info.trim().to_string(), body });
    }
    blocks
}

/// Runs `kachel ARGS FILE`, returning (exit code, stdout).
fn kachel(args: &[&str], file: &Path) -> (i32, String) {
    let output = common::kachel().args(args).arg(file).output().expect("kachel runs");
    (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The codes of the diagnostics in `kachel check --json` output, sorted.
fn codes_of(json: &str) -> Vec<String> {
    let value: serde_json::Value = serde_json::from_str(json).expect("check --json prints JSON");
    let mut codes: Vec<String> = value["diagnostics"]
        .as_array()
        .expect("a diagnostics array")
        .iter()
        .map(|d| d["code"].as_str().expect("a code").to_string())
        .collect();
    codes.sort();
    codes
}

// Line budget (ADR 0059 amendment, M4-02): 1200 lines, raised from about 1000 for the M4 style docs.
const LANGUAGE_MD_LINE_BUDGET: usize = 1200;

#[test]
fn language_md_stays_within_its_line_budget() {
    let text = fs::read_to_string(LANGUAGE_MD).expect("docs/LANGUAGE.md exists");
    let lines = text.lines().count();
    assert!(
        lines <= LANGUAGE_MD_LINE_BUDGET,
        "docs/LANGUAGE.md has {lines} lines, the budget is {LANGUAGE_MD_LINE_BUDGET}"
    );
}

#[test]
fn language_md_code_blocks_hold() {
    let text = fs::read_to_string(LANGUAGE_MD).expect("docs/LANGUAGE.md exists");
    let blocks = blocks(&text);
    assert!(!blocks.is_empty(), "docs/LANGUAGE.md has no code blocks");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut failures = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let words: Vec<&str> = block.info.split_whitespace().collect();
        if words.first() != Some(&"kachel") {
            continue;
        }
        let file = dir.join(format!("language_md_line_{}.kl", block.line));
        fs::write(&file, &block.body).expect("write block file");
        let fail = |msg: String| format!("LANGUAGE.md:{}: {msg}", block.line);

        match words.get(1).copied() {
            Some("check") => {
                let (code, stdout) = kachel(&["check"], &file);
                if code != 0 || !stdout.is_empty() {
                    failures.push(fail(format!("`kachel check` should be clean, got:\n{stdout}")));
                }
            }
            Some(mode) if mode.starts_with("error=") => {
                let mut expected: Vec<String> = mode["error=".len()..].split(',').map(str::to_string).collect();
                expected.sort();
                let (_, stdout) = kachel(&["check", "--json"], &file);
                let actual = codes_of(&stdout);
                if actual != expected {
                    failures.push(fail(format!("expected codes {expected:?}, got {actual:?}")));
                }
            }
            Some("run") => {
                let output_block = blocks.get(i + 1).filter(|b| b.info == "output");
                // `fake=NAME` gives `--fake NAME=FILE`, where FILE is written from the nearest preceding `json fake=NAME`
                // block. The file lives next to the block files, so the example needs no file of its own.
                let mut run_args: Vec<String> = vec!["run".into()];
                for name in words.iter().filter_map(|w| w.strip_prefix("fake=")) {
                    let info = format!("json fake={name}");
                    match blocks[..i].iter().rev().find(|b| b.info == info) {
                        Some(json) => {
                            let path = dir.join(format!("language_md_fake_{name}_{}.json", block.line));
                            fs::write(&path, &json.body).expect("write fake file");
                            run_args.extend(["--fake".into(), format!("{name}={}", path.display())]);
                        }
                        None => {
                            failures.push(fail(format!("`fake={name}` needs a `json fake={name}` block before it")))
                        }
                    }
                }
                let run_args: Vec<&str> = run_args.iter().map(String::as_str).collect();
                let interp_args: Vec<&str> = run_args.iter().copied().chain(["--backend=interp"]).collect();
                match output_block {
                    None => failures.push(fail("`kachel run` must be followed directly by an `output` block".into())),
                    Some(expected) => {
                        // The default backend is the JIT (ADR 0059); the same block on the interpreter (ADR 0048) must
                        // print the same and exit the same way.
                        let (code, stdout) = kachel(&run_args, &file);
                        if code != 0 {
                            failures.push(fail(format!("`kachel run` exits with {code}")));
                        } else if stdout != expected.body {
                            failures.push(fail(format!(
                                "output differs:\n--- expected\n{}--- actual\n{stdout}",
                                expected.body
                            )));
                        }
                        let (code, stdout) = kachel(&interp_args, &file);
                        if code != 0 {
                            failures.push(fail(format!("`kachel run --backend=interp` exits with {code}")));
                        } else if stdout != expected.body {
                            failures.push(fail(format!(
                                "interpreter output differs:\n--- expected\n{}--- actual\n{stdout}",
                                expected.body
                            )));
                        }
                    }
                }
            }
            _ => failures.push(fail(
                "a `kachel` block needs a mode: `kachel check`, `kachel error=CODES` or `kachel run`".into(),
            )),
        }
    }

    assert!(
        failures.is_empty(),
        "{} failing code block(s) in docs/LANGUAGE.md:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
