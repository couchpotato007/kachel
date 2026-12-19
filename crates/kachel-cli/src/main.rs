//! The `kachel` command line: `kachel check [--json] PATH...`, `kachel run [--json] PATH` and
//! `kachel explain CODE`.

use kachel_diag::registry;
use kachel_diag::{report_to_json, report_to_text, span_of, to_json_line, Diagnostic, Report, Severity};
use kachel_ir::{lower, run, Panic};
use kachel_sema::{analyze, Input};
use serde::Serialize;
use std::fs;
use std::io::{BufWriter, ErrorKind, Write};
use std::process::ExitCode;

const USAGE: &str = "usage: kachel check [--json] PATH...\n       kachel run [--json] PATH\n       kachel explain CODE\n";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("run") => run_command(&args[1..]),
        Some("explain") => explain(&args[1..]),
        _ => usage_error(),
    }
}

fn usage_error() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(2)
}

/// Splits `--json` from the paths. `None` if an unknown flag is given.
fn split_flags(args: &[String]) -> Option<(bool, Vec<&str>)> {
    let mut json = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with("--") => return None,
            path => paths.push(path),
        }
    }
    Some((json, paths))
}

/// Reads one file into `inputs`. A missing file yields E0001 in `report` and is not an input.
fn load(path: &str, report: &mut Report, inputs: &mut Vec<Input>) -> Result<(), ExitCode> {
    match fs::read_to_string(path) {
        Ok(text) => {
            inputs.push(Input {
                path: path.to_string(),
                text,
            });
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            report.diagnostics.push(file_not_found(path));
            Ok(())
        }
        Err(e) => {
            eprintln!("kachel: cannot read {path}: {e}");
            Err(ExitCode::from(1))
        }
    }
}

fn print_report(report: &Report, json: bool) {
    if json {
        println!("{}", report_to_json(report));
    } else {
        print!("{}", report_to_text(report));
    }
}

fn check(args: &[String]) -> ExitCode {
    let Some((json, paths)) = split_flags(args) else {
        return usage_error();
    };
    if paths.is_empty() {
        return usage_error();
    }

    let mut report = Report {
        diagnostics: Vec::new(),
        files_checked: 0,
    };
    let mut inputs = Vec::new();
    for path in paths {
        if let Err(code) = load(path, &mut report, &mut inputs) {
            return code;
        }
    }
    let analysis = analyze(&inputs);
    report.diagnostics.extend(analysis.diagnostics);
    report.files_checked = inputs.len();

    print_report(&report, json);
    if report.has_errors() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `kachel run PATH`: analyse, then execute `pub fn main()`.
fn run_command(args: &[String]) -> ExitCode {
    let Some((json, paths)) = split_flags(args) else {
        return usage_error();
    };
    let [path] = paths.as_slice() else {
        return usage_error();
    };
    let path = *path;

    let mut report = Report {
        diagnostics: Vec::new(),
        files_checked: 0,
    };
    let mut inputs = Vec::new();
    if let Err(code) = load(path, &mut report, &mut inputs) {
        return code;
    }
    let analysis = analyze(&inputs);
    report.diagnostics.extend(analysis.diagnostics);
    report.files_checked = inputs.len();
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }

    let program = lower(&analysis.files);
    let Some(main) = program.main else {
        report.diagnostics.push(missing_main(path));
        print_report(&report, json);
        return ExitCode::from(1);
    };

    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let result = run(&program, main, &mut out);
    let _ = out.flush();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(panic) => {
            print_panic(&panic, json);
            ExitCode::from(101)
        }
    }
}

#[derive(Serialize)]
struct PanicLine<'a> {
    panic: &'a Panic,
}

fn print_panic(panic: &Panic, json: bool) {
    if json {
        eprintln!("{}", to_json_line(&PanicLine { panic }));
    } else {
        eprintln!("panic[{}]: {}", panic.code, panic.message);
        for frame in &panic.stack {
            eprintln!(
                "  at {} ({}:{}:{})",
                frame.function, frame.file, frame.span.start.line, frame.span.start.col
            );
        }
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

fn missing_main(path: &str) -> Diagnostic {
    Diagnostic {
        code: "E0002".into(),
        severity: Severity::Error,
        message: "no `pub fn main()` in the program".into(),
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
