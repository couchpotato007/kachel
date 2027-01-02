//! The checker on programs with a syntax error (ADR 0087): examples with a token left out, and cut off after a token.
//! The check must end without a panic and report the error.
//! `KACHEL_BROKEN=1` with `--nocapture` prints what the checker reports besides the syntax errors, to look for reports
//! that only follow from one.

use kachel_sema::{analyze_overlay, Arg, Overlay, Policy};
use std::path::Path;

fn check(project: &Path, path: &Path, text: String, what: &str) {
    let (_, errors, _) = kachel_syntax::parse(&text);
    let mut overlay = Overlay::default();
    overlay.insert(path, text);
    let arg = Arg { display: project.display().to_string(), path: project.to_path_buf() };
    let analysis = analyze_overlay(&[arg], Policy::Machine, &overlay).unwrap();
    assert!(analysis.diagnostics.len() >= errors.len(), "{what}: a syntax error is not reported");
    if std::env::var_os("KACHEL_BROKEN").is_some() && !errors.is_empty() {
        for d in &analysis.diagnostics[errors.len()..] {
            println!("{what}: {}:{} {} {}", d.span.start.line, d.span.start.col, d.code, d.message);
        }
    }
}

#[test]
fn a_broken_program_is_checked() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").canonicalize().unwrap();
    let step: usize = std::env::var("KACHEL_BROKEN_STEP").map_or(97, |s| s.parse().unwrap());
    for (dir, file) in [("bar", "bar.kl"), ("bar", "calendar.kl"), ("paper", "paper.kl"), ("xp", "taskbar.kl")] {
        let project = root.join(dir);
        let path = project.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        for span in words(&text).into_iter().step_by(step) {
            let line = text[..span.start].matches('\n').count() + 1;
            let what = format!("{file}:{line} without {:?}", &text[span.clone()]);
            check(&project, &path, format!("{} {}", &text[..span.start], &text[span.end..]), &what);
            check(&project, &path, text[..span.end].to_string(), &format!("{file}:{line} cut off"));
        }
    }
}

/// The ranges of the words and of the other characters.
fn words(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut in_word = false;
    for (at, c) in text.char_indices() {
        let word = c.is_alphanumeric() || c == '_';
        match out.last_mut() {
            Some(last) if word && in_word => last.end = at + c.len_utf8(),
            _ if !c.is_whitespace() => out.push(at..at + c.len_utf8()),
            _ => {}
        }
        in_word = word;
    }
    out
}
