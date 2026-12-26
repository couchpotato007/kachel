//! The parser on broken text (ADR 0087): every example and golden program with a token left out, and cut off after a
//! token. The parser must end without a panic, and an error node must never come without a syntax error, because only the
//! errors keep a program with such a node from running.

use kachel_syntax::parse;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "kl") {
            out.push(path);
        }
    }
}

/// Rough tokens: words, runs of spaces, and single other characters.
fn pieces(text: &str) -> Vec<std::ops::Range<usize>> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut last = 2;
    for (at, c) in text.char_indices() {
        let k = kind(c);
        match out.last_mut() {
            Some(piece) if k == last && k != 2 => piece.end = at + c.len_utf8(),
            _ => out.push(at..at + c.len_utf8()),
        }
        last = k;
    }
    out.retain(|p| !text[p.clone()].trim().is_empty());
    out
}

/// The debug text of a tree without its string literals: a program may name something `Error`, as `dbus.Error`.
fn without_strings(tree: &str) -> String {
    let mut out = String::with_capacity(tree.len());
    let (mut inside, mut escaped) = (false, false);
    for c in tree.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if inside => escaped = true,
            '"' => inside = !inside,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

#[test]
fn a_name_is_not_an_error_node_but_an_error_node_is_found() {
    let named = format!("{:?}", parse("fn f(e: dbus.Error)\nend\n").0);
    assert!(named.contains("Error") && !without_strings(&named).contains("Error"), "{named}");
    let broken = format!("{:?}", parse("fn f(e: )\nend\n").0);
    assert!(without_strings(&broken).contains("Error"), "{broken}");
}

fn check(text: &str, what: &str) {
    let (file, errors, _) = parse(text);
    if errors.is_empty() {
        let tree = without_strings(&format!("{file:?}"));
        assert!(!tree.contains("Error"), "{what}: an error node without a syntax error in\n{text}");
        assert!(file.skipped.is_empty(), "{what}: skipped names without a syntax error in\n{text}");
    }
}

#[test]
fn a_broken_program_is_parsed_to_its_end() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut paths = Vec::new();
    for dir in ["examples", "tests/golden/check", "tests/golden/run"] {
        sources(&root.join(dir), &mut paths);
    }
    assert!(paths.len() > 100);
    let mut runs = 0;
    for path in &paths {
        // A golden case can hold invalid UTF-8.
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let pieces = pieces(&text);
        // A large file is sampled: the cost of one run grows with the file as well.
        let step = (pieces.len() / 150).max(1);
        for piece in pieces.iter().step_by(step) {
            let name = format!("{} without {:?} at {}", path.display(), &text[piece.clone()], piece.start);
            check(&format!("{}{}", &text[..piece.start], &text[piece.end..]), &name);
            check(&text[..piece.end], &format!("{} cut off at {}", path.display(), piece.end));
            runs += 2;
        }
    }
    assert!(runs > 10_000, "{runs}");
}
