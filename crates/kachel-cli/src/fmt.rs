//! `kachel fmt` (ADR 0088): formats a file, or every `.kl` file of a directory. The rules are in `kachel_syntax::format`.

use crate::cli::FmtArgs;
use crate::{file_not_found, print_report, query_error};
use kachel_diag::{span_of, to_json_line, Diagnostic, Report};
use kachel_syntax::format::format;
use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The exit code of `--check` when a file is not formatted. 1 is an error, as for every command.
const NOT_FORMATTED: u8 = 3;

/// The answer: the files that changed (with `--check`: that would change), and the errors of the files that were left.
#[derive(Serialize)]
struct FmtOut {
    files: Vec<String>,
    files_checked: usize,
    diagnostics: Vec<Diagnostic>,
}

pub fn command(args: FmtArgs) -> ExitCode {
    let path = PathBuf::from(&args.path);
    let mut out = FmtOut { files: Vec::new(), files_checked: 0, diagnostics: Vec::new() };
    let mut paths = Vec::new();
    if path.is_dir() {
        if let Err(e) = sources(&path, &mut paths) {
            let message = format!("cannot read a project directory: {e}");
            out.diagnostics.push(query_error("E0023", message, &args.path));
        }
    } else if path.is_file() {
        paths.push(path);
    } else {
        out.diagnostics.push(file_not_found(&args.path));
    }
    for path in &paths {
        out.files_checked += 1;
        match format_file(path, args.check) {
            Ok(true) => out.files.push(path.display().to_string()),
            Ok(false) => {}
            Err(diagnostics) => out.diagnostics.extend(diagnostics),
        }
    }
    let failed = !out.diagnostics.is_empty();
    let unformatted = args.check && !out.files.is_empty();
    if args.json {
        println!("{}", to_json_line(&out));
    } else {
        for file in &out.files {
            println!("{} {file}", if args.check { "not formatted:" } else { "formatted" });
        }
        if failed {
            print_report(&Report { diagnostics: out.diagnostics, files_checked: out.files_checked }, false);
        }
    }
    match (failed, unformatted) {
        (true, _) => ExitCode::from(1),
        (false, true) => ExitCode::from(NOT_FORMATTED),
        (false, false) => ExitCode::SUCCESS,
    }
}

/// The `.kl` files of `dir` and below, by name. Hidden directories are left out, as in every command.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut entries = std::fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if !entry.file_name().to_string_lossy().starts_with('.') {
                sources(&path, out)?;
            }
        } else if path.is_file() && path.extension().is_some_and(|e| e == "kl") {
            out.push(path);
        }
    }
    Ok(())
}

/// Formats one file, and writes it unless `check` is set. Whether it was not formatted, or why it is left as it is.
fn format_file(path: &Path, check: bool) -> Result<bool, Vec<Diagnostic>> {
    let file = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| unreadable(&file, &e.to_string()))?;
    let text = String::from_utf8(bytes).map_err(|_| unreadable(&file, "not valid UTF-8"))?;
    let formatted = format(&text).map_err(|errors| {
        let diagnostic = |e: kachel_syntax::SyntaxError| {
            let mut d = query_error(e.code, e.message, &file);
            d.span = span_of(&text, e.span);
            d
        };
        errors.into_iter().map(diagnostic).collect::<Vec<_>>()
    })?;
    if formatted == text {
        return Ok(false);
    }
    if !check {
        std::fs::write(path, formatted)
            .map_err(|e| vec![query_error("E0022", format!("cannot write an output file: {e}"), &file)])?;
    }
    Ok(true)
}

fn unreadable(file: &str, reason: &str) -> Vec<Diagnostic> {
    vec![query_error("E0005", format!("cannot read source file: {reason}"), file)]
}
