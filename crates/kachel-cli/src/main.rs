//! The `kachel` command line: `kachel check [--json] PATH...`, `kachel run [--json] PATH`,
//! `kachel annotate [--pub] [--dry-run] [--json] PATH` and `kachel explain CODE`.

use kachel_diag::registry;
use kachel_diag::{report_to_json, report_to_text, span_of, to_json_line, Diagnostic, Edit, Report, Severity, Span};
use kachel_ir::{lower, run, Panic};
use kachel_sema::{analyze, Analysis, Arg};
use serde::Serialize;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: kachel check [--json] PATH...\n       kachel run [--json] PATH\n       kachel test [--json] [--filter TEXT] [PATH]\n       kachel annotate [--pub] [--dry-run] [--json] PATH\n       kachel explain CODE\n";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("run") => run_command(&args[1..]),
        Some("test") => test_command(&args[1..]),
        Some("annotate") => annotate(&args[1..]),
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

/// Turns the command-line paths into analysis arguments. A missing path yields E0001 in `report` and
/// is not an argument.
fn arguments(paths: &[&str], report: &mut Report) -> Vec<Arg> {
    let mut args = Vec::new();
    for path in paths {
        if std::path::Path::new(path).exists() {
            args.push(Arg {
                display: path.to_string(),
                path: PathBuf::from(path),
            });
        } else {
            report.diagnostics.push(file_not_found(path));
        }
    }
    args
}

/// Analyses the paths. An I/O error ends the command with exit code 1.
fn analyse(paths: &[&str], report: &mut Report) -> Result<Analysis, ExitCode> {
    let args = arguments(paths, report);
    match analyze(&args) {
        Ok(analysis) => Ok(analysis),
        Err(e) => {
            eprintln!("kachel: {e}");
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
    let mut analysis = match analyse(&paths, &mut report) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    report.files_checked = analysis.files_checked;

    print_report(&report, json);
    if report.has_errors() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `kachel run PATH`: analyse, then execute `pub fn main()` of the package at PATH.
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
    let mut analysis = match analyse(&[path], &mut report) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    report.files_checked = analysis.files_checked;
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }

    // The program is lowered and run on a thread with a large stack (`on_big_stack`): the interpreter recurses
    // with the calls of the program, up to the depth limit of SPEC 7.
    let outcome = on_big_stack(move || {
        let program = lower(&analysis);
        let main = program.main?;
        let stdout = std::io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        let result = run(&program, main, &mut out);
        let _ = out.flush();
        Some(result)
    });
    match outcome {
        None => {
            report.diagnostics.push(missing_main(path));
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(panic)) => {
            print_panic(&panic, json);
            ExitCode::from(101)
        }
    }
}

/// Runs `f` on a thread with a 512 MiB stack and returns its result. A panic of the thread (a bug) is passed on.
fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .expect("the interpreter thread starts")
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// One run of a `test` block: the result, and the program output the test wrote.
struct TestRun {
    name: String,
    file: String,
    span: Span,
    duration_ms: u64,
    panic: Option<Panic>,
    output: String,
}

/// `kachel test [--json] [--filter TEXT] [PATH]` (SPEC 11.1): analyses like `check`; with errors it prints them and
/// exits 1. Otherwise it runs every test whose name contains TEXT, in package order, then file, then position, each
/// in a fresh run with its output captured. It exits 1 when a test panics.
fn test_command(args: &[String]) -> ExitCode {
    let mut json = false;
    let mut filter = String::new();
    let mut paths = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--filter" => match rest.next() {
                Some(text) => filter = text.clone(),
                None => return usage_error(),
            },
            flag if flag.starts_with("--") => return usage_error(),
            path => paths.push(path),
        }
    }
    let path = match paths.as_slice() {
        [] => ".",
        [path] => *path,
        _ => return usage_error(),
    };

    let mut report = Report {
        diagnostics: Vec::new(),
        files_checked: 0,
    };
    let mut analysis = match analyse(&[path], &mut report) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    report.files_checked = analysis.files_checked;
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }

    let runs = on_big_stack(move || run_tests(&analysis, &filter));
    print_test_runs(&runs, json)
}

/// Runs the tests of the program whose names contain `filter`. Lowering and running happen on the big stack.
fn run_tests(analysis: &Analysis, filter: &str) -> Vec<TestRun> {
    let program = lower(analysis);
    let mut runs = Vec::new();
    for test in program.tests.iter().filter(|t| t.name.contains(filter)) {
        let mut out = Vec::new();
        let start = Instant::now();
        let result = run(&program, test.function, &mut out);
        runs.push(TestRun {
            name: test.name.clone(),
            file: test.file.clone(),
            span: test.span.clone(),
            duration_ms: start.elapsed().as_millis() as u64,
            panic: result.err(),
            output: String::from_utf8_lossy(&out).into_owned(),
        });
    }
    runs
}

/// One test in the JSON of `kachel test` (SPEC 11.1), with the program output it wrote.
#[derive(Serialize)]
struct TestOut<'a> {
    name: &'a str,
    file: &'a str,
    span: &'a Span,
    status: &'static str,
    duration_ms: u64,
    panic: Option<&'a Panic>,
    output: &'a str,
}

#[derive(Serialize)]
struct TestsOut<'a> {
    tests: Vec<TestOut<'a>>,
    passed: usize,
    failed: usize,
}

/// Prints the results of `kachel test`, as JSON or as one line per test followed by the counts. Exit code 1 when a
/// test failed.
fn print_test_runs(runs: &[TestRun], json: bool) -> ExitCode {
    let failed = runs.iter().filter(|r| r.panic.is_some()).count();
    let passed = runs.len() - failed;
    if json {
        let tests = runs
            .iter()
            .map(|r| TestOut {
                name: &r.name,
                file: &r.file,
                span: &r.span,
                status: if r.panic.is_some() { "fail" } else { "pass" },
                duration_ms: r.duration_ms,
                panic: r.panic.as_ref(),
                output: &r.output,
            })
            .collect();
        println!("{}", to_json_line(&TestsOut { tests, passed, failed }));
    } else {
        for r in runs {
            match &r.panic {
                None => println!("PASS {}", r.name),
                Some(panic) => {
                    println!("FAIL {}", r.name);
                    println!("    panic[{}]: {}", panic.code, panic.message);
                    for frame in &panic.stack {
                        println!(
                            "      at {} ({}:{}:{})",
                            frame.function, frame.file, frame.span.start.line, frame.span.start.col
                        );
                    }
                }
            }
        }
        println!("{passed} passed, {failed} failed");
    }
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `kachel annotate --dry-run --json` (SPEC 11.1): the edits and the number of functions they annotate.
#[derive(Serialize)]
struct AnnotateOut {
    edits: Vec<Edit>,
    functions: usize,
}

/// One insertion of `kachel annotate`: where it goes, and the file it writes to.
struct Insertion {
    /// The package and file index of the file in the analysis.
    file: (usize, usize),
    offset: usize,
    text: String,
}

/// `kachel annotate [--pub] [--dry-run] [--json] PATH` (SPEC 11.1): inserts the inferred signature of every
/// function that lacks a parameter or return annotation. The package must have no errors; then nothing is
/// written if `--dry-run` is given.
fn annotate(args: &[String]) -> ExitCode {
    let mut pub_only = false;
    let mut dry_run = false;
    let mut json = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--pub" => pub_only = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            flag if flag.starts_with("--") => return usage_error(),
            path => paths.push(path),
        }
    }
    let [path] = paths.as_slice() else {
        return usage_error();
    };

    let mut report = Report {
        diagnostics: Vec::new(),
        files_checked: 0,
    };
    let mut analysis = match analyse(&[path], &mut report) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    report.files_checked = analysis.files_checked;
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }

    let mut insertions = Vec::new();
    let mut functions = 0;
    for (p, package) in analysis.packages.iter().enumerate().filter(|(_, p)| p.owned) {
        for annotation in &package.annotations {
            if pub_only && !annotation.public {
                continue;
            }
            functions += 1;
            for (offset, text) in &annotation.edits {
                insertions.push(Insertion {
                    file: (p, annotation.file),
                    offset: *offset,
                    text: text.clone(),
                });
            }
        }
    }
    // Edits are reported in file order, then position order; insertions at one offset keep their order.
    insertions.sort_by_key(|i| {
        let file = &analysis.packages[i.file.0].files[i.file.1].path;
        (file.clone(), i.offset)
    });
    let file_count = {
        let mut files: Vec<(usize, usize)> = insertions.iter().map(|i| i.file).collect();
        files.dedup();
        files.len()
    };

    if dry_run {
        let edits: Vec<Edit> = insertions
            .iter()
            .map(|i| {
                let file = &analysis.packages[i.file.0].files[i.file.1];
                Edit {
                    file: file.path.clone(),
                    span: span_of(&file.text, i.offset..i.offset),
                    text: i.text.clone(),
                }
            })
            .collect();
        if json {
            println!("{}", to_json_line(&AnnotateOut { edits, functions }));
        } else {
            for edit in &edits {
                println!(
                    "{}:{}:{}: insert {:?}",
                    edit.file, edit.span.start.line, edit.span.start.col, edit.text
                );
            }
            println!("would annotate {functions} functions in {file_count} files");
        }
        return ExitCode::SUCCESS;
    }

    // Write each file once, with its insertions applied from the start (offsets are of the analysed text).
    let mut files: Vec<(usize, usize)> = insertions.iter().map(|i| i.file).collect();
    files.dedup();
    for (p, f) in files {
        let file = &analysis.packages[p].files[f];
        let mut out = String::new();
        let mut last = 0;
        for insertion in insertions.iter().filter(|i| i.file == (p, f)) {
            out.push_str(&file.text[last..insertion.offset]);
            out.push_str(&insertion.text);
            last = insertion.offset;
        }
        out.push_str(&file.text[last..]);
        if let Err(e) = std::fs::write(&file.disk_path, out) {
            eprintln!("kachel: {}: {e}", file.path);
            return ExitCode::from(1);
        }
    }
    println!("annotated {functions} functions in {file_count} files");
    ExitCode::SUCCESS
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
