//! Checks the code blocks of `docs/LANGUAGE.md`, so the reference cannot drift from the compiler.
//! The convention is written at the top of that file. Each checked block is written to its own file
//! under `CARGO_TARGET_TMPDIR` and run with the `kachel` binary; all failing blocks are reported. A `kachel run`
//! block runs on the interpreter and on the JIT, which must print the same (ADR 0048), except the blocks in `JIT_SKIPPED`.

use std::fs;
use std::path::Path;
use std::process::Command;

const LANGUAGE_MD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/LANGUAGE.md");

/// The `kachel run` blocks that the JIT does not run yet (ADR 0048): the first line of the block, and why it is skipped.
/// Every `kachel run` block runs on both backends; an entry must match exactly one run block, or the test fails. The list
/// must be empty when M3-19 and M3-20 are done.
const JIT_SKIPPED: &[(&str, &str)] = &[
    (
        "type Point = {x: float, y: float}",
        "polymorphic recursion of `wrap` (ADR 0044): a pending user decision, refused by the JIT until it is made",
    ),
    ("import \"std/json\"", "`json.decode` is M2 (M3-19/M3-20)"),
    ("import \"std/re\"", "the Regex type is M2 (M3-19/M3-20)"),
];

/// One fenced code block: its opening line (1-based), its info string and its body.
struct Block {
    line: usize,
    info: String,
    body: String,
}

impl Block {
    /// The first line of the body: the key of the block in `JIT_SKIPPED`.
    fn first_line(&self) -> &str {
        self.body.lines().next().unwrap_or("")
    }
}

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
        blocks.push(Block {
            line: index + 1,
            info: info.trim().to_string(),
            body,
        });
    }
    blocks
}

/// Runs `kachel ARGS FILE`, returning (exit code, stdout).
fn kachel(args: &[&str], file: &Path) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(args)
        .arg(file)
        .output()
        .expect("kachel runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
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

#[test]
fn language_md_code_blocks_hold() {
    let text = fs::read_to_string(LANGUAGE_MD).expect("docs/LANGUAGE.md exists");
    let blocks = blocks(&text);
    assert!(!blocks.is_empty(), "docs/LANGUAGE.md has no code blocks");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut failures = Vec::new();
    let run_firsts: Vec<&str> = blocks
        .iter()
        .filter(|b| b.info.split_whitespace().nth(1) == Some("run") && b.info.starts_with("kachel"))
        .map(Block::first_line)
        .collect();
    for (first, reason) in JIT_SKIPPED {
        if run_firsts.iter().filter(|f| *f == first).count() != 1 {
            failures.push(format!("JIT_SKIPPED entry `{first}` ({reason}) matches no single `kachel run` block"));
        }
    }
    let jit_skipped: Vec<&str> = JIT_SKIPPED.iter().map(|(first, _)| *first).collect();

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
                let mut expected: Vec<String> = mode["error=".len()..]
                    .split(',')
                    .map(str::to_string)
                    .collect();
                expected.sort();
                let (_, stdout) = kachel(&["check", "--json"], &file);
                let actual = codes_of(&stdout);
                if actual != expected {
                    failures.push(fail(format!("expected codes {expected:?}, got {actual:?}")));
                }
            }
            Some("run") => {
                let output_block = blocks.get(i + 1).filter(|b| b.info == "output");
                match output_block {
                    None => failures.push(fail(
                        "`kachel run` must be followed directly by an `output` block".into(),
                    )),
                    Some(expected) => {
                        let (code, stdout) = kachel(&["run"], &file);
                        if code != 0 {
                            failures.push(fail(format!("`kachel run` exits with {code}")));
                        } else if stdout != expected.body {
                            failures.push(fail(format!(
                                "output differs:\n--- expected\n{}--- actual\n{stdout}",
                                expected.body
                            )));
                        }
                        // The same block on the JIT (ADR 0048): same output, same exit code, unless the block is skipped.
                        if !jit_skipped.contains(&block.first_line()) {
                            let (code, stdout) = kachel(&["run", "--backend=jit"], &file);
                            if code != 0 {
                                failures.push(fail(format!("`kachel run --backend=jit` exits with {code}")));
                            } else if stdout != expected.body {
                                failures.push(fail(format!(
                                    "JIT output differs:\n--- expected\n{}--- actual\n{stdout}",
                                    expected.body
                                )));
                            }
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
