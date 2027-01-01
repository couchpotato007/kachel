//! Checks the code blocks of `docs/LANGUAGE.md` and of the feature guides in `docs/guides/`, so the reference cannot drift
//! from the compiler. The convention is written at the top of LANGUAGE.md; the block harness is `common::check_blocks`.
//! Every guide is also embedded in `kachel doc` (ADR 0061), so the test compares the two lists of guides.

mod common;

use common::check_blocks;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

const LANGUAGE_MD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/LANGUAGE.md");
const GUIDES_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/guides");

// Line budget: 800 lines (ADR 0061 amendment); feature guides are in `kachel doc guide`.
const LANGUAGE_MD_LINE_BUDGET: usize = 800;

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
    assert!(text.contains("```"), "docs/LANGUAGE.md has no code blocks");
    let failures = check_blocks("LANGUAGE.md", &text, Path::new(env!("CARGO_TARGET_TMPDIR")));
    assert!(
        failures.is_empty(),
        "{} failing code block(s) in docs/LANGUAGE.md:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The guides of `docs/guides/`: the file name of each Markdown file, without its extension.
fn guide_files() -> BTreeSet<String> {
    fs::read_dir(GUIDES_DIR)
        .expect("docs/guides exists")
        .map(|entry| entry.expect("readable directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .map(|path| path.file_stem().expect("a file name").to_string_lossy().into_owned())
        .collect()
}

#[test]
fn guide_code_blocks_hold() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut failures = Vec::new();
    for name in guide_files() {
        let path = Path::new(GUIDES_DIR).join(format!("{name}.md"));
        let text = fs::read_to_string(&path).expect("a readable guide");
        failures.extend(check_blocks(&format!("docs/guides/{name}.md"), &text, dir));
    }
    assert!(
        failures.is_empty(),
        "{} failing code block(s) in docs/guides:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn every_guide_file_is_embedded() {
    let output = common::kachel().args(["doc", "guides", "--json"]).output().expect("kachel runs");
    assert!(output.status.success(), "`kachel doc guides --json` failed");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("`doc guides --json` prints JSON");
    let embedded: BTreeSet<String> = value["guides"]
        .as_array()
        .expect("a guides array")
        .iter()
        .map(|g| g["name"].as_str().expect("a name").to_string())
        .collect();
    // `language` is docs/LANGUAGE.md, the block harness checks it above, so it is not a file of docs/guides.
    let mut expected = guide_files();
    expected.insert("language".to_string());
    assert_eq!(expected, embedded, "docs/guides and `kachel doc guides` name different guides");
}

/// The stdout of `kachel doc ARGS` (text form), which must succeed.
fn doc_stdout(args: &[&str]) -> String {
    let output = common::kachel().arg("doc").args(args).output().expect("kachel runs");
    assert!(output.status.success(), "`kachel doc {}` failed", args.join(" "));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn the_language_reference_is_the_first_guide_and_its_comment_is_not_printed() {
    let text = doc_stdout(&["guides"]);
    let first = text.lines().next().expect("a first guide");
    assert!(first.starts_with("language") && first.contains("The compact reference for Kachel"), "first line: {first}");
    let shown = doc_stdout(&["guide", "language"]);
    assert!(shown.starts_with("# Kachel language reference"), "the guide starts with its title, not its comment");
    assert!(!shown.contains("Code blocks in this file"), "the HTML comment of LANGUAGE.md is printed");
    assert!(!shown.contains("<!--"), "the HTML comment of LANGUAGE.md is printed");
}

#[test]
fn kachel_doc_ends_with_a_line_that_names_the_guides() {
    let text = doc_stdout(&[]);
    let last = text.lines().last().expect("a last line");
    assert!(last.contains("kachel doc guide language") && last.contains("kachel doc guides"), "last line: {last}");
}
