//! The `kachel` command line: `kachel check [--json] PATH...` and `kachel explain CODE`.

use kachel_diag::registry;
use kachel_diag::{report_to_json, report_to_text, span_of, Diagnostic, Report, Severity};
use std::fs;
use std::io::ErrorKind;
use std::process::ExitCode;

const USAGE: &str = "usage: kachel check [--json] PATH...\n       kachel explain CODE\n";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("explain") => explain(&args[1..]),
        _ => usage_error(),
    }
}

fn usage_error() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(2)
}

/// Reads every path. A missing file yields E0001 and does not count as checked.
fn check(args: &[String]) -> ExitCode {
    let mut json = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with("--") => return usage_error(),
            path => paths.push(path),
        }
    }
    if paths.is_empty() {
        return usage_error();
    }

    let mut report = Report {
        diagnostics: Vec::new(),
        files_checked: 0,
    };
    for path in paths {
        match fs::read(path) {
            Ok(_) => report.files_checked += 1,
            Err(e) if e.kind() == ErrorKind::NotFound => report.diagnostics.push(file_not_found(path)),
            Err(e) => {
                eprintln!("kachel: cannot read {path}: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if json {
        println!("{}", report_to_json(&report));
    } else {
        print!("{}", report_to_text(&report));
    }
    if report.has_errors() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn file_not_found(path: &str) -> Diagnostic {
    Diagnostic {
        code: "E0001".into(),
        severity: Severity::Error,
        message: "file not found".into(),
        file: path.into(),
        span: span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

fn explain(args: &[String]) -> ExitCode {
    let [code] = args else {
        return usage_error();
    };
    match registry::lookup(code) {
        Some(info) => {
            print!("{}", info.explain);
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("unknown code: {code}");
            ExitCode::from(1)
        }
    }
}
