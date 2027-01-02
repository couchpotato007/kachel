//! Checks the reference of the embedded packages that `kachel doc` prints (ADR 0061). Every package has a package doc, and
//! every `pub` item has a doc comment. A doc comment may hold an example: a fenced block with the info string `kachel run`,
//! followed directly by a fenced block `output`. Each example is written to its own file under `CARGO_TARGET_TMPDIR` and
//! runs on the JIT and on the interpreter, both must exit 0 and print exactly the output. The texts are read through
//! `kachel doc PKG --json`, not from the sources.

mod common;

use common::{blocks, run_on_both_backends};
use serde_json::Value;
use std::fs;
use std::path::Path;

/// The JSON of a `kachel doc` command, which must succeed.
fn doc_json(args: &[&str]) -> Value {
    let output = common::kachel().arg("doc").arg("--json").args(args).output().expect("kachel runs");
    assert!(output.status.success(), "`kachel doc --json {args:?}` exits with {:?}", output.status.code());
    serde_json::from_slice(&output.stdout).expect("`kachel doc --json` prints JSON")
}

/// The import paths of the embedded packages, as `kachel doc` lists them.
fn packages() -> Vec<String> {
    let value = doc_json(&[]);
    value["packages"]
        .as_array()
        .expect("a packages array")
        .iter()
        .map(|p| p["name"].as_str().expect("a package name").to_string())
        .collect()
}

/// The texts of one package with where they come from: its package doc, then the doc of each of its items.
fn docs_of(package: &str) -> Vec<(String, String)> {
    let value = doc_json(&[package]);
    let mut docs = vec![(format!("{package} (package doc)"), value["doc"].as_str().unwrap_or("").to_string())];
    for item in value["items"].as_array().expect("an items array") {
        let name = item["name"].as_str().expect("an item name");
        docs.push((format!("{package}.{name}"), item["doc"].as_str().unwrap_or("").to_string()));
    }
    docs
}

#[test]
fn every_embedded_package_and_pub_item_has_a_doc_comment() {
    let mut missing = Vec::new();
    for package in packages() {
        let value = doc_json(&[&package]);
        if value["doc"].as_str().unwrap_or("").trim().is_empty() {
            missing.push(format!("{package} (package doc)"));
        }
        for item in value["items"].as_array().expect("an items array") {
            if item["doc"].as_str().unwrap_or("").trim().is_empty() {
                missing.push(format!("{package}.{}", item["name"].as_str().unwrap_or("?")));
            }
        }
    }
    assert!(missing.is_empty(), "no doc comment for:\n{}", missing.join("\n"));
}

#[test]
fn every_doc_example_runs_on_both_backends_with_its_output() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut examples = 0;
    let mut failures = Vec::new();
    for package in packages() {
        for (place, text) in docs_of(&package) {
            let found = blocks(&text);
            for (index, block) in found.iter().enumerate() {
                if block.info.split_whitespace().collect::<Vec<_>>() != ["kachel", "run"] {
                    continue;
                }
                examples += 1;
                let Some(expected) = found.get(index + 1).filter(|b| b.info == "output") else {
                    failures.push(format!("{place}: `kachel run` must be followed directly by an `output` block"));
                    continue;
                };
                let name: String = place.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                let file = dir.join(format!("doc_example_{name}_{index}.kl"));
                fs::write(&file, &block.body).expect("write the example file");
                for problem in run_on_both_backends(&["run"], &file, &expected.body) {
                    failures.push(format!("{place}:\n{problem}"));
                }
            }
        }
    }
    assert!(examples > 0, "no doc examples found in the embedded packages");
    assert!(failures.is_empty(), "{} failing doc example(s):\n\n{}", failures.len(), failures.join("\n\n"));
}
