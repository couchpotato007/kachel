//! The `kachel` command line: `kachel check [--json] PATH...`, `kachel run [--json] PATH`,
//! `kachel annotate [--pub] [--dry-run] [--json] PATH` and `kachel explain CODE`.

use clap::error::ErrorKind;
use cli::{
    AnnotateArgs, CheckArgs, Command, DocArgs, DumpArgs, ExplainArgs, QueryArgs, Question, RenderArgs, RunArgs,
    TestArgs,
};
use kachel_diag::registry;
use kachel_diag::{
    report_to_json, report_to_text, span_of, to_json_line, Diagnostic, Edit, Label, Pos, Report, Severity, Span,
};
use kachel_ir::{
    lower, lower_for_run, parse_fake_niri, run, Clock, Fake, FakeDbus, FakeFs, FakeNiri, FnId, Panic, Program, Runtime,
    ServiceFakes,
};
use kachel_sema::complete::Completion;
use kachel_sema::query::{self, Definition, FileRef, Query, Reference, Symbol, TypeAt};
use kachel_sema::rename::RenameEdit;
use kachel_sema::{analyze_again, analyze_std, Analysis, Arg, Cache, Overlay, Policy};
use kachel_ui::{Carry, Check, Headless, NoDisplay, Render, RenderSettings, Shell, SurfaceBackend, SurfaceView};
use kachel_wayland::{BackendError, WaylandBackend};
pub use lock_cmd::{lock_on_display, supervise, ChildMode};
use serde::Serialize;
use std::cell::RefCell;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

mod bench;
mod call;
mod cli;
mod dbus_cmd;
mod dbus_gen;
mod fmt;
mod guides;
mod inspect;
mod leak;
mod lock_cmd;
mod lsp;
mod mcp;

pub fn main() -> ExitCode {
    let code = dispatch();
    // With `KACHEL_LEAK_CHECK=1` the process must end with no heap object alive (ADR 0054, point 6). The programs' tables
    // and globals are released by then: each command drops its compiled program before it returns.
    if std::env::var("KACHEL_LEAK_CHECK").as_deref() == Ok("1") {
        if let Some(message) = leak::leak_message(kachel_rt::live_objects_total()) {
            eprintln!("{message}");
            return ExitCode::from(70);
        }
    }
    code
}

fn dispatch() -> ExitCode {
    let command = match cli::parse() {
        Ok(command) => command,
        Err(code) => return code,
    };
    match command {
        Command::Check(args) => check(args),
        Command::Run(args) => run_command(args),
        Command::Lock(args) => lock_cmd::lock_command(args),
        Command::Render(args) => render_command(args),
        Command::Test(args) => test_command(args),
        Command::Annotate(args) => annotate(args),
        Command::Fmt(args) => fmt::command(args),
        Command::Dump(args) => dump_command(args),
        Command::Bench(args) => bench::bench_command(args),
        Command::Explain(args) => explain(args),
        Command::Query(args) => query_command(args),
        Command::Doc(args) => doc_command(args),
        Command::Inspect(args) => inspect::inspect_command(args),
        Command::Call(args) => call::call_command(args),
        Command::Mcp(args) => mcp::mcp_command(args),
        Command::Lsp(_) => lsp::lsp_command(),
        Command::Dbus(args) => dbus_cmd::dbus_command(args),
        Command::Completions(args) => cli::completions(args.shell),
    }
}

/// Turns the command-line paths into analysis arguments. A missing path yields E0001 in `report` and
/// is not an argument.
fn arguments(paths: &[&str], report: &mut Report) -> Vec<Arg> {
    let mut args = Vec::new();
    for path in paths {
        if std::path::Path::new(path).exists() {
            args.push(Arg { display: path.to_string(), path: PathBuf::from(path) });
        } else {
            report.diagnostics.push(file_not_found(path));
        }
    }
    args
}

/// Which system fonts a run looks at (M7-14): a headless run, a fake clock or a snapshot has `KACHEL_FONT_DIRS` only.
fn font_policy(headless: bool, snapshot: bool, fakes: bool) -> Policy {
    // The icons of a headless run come from `KACHEL_ICON_DIRS` only (ADR 0106), as its fonts do.
    kachel_ir::set_icons_headless(headless || snapshot || fakes);
    if headless || snapshot || fakes {
        Policy::Headless
    } else {
        Policy::Machine
    }
}

/// Analyses the paths, without what only queries read. An I/O error ends the command with exit code 1.
fn analyse(paths: &[&str], report: &mut Report, fonts: Policy) -> Result<Analysis, ExitCode> {
    analyse_keeping(paths, report, fonts, &mut Cache::without_queries())
}

/// `analyse` that makes what `cache` says.
fn analyse_keeping(
    paths: &[&str],
    report: &mut Report,
    fonts: Policy,
    cache: &mut Cache,
) -> Result<Analysis, ExitCode> {
    let args = arguments(paths, report);
    match analyze_again(&args, fonts, &Overlay::default(), cache) {
        Ok(analysis) => Ok(analysis),
        Err(e) => {
            eprintln!("error[E0023]: cannot read a project directory: {e}");
            Err(ExitCode::from(1))
        }
    }
}

/// The analysis of the program at `path` as `kachel run` and `kachel lock DIR` take it: the checker's diagnostics, the
/// shader step and the count of files (ADR 0083). Its errors are in `report`; an I/O error ends the command.
pub(crate) fn analyse_program(path: &str, report: &mut Report, fonts: Policy) -> Result<Analysed, ExitCode> {
    let mut analysis = analyse(&[path], report, fonts)?;
    let lowered = finish_report(&mut analysis, report);
    Ok(Analysed { analysis, lowered })
}

/// An analysis to be run, and its program if the shader step has lowered it already (#337).
pub(crate) struct Analysed {
    pub(crate) analysis: Analysis,
    pub(crate) lowered: Option<Program>,
}

impl Analysed {
    /// The program, as a run needs it.
    pub(crate) fn program(&mut self) -> Program {
        self.lowered.take().unwrap_or_else(|| lower_for_run(&self.analysis))
    }
}

/// The diagnostics of an analysis as every command reports them: the checker's, then the refusals of its shaders. The
/// language server (#203) gives the same report as `kachel check`. The result is that of `shader_step`.
pub(crate) fn finish_report(analysis: &mut Analysis, report: &mut Report) -> Option<Program> {
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    let lowered = shader_step(analysis, report);
    report.files_checked = analysis.files_checked;
    lowered
}

/// The shared step of every command (ADR 0083, M8-07): the shader functions of the analysed program become WGSL shaders,
/// or their refusals are reported as errors. The result is the program of a run, if it was lowered for that.
fn shader_step(analysis: &mut Analysis, report: &mut Report) -> Option<Program> {
    // A program with errors is not lowered: its names may not resolve (ADR 0083). Its errors are reported.
    if report.has_errors() {
        return None;
    }
    let (refusals, lowered) = kachel_ir::attach_and_lower(analysis);
    report.diagnostics.extend(refusals.iter().map(refusal_diagnostic));
    lowered
}

/// The diagnostic of a refusal of a shader function (one function for every command): the code, the message
/// and the place, and a label at the `Shader` call that runs the function on the GPU.
pub(crate) fn refusal_diagnostic(r: &kachel_ir::Refusal) -> Diagnostic {
    let labels = r
        .site
        .iter()
        .map(|site| Label {
            file: Some(site.file.clone()),
            span: site.span.clone(),
            message: format!("this `Shader` runs `{}` on the GPU", site.function),
        })
        .collect();
    Diagnostic {
        code: r.code.into(),
        severity: Severity::Error,
        message: r.message.clone(),
        file: r.file.clone(),
        span: r.span.clone(),
        labels,
        notes: vec![],
        fixes: vec![],
    }
}

fn print_report(report: &Report, json: bool) {
    if json {
        println!("{}", report_to_json(report));
    } else {
        print!("{}", report_to_text(report));
    }
}

fn check(args: CheckArgs) -> ExitCode {
    let json = args.json;
    let paths: Vec<&str> = args.paths.iter().map(String::as_str).collect();

    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    let mut analysis = match analyse(&paths, &mut report, Policy::Machine) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    finish_report(&mut analysis, &mut report);

    print_report(&report, json);
    if report.has_errors() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `kachel run [--json] [--headless [--snapshot DIR]] [--fake SERVICE=FILE]... PATH`: analyse, then execute `pub fn main()` of
/// the package at PATH on the event loop (SPEC 7, ADR 0025). The run ends when nothing is pending. A panic of `main` ends it
/// with exit code 101; a panic in a callback is reported and the run goes on (exit code 101 at the end). `--headless` runs the
/// surfaces of the shell offscreen (ADR 0030); `--snapshot DIR` writes them when the run ends.
fn run_command(args: RunArgs) -> ExitCode {
    let RunArgs {
        json,
        backend,
        headless,
        snapshot,
        inspect_socket,
        no_reload,
        fake: fake_args,
        fake_log,
        real,
        path,
        ..
    } = args;
    let reload = !no_reload;
    let path = path.as_str();
    // A run on a display shows its bars there. The Vulkan loader loads every installed driver when the instance is made,
    // and that costs idle RSS (ADR 0066: lavapipe with LLVM was 22 MB, `VK_LOADER_DRIVERS_SELECT='*intel*'` gave 34.1 MB
    // VmRSS instead of 61.8 MB), so the drivers of the machine's GPU are selected here, before any thread starts: the
    // environment is process-wide.
    if !headless && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty()) {
        kachel_render::choose_vulkan_drivers();
    }
    let (backend, fallback) = default_backend(backend);
    // `both` runs each backend's session with no inspector and no fake log of its own: both would write the same socket
    // or file (ADR 0040, M3-20 70-C).
    if backend == Backend::Both && (inspect_socket.is_some() || fake_log.is_some()) {
        return cli::usage(
            "run",
            ErrorKind::ArgumentConflict,
            "`--backend=both` runs each backend with no inspector and no fake log: `--inspect-socket` and \
             `--fake-log` cannot be given with it",
        );
    }

    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    let analysed =
        match analyse_program(path, &mut report, font_policy(headless, snapshot.is_some(), !fake_args.is_empty())) {
            Ok(analysed) => analysed,
            Err(code) => return code,
        };
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }
    if snapshot.is_some() && !headless {
        report.diagnostics.push(driver_error("E0010", "`--snapshot` needs `--headless`".into(), path));
        print_report(&report, json);
        return ExitCode::from(1);
    }
    let inspect = match inspect_socket_of(inspect_socket.as_deref(), path) {
        Ok(inspect) => inspect,
        Err(diagnostic) => {
            report.diagnostics.push(*diagnostic);
            print_report(&report, json);
            return ExitCode::from(1);
        }
    };
    // The snapshot directory is kept for `both`, which writes its files only when the two backends agree.
    let snapshot_dir = snapshot.clone();
    let run = ShellRun {
        fallback,
        fake_args,
        fake_log,
        real,
        headless,
        snapshot: match (headless, snapshot) {
            (true, Some(dir)) => Snapshot::Dir(dir),
            _ => Snapshot::None,
        },
        inspect,
        json,
        project: path.to_string(),
        reload,
        lock: false,
        lock_make: None,
        lock_program: false,
        fallback_reason: RefCell::new(None),
        pulse: None,
        checked: RefCell::new(None),
    };
    execute_run(analysed, report, run, backend, snapshot_dir)
}

/// Runs an analysed program with its options: its fakes, its backend, and the exit code of its end. The end of `kachel run` and
/// of `kachel lock` (ADR 0117): the program is lowered and run, and the report of its panics is printed.
fn execute_run(
    mut analysed: Analysed,
    mut report: Report,
    run: ShellRun,
    backend: Backend,
    snapshot_dir: Option<String>,
) -> ExitCode {
    let headless = run.headless;
    let json = run.json;
    let path_owned = run.project.clone();
    let path = path_owned.as_str();
    if let Err(diagnostic) = fakes_of(&run) {
        report.diagnostics.push(*diagnostic);
        print_report(&report, json);
        return ExitCode::from(1);
    }

    // The program is lowered and run on a thread with a large stack (`on_big_stack`): the interpreter recurses
    // with the calls of the program, up to the depth limit of SPEC 7.
    // A run with a display shows its bars there (ADR 0032); `--headless` renders them offscreen. Without a display a bar is
    // refused with E0016 when the program asks for one.
    let display = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty());
    // A program without a shell runs `main` alone under `both` (ADR 0040): the flags of a shell run mean nothing for it.
    let shell_flags = headless || !matches!(run.snapshot, Snapshot::None) || !run.fake_args.is_empty();
    let outcome = on_stack(render_stack(backend), move || {
        let program = analysed.program();
        run.checked.replace(Some(analysed.analysis));
        let main = program.main?;
        if backend == Backend::Both {
            if program.is_shell() {
                return Some(run_shell_both(&run.project, &run.fake_args, &run.real, run.json));
            }
            if shell_flags {
                let message = "`--backend=both` runs a program without a shell alone: `--headless`, `--snapshot` and `--fake` need a shell".to_string();
                return Some(RunEnd::Driver(Box::new(driver_error("E0010", message, &run.project))));
            }
            return Some(run_main_both(&program, main, &run.project, run.json));
        }
        let stdout = std::io::stdout();
        // A shell runs until it is stopped, often by a signal: its output is written line by line, or `print` would be seen
        // late or never (#230). Any other program may print a lot: its output is buffered, and written when the program
        // waits for an event and at its end.
        let mut out: Box<dyn Write> =
            if !program.is_shell() { Box::new(BufWriter::new(stdout.lock())) } else { Box::new(stdout.lock()) };
        let end = if headless {
            run_shell(Arc::new(program), &mut out, &run, Render::here(Headless::default(), &render_settings()), backend)
        } else if display {
            match Render::thread(render_settings(), WaylandBackend::connect) {
                Ok(render) => run_shell(Arc::new(program), &mut out, &run, render, backend),
                Err(BackendError::Display(message)) => RunEnd::Display(message),
                Err(BackendError::Library(message)) => RunEnd::Library(message),
            }
        } else {
            run_shell(Arc::new(program), &mut out, &run, Render::here(NoDisplay, &render_settings()), backend)
        };
        let _ = out.flush();
        Some(end)
    });
    end_run(outcome, report, json, path, snapshot_dir)
}

/// Reports how a run of the program `path` ended, and returns its exit code. None is a program without a `main`.
fn end_run(
    outcome: Option<RunEnd>,
    mut report: Report,
    json: bool,
    path: &str,
    snapshot_dir: Option<String>,
) -> ExitCode {
    let (earlier, outcome) = match outcome {
        Some(RunEnd::Earlier(panics, end)) => (panics, Some(*end)),
        other => (Panics::default(), other),
    };
    for panic in &earlier.kept {
        print_panic(panic, json);
    }
    let code = match outcome {
        None => {
            report.diagnostics.push(missing_main(path));
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(RunEnd::Earlier(..)) => unreachable!("the earlier panics were taken out"),
        Some(RunEnd::Done(callback_panics, refused)) => {
            for panic in &callback_panics.kept {
                print_panic(panic, json);
            }
            if callback_panics.any() {
                ExitCode::from(101)
            } else if refused > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Some(RunEnd::Panic(panic)) => {
            print_panic(&panic, json);
            ExitCode::from(101)
        }
        Some(RunEnd::Snapshot(message)) => {
            report.diagnostics.push(driver_error("E0010", message, path));
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(RunEnd::Display(message)) => {
            report.diagnostics.push(driver_error("E0016", message, path));
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(RunEnd::Lock(message)) => {
            report.diagnostics.push(driver_error("E0520", message, path));
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(RunEnd::Library(message)) => {
            report.diagnostics.push(driver_error("E0030", message, path));
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(RunEnd::Driver(diagnostic)) => {
            report.diagnostics.push(*diagnostic);
            print_report(&report, json);
            ExitCode::from(1)
        }
        Some(RunEnd::Compared(Compared::Same(captured, files))) => {
            write_captured(&captured);
            match snapshot_dir.as_deref().map_or(Ok(()), |dir| write_files(&files, dir)) {
                Ok(()) => ExitCode::from(captured.exit),
                Err(message) => {
                    report.diagnostics.push(driver_error("E0010", message, path));
                    print_report(&report, json);
                    ExitCode::from(1)
                }
            }
        }
        Some(RunEnd::Compared(Compared::Differ(mismatch))) => {
            print_mismatch(&mismatch, report.files_checked, json);
            ExitCode::from(1)
        }
    };
    if earlier.any() {
        ExitCode::from(101)
    } else {
        code
    }
}

/// The execution backend (ADR 0035): the interpreter (the oracle, not documented for users), the JIT, or both, compared
/// (ADR 0040).
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Backend {
    Interp,
    Jit,
    Both,
}

/// The backend of a command and whether it may fall back to the interpreter: with no `--backend` flag the JIT runs, and a
/// construct it refuses runs on the interpreter with the warning W0011 (ADR 0059, point 2). A flag keeps E0017.
fn default_backend(flag: Option<Backend>) -> (Backend, bool) {
    match flag {
        Some(backend) => (backend, false),
        None => (Backend::Jit, true),
    }
}

/// The warning W0011 of a run that falls back to the interpreter (ADR 0059, point 2): the construct the JIT refused, at its
/// location. It goes to stderr, as text or as a JSON line with `--json`, so that the stdout of the program stays as it is.
fn fallback_warning(error: kachel_jit::JitError, json: bool) {
    eprint_report(&fallback_report(error), json);
}

/// The report of a run that falls back: W0011 for the construct the JIT refused, or E0026 when the JIT panicked instead.
fn fallback_report(error: kachel_jit::JitError) -> Report {
    let diagnostic = match error {
        kachel_jit::JitError::Unsupported { what, file, span } => Diagnostic {
            code: "W0011".into(),
            severity: Severity::Warning,
            message: format!("the JIT does not compile {what} yet; this run uses the interpreter"),
            file,
            span,
            labels: vec![],
            notes: vec![],
            fixes: vec![],
        },
        kachel_jit::JitError::Panic(panic) => unexpected_jit_panic(panic),
        kachel_jit::JitError::Cancelled => unexpected_jit_cancel(),
    };
    Report { diagnostics: vec![diagnostic], files_checked: 0 }
}

/// The E0026 diagnostic for a JIT panic where only a refusal was expected (ADR 0059): a bug in kachel. The location is
/// the panic's.
/// The diagnostic for a cancelled JIT compile. Only a running shell cancels a compile (ADR 0110), so this is an internal error.
fn unexpected_jit_cancel() -> Diagnostic {
    Diagnostic {
        code: "E0026".into(),
        severity: Severity::Error,
        message: "internal error: the JIT compile was cancelled where no compile is cancelled".into(),
        file: String::new(),
        span: kachel_diag::span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

fn unexpected_jit_panic(panic: Panic) -> Diagnostic {
    Diagnostic {
        code: "E0026".into(),
        severity: Severity::Error,
        message: format!(
            "internal error: the JIT returned a panic where only a refusal was expected: {}",
            panic.message
        ),
        file: panic.file,
        span: panic.span,
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

/// The diagnostic E0017 for a construct the JIT does not compile yet (the location is the construct).
fn jit_unsupported(error: kachel_jit::JitError) -> Diagnostic {
    match error {
        kachel_jit::JitError::Unsupported { what, file, span } => Diagnostic {
            code: "E0017".into(),
            severity: Severity::Error,
            message: format!("{what} is not yet supported by the JIT; `--backend=interp` runs the program"),
            file,
            span,
            labels: vec![],
            notes: vec![],
            fixes: vec![],
        },
        kachel_jit::JitError::Panic(panic) => unexpected_jit_panic(panic),
        kachel_jit::JitError::Cancelled => unexpected_jit_cancel(),
    }
}

/// The outcome of `--backend=both` (ADR 0040): the interpreter's run and its snapshot files when the two backends agree,
/// or the mismatch.
enum Compared {
    Same(Captured, Vec<SnapshotFile>),
    Differ(Box<Mismatch>),
}

/// What one backend did with a run (ADR 0040): its stdout, the text it wrote to stderr (a panic), and its exit code.
#[derive(Clone, PartialEq, Eq, Serialize)]
struct Captured {
    stdout: String,
    stderr: String,
    #[serde(serialize_with = "exit_as_text")]
    exit: u8,
}

/// The exit code as text in the JSON of a mismatch, as the first difference names it.
fn exit_as_text<S: serde::Serializer>(code: &u8, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&code.to_string())
}

/// The first place where two runs differ (ADR 0040): the stream (`stdout`, `stderr`, `exit`, or `test`), its 1-based
/// line, and the line on each side (`None` where a side has no such line).
#[derive(Clone, PartialEq, Eq, Serialize)]
struct Difference {
    stream: &'static str,
    line: usize,
    interp: Option<String>,
    jit: Option<String>,
}

/// A mismatch of `--backend=both` (ADR 0040): the E0018 diagnostic, the first difference, and what each backend did.
struct Mismatch {
    diagnostic: Diagnostic,
    difference: Difference,
    interp: Captured,
    jit: Captured,
}

impl Mismatch {
    fn new(
        message: String,
        file: &str,
        span: Span,
        difference: Difference,
        interp: Captured,
        jit: Captured,
    ) -> Mismatch {
        let shown = |line: &Option<String>| line.clone().unwrap_or_else(|| "<no line>".to_string());
        let diagnostic = Diagnostic {
            code: "E0018".into(),
            severity: Severity::Error,
            message,
            file: file.into(),
            span,
            labels: vec![],
            notes: vec![format!("interp: {}", shown(&difference.interp)), format!("jit: {}", shown(&difference.jit))],
            fixes: vec![],
        };
        Mismatch { diagnostic, difference, interp, jit }
    }
}

/// The JSON of a mismatch (ADR 0040): the diagnostic object of E0018, with both sides and the first difference.
#[derive(Serialize)]
struct MismatchOut<'a> {
    diagnostics: Vec<MismatchDiagnostic<'a>>,
    files_checked: usize,
}

#[derive(Serialize)]
struct MismatchDiagnostic<'a> {
    #[serde(flatten)]
    diagnostic: &'a Diagnostic,
    interp: &'a Captured,
    jit: &'a Captured,
    first_difference: &'a Difference,
}

/// Prints a mismatch: the E0018 diagnostic on stderr for people, or as one JSON line on stdout.
fn print_mismatch(mismatch: &Mismatch, files_checked: usize, json: bool) {
    if json {
        let out = MismatchOut {
            diagnostics: vec![MismatchDiagnostic {
                diagnostic: &mismatch.diagnostic,
                interp: &mismatch.interp,
                jit: &mismatch.jit,
                first_difference: &mismatch.difference,
            }],
            files_checked,
        };
        println!("{}", to_json_line(&out));
    } else {
        let report = Report { diagnostics: vec![mismatch.diagnostic.clone()], files_checked };
        kachel_ir::logged_eprint!("{}", report_to_text(&report));
    }
}

/// The first difference between two runs (ADR 0040): stdout, then stderr, then the exit code. `None` if they agree.
fn first_difference(interp: &Captured, jit: &Captured) -> Option<Difference> {
    if interp == jit {
        return None;
    }
    text_difference("stdout", &interp.stdout, &jit.stdout)
        .or_else(|| text_difference("stderr", &interp.stderr, &jit.stderr))
        .or_else(|| exit_difference(interp.exit, jit.exit))
}

/// The first line where two texts differ, named `stream` (`None` if they are the same).
fn text_difference(stream: &'static str, interp: &str, jit: &str) -> Option<Difference> {
    if interp == jit {
        return None;
    }
    let interp_lines: Vec<&str> = interp.split('\n').collect();
    let jit_lines: Vec<&str> = jit.split('\n').collect();
    // The texts differ and `split` joins back to the text, so some line differs.
    let index =
        (0..interp_lines.len().max(jit_lines.len())).find(|&i| interp_lines.get(i) != jit_lines.get(i)).unwrap_or(0);
    Some(Difference {
        stream,
        line: index + 1,
        interp: interp_lines.get(index).map(|line| line.to_string()),
        jit: jit_lines.get(index).map(|line| line.to_string()),
    })
}

/// The difference of two exit codes (`None` if they are the same), named `exit` and on line 1.
fn exit_difference(interp: u8, jit: u8) -> Option<Difference> {
    (interp != jit).then(|| Difference {
        stream: "exit",
        line: 1,
        interp: Some(interp.to_string()),
        jit: Some(jit.to_string()),
    })
}

/// Runs `main` on both backends, each with its output captured, and compares them (ADR 0040). The program is compiled
/// first: a construct the JIT refuses is E0017, as with `--backend=jit`, and nothing runs.
fn run_main_both(program: &Program, main: FnId, file: &str, json: bool) -> RunEnd {
    let mono = kachel_ir::monomorphize(program, &[main]);
    let compiled = match kachel_jit::Compiled::compile(&mono) {
        Ok(compiled) => compiled,
        Err(unsupported) => return RunEnd::Driver(Box::new(jit_unsupported(unsupported))),
    };
    let interp = capture(json, |out| run(program, main, out));
    let jit = capture(json, |out| compiled.run(main, out));
    RunEnd::Compared(match first_difference(&interp, &jit) {
        None => Compared::Same(interp, Vec::new()),
        Some(difference) => Compared::Differ(Box::new(mismatch_of(file, difference, interp, jit))),
    })
}

/// The E0018 mismatch of two backends that differ at `difference` (ADR 0040).
fn mismatch_of(file: &str, difference: Difference, interp: Captured, jit: Captured) -> Mismatch {
    let message = format!("the interpreter and the JIT differ on {} at line {}", difference.stream, difference.line);
    Mismatch::new(message, file, span_of("", 0..0), difference, interp, jit)
}

/// The first snapshot file where two headless runs differ (ADR 0040): the position of the file in the snapshot is the line,
/// and the sides name the files. `None` if the snapshots agree.
fn snapshot_difference(interp: &[SnapshotFile], jit: &[SnapshotFile]) -> Option<Difference> {
    if interp == jit {
        return None;
    }
    let index = (0..interp.len().max(jit.len())).find(|&i| interp.get(i) != jit.get(i)).unwrap_or(0);
    Some(Difference {
        stream: "snapshot",
        line: index + 1,
        interp: interp.get(index).map(|file| file.name.clone()),
        jit: jit.get(index).map(|file| file.name.clone()),
    })
}

/// One backend's run of a shell program under `both`: what it captured, and its snapshot files.
struct Side {
    captured: Captured,
    files: Vec<SnapshotFile>,
}

/// Runs a shell program on both backends (ADR 0040, M3-20 70-C). Each backend runs on its own thread with its stack, in its
/// own session and event loop: headless, with no inspector and no reload. The JIT goes first, so a construct it refuses
/// (E0017) is reported before the interpreter runs anything. The runs are compared: stdout, stderr, exit code, then the
/// snapshot files, which the caller writes only when the backends agree.
fn run_shell_both(path: &str, fake_args: &[String], real: &[String], json: bool) -> RunEnd {
    let jit = match shell_side(path, fake_args, real, json, Backend::Jit) {
        Ok(side) => side,
        Err(end) => return end,
    };
    let interp = match shell_side(path, fake_args, real, json, Backend::Interp) {
        Ok(side) => side,
        Err(end) => return end,
    };
    match first_difference(&interp.captured, &jit.captured).or_else(|| snapshot_difference(&interp.files, &jit.files)) {
        None => RunEnd::Compared(Compared::Same(interp.captured, interp.files)),
        Some(difference) => {
            RunEnd::Compared(Compared::Differ(Box::new(mismatch_of(path, difference, interp.captured, jit.captured))))
        }
    }
}

/// One backend's run of a shell program for `run_shell_both`. A run that does not end with a result of the program (a driver
/// error such as E0017) is `Err` with that outcome, which is reported as it is.
fn shell_side(path: &str, fake_args: &[String], real: &[String], json: bool, backend: Backend) -> Result<Side, RunEnd> {
    let run = ShellRun {
        fallback: false,
        fake_args: fake_args.to_vec(),
        fake_log: None,
        real: real.to_vec(),
        headless: true,
        snapshot: Snapshot::Memory(RefCell::new(Vec::new())),
        inspect: None,
        json,
        project: path.to_string(),
        reload: false,
        lock: false,
        lock_make: None,
        lock_program: false,
        fallback_reason: RefCell::new(None),
        pulse: None,
        checked: RefCell::new(None),
    };
    let path = path.to_string();
    on_stack(render_stack(backend), move || {
        let program = lower_path(&path, Policy::Headless).map_err(RunEnd::Driver)?;
        let mut out = Vec::new();
        let end = run_shell(
            Arc::new(program),
            &mut out,
            &run,
            Render::here(Headless::default(), &render_settings()),
            backend,
        );
        let captured = shell_captured(end, out, json)?;
        Ok(Side { captured, files: run.taken_snapshot() })
    })
}

/// The lowered program of the file or directory at `path`, which was checked already (its diagnostics are not repeated).
fn lower_path(path: &str, fonts: Policy) -> Result<Program, Box<Diagnostic>> {
    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    let args = arguments(&[path], &mut report);
    let mut analysis = analyze_again(&args, fonts, &Overlay::default(), &mut Cache::without_queries())
        .map_err(|e| Box::new(driver_error("E0001", e.to_string(), path)))?;
    // The shader functions are made shaders here too (ADR 0083, M8-07): a refused one stops the run.
    kachel_ir::lower_with_shaders(&mut analysis, &mut Default::default())
        .map_err(|refusals| Box::new(refusal_diagnostic(&refusals[0])))
}

/// What one backend captured of a shell run, as `Captured`: the callback panics as `kachel run` writes them, with its exit
/// code. An end that is not a result of the program (a driver error, a snapshot that could not be taken) is `Err`.
fn shell_captured(end: RunEnd, out: Vec<u8>, json: bool) -> Result<Captured, RunEnd> {
    let (stderr, exit) = match end {
        RunEnd::Done(panics, refused) => {
            let exit = if panics.any() {
                101
            } else if refused > 0 {
                1
            } else {
                0
            };
            (panics.kept.iter().map(|panic| panic_text(panic, json)).collect(), exit)
        }
        RunEnd::Panic(panic) => (panic_text(&panic, json), 101),
        other => return Err(other),
    };
    Ok(Captured { stdout: String::from_utf8_lossy(&out).into_owned(), stderr, exit })
}

/// Runs one backend with its output captured: its stdout, its panic as `kachel run` writes it, and its exit code (101
/// for a panic, as `kachel run` exits).
fn capture(json: bool, run_once: impl FnOnce(&mut Vec<u8>) -> Result<(), Panic>) -> Captured {
    let mut out = Vec::new();
    let (stderr, exit) = match run_once(&mut out) {
        Ok(()) => (String::new(), 0),
        Err(panic) => (panic_text(&panic, json), 101),
    };
    Captured { stdout: String::from_utf8_lossy(&out).into_owned(), stderr, exit }
}

/// Writes what the interpreter did when the backends agreed: its stdout and its stderr, once.
fn write_captured(captured: &Captured) {
    let _ = std::io::stdout().write_all(captured.stdout.as_bytes());
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().write_all(captured.stderr.as_bytes());
}

/// The panics of the components and the callbacks of a run: those that are still to print, and whether one was printed as it
/// happened. Either makes the exit code 101.
#[derive(Default)]
struct Panics {
    kept: Vec<Panic>,
    printed: bool,
}

impl Panics {
    fn any(&self) -> bool {
        self.printed || !self.kept.is_empty()
    }

    fn extend(&mut self, later: Panics) {
        self.kept.extend(later.kept);
        self.printed |= later.printed;
    }
}

/// How a run ended: its callback panics and the number of bars the backend refused, a panic of `main`, a snapshot that
/// could not be written, or a display that could not be connected.
enum RunEnd {
    Done(Panics, usize),
    Panic(Panic),
    Snapshot(String),
    Display(String),
    /// A run-time library that cannot be loaded (E0030): the Wayland client's, when the bars need the display.
    Library(String),
    /// The session of `kachel lock` cannot be locked, or was not unlocked after its grant (E0520).
    Lock(String),
    /// A fake of the run could not be set up again for a new generation.
    Driver(Box<Diagnostic>),
    /// The callback panics of earlier generations of a reloaded run, with how the last generation ended (ADR 0034).
    Earlier(Panics, Box<RunEnd>),
    /// The program ran on both backends (ADR 0040): the interpreter's run when they agree, or the mismatch.
    Compared(Compared),
}

/// Keeps the callback panics of earlier generations when the last one ends otherwise (a panic of `main`, a display that
/// is missing): they are reported, and the exit code is 101 (ADR 0034).
fn keep_panics(panics: Panics, end: RunEnd) -> RunEnd {
    if panics.any() {
        RunEnd::Earlier(panics, Box::new(end))
    } else {
        end
    }
}

/// The options of a run of a shell: its fakes (as the `--fake` arguments, rebuilt for each generation), the snapshot directory,
/// the socket of its inspector (ADR 0031), whether the panics are JSON, and the project with its hot reload (ADR 0034).
struct ShellRun {
    fake_args: Vec<String>,
    fake_log: Option<String>,
    /// The services connected to the real ones (`--real`).
    real: Vec<String>,
    headless: bool,
    snapshot: Snapshot,
    /// The socket of the inspector, and whether it was asked for with `--inspect-socket` (which holds the fake clock).
    inspect: Option<(PathBuf, bool)>,
    json: bool,
    /// The file or directory the program was analysed from.
    project: String,
    /// Whether the project is watched and reloaded when it changes (`--no-reload` turns it off).
    reload: bool,
    /// Whether a generation that the JIT refuses runs on the interpreter with W0011 (no `--backend` was given, ADR 0059).
    fallback: bool,
    /// The session lock of `kachel lock` (ADR 0117): `--fake lock=FILE` is allowed, and the run must end unlocked.
    lock: bool,
    /// The checker of a display lock, made by `lock_on_display` from the wake of its thread: each generation makes its own.
    lock_make: Option<lock_cmd::LockMake>,
    /// A lock run with a DIR: its first generation may be replaced by the built-in fallback (ADR 0117, #309).
    lock_program: bool,
    /// The reason of the rescue, once it happened: the generations after it name it in `lock.status`.
    fallback_reason: RefCell<Option<String>>,
    /// The pulse of a lock program on a display, which its watchdog reads (ADR 0117, #309). None otherwise.
    pulse: Option<Arc<kachel_ir::pulse::Pulse>>,
    /// What the checker found, which only the lowering needs (#314): the first generation frees it after its first frame.
    checked: RefCell<Option<Analysis>>,
}

/// Data that only the start of a shell needs (#314). The hook of `Shell::after_main_starts` frees it with its second call, after
/// the first presented frame: freed before it, the data would delay that frame. A headless shell presents no frame, so its data
/// goes with the first call.
struct StartupData<T> {
    data: Option<T>,
    calls_left: u8,
}

impl<T> StartupData<T> {
    fn new(data: Option<T>, headless: bool) -> Self {
        Self { data, calls_left: if headless { 1 } else { 2 } }
    }

    /// One call of the hook.
    fn hook(&mut self) {
        self.calls_left = self.calls_left.saturating_sub(1);
        if self.calls_left == 0 {
            self.data = None;
        }
    }
}

#[cfg(test)]
mod startup_data_tests {
    use super::StartupData;
    use std::rc::Rc;

    #[test]
    fn a_display_shell_frees_it_after_the_first_frame_and_a_headless_one_when_main_has_started() {
        for (headless, kept_after_main) in [(false, true), (true, false)] {
            let data = Rc::new(());
            let mut startup = StartupData::new(Some(Rc::clone(&data)), headless);
            assert_eq!(Rc::strong_count(&data), 2);
            startup.hook();
            assert_eq!(Rc::strong_count(&data) == 2, kept_after_main);
            startup.hook();
            assert_eq!(Rc::strong_count(&data), 1);
        }
    }
}

/// Where a headless run keeps its snapshot (ADR 0030): in a directory, or in memory, which `both` compares before it writes
/// any file (ADR 0040).
enum Snapshot {
    None,
    Dir(String),
    Memory(RefCell<Vec<SnapshotFile>>),
}

impl ShellRun {
    /// The snapshot files a `both` run took in memory (none for a run that writes its snapshot to a directory).
    fn taken_snapshot(&self) -> Vec<SnapshotFile> {
        match &self.snapshot {
            Snapshot::Memory(files) => files.take(),
            Snapshot::None | Snapshot::Dir(_) => Vec::new(),
        }
    }
}

/// The fakes of a run: its clock (ADR 0025) and its fake niri service (ADR 0027). A headless run without niri has one
/// output of its own (ADR 0030), unless `NIRI_SOCKET` names a real niri.
fn fakes_of(run: &ShellRun) -> Result<Fakes, Box<Diagnostic>> {
    let mut fakes = fake_options(&run.fake_args, &run.real, run.fake_log.as_deref(), None, run.lock)?;
    if run.headless && fakes.services.niri.is_none() && std::env::var_os("NIRI_SOCKET").is_none() {
        fakes.services.niri = Some(headless_outputs());
    }
    // A run connects to the real bus at its first call (ADR 0102, point 6), and to PipeWire at the first use of
    // `kachel/audio` (ADR 0113), unless it is headless, writes a snapshot or has a fake: such a run connects only with
    // `--real dbus` and `--real audio`.
    if !run.headless && matches!(run.snapshot, Snapshot::None) && run.fake_args.is_empty() {
        fakes.services.real_dbus = true;
        kachel_ir::allow_nmcli();
        fakes.services.real_audio = true;
        fakes.services.real_brightness = true;
        fakes.services.real_clipboard = true;
        fakes.services.real_idle = true;
        fakes.services.real_keyboard = true;
        fakes.services.real_http = true;
        fakes.services.real_system = true;
        fakes.services.real_nightlight = true;
    }
    Ok(fakes)
}

/// The directory a project is watched in: the directory itself, or the one that holds the file (ADR 0034).
fn project_root(path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_dir() {
        return path.to_path_buf();
    }
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// What the check of a reload keeps for the next one (ADR 0097): the checked packages and the checked shader functions.
type Checked = (Cache, kachel_ir::CheckedShaders);

/// The check of a project on a hot reload (ADR 0034): the analysis of `kachel run`, and the program when it has no errors
/// and a `main`. Its report holds the diagnostics of the check. `kept` holds the checked packages from one reload to the
/// next (ADR 0097).
fn reload_check(path: String, fonts: Policy, kept: Rc<RefCell<Checked>>) -> Check {
    Box::new(move || {
        let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
        let args = arguments(&[path.as_str()], &mut report);
        let checked = analyze_again(&args, fonts, &Overlay::default(), &mut kept.borrow_mut().0);
        let mut analysis = match checked {
            Ok(analysis) => analysis,
            Err(e) => {
                report.diagnostics.push(driver_error("E0001", e.to_string(), &path));
                return Err(report);
            }
        };
        report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
        report.files_checked = analysis.files_checked;
        if report.has_errors() {
            return Err(report);
        }
        let program = match kachel_ir::lower_with_shaders(&mut analysis, &mut kept.borrow_mut().1) {
            Ok(program) => program,
            Err(refusals) => {
                report.diagnostics.extend(refusals.iter().map(refusal_diagnostic));
                return Err(report);
            }
        };
        if program.main.is_none() {
            report.diagnostics.push(missing_main(&path));
            return Err(report);
        }
        Ok(program)
    })
}

/// What the environment sets for the render side of a run: Reduce Motion (#124) and the frame log (#126).
fn render_settings() -> RenderSettings {
    RenderSettings {
        reduced_motion: kachel_ui::reduced_from_env(),
        frame_log: std::env::var_os("KACHEL_FRAME_LOG").map(PathBuf::from),
    }
}

/// Runs the program on a shell whose surfaces are shown by `render` (SPEC 10.4, ADR 0030, ADR 0032, ADR 0078). A reload (ADR 0034)
/// starts a new generation of the program on the same render side, with what the last one kept, and its fakes: the fakes are
/// built once for the run, and the next generation takes them from the last one (ADR 0053, point 1).
fn run_shell<B: SurfaceBackend>(
    program: Arc<Program>,
    out: &mut dyn Write,
    run: &ShellRun,
    render: Render<B>,
    engine: Backend,
) -> RunEnd {
    let mut fakes = match fakes_of(run) {
        Ok(fakes) => fakes,
        Err(diagnostic) => return RunEnd::Driver(diagnostic),
    };
    let mut program = program;
    // The first generation of a default shell starts on the interpreter and changes to compiled code (ADR 0110).
    // A program without a shell runs as before (ADR 0110): it has no loop for the change to wait for.
    let mut plan = if !program.is_shell() { Plan::Regular } else { first_plan(run, engine) };
    let mut render = render;
    let mut carry = None;
    // The program of the generation before: it is freed after the first frame of the new one (#244).
    let mut replaced = None;
    let mut panics = Panics::default();
    let mut refused = 0;
    // The compiled code lives across the generations (ADR 0053, point 5): a reload compiles only what the cache lacks.
    let mut cache = kachel_jit::JitCache::default();
    // Empty until the first reload, so a shell that is never edited does not pay for it (ADR 0097).
    let checked = Rc::new(RefCell::new((Cache::without_queries(), Default::default())));
    loop {
        let main = program.main.expect("a checked program has a main");
        let old = replaced.take();
        let this = std::mem::replace(&mut plan, Plan::Regular);
        match run_generation(
            &program,
            main,
            out,
            run,
            carry.take(),
            fakes,
            render,
            engine,
            &mut cache,
            &checked,
            old,
            this,
        ) {
            Generation::Done(RunEnd::Done(last, count)) => {
                panics.extend(last);
                return RunEnd::Done(panics, refused + count);
            }
            Generation::Done(end) => return keep_panics(panics, end),
            Generation::Reloaded {
                program: next,
                render: next_render,
                carry: next_carry,
                fakes: next_fakes,
                panics: done,
                refused: count,
            } => {
                panics.extend(done);
                refused += count;
                replaced = Some(std::mem::replace(&mut program, next));
                // The built-in fallback is compiled up front and changes nothing in place: a rescue is no reload that changes to
                // compiled code (#309). Its closures would be refused by a change (W0025).
                plan = if run.fallback_reason.borrow().is_some() {
                    Plan::Regular
                } else {
                    reload_plan(&program, &next_carry, run, engine)
                };
                render = next_render;
                carry = Some(*next_carry);
                fakes = *next_fakes;
            }
        }
    }
}

/// What a generation of the program ended with: the run is over, or the project was reloaded and the next generation runs
/// the new program on the same render side, with what this one kept and its fakes.
enum Generation<B: SurfaceBackend> {
    Done(RunEnd),
    Reloaded {
        program: Arc<Program>,
        render: Render<B>,
        carry: Box<Carry>,
        fakes: Box<Fakes>,
        panics: Panics,
        refused: usize,
    },
}

/// When the change of a shell that starts on the interpreter happens (ADR 0110). `KACHEL_CHANGE_AT` is a test switch:
/// `turn:N` starts the compile and changes at the start of iteration N, waiting for the compile there; `never` runs no
/// compile and no change; unset, or any other value (also `turn:0` or a number that is not one), changes as soon as the
/// compile is ready. `ask` changes only when the inspector asks (`backend.change`).
#[derive(Clone, Copy)]
enum ChangeAt {
    Turn(usize),
    Ready,
    /// The change happens when `backend.change` asks for it (ADR 0110).
    Ask,
}

/// How a generation runs (ADR 0110): `Regular` as today (the JIT compiles before `main`), `Change` on the interpreter with the
/// compile on a thread, or `Never` on the interpreter alone (the test switch). Only the first generation of a default shell
/// is `Change` or `Never`; the later generations are `Regular`.
#[derive(Clone, Copy)]
enum Plan {
    Regular,
    Change(ChangeAt),
    Never,
}

/// The plan of the first generation: a shell on the default backend (no `--backend`) changes, unless `KACHEL_CHANGE_AT` says
/// otherwise. A flag keeps its backend from the first frame on.
fn first_plan(run: &ShellRun, engine: Backend) -> Plan {
    if !(run.fallback && engine == Backend::Jit) {
        return Plan::Regular;
    }
    match std::env::var("KACHEL_CHANGE_AT").as_deref() {
        Ok("never") => Plan::Never,
        Ok("ask") => Plan::Change(ChangeAt::Ask),
        Ok(text) => match text.strip_prefix("turn:").and_then(|n| n.parse::<usize>().ok()) {
            Some(turn) if turn >= 1 => Plan::Change(ChangeAt::Turn(turn)),
            _ => Plan::Change(ChangeAt::Ready),
        },
        Err(_) => Plan::Change(ChangeAt::Ready),
    }
}

/// The plan of a reload (ADR 0110, #282, point 2): a default shell starts the new generation on the interpreter and changes in
/// place, as the first generation does. A state that the reload keeps and that holds a closure now takes today's way instead,
/// with the JIT from the start: the interpreter cannot adopt such a state (ADR 0053, point 8), so the state would be lost.
fn reload_plan(program: &Program, carry: &Carry, run: &ShellRun, engine: Backend) -> Plan {
    let keeps_closure = carry.states.iter().any(|state| kachel_ir::holds_closure(&state.value));
    if keeps_closure || !program.is_shell() {
        return Plan::Regular;
    }
    first_plan(run, engine)
}

/// The stderr line of a change that was applied, printed only when `KACHEL_CHANGE_LOG` is set (a test signal).
const CHANGED_SIGNAL: &str = "kachel: the shell changed to compiled code";

/// The compile of a generation that changes in place (ADR 0110): its pending compile, and the cache of the JIT, which is
/// with the compile while it runs and comes back when the compile ends.
#[derive(Default)]
struct Changing {
    pending: Rc<RefCell<Option<kachel_jit::pending::Pending>>>,
    cache: Rc<RefCell<Option<kachel_jit::JitCache>>>,
}

impl Changing {
    /// Ends the generation's compile however the generation ended: a compile that still runs is cancelled and joined (its
    /// result is dropped), and the cache comes back to `cache`. A change releases the startup memory of the compiler here too.
    fn finish(self, cache: &mut kachel_jit::JitCache, changes: bool) {
        let pending = self.pending.borrow_mut().take();
        if let Some(pending) = pending {
            pending.cancel();
            let finished = pending.take();
            *self.cache.borrow_mut() = Some(finished.cache);
        }
        if let Some(back) = self.cache.borrow_mut().take() {
            *cache = back;
        }
        if changes {
            kachel_rt::closures::track(false);
            kachel_ir::release_startup_memory();
        }
    }
}

/// Sets the change of `runtime` (ADR 0110, #277): the compile starts on a thread with the entries of the session, and the loop
/// applies the change when it is ready. Returns the start of the compile, which the caller calls (with the first frame, or at
/// the turn of a `ChangeAt::Turn`, which starts and waits for it itself).
fn set_change(
    runtime: &mut kachel_ir::Runtime<'_>,
    program: &Arc<Program>,
    entries: Vec<FnId>,
    at: ChangeAt,
    changing: &Changing,
    engine: &kachel_ui::Engine,
    json: bool,
) -> std::io::Result<Rc<dyn Fn()>> {
    let wake: Box<dyn Fn() + Send> = Box::new(runtime.change_waker()?);
    let wake = Rc::new(RefCell::new(Some(wake)));
    let signal = std::env::var_os("KACHEL_CHANGE_LOG").is_some();
    let program = Arc::clone(program);
    let fault_program = Arc::clone(&program);
    let start: Rc<dyn Fn()> = {
        let pending = Rc::clone(&changing.pending);
        let home = Rc::clone(&changing.cache);
        let started = engine.clone();
        Rc::new(move || {
            if pending.borrow().is_some() {
                return;
            }
            let Some(wake) = wake.borrow_mut().take() else { return };
            let cache = home.borrow_mut().take().unwrap_or_default();
            // `turn:N` and `ask` wait for the compile, so it runs at the priority of the shell.
            let compile = match at {
                ChangeAt::Ready => kachel_jit::pending::Pending::start,
                ChangeAt::Turn(_) | ChangeAt::Ask => kachel_jit::pending::Pending::start_awaited,
            };
            *pending.borrow_mut() = Some(compile(Arc::clone(&program), entries.clone(), cache, wake));
            started.update(|state| state.change = "compiling");
        })
    };
    let asked = engine.clone();
    let seen = std::cell::Cell::new(0usize);
    let ready_pending = Rc::clone(&changing.pending);
    let ready_start = Rc::clone(&start);
    let ready = move || {
        let turn = seen.get() + 1;
        seen.set(turn);
        let is_ready = || ready_pending.borrow().as_ref().is_some_and(|p| p.ready());
        match at {
            ChangeAt::Turn(n) if turn == n => {
                ready_start();
                while !is_ready() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                true
            }
            ChangeAt::Turn(_) => false,
            ChangeAt::Ready => is_ready(),
            // `backend.change` asked: the compile starts now, and the loop waits for it here (ADR 0110).
            ChangeAt::Ask => {
                if !asked.asked() {
                    return false;
                }
                ready_start();
                while !is_ready() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                true
            }
        }
    };
    let apply_pending = Rc::clone(&changing.pending);
    let apply_home = Rc::clone(&changing.cache);
    let apply_engine = engine.clone();
    let unmatched_fault = std::env::var("KACHEL_JIT_FAULT").is_ok_and(|fault| fault == "unmatched_change");
    let apply = move |session: &mut kachel_ir::Session<'_>| {
        let Some(pending) = apply_pending.borrow_mut().take() else { return };
        let finished = pending.take();
        *apply_home.borrow_mut() = Some(finished.cache);
        match finished.outcome {
            kachel_jit::pending::Outcome::Compiled(_) if unmatched_fault => {
                change_refused(fault_unmatched(&fault_program), json, &apply_engine);
            }
            kachel_jit::pending::Outcome::Compiled(compiled) => {
                let instances = compiled.compiled_instances();
                match kachel_jit::change_session(session, compiled) {
                    Ok(()) => {
                        apply_engine.update(|state| {
                            state.running = "jit";
                            state.change = "done";
                            state.instances = Some(instances);
                            state.reason = None;
                        });
                        if signal {
                            kachel_ir::logged_eprintln!("{CHANGED_SIGNAL}");
                        }
                    }
                    Err(kachel_ir::ChangeError::Refused(unmatched)) => change_refused(unmatched, json, &apply_engine),
                    Err(kachel_ir::ChangeError::NotOwned) => change_refused(
                        kachel_jit::Unmatched {
                            what: "the state of the shell cannot be taken over".to_string(),
                            function: String::new(),
                            file: String::new(),
                            line: 0,
                        },
                        json,
                        &apply_engine,
                    ),
                }
            }
            // A cancelled compile prints nothing (ADR 0110): the shell was reloaded or ended first.
            kachel_jit::pending::Outcome::Cancelled => {}
            kachel_jit::pending::Outcome::Failed(error) => {
                let report = fallback_report(error);
                apply_engine.update(|state| {
                    state.change = "failed";
                    state.reason = Some(first_diagnostic(&report));
                });
                eprint_report(&report, json);
            }
        }
        kachel_rt::closures::track(false);
        kachel_ir::release_startup_memory();
    };
    runtime.set_change(kachel_ir::PendingChange { ready: Box::new(ready), apply: Box::new(apply) });
    Ok(start)
}

/// The value that the `unmatched_change` fault (a test switch of `KACHEL_JIT_FAULT`) refuses: the function `main`, as if it had
/// no compiled counterpart.
fn fault_unmatched(program: &Program) -> kachel_jit::Unmatched {
    let main = program.main.and_then(|main| program.functions.get(main));
    match main {
        Some(main) => kachel_jit::Unmatched {
            what: "the test fault `unmatched_change` refuses the change".to_string(),
            function: main.name.clone(),
            file: main.file.clone(),
            line: main.body.span.start.line,
        },
        None => kachel_jit::Unmatched {
            what: "the test fault `unmatched_change` refuses the change".to_string(),
            function: String::new(),
            file: String::new(),
            line: 0,
        },
    }
}

/// The warning W0025 of a change that the check refused: the shell stays on the interpreter (ADR 0110). It names the value
/// that has no compiled counterpart, and its function and location, as text or as a JSON line with `--json`.
fn change_refused(unmatched: kachel_jit::Unmatched, json: bool, engine: &kachel_ui::Engine) {
    let function =
        if unmatched.function.is_empty() { String::new() } else { format!(" (in `{}`)", unmatched.function) };
    let pos = kachel_diag::Pos { line: unmatched.line.max(1), col: 1 };
    let diagnostic = Diagnostic {
        code: "W0025".into(),
        severity: Severity::Warning,
        message: format!("the shell stays on the interpreter: {}{function}", unmatched.what),
        file: unmatched.file,
        span: kachel_diag::Span { start: pos, end: pos },
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    };
    let report = Report { diagnostics: vec![diagnostic], files_checked: 0 };
    engine.update(|state| {
        state.change = "refused";
        state.reason = Some(first_diagnostic(&report));
    });
    eprint_report(&report, json);
}

/// The first diagnostic of a report as a JSON object (the `reason` of `backend`, ADR 0110).
fn first_diagnostic(report: &Report) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(&report_to_json(report))
        .ok()
        .and_then(|value| value.get("diagnostics").and_then(|list| list.get(0)).cloned())
        .unwrap_or(serde_json::Value::Null)
}

/// The W0030 of a lock program that the built-in fallback replaced (ADR 0117, #309): a warning with the reason.
pub(crate) fn rescue_report(reason: &str, project: &str) -> Report {
    let diagnostic = Diagnostic {
        code: "W0030".into(),
        severity: Severity::Warning,
        message: format!("the lock program failed: {reason}; the built-in lock screen is shown"),
        file: project.into(),
        span: span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    };
    Report { diagnostics: vec![diagnostic], files_checked: 0 }
}

/// Prints a report on stderr, as JSON with `json` and as text otherwise.
fn eprint_report(report: &Report, json: bool) {
    if json {
        kachel_ir::logged_eprintln!("{}", report_to_json(report));
    } else {
        kachel_ir::logged_eprint!("{}", report_to_text(report));
    }
}

/// Runs one generation of the program: its runtime and shell, from `main` until the loop ends or the project is reloaded.
/// The runtime of the old generation is dropped before the new one starts, so its timers and processes end first (ADR 0034).
/// The fakes are the run's, as the last generation leaves them (ADR 0053, point 1).
/// It ends the generation's compile however it ends (ADR 0110): a compile that still runs is cancelled and joined, and the
/// cache of the JIT comes back to `cache`. The runtime of the generation is dropped before this, so the closures of the
/// change are gone too.
#[allow(clippy::too_many_arguments)]
fn run_generation<B: SurfaceBackend>(
    program: &Arc<Program>,
    main: FnId,
    out: &mut dyn Write,
    run: &ShellRun,
    carry: Option<Carry>,
    fakes: Fakes,
    render: Render<B>,
    engine: Backend,
    cache: &mut kachel_jit::JitCache,
    checked: &Rc<RefCell<Checked>>,
    replaced: Option<Arc<Program>>,
    plan: Plan,
) -> Generation<B> {
    let changing = Changing::default();
    let changes = matches!(plan, Plan::Change(_));
    if changes {
        *changing.cache.borrow_mut() = Some(std::mem::take(cache));
    }
    let generation = run_generation_in(
        program, main, out, run, carry, fakes, render, engine, cache, checked, replaced, plan, &changing,
    );
    changing.finish(cache, changes);
    generation
}

/// The body of `run_generation`: one generation of the program, from `main` until the loop ends or the project is reloaded.
#[allow(clippy::too_many_arguments)]
fn run_generation_in<B: SurfaceBackend>(
    program: &Arc<Program>,
    main: FnId,
    out: &mut dyn Write,
    run: &ShellRun,
    carry: Option<Carry>,
    fakes: Fakes,
    render: Render<B>,
    engine: Backend,
    cache: &mut kachel_jit::JitCache,
    checked: &Rc<RefCell<Checked>>,
    replaced: Option<Arc<Program>>,
    plan: Plan,
    changing: &Changing,
) -> Generation<B> {
    // The code of the session runs on the engine of `--backend` (ADR 0049): the JIT compiles `main` and the components,
    // which are the entries of the session (its event handlers are closures of these functions).
    // A generation the JIT refuses runs on the interpreter when the run may fall back (ADR 0059, point 2). The next generation
    // decides again, so a reload that removes the construct goes back to the JIT.
    let mut compiled_count = None;
    let first = carry.is_none();
    let mut garbage: (Option<Arc<Program>>, Option<kachel_ir::MonoProgram>) = (replaced, None);
    let compiled = match engine {
        Backend::Jit if matches!(plan, Plan::Regular) => {
            let entries: Vec<FnId> = std::iter::once(main).chain(component_entries(program)).collect();
            // A default run keeps the layout of every initializer (ADR 0110, point 3): its cached code and kept closures need it.
            let mono = if run.fallback && program.is_shell() {
                kachel_ir::monomorphize_all_lets(program, &entries)
            } else {
                kachel_ir::monomorphize(program, &entries)
            };
            let compiled = kachel_jit::Compiled::compile_session_with(&mono, cache);
            garbage.1 = Some(mono);
            match compiled {
                Ok(compiled) => Some(compiled),
                Err(unsupported) if run.fallback => {
                    fallback_warning(unsupported, run.json);
                    None
                }
                Err(unsupported) => return Generation::Done(RunEnd::Driver(Box::new(jit_unsupported(unsupported)))),
            }
        }
        _ => None,
    };
    // The closures of the session are tracked from before any program code runs, so that a change can rewrite them (ADR 0110).
    if matches!(plan, Plan::Change(_)) {
        kachel_rt::closures::track(true);
    }
    let runtime = match compiled {
        Some(compiled) => {
            compiled_count = Some(compiled.compiled_instances());
            Runtime::with_evaluator(program, fakes.clock, fakes.services, move |state| {
                Box::new(kachel_jit::JitEvaluator::new(compiled, program, out, state))
            })
        }
        None => Runtime::with_niri(program, out, fakes.clock, fakes.services),
    };
    let mut runtime = match runtime {
        Ok(runtime) => runtime,
        Err(panic) => return Generation::Done(RunEnd::Panic(panic)),
    };
    if let Some(make) = &run.lock_make {
        runtime.lock_with(make);
    }
    if let Some(pulse) = &run.pulse {
        runtime.set_pulse(Arc::clone(pulse));
    }
    // A lock program that a rescue replaced names the reason in `lock.status` (ADR 0117, #309).
    if run.lock {
        runtime.set_lock_fallback(run.fallback_reason.borrow().clone());
    }
    // The engine that `backend` reports (ADR 0110): the engine of the code, and the change of this generation.
    let engine = kachel_ui::Engine::new(
        kachel_ui::EngineState {
            running: if compiled_count.is_some() { "jit" } else { "interpreter" },
            ..Default::default()
        },
        matches!(plan, Plan::Change(ChangeAt::Ask)),
    );
    let mut change_start = None;
    if let Plan::Change(at) = plan {
        let entries: Vec<FnId> = std::iter::once(main).chain(component_entries(program)).collect();
        match set_change(&mut runtime, program, entries, at, changing, &engine, run.json) {
            Ok(start) => change_start = Some((start, at)),
            Err(error) => {
                let message = format!("the compile of a shell could not start: {error}");
                return Generation::Done(RunEnd::Driver(Box::new(driver_error("E0026", message, &run.project))));
            }
        }
    }
    let mut shell = Shell::on(&mut runtime, program, render);
    shell.set_engine(engine.clone());
    // A lock program with a DIR is replaced by the built-in fallback when it fails (ADR 0117, #309); the first generation only.
    if first && run.lock_program {
        shell.rescue_with(lock_cmd::fallback_program);
    }
    // The syntax trees and the types of the checker are most of the heap of a big program (#314).
    let mut checked_analysis = StartupData::new(run.checked.take(), run.headless);
    if let Some((start, ChangeAt::Ready)) = change_start {
        // The compile starts with the first call of the hook, once `main` has started (ADR 0058): a headless shell reports no
        // presented frame, so a start after the first frame would never come there. A turn starts it itself (`set_change`).
        let mut calls = 0;
        shell.after_main_starts(move || {
            calls += 1;
            if calls == 1 {
                start();
            }
            // The heap is given back when the change is applied.
            checked_analysis.hook();
        });
    } else if compiled_count.is_some() {
        // ADR 0058, points 1 and 2: the compiler's text pages and heap are given back once `main` has started, on this
        // thread. What the compiler is done with is freed then too: before the first frame of a reload it would cost the user
        // about 10 ms of waiting (#244).
        shell.after_main_starts(move || {
            drop(std::mem::take(&mut garbage));
            checked_analysis.hook();
            kachel_ir::release_startup_memory();
        });
    } else {
        shell.after_main_starts(move || {
            checked_analysis.hook();
            kachel_ir::release_startup_memory();
        });
    }
    if let Some(mut carry) = carry {
        // The instances this reload compiled (`reload.status`, "compiled"): None on the interpreter.
        carry.compiled = compiled_count;
        shell.resume(carry);
    }
    if let Some((path, explicit)) = run.inspect.clone() {
        shell.inspect_at(path, explicit);
        shell.set_program(std::path::absolute(&run.project).unwrap_or_else(|_| PathBuf::from(&run.project)));
    }
    let json = run.json;
    shell.report_panics(move |panic| print_panic(panic, json));
    // `--backend=both` compares what the backends printed, so its panics are kept for the comparison.
    if !matches!(run.snapshot, Snapshot::Memory(_)) {
        shell.report_as_they_happen();
    }
    if run.reload {
        shell.hot_reload(
            project_root(&run.project),
            json,
            reload_check(
                run.project.clone(),
                font_policy(run.headless, !matches!(run.snapshot, Snapshot::None), !run.fake_args.is_empty()),
                Rc::clone(checked),
            ),
        );
    }
    let panics = match shell.run(main) {
        Ok(kept) => Panics { kept, printed: shell.reported_live() },
        Err(panic) => return Generation::Done(RunEnd::Panic(panic)),
    };
    // A granted display lock is unlocked at once, before anything else can end the run (ADR 0117): its proof and its render
    // go to the unlock. A panic of a callback is still reported, and does not keep the session locked.
    if run.lock && !run.headless {
        if let Some(granted) = shell.take_lock_granted() {
            let refused = shell.refused();
            let (render, _carry) = shell.into_parts();
            return Generation::Done(match render.unlock(granted) {
                Ok(()) => RunEnd::Done(panics, refused),
                Err(message) => keep_panics(panics, RunEnd::Lock(message)),
            });
        }
    }
    if let Some(error) = shell.render_error() {
        let driver = RunEnd::Driver(Box::new(driver_error(error.code(), error.message(), &run.project)));
        return Generation::Done(keep_panics(panics, driver));
    }
    if let Some(next) = shell.take_reloaded() {
        let refused = shell.refused();
        let rescued = shell.rescued().map(str::to_string);
        let (render, mut carry) = shell.into_parts();
        let (clock, services) = runtime.take_fakes();
        if let Some(reason) = rescued {
            // The fallback starts with no states and no pictures of the lock program: a name of the program means nothing to it (#309).
            carry.states.clear();
            carry.pictures.clear();
            eprint_report(&rescue_report(&reason, &run.project), run.json);
            *run.fallback_reason.borrow_mut() = Some(reason);
        }
        return Generation::Reloaded {
            program: Arc::new(next),
            render,
            carry: Box::new(carry),
            fakes: Box::new(Fakes { clock, services }),
            panics,
            refused,
        };
    }
    let files = match &run.snapshot {
        Snapshot::None => None,
        _ => match shell.surfaces() {
            Ok(surfaces) => Some(snapshot_files(&surfaces)),
            Err(e) => {
                let driver = RunEnd::Driver(Box::new(driver_error(e.code(), e.message(), &run.project)));
                return Generation::Done(keep_panics(panics, driver));
            }
        },
    };
    let snapshot = match (&run.snapshot, files) {
        (Snapshot::Dir(dir), Some(files)) => files.and_then(|files| write_files(&files, dir)),
        (Snapshot::Memory(kept), Some(files)) => files.map(|files| kept.replace(files)).map(drop),
        _ => Ok(()),
    };
    if let Err(message) = snapshot {
        return Generation::Done(RunEnd::Snapshot(message));
    }
    // A lock that was not unlocked is no success (ADR 0117): its run ends without a granted check.
    if run.lock && !shell.lock_granted() {
        let message = if run.headless {
            "`kachel lock` ended without an unlock: no check was granted".to_string()
        } else {
            "`kachel lock` ended without an unlock: the session stays locked".to_string()
        };
        return Generation::Done(RunEnd::Driver(Box::new(driver_error("E0010", message, &run.project))));
    }
    Generation::Done(RunEnd::Done(panics, shell.refused()))
}

/// The socket of the inspector of a run (ADR 0031, ADR 0032), and whether it was given: `--inspect-socket PATH`, or
/// `$XDG_RUNTIME_DIR/kachel/PID.sock` by default. The directory of a given path must exist (E0015); the default directory
/// is created.
fn inspect_socket_of(given: Option<&str>, file: &str) -> Result<Option<(PathBuf, bool)>, Box<Diagnostic>> {
    match given {
        Some(path) => {
            let path = PathBuf::from(path);
            match path.parent() {
                Some(dir) if dir.as_os_str().is_empty() || dir.is_dir() => Ok(Some((path, true))),
                _ => Err(Box::new(driver_error(
                    "E0015",
                    format!("the directory of the inspector socket {} does not exist", path.display()),
                    file,
                ))),
            }
        }
        None => kachel_ui::default_socket(std::process::id())
            .map(|path| Some((path, false)))
            .map_err(|e| Box::new(driver_error("E0015", format!("cannot create the inspector directory: {e}"), file))),
    }
}

/// One file of a snapshot (ADR 0030): its name in the snapshot directory and its bytes.
#[derive(PartialEq, Eq)]
struct SnapshotFile {
    name: String,
    bytes: Vec<u8>,
}

/// The snapshot of the open surfaces (ADR 0030): for each, `NAME.png` (the frame; NAME is `bar-OUTPUT` or
/// `background-OUTPUT`) and `NAME.json` (the scene,
/// pretty printed).
fn snapshot_files(surfaces: &[SurfaceView]) -> Result<Vec<SnapshotFile>, String> {
    let mut files = Vec::new();
    for surface in surfaces {
        let png =
            surface.frame.encode_png().map_err(|e| format!("cannot encode the frame of {}: {e}", surface.output))?;
        files.push(SnapshotFile { name: format!("{}.png", surface.name), bytes: png });
        let text = serde_json::to_string_pretty(&surface.scene).expect("a scene is JSON");
        files.push(SnapshotFile { name: format!("{}.json", surface.name), bytes: format!("{text}\n").into_bytes() });
    }
    Ok(files)
}

/// Writes the files of a snapshot into `dir`, which is created if it does not exist.
fn write_files(files: &[SnapshotFile], dir: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create the snapshot directory {dir}: {e}"))?;
    for file in files {
        let path = Path::new(dir).join(&file.name);
        fs::write(&path, &file.bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

/// The niri of a headless run without one (ADR 0030): one output, `HEADLESS-1`, 1920 by 1080 at scale 1, and no windows.
fn headless_outputs() -> FakeNiri {
    const OUTPUTS: &str = r#"{"outputs": {"HEADLESS-1": {"name": "HEADLESS-1", "make": "Headless", "model": "1",
        "modes": [{"width": 1920, "height": 1080, "refresh_rate": 60000, "is_preferred": true}], "current_mode": 0,
        "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
        "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}}}"#;
    FakeNiri {
        file: parse_fake_niri(OUTPUTS).expect("the built-in outputs are a fake niri file"),
        log: None,
        recorded: Vec::new(),
    }
}

/// The fakes of a run: its clock (ADR 0025) and its services (ADR 0027, ADR 0093).
struct Fakes {
    clock: Clock,
    services: ServiceFakes,
}

/// The fakes of the `--fake SERVICE=FILE` options, with `--fake-log FILE` (the actions of the fake niri, the calls of
/// the fake D-Bus, the accepted sets of the fake audio (#288), and the answers of the activation tokens, ADR 0103) and
/// `--advance MS` (the run ends MS after the start of the clock; without a `time` fake the clock starts at 0). `--real SERVICE` connects a service to the real
/// one: `dbus` (ADR 0102, point 6), `audio` (ADR 0113), `brightness` (ADR 0114) or `nightlight` (ADR 0121). A `time` file that cannot be read or parsed is E0009; a niri, D-Bus
/// or audio file is E0513. A service with no fake, a malformed option, a log without a fake, and `--real dbus` with `--fake
/// dbus=FILE` or `--real audio` with `--fake audio=FILE` are E0010.
fn fake_options(
    fakes: &[String],
    real: &[String],
    log: Option<&str>,
    advance: Option<i64>,
    lock_allowed: bool,
) -> Result<Fakes, Box<Diagnostic>> {
    let mut clock = Clock::Real;
    let mut lock = None;
    let mut niri = None;
    let mut fs = None;
    let mut dbus = None;
    let mut dbus_file = None;
    let mut audio = None;
    let mut audio_file = None;
    let mut brightness = None;
    let mut brightness_file = None;
    let mut clipboard = None;
    let mut idle = None;
    let mut keyboard = None;
    let mut http = None;
    let mut system = None;
    let mut nightlight = None;
    for fake in fakes {
        let Some((service, file)) = fake.split_once('=') else {
            return Err(Box::new(driver_error("E0010", format!("`--fake` takes SERVICE=FILE, found `{fake}`"), fake)));
        };
        match service {
            "time" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0009", format!("cannot read the fake time file: {e}"), file))
                })?;
                clock = kachel_ir::parse_fake_time(&text)
                    .map_err(|message| Box::new(driver_error("E0009", message, file)))?;
            }
            "niri" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake niri file: {e}"), file))
                })?;
                let parsed = kachel_ir::parse_fake_niri(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                niri = Some(FakeNiri { file: parsed, log: None, recorded: Vec::new() });
            }
            "dbus" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake D-Bus file: {e}"), file))
                })?;
                let mut parsed = kachel_ir::parse_fake_dbus(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                // The pictures of the file are full paths: the directory of the file, made absolute (#274).
                let parent = std::path::Path::new(file).parent().filter(|p| !p.as_os_str().is_empty());
                let dir = std::fs::canonicalize(parent.unwrap_or(std::path::Path::new("."))).unwrap_or_default();
                kachel_ir::resolve_fake_dbus_paths(&mut parsed, &dir);
                dbus = Some(FakeDbus { file: parsed, log: None, recorded: Vec::new(), names: Default::default() });
                dbus_file = Some(file);
            }
            "audio" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake audio file: {e}"), file))
                })?;
                let parsed = kachel_ir::audio::parse_fake_audio(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                audio = Some(kachel_ir::audio::FakeAudio::new(parsed));
                audio_file = Some(file);
            }
            "brightness" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake brightness file: {e}"), file))
                })?;
                let parsed = kachel_ir::brightness::parse_fake_brightness(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                brightness = Some(kachel_ir::brightness::FakeBrightness::new(parsed));
                brightness_file = Some(file);
            }
            "lock" if lock_allowed => {
                lock = Some(read_fake_lock(file)?);
            }
            "keyboard" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake keyboard file: {e}"), file))
                })?;
                let parsed = kachel_ir::keyboard::parse_fake_keyboard(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                keyboard = Some(parsed);
            }
            "system" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake system file: {e}"), file))
                })?;
                let parsed = kachel_ir::system::parse_fake_system(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                system = Some(kachel_ir::system::FakeSystem::new(parsed));
            }
            "nightlight" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake nightlight file: {e}"), file))
                })?;
                let parsed = kachel_ir::nightlight::parse_fake_nightlight(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                nightlight = Some(parsed);
            }
            "idle" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake idle file: {e}"), file))
                })?;
                let parsed = kachel_ir::idle::parse_fake_idle(&text)
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                idle = Some(parsed);
            }
            "clipboard" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake clipboard file: {e}"), file))
                })?;
                let parent = std::path::Path::new(file).parent().filter(|p| !p.as_os_str().is_empty());
                let parsed =
                    kachel_ir::clipboard::parse_fake_clipboard(&text, parent.unwrap_or(std::path::Path::new(".")))
                        .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                clipboard = Some(kachel_ir::clipboard::FakeClipboard::new(parsed));
            }
            "http" => {
                let text = std::fs::read_to_string(file).map_err(|e| {
                    Box::new(driver_error("E0513", format!("cannot read the fake HTTP file: {e}"), file))
                })?;
                let parent = std::path::Path::new(file).parent().filter(|p| !p.as_os_str().is_empty());
                let parsed = kachel_ir::http::parse_fake_http(&text, parent.unwrap_or(std::path::Path::new(".")))
                    .map_err(|message| Box::new(driver_error("E0513", message, file)))?;
                http = Some(parsed);
            }
            "fs" => {
                let dir = PathBuf::from(file);
                if !dir.is_dir() {
                    let message = "`--fake fs=DIR` needs a directory, which stands for `/`".to_string();
                    return Err(Box::new(driver_error("E0010", message, file)));
                }
                fs = Some(FakeFs { dir, ..FakeFs::default() });
            }
            _ => {
                return Err(Box::new(driver_error(
                    "E0010",
                    format!("there is no fake for the service `{service}`"),
                    file,
                )))
            }
        }
    }
    let mut real_dbus = false;
    let mut real_audio = false;
    let mut real_brightness = false;
    let mut real_nightlight = false;
    for service in real {
        match service.as_str() {
            "dbus" => real_dbus = true,
            "audio" => real_audio = true,
            "brightness" => real_brightness = true,
            "nightlight" => real_nightlight = true,
            other => {
                let message = format!(
                    "there is no real service `{other}`: `--real` takes `dbus`, `audio`, `brightness` or `nightlight`"
                );
                return Err(Box::new(driver_error("E0010", message, other)));
            }
        }
    }
    if let (true, Some(file)) = (real_dbus, dbus_file) {
        let message = "`--real dbus` and `--fake dbus=FILE` cannot be given together".to_string();
        return Err(Box::new(driver_error("E0010", message, file)));
    }
    if let (true, Some(file)) = (real_audio, audio_file) {
        let message = "`--real audio` and `--fake audio=FILE` cannot be given together".to_string();
        return Err(Box::new(driver_error("E0010", message, file)));
    }
    if let (true, Some(file)) = (real_brightness, brightness_file) {
        let message = "`--real brightness` and `--fake brightness=FILE` cannot be given together".to_string();
        return Err(Box::new(driver_error("E0010", message, file)));
    }
    if let Some(log) = log {
        if niri.is_none()
            && fs.is_none()
            && dbus.is_none()
            && audio.is_none()
            && brightness.is_none()
            && clipboard.is_none()
            && http.is_none()
            && system.is_none()
            && lock.is_none()
        {
            let message = "`--fake-log` needs `--fake niri=FILE`, `--fake fs=DIR`, `--fake dbus=FILE`, `--fake audio=FILE`, `--fake brightness=FILE`, `--fake clipboard=FILE`, `--fake http=FILE` or `--fake system=FILE`"
                .into();
            return Err(Box::new(driver_error("E0010", message, log)));
        }
        if let Some(fake) = &mut lock {
            fake.log_file = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut niri {
            fake.log = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut fs {
            fake.log = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut dbus {
            fake.log = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut audio {
            fake.log_file = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut brightness {
            fake.log_file = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut clipboard {
            fake.log_file = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut http {
            fake.log_file = Some(PathBuf::from(log));
        }
        if let Some(fake) = &mut system {
            fake.log_file = Some(PathBuf::from(log));
        }
    }
    if let Some(ms) = advance {
        clock = match clock {
            Clock::Fake(fake) => Clock::Fake(Fake { until: fake.start.saturating_add(ms), ..fake }),
            Clock::Real => Clock::Fake(Fake::new(0, ms, None)),
        };
    }
    Ok(Fakes {
        clock,
        services: ServiceFakes {
            niri,
            fs,
            dbus,
            real_dbus,
            covers: Default::default(),
            apps: Default::default(),
            audio: audio.map_or(kachel_ir::audio::Backend::None, kachel_ir::audio::Backend::Fake),
            real_audio,
            brightness: brightness.map_or(kachel_ir::brightness::Backend::None, kachel_ir::brightness::Backend::Fake),
            real_brightness,
            system: system
                .map_or(kachel_ir::system::Backend::None, |fake| kachel_ir::system::Backend::Fake(Box::new(fake))),
            real_system: false,
            clipboard: clipboard.map_or(kachel_ir::clipboard::Backend::None, kachel_ir::clipboard::Backend::Fake),
            clipboard_history: Default::default(),
            real_clipboard: false,
            idle: idle.map_or(kachel_ir::idle::Backend::None, kachel_ir::idle::Backend::Fake),
            idle_watches: Vec::new(),
            real_idle: false,
            keyboard: keyboard.map_or(kachel_ir::keyboard::Backend::None, kachel_ir::keyboard::Backend::Fake),
            real_keyboard: false,
            nightlight: match nightlight {
                Some(fake) => kachel_ir::nightlight::Carried {
                    backend: kachel_ir::nightlight::Backend::Fake(kachel_ir::nightlight::FakeNightlight::new(fake)),
                    wanted: None,
                },
                None => Default::default(),
            },
            real_nightlight,
            lock,
            http,
            real_http: false,
        },
    })
}

/// Reads the fake lock file of `--fake lock=FILE` (ADR 0117): `{"password": "...", "delay_ms": 200}`, the delay optional. Its
/// text is never in a message, and the password is wiped once the checker has it. A bad file is E0513.
fn read_fake_lock(file: &str) -> Result<kachel_ir::lock::Fake, Box<Diagnostic>> {
    #[derive(serde::Deserialize)]
    struct LockFile {
        password: String,
        #[serde(default)]
        delay_ms: i64,
    }
    let text = std::fs::read_to_string(file)
        .map_err(|e| Box::new(driver_error("E0513", format!("cannot read the fake lock file: {e}"), file)))?;
    let parsed = serde_json::from_str::<LockFile>(&text);
    wipe(text);
    // serde's message can repeat a value of the file, so the message is not given.
    let file_text = parsed.map_err(|_| {
        let message =
            "the fake lock file is `{\"password\": \"...\", \"delay_ms\": 200}` with a password string".to_string();
        Box::new(driver_error("E0513", message, file))
    })?;
    let fake = kachel_ir::lock::Fake::new(&file_text.password, file_text.delay_ms);
    wipe(file_text.password);
    Ok(fake)
}

/// Overwrites the bytes of `text` with zeros before the memory is freed (ADR 0119): a password does not stay where it was read.
fn wipe(mut text: String) {
    // SAFETY: zero bytes are valid UTF-8, so the string is valid while it is overwritten.
    let bytes = unsafe { text.as_mut_vec() };
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned byte of the vector.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

/// `kachel render PATH --component Name [--backend=jit|interp|both] [--props JSON] [--state PATH.NAME=JSON]... --size WxH
/// --out x.png [--scale N] [--background COLOR] [--fake SERVICE=FILE]... [--fake-log FILE] [--advance MS | --at DURATION]
/// [--settle] [--json]` (SPEC 11.2, ADR 0022, ADR 0067): `--at` renders the frame at a fake time (`150ms`, `2s`), its
/// transitions as they run; `--settle` runs the transitions until they end; `--advance MS` is `--at MSms`. Analyses the project like `run`, renders the component `Name` of its root package headless,
/// writes the PNG to `x.png` and the scene JSON to `x.json`. `--props` defaults to `{}`, `--background` to `#000000`.
/// `--backend` picks the evaluator of the runtime (ADR 0049, default `interp`); `both` renders on each and compares them
/// (ADR 0040). The render runs on one thread, whose stack depends on the backend (`render_stack`).
fn render_command(args: RenderArgs) -> ExitCode {
    let scale = args.scale.unwrap_or(1.0);
    let background = args.background.unwrap_or([0, 0, 0, 0xff]);
    let states: Vec<kachel_ui::StateInput> = args.state.iter().filter_map(|text| parse_state(text)).collect();
    // `--at` takes a duration: a bad one is E0010 once the arguments are read (below).
    let (at, bad_at) = match args.at.as_deref() {
        None => (None, None),
        Some(text) => match parse_duration(text) {
            Some(ms) => (Some(ms), None),
            None => (None, Some(text.to_string())),
        },
    };
    let advance = args.advance;
    let json = args.json;
    let backend = args.backend;
    let component = args.component;
    let props = args.props;
    let size = args.size;
    let out = args.out;
    let fakes = args.fake;
    let fake_log = args.fake_log;
    let real = args.real;
    let settle = args.settle;
    let path = args.path;

    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    if let Some(text) = bad_at {
        let message = format!("`--at` takes a duration such as `150ms` or `2s`, not `{text}`");
        report.diagnostics.push(driver_error("E0010", message, &path));
        print_report(&report, json);
        return ExitCode::from(1);
    }
    // `--advance MS` is `--at MSms`; `--at` and `--settle` need a fake clock, which starts at 0.
    let at = at.or(advance);
    let clock_ms = if at.is_none() && settle { Some(0) } else { at };
    let advance = clock_ms;
    let (backend, fallback) = default_backend(backend);
    let mut analysis = match analyse(&[path.as_str()], &mut report, Policy::Headless) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    shader_step(&mut analysis, &mut report);
    report.files_checked = analysis.files_checked;
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }

    let request = RenderRequest {
        path,
        component,
        props,
        states,
        size,
        out,
        scale,
        background,
        fakes,
        fake_log,
        real,
        advance,
        at,
        settle,
    };
    on_stack(render_stack(backend), move || render_run(analysis, request, backend, fallback, json, report))
}

/// Runs `f` on a thread with a stack of `size` bytes and returns its result. A panic of the thread (a bug) is passed on.
fn on_stack<T: Send + 'static>(size: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(size)
        .spawn(f)
        .expect("the render thread starts")
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// What `render_command` asks of a render: the paths and values of its flags.
struct RenderRequest {
    path: String,
    component: String,
    props: String,
    states: Vec<kachel_ui::StateInput>,
    size: (u32, u32),
    out: String,
    scale: f32,
    background: [u8; 4],
    fakes: Vec<String>,
    fake_log: Option<String>,
    /// The services connected to the real ones (`--real`).
    real: Vec<String>,
    /// The fake clock's start is 0 and it stops at this time when given (`--advance`, `--at`, `--settle`).
    advance: Option<i64>,
    /// The time the frame is rendered at, after the start (`--at`, `--advance`).
    at: Option<i64>,
    /// Whether the transitions run until they settle (`--settle`).
    settle: bool,
}

/// A duration of the command line: `150ms` or `2s`, never negative. Anything else is None.
fn parse_duration(text: &str) -> Option<i64> {
    let ms = match text.strip_suffix("ms") {
        Some(number) => number.parse::<i64>().ok()?,
        None => text.strip_suffix('s')?.parse::<i64>().ok()?.checked_mul(1000)?,
    };
    (ms >= 0).then_some(ms)
}

/// A `--state PATH.NAME=JSON` value: the path of the instance (its component, then `/` and the child names), the name of
/// its `state`, and the JSON text. The name is the part after the last `.` before the `=`.
fn parse_state(text: &str) -> Option<kachel_ui::StateInput> {
    let (target, json) = text.split_once('=')?;
    let (path, name) = target.rsplit_once('.')?;
    if path.is_empty() || name.is_empty() {
        return None;
    }
    Some(kachel_ui::StateInput { path: path.to_string(), name: name.to_string(), json: json.to_string() })
}

/// The entries of the JIT for a render: the body of every component and the defaults of its props, which a session calls
/// (ADR 0049).
fn component_entries(program: &Program) -> Vec<FnId> {
    program
        .components
        .iter()
        .flat_map(|c| std::iter::once(c.function).chain(c.props.iter().filter_map(|p| p.default)))
        .collect()
}

/// The errors that stop a render before any backend runs: the fake options, the size, the component and the props.
fn prepare(analysis: &Analysis, program: &Program, request: &RenderRequest) -> Result<(), Box<Diagnostic>> {
    fake_options(&request.fakes, &request.real, request.fake_log.as_deref(), request.advance, false)?;
    if request.size.0 == 0 || request.size.1 == 0 {
        let message = format!("`--size` needs two positive numbers, found {}x{}", request.size.0, request.size.1);
        return Err(Box::new(driver_error("E0010", message, &request.path)));
    }
    let component = component_of(analysis, program, request)?;
    kachel_ir::decode_props(program, component, &request.props)
        .map(|_| ())
        .map_err(|message| Box::new(driver_error("E0006", message, &request.path)))
}

/// The component of the request, in the root package (E0007).
fn component_of<'p>(
    analysis: &Analysis,
    program: &'p Program,
    request: &RenderRequest,
) -> Result<&'p kachel_ir::Component, Box<Diagnostic>> {
    let root = analysis.root.map(|r| &analysis.packages[r]);
    let function = root.and_then(|pkg| find_component(pkg, &request.component));
    function.and_then(|f| program.components.iter().find(|c| c.function == f)).ok_or_else(|| {
        Box::new(driver_error(
            "E0007",
            format!("no component `{}` in the root package", request.component),
            &request.path,
        ))
    })
}

/// Renders on the thread of the program (`on_stack`), with the backends `backend` asks for. The errors of the driver come
/// first, then a construct the JIT refuses (E0017): nothing runs before both are clear. `both` runs the interpreter and the
/// JIT and compares what each showed (E0018, ADR 0040); the interpreter's output is shown when they agree.
fn render_run(
    analysis: Analysis,
    request: RenderRequest,
    backend: Backend,
    fallback: bool,
    json: bool,
    mut report: Report,
) -> ExitCode {
    let program = lower(&analysis);
    if let Err(diagnostic) = prepare(&analysis, &program, &request) {
        report.diagnostics.push(*diagnostic);
        print_report(&report, json);
        return ExitCode::from(1);
    }
    // The JIT's code of the render. A construct it refuses is E0017, or on the default backend the warning W0011 and the
    // render goes on the interpreter (ADR 0059, point 2).
    let (compiled, instance) = match backend {
        Backend::Interp => (None, None),
        Backend::Jit | Backend::Both => match compile_render(&analysis, &program, &request) {
            Ok((code, instance)) => (Some(code), Some(instance)),
            Err(unsupported) if fallback => {
                fallback_warning(unsupported, json);
                (None, None)
            }
            Err(unsupported) => {
                report.diagnostics.push(jit_unsupported(unsupported));
                print_report(&report, json);
                return ExitCode::from(1);
            }
        },
    };
    match backend {
        Backend::Interp | Backend::Jit => {
            finish(attempt(&analysis, &program, &request, compiled, instance), &request, json, report)
        }
        Backend::Both => {
            let interp = attempt(&analysis, &program, &request, None, None);
            let jit = attempt(&analysis, &program, &request, compiled, instance);
            let (shown_interp, shown_jit) = (shown(&interp, json), shown(&jit, json));
            match render_difference(&shown_interp, &shown_jit) {
                None => finish(interp, &request, json, report),
                Some((message, difference)) => {
                    let mismatch = Mismatch::new(
                        message,
                        &request.path,
                        span_of("", 0..0),
                        difference,
                        captured_of(&shown_interp),
                        captured_of(&shown_jit),
                    );
                    print_mismatch(&mismatch, report.files_checked, json);
                    ExitCode::from(1)
                }
            }
        }
    }
}

/// The JIT's code of a render (ADR 0049): the compiled session and the instance of the component, or the construct the JIT
/// refuses. The component is called by its instance (70-D); a generic component has none until a use site makes one.
fn compile_render(
    analysis: &Analysis,
    program: &Program,
    request: &RenderRequest,
) -> Result<(kachel_jit::Compiled, usize), kachel_jit::JitError> {
    let mono = kachel_ir::monomorphize(program, &component_entries(program));
    let root =
        component_of(analysis, program, request).unwrap_or_else(|_| unreachable!("prepare checked the component"));
    let instance = mono.entry(root.function).ok_or_else(|| {
        let what = format!("a render of the generic component `{}`, which has no use site", root.name);
        let span = kachel_diag::span_of("", 0..0);
        kachel_jit::JitError::Unsupported { what, file: request.path.clone(), span }
    })?;
    let code = kachel_jit::Compiled::compile_session(&mono)?;
    // The tree names the instance as the compiled program does: the mono index plus `MONO_COMPONENT_BASE` (ADR 0110).
    Ok((code, kachel_ir::MONO_COMPONENT_BASE + instance))
}

/// What a render gave: driver diagnostics (a `--state` that cannot be set), a panic of the program's initialisation, or the
/// rendered component (with the panics that replaced components by error nodes, ADR 0023).
enum RenderOutcome {
    Driver(Vec<Diagnostic>),
    Panic(Panic),
    Rendered(kachel_ui::Rendered),
}

/// One backend's render: the program's output (what it wrote to stderr), and the outcome.
struct Attempt {
    output: Vec<u8>,
    outcome: RenderOutcome,
}

/// Renders once: on the interpreter when `compiled` is `None`, otherwise on the JIT with the compiled program and the
/// instance of the component (`instance`).
fn attempt(
    analysis: &Analysis,
    program: &Program,
    request: &RenderRequest,
    compiled: Option<kachel_jit::Compiled>,
    instance: Option<usize>,
) -> Attempt {
    let mut output = Vec::new();
    let outcome = render_once(analysis, program, request, compiled, instance, &mut output);
    Attempt { output, outcome }
}

fn render_once(
    analysis: &Analysis,
    program: &Program,
    request: &RenderRequest,
    compiled: Option<kachel_jit::Compiled>,
    instance: Option<usize>,
    output: &mut Vec<u8>,
) -> RenderOutcome {
    let component = match component_of(analysis, program, request) {
        Ok(component) => component,
        Err(diagnostic) => return RenderOutcome::Driver(vec![*diagnostic]),
    };
    let given = match kachel_ir::decode_props(program, component, &request.props) {
        Ok(given) => given,
        Err(message) => return RenderOutcome::Driver(vec![driver_error("E0006", message, &request.path)]),
    };
    let fakes = match fake_options(&request.fakes, &request.real, request.fake_log.as_deref(), request.advance, false) {
        Ok(fakes) => fakes,
        Err(diagnostic) => return RenderOutcome::Driver(vec![*diagnostic]),
    };
    let options = kachel_ui::Options {
        scale: request.scale,
        background: request.background,
        at: request.at,
        settle: request.settle,
        reduced: kachel_ui::reduced_from_env(),
    };
    let (clock, services) = (fakes.clock, fakes.services);
    let rendered = match compiled {
        None => kachel_ui::render(
            program,
            component,
            instance,
            given,
            &request.states,
            request.size,
            options,
            move |program| Runtime::with_niri(program, output, clock, services),
        ),
        Some(compiled) => kachel_ui::render(
            program,
            component,
            instance,
            given,
            &request.states,
            request.size,
            options,
            move |program| {
                Runtime::with_evaluator(program, clock, services, move |state| {
                    Box::new(kachel_jit::JitEvaluator::new(compiled, program, output, state))
                })
            },
        ),
    };
    match rendered {
        Ok(rendered) => RenderOutcome::Rendered(rendered),
        Err(kachel_ui::RenderError::Panic(panic)) => RenderOutcome::Panic(panic),
        Err(kachel_ui::RenderError::Renderer(e)) => {
            RenderOutcome::Driver(vec![driver_error(e.code(), e.message(), &request.path)])
        }
        Err(kachel_ui::RenderError::State(e)) => {
            RenderOutcome::Driver(vec![driver_error(e.code, e.message, &request.path)])
        }
        Err(kachel_ui::RenderError::Clock(message)) => {
            RenderOutcome::Driver(vec![driver_error("E0014", message, &request.path)])
        }
        Err(kachel_ui::RenderError::Settle) => RenderOutcome::Driver(vec![driver_error(
            "E0032",
            "the animations did not settle within 60 s".into(),
            &request.path,
        )]),
    }
}

/// Shows an attempt the way `kachel render` shows a render without `both`: the program's output and its panics on stderr,
/// the PNG and the scene JSON written to the files of the request. Returns the exit code.
fn finish(attempt: Attempt, request: &RenderRequest, json: bool, mut report: Report) -> ExitCode {
    let _ = std::io::stderr().write_all(&attempt.output);
    match attempt.outcome {
        RenderOutcome::Driver(diagnostics) => {
            report.diagnostics.extend(diagnostics);
            print_report(&report, json);
            ExitCode::from(1)
        }
        RenderOutcome::Panic(panic) => {
            print_panic(&panic, json);
            ExitCode::from(101)
        }
        RenderOutcome::Rendered(rendered) => {
            // A component that panicked is an error node in the output; the panic is still reported (ADR 0023).
            for panic in &rendered.panics {
                print_panic(panic, json);
            }
            let scene_path = std::path::Path::new(&request.out).with_extension("json");
            let written = std::fs::write(&request.out, &rendered.png)
                .and_then(|_| std::fs::write(&scene_path, scene_text(&rendered.scene)));
            match written {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error[E0022]: cannot write an output file: {e}");
                    ExitCode::from(1)
                }
            }
        }
    }
}

/// The scene as `kachel render` writes it to `x.json`: pretty JSON with a line break at the end.
fn scene_text(scene: &serde_json::Value) -> String {
    serde_json::to_string_pretty(scene).expect("the scene is JSON") + "\n"
}

/// What a render showed, as `both` compares it (ADR 0040): its stderr (the program's output, then its panics, or the
/// driver's report), its exit code, its scene JSON and its PNG.
struct Shown {
    stderr: String,
    exit: u8,
    scene: String,
    png: Vec<u8>,
}

fn shown(attempt: &Attempt, json: bool) -> Shown {
    let mut stderr = String::from_utf8_lossy(&attempt.output).into_owned();
    match &attempt.outcome {
        RenderOutcome::Driver(diagnostics) => {
            let report = Report { diagnostics: diagnostics.clone(), files_checked: 0 };
            stderr.push_str(&report_to_text(&report));
            Shown { stderr, exit: 1, scene: String::new(), png: Vec::new() }
        }
        RenderOutcome::Panic(panic) => {
            stderr.push_str(&panic_text(panic, json));
            Shown { stderr, exit: 101, scene: String::new(), png: Vec::new() }
        }
        RenderOutcome::Rendered(rendered) => {
            for panic in &rendered.panics {
                stderr.push_str(&panic_text(panic, json));
            }
            Shown { stderr, exit: 0, scene: scene_text(&rendered.scene), png: rendered.png.clone() }
        }
    }
}

/// The two sides of a render as a mismatch shows them (ADR 0040): the scene JSON is the stdout of the side.
fn captured_of(shown: &Shown) -> Captured {
    Captured { stdout: shown.scene.clone(), stderr: shown.stderr.clone(), exit: shown.exit }
}

/// The first difference between two renders (E0018): the stderr, the exit code, the scene JSON, then the PNG at its first
/// differing pixel. Returns the message of the diagnostic and the difference.
fn render_difference(interp: &Shown, jit: &Shown) -> Option<(String, Difference)> {
    let by_line = |difference: Difference| {
        (format!("the interpreter and the JIT differ on {} at line {}", difference.stream, difference.line), difference)
    };
    if let Some(difference) = text_difference("stderr", &interp.stderr, &jit.stderr) {
        return Some(by_line(difference));
    }
    if let Some(difference) = exit_difference(interp.exit, jit.exit) {
        return Some(by_line(difference));
    }
    if let Some(difference) = text_difference("scene", &interp.scene, &jit.scene) {
        return Some(by_line(difference));
    }
    if interp.png == jit.png {
        return None;
    }
    Some(match kachel_render::first_pixel_difference(&interp.png, &jit.png) {
        Some(pixel) => (
            format!("the interpreter and the JIT differ on png at pixel ({}, {})", pixel.x, pixel.y),
            Difference {
                stream: "png",
                line: pixel.y as usize + 1,
                interp: Some(format!("pixel ({}, {}) is {:?}", pixel.x, pixel.y, pixel.interp)),
                jit: Some(format!("pixel ({}, {}) is {:?}", pixel.x, pixel.y, pixel.jit)),
            },
        ),
        None => (
            "the interpreter and the JIT differ on png (the bytes differ)".to_string(),
            Difference {
                stream: "png",
                line: 1,
                interp: Some(format!("{} bytes", interp.png.len())),
                jit: Some(format!("{} bytes", jit.png.len())),
            },
        ),
    })
}

/// The global id of the component `name` of a package (`pub` or not), if it has one.
fn find_component(pkg: &kachel_sema::CheckedPackage, name: &str) -> Option<usize> {
    let mut g = pkg.item_base;
    for file in &pkg.files {
        for item in &file.file.items {
            if let kachel_syntax::ast::Item::Fn(f) = item {
                if f.component.is_some() && f.name.name == name {
                    return Some(g);
                }
            }
            g += 1;
        }
    }
    None
}

/// `WxH` in logical pixels. Zero is parsed here and refused by `render_command` (E0010).
fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once('x')?;
    Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
}

/// A driver diagnostic (E00xx) for the file or argument `file`.
fn driver_error(code: &str, message: String, file: &str) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        severity: Severity::Error,
        message,
        file: file.into(),
        span: span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

/// The stack of the interpreter's thread: `run`, `test` and the interpreter's render (`BIG_STACK`).
const BIG_STACK: usize = 512 << 20;

/// The stack of the thread of a render (ADR 0049): the interpreter's, as for `run`, for `interp` and for `both` (which runs
/// the interpreter too); the JIT's program stack for `jit`. The thread is one per runtime, whatever the backend.
fn render_stack(backend: Backend) -> usize {
    match backend {
        Backend::Jit => kachel_jit::PROGRAM_STACK,
        Backend::Interp | Backend::Both => BIG_STACK,
    }
}

/// Runs `f` on a thread with a 512 MiB stack and returns its result. A panic of the thread (a bug) is passed on.
fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(BIG_STACK)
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
fn test_command(args: TestArgs) -> ExitCode {
    let json = args.json;
    let backend = args.backend;
    let filter = args.filter.unwrap_or_default();
    let path = args.path.unwrap_or_else(|| ".".to_string());
    let path = path.as_str();

    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    let (backend, fallback) = default_backend(backend);
    let mut analysis = match analyse(&[path], &mut report, Policy::Headless) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    shader_step(&mut analysis, &mut report);
    report.files_checked = analysis.files_checked;
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }

    match on_big_stack(move || run_tests(&analysis, &filter, backend, fallback, json)) {
        Ok(TestsOutcome::Runs(runs)) => print_test_runs(&runs, json),
        Ok(TestsOutcome::Differ(mismatch)) => {
            print_mismatch(&mismatch, report.files_checked, json);
            ExitCode::from(1)
        }
        Err(diagnostic) => {
            report.diagnostics.push(*diagnostic);
            print_report(&report, json);
            ExitCode::from(1)
        }
    }
}

/// The outcome of `kachel test`: the results of the selected tests, or the first test on which the backends differ (ADR 0040).
enum TestsOutcome {
    Runs(Vec<TestRun>),
    Differ(Box<Mismatch>),
}

/// Runs the tests of the program whose names contain `filter`. Lowering and running happen on the big stack. With the
/// JIT the selected tests are compiled first: an unsupported construct is E0017 before any test runs, or with `fallback`
/// (no `--backend` flag, ADR 0059) the warning W0011 and the tests run on the interpreter. With `both` the tests run on the
/// interpreter and on the JIT, and their results are compared test by test (ADR 0040).
fn run_tests(
    analysis: &Analysis,
    filter: &str,
    backend: Backend,
    fallback: bool,
    json: bool,
) -> Result<TestsOutcome, Box<Diagnostic>> {
    let program = lower(analysis);
    let selected: Vec<&kachel_ir::Test> = program.tests.iter().filter(|t| t.name.contains(filter)).collect();
    let compiled = if backend == Backend::Interp {
        None
    } else {
        let entries: Vec<FnId> = selected.iter().map(|t| t.function).collect();
        let mono = kachel_ir::monomorphize(&program, &entries);
        match kachel_jit::Compiled::compile(&mono) {
            Ok(compiled) => Some(compiled),
            Err(unsupported) if fallback => {
                fallback_warning(unsupported, json);
                None
            }
            Err(unsupported) => return Err(Box::new(jit_unsupported(unsupported))),
        }
    };
    // Without compiled code the tests run on the interpreter, also when the JIT was the default and fell back.
    let interp_runs = (backend != Backend::Jit || compiled.is_none()).then(|| run_each(&program, &selected, None));
    let jit_runs = compiled.as_ref().map(|compiled| run_each(&program, &selected, Some(compiled)));
    match (interp_runs, jit_runs) {
        (Some(interp), Some(jit)) => Ok(compare_tests(interp, jit)),
        (Some(runs), None) | (None, Some(runs)) => Ok(TestsOutcome::Runs(runs)),
        (None, None) => unreachable!("one backend runs the tests"),
    }
}

/// Runs the selected tests on one backend: the interpreter when `compiled` is `None`, otherwise the compiled program.
fn run_each(program: &Program, selected: &[&kachel_ir::Test], compiled: Option<&kachel_jit::Compiled>) -> Vec<TestRun> {
    selected
        .iter()
        .map(|test| {
            let mut out = Vec::new();
            let start = Instant::now();
            let result = match compiled {
                Some(compiled) => compiled.run(test.function, &mut out),
                None => run(program, test.function, &mut out),
            };
            TestRun {
                name: test.name.clone(),
                file: test.file.clone(),
                span: test.span,
                duration_ms: start.elapsed().as_millis() as u64,
                panic: result.err(),
                output: String::from_utf8_lossy(&out).into_owned(),
            }
        })
        .collect()
}

/// The first test on which the two backends differ, in test order (ADR 0040). The difference names the test's line in
/// the human report of `kachel test`. Without a difference the interpreter's results are the results.
fn compare_tests(interp: Vec<TestRun>, jit: Vec<TestRun>) -> TestsOutcome {
    let mut line = 1;
    for (interp_run, jit_run) in interp.iter().zip(&jit) {
        let (interp_side, jit_side) = (test_captured(interp_run), test_captured(jit_run));
        if interp_side != jit_side {
            let difference = Difference {
                stream: "test",
                line,
                interp: Some(test_record(&interp_side)),
                jit: Some(test_record(&jit_side)),
            };
            let message = format!("the interpreter and the JIT differ on test `{}` at line {line}", interp_run.name);
            let mismatch = Mismatch::new(message, &interp_run.file, interp_run.span, difference, interp_side, jit_side);
            return TestsOutcome::Differ(Box::new(mismatch));
        }
        line += report_lines(interp_run);
    }
    TestsOutcome::Runs(interp)
}

/// What a test did, as the captured run of a backend: its output, its panic (one line on stderr), and 0 (pass) or 1 (fail).
fn test_captured(run: &TestRun) -> Captured {
    let (stderr, exit) = match &run.panic {
        None => (String::new(), 0),
        Some(panic) => (format!("panic[{}]: {}\n", panic.code, panic.message), 1),
    };
    Captured { stdout: run.output.clone(), stderr, exit }
}

/// A test's captured run as one line, for the notes of a mismatch of `test`.
fn test_record(captured: &Captured) -> String {
    format!("exit {}; stdout {:?}; stderr {:?}", captured.exit, captured.stdout, captured.stderr)
}

/// How many lines a test takes in the human report of `kachel test`: its status line, and its panic and frames.
fn report_lines(run: &TestRun) -> usize {
    run.panic.as_ref().map_or(1, |panic| 2 + panic.stack.len())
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
fn annotate(args: AnnotateArgs) -> ExitCode {
    let pub_only = args.pub_only;
    let dry_run = args.dry_run;
    let json = args.json;
    let path = args.path.as_str();

    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    // The annotations are among what only queries read, so this analysis makes them.
    let mut analysis = match analyse_keeping(&[path], &mut report, Policy::Machine, &mut Cache::default()) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    finish_report(&mut analysis, &mut report);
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
                insertions.push(Insertion { file: (p, annotation.file), offset: *offset, text: text.clone() });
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
                Edit { file: file.path.clone(), span: span_of(&file.text, i.offset..i.offset), text: i.text.clone() }
            })
            .collect();
        if json {
            println!("{}", to_json_line(&AnnotateOut { edits, functions }));
        } else {
            for edit in &edits {
                println!("{}:{}:{}: insert {:?}", edit.file, edit.span.start.line, edit.span.start.col, edit.text);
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
            eprintln!("error[E0022]: cannot write an output file: {}: {e}", file.path);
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
    kachel_ir::logged_eprint!("{}", panic_text(panic, json));
}

/// A panic as `kachel run` writes it to stderr: one JSON line, or the message and the frames (with line breaks).
fn panic_text(panic: &Panic, json: bool) -> String {
    if json {
        format!("{}\n", to_json_line(&PanicLine { panic }))
    } else {
        let mut text = format!("panic[{}]: {}\n", panic.code, panic.message);
        for frame in &panic.stack {
            text.push_str(&format!(
                "  at {} ({}:{}:{})\n",
                frame.function, frame.file, frame.span.start.line, frame.span.start.col
            ));
        }
        text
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

/// A diagnostic of a query argument (E0001 for a file or package that is not there, or outside the root).
fn query_error(code: &str, message: String, file: &str) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        severity: Severity::Error,
        message,
        file: file.into(),
        span: span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

/// Prints the diagnostics of a failed query (JSON with `--json`) and gives exit code 1.
fn query_failed(diagnostics: Vec<Diagnostic>, json: bool) -> ExitCode {
    let report = Report { diagnostics, files_checked: 0 };
    print_report(&report, json);
    ExitCode::from(1)
}

/// The `refs` answer as printed: the symbol is `null` where there is no name at the position.
#[derive(Serialize)]
struct ReferencesOut {
    symbol: Option<Definition>,
    references: Vec<Reference>,
}

/// `kachel query type-at|defs|refs|complete FILE:LINE:COL`, `kachel query rename FILE:LINE:COL NAME` and `kachel query symbols PATH` (SPEC 11.1, ADR 0010). The project
/// is the directory `--root` (default: the current directory); every package under it is analysed, and the queries
/// answer for the packages that were checked, even when the project has errors (those are not printed).
fn query_command(args: QueryArgs) -> ExitCode {
    let json = args.json;
    let root_path = PathBuf::from(&args.root);
    if !root_path.is_dir() {
        return query_failed(vec![query_error("E0001", "file not found".into(), &args.root)], json);
    }
    match args.question {
        Question::TypeAt { position } => query_at("type-at", &position, &root_path, json),
        Question::Defs { position } => query_at("defs", &position, &root_path, json),
        Question::Refs { position } => query_at("refs", &position, &root_path, json),
        Question::Complete { position } => query_at("complete", &position, &root_path, json),
        Question::Rename { position, name } => query_rename(&position, &name, &root_path, json),
        Question::Symbols { path } => query_symbols(&path, &root_path, json),
    }
}

/// The analysis of the project under `root`, with its diagnostics left out. An I/O error ends the command.
fn project(root: &Path) -> Result<Analysis, ExitCode> {
    match kachel_sema::analyze(&[Arg { display: String::new(), path: root.to_path_buf() }]) {
        Ok(analysis) => Ok(analysis),
        Err(e) => {
            eprintln!("error[E0023]: cannot read a project directory: {e}");
            Err(ExitCode::from(1))
        }
    }
}

/// The file and the byte offset of a `FILE:LINE:COL` argument, which must be in a file under `root`.
fn position_argument(argument: &str, root: &PathBuf) -> Result<(PathBuf, usize), Diagnostic> {
    let (file, pos) = query::parse_position(argument)?;
    let path = PathBuf::from(&file);
    let text = std::fs::read_to_string(&path).map_err(|_| file_not_found(&file))?;
    if !under_root(&path, root) {
        return Err(query_error("E0001", "file is outside the project root".into(), &file));
    }
    let offset = query::offset_of(&file, &text, pos)?;
    Ok((path, offset))
}

/// The answer of `rename`: the edits, by file and position.
#[derive(Serialize)]
struct RenameOut {
    edits: Vec<Edit>,
}

/// `rename FILE:LINE:COL NAME` (#210): the edits of a rename, or the refusal with exit code 1. No file is changed.
fn query_rename(argument: &str, name: &str, root: &PathBuf, json: bool) -> ExitCode {
    let (path, offset) = match position_argument(argument, root) {
        Ok(found) => found,
        Err(diagnostic) => return query_failed(vec![diagnostic], json),
    };
    let args = [Arg { display: String::new(), path: root.clone() }];
    let (analysis, diagnostics) = match lsp::project::analyse_args(&args, &Overlay::default()) {
        Ok(result) => result,
        Err(reason) => {
            eprintln!("error[E0023]: cannot read a project directory: {reason}");
            return ExitCode::from(1);
        }
    };
    let q = Query::new(&analysis);
    let refused = |code: &str, message: String| {
        let mut diagnostic = query_error(code, message, &path.display().to_string());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        diagnostic.span = span_of(&text, offset..offset);
        query_failed(vec![diagnostic], json)
    };
    let Some(at) = q.locate(&path) else {
        return refused("E0038", "there is no name to rename here: the file is in no package of the project".into());
    };
    let recheck = |texts| lsp::project::analyse_args(&args, &overlay_of(Overlay::default(), texts));
    match q.rename(at, offset, name, &diagnostics, recheck) {
        Err(refusal) => refused(refusal.code, refusal.message),
        Ok(edits) => {
            let edit = |e: &RenameEdit| Edit {
                file: q.path(e.file).to_string(),
                span: span_of(q.source(e.file), e.span.clone()),
                text: e.text.clone(),
            };
            let out = RenameOut { edits: edits.iter().map(edit).collect() };
            print_answer(&out, json, |out| {
                if out.edits.is_empty() {
                    return "no edits: this is the name already\n".to_string();
                }
                let line = |(e, r): (&Edit, &RenameEdit)| {
                    let old = &q.source(r.file)[r.span.clone()];
                    format!("{}:{}-{} `{old}` -> `{}`\n", e.file, pos_text(e.span.start), pos_text(e.span.end), e.text)
                };
                out.edits.iter().zip(&edits).map(line).collect()
            })
        }
    }
}

/// `overlay` with the texts of a rename in place of the files.
pub(crate) fn overlay_of(mut overlay: Overlay, texts: Vec<(PathBuf, String)>) -> Overlay {
    for (path, text) in texts {
        overlay.insert(&path, text);
    }
    overlay
}

/// `type-at`, `defs`, `refs` and `complete` at one `FILE:LINE:COL`.
fn query_at(sub: &str, argument: &str, root: &PathBuf, json: bool) -> ExitCode {
    let (path, offset) = match position_argument(argument, root) {
        Ok(found) => found,
        Err(diagnostic) => return query_failed(vec![diagnostic], json),
    };
    let analysis = match project(root) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    let q = Query::new(&analysis);
    // A file outside the packages of the project has no answers: they are empty, not errors.
    let at: Option<FileRef> = q.locate(&path);
    match (sub, at) {
        ("type-at", Some(at)) => print_answer(&q.type_at(at, offset), json, type_text),
        ("type-at", None) => print_answer(&TypeAt { ty: None, kind: None, span: None }, json, type_text),
        ("defs", Some(at)) => {
            let definitions = q.defs(at, offset);
            print_answer(&DefsOut { definitions: &definitions }, json, |_| defs_text(&definitions))
        }
        ("complete", at) => {
            let completions = at.map(|at| q.complete(at, offset)).unwrap_or_default();
            print_answer(&CompletionsOut { completions: &completions }, json, |_| completions_text(&completions))
        }
        ("defs", None) => print_answer(&DefsOut { definitions: &[] }, json, |_| defs_text(&[])),
        _ => {
            let answer = at.and_then(|at| q.refs(at, offset));
            let out = match answer {
                Some(r) => ReferencesOut { symbol: Some(r.symbol), references: r.references },
                None => ReferencesOut { symbol: None, references: Vec::new() },
            };
            print_answer(&out, json, refs_text)
        }
    }
}

#[derive(Serialize)]
struct DefsOut<'a> {
    definitions: &'a [Definition],
}

#[derive(Serialize)]
struct CompletionsOut<'a> {
    completions: &'a [Completion],
}

/// Prints an answer as one line of JSON, or as the text form.
fn print_answer<T: Serialize>(value: &T, json: bool, text: impl FnOnce(&T) -> String) -> ExitCode {
    if json {
        println!("{}", to_json_line(value));
    } else {
        print!("{}", text(value));
    }
    ExitCode::SUCCESS
}

/// A position as `LINE:COL`.
fn pos_text(pos: Pos) -> String {
    format!("{}:{}", pos.line, pos.col)
}

fn type_text(answer: &TypeAt) -> String {
    match (&answer.ty, &answer.span) {
        (Some(ty), Some(span)) => format!(
            "{ty} ({} at {}-{})\n",
            answer.kind.unwrap_or("expression"),
            pos_text(span.start),
            pos_text(span.end)
        ),
        _ => "no expression or pattern here\n".to_string(),
    }
}

fn defs_text(definitions: &[Definition]) -> String {
    if definitions.is_empty() {
        return "no definition here\n".to_string();
    }
    definitions.iter().map(definition_line).collect()
}

/// One line per name: its kind, its signature (or the name alone), and the first line of its doc.
fn completions_text(completions: &[Completion]) -> String {
    if completions.is_empty() {
        return "no completion here\n".to_string();
    }
    let line = |c: &Completion| {
        // The signature of an item starts with its keyword, that of a local with its name. Another one follows the name.
        let shown = match &c.signature {
            Some(signature) if signature.starts_with(&format!("{} ", c.kind)) => signature.clone(),
            Some(signature) if signature.starts_with(&c.name) => format!("{} {signature}", c.kind),
            Some(signature) => format!("{} {} ({signature})", c.kind, c.name),
            None => format!("{} {}", c.kind, c.name),
        };
        let doc = c.doc.as_deref().and_then(|d| d.lines().next()).map(|d| format!("  -- {d}")).unwrap_or_default();
        format!("{shown}{}{doc}\n", if c.required { " (required)" } else { "" })
    };
    completions.iter().map(line).collect()
}

fn definition_line(d: &Definition) -> String {
    match (&d.file, &d.span) {
        (Some(file), Some(span)) => format!("{} {} at {file}:{}\n", d.kind, d.name, pos_text(span.start)),
        _ => format!("{} {} (standard intrinsic, no source)\n", d.kind, d.name),
    }
}

fn refs_text(out: &ReferencesOut) -> String {
    let Some(symbol) = &out.symbol else {
        return "no symbol here\n".to_string();
    };
    let mut text = definition_line(symbol);
    for r in &out.references {
        text.push_str(&format!("  {}:{}\n", r.file, pos_text(r.span.start)));
    }
    text
}

/// Whether `path` lies under the project root.
fn under_root(path: &PathBuf, root: &PathBuf) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(root)) {
        (Ok(p), Ok(r)) => p.starts_with(r),
        _ => false,
    }
}

/// Whether `path` names an embedded package: a standard one (`std/...`) or a built-in service (`kachel/...`).
fn is_embedded(path: &str) -> bool {
    path.starts_with("std/") || path.starts_with("kachel/")
}

/// `symbols PATH`: the packages under PATH (a directory, or a file for its package) or a standard package (`std/...`).
fn query_symbols(path: &str, root: &PathBuf, json: bool) -> ExitCode {
    #[allow(clippy::type_complexity)]
    let (analysis, include): (Analysis, Box<dyn Fn(&str) -> bool>) = if is_embedded(path) {
        let analysis = match analyze_std(path) {
            Ok(analysis) => analysis,
            Err(e) => {
                eprintln!("error[E0023]: cannot read a project directory: {e}");
                return ExitCode::from(1);
            }
        };
        let wanted = path.to_string();
        (analysis, Box::new(move |name: &str| name == wanted))
    } else {
        let target = PathBuf::from(path);
        if !target.exists() {
            return query_failed(vec![file_not_found(path)], json);
        }
        if !under_root(&target, root) {
            return query_failed(vec![query_error("E0001", "path is outside the project root".into(), path)], json);
        }
        let analysis = match project(root) {
            Ok(analysis) => analysis,
            Err(code) => return code,
        };
        let canonical_root = std::fs::canonicalize(root).unwrap_or_default();
        let canonical = std::fs::canonicalize(&target).unwrap_or_default();
        let dir =
            if target.is_dir() { canonical.clone() } else { canonical.parent().map(PathBuf::from).unwrap_or_default() };
        let rel = dir
            .strip_prefix(&canonical_root)
            .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
            .unwrap_or_default();
        let is_dir = target.is_dir();
        let include: Box<dyn Fn(&str) -> bool> = Box::new(move |name: &str| {
            if is_dir {
                rel.is_empty() || name == rel || name.starts_with(&format!("{rel}/"))
            } else {
                name == rel
            }
        });
        (analysis, include)
    };
    let q = Query::new(&analysis);
    let symbols: Vec<Symbol> = q.symbols(&*include);
    if is_embedded(path) && symbols.is_empty() {
        return query_failed(vec![query_error("E0001", format!("no standard package `{path}`"), path)], json);
    }
    #[derive(Serialize)]
    struct SymbolsOut<'a> {
        symbols: &'a [Symbol],
    }
    print_answer(&SymbolsOut { symbols: &symbols }, json, |out| {
        out.symbols
            .iter()
            .map(|s| {
                let qualified = if s.package.is_empty() { s.name.clone() } else { format!("{}.{}", s.package, s.name) };
                let mut text =
                    format!("{} {} {qualified}: {}\n", s.visibility, s.kind, s.ty.clone().unwrap_or_default());
                // The doc comment stands below its item, indented.
                for line in s.doc.iter().flat_map(|doc| doc.lines()) {
                    text.push_str(format!("  {line}").trim_end());
                    text.push('\n');
                }
                text
            })
            .collect()
    })
}

/// `kachel doc [PKG[.NAME] | guides | guide NAME] [--json]` (ADR 0061): the reference of the embedded packages, built on
/// their doc comments, and the feature guides of `docs/guides/`. Without an argument it lists the packages with the first
/// sentence of their doc; `PKG` prints the package doc and every `pub` item (its signature and doc); `PKG.NAME` prints
/// that item. `guides` lists the guides, `guide NAME` prints one. Unknown packages and items are E0027, unknown guides E0031.
fn doc_command(args: DocArgs) -> ExitCode {
    let json = args.json;
    let operands: Vec<&str> = args.operands.iter().map(String::as_str).collect();
    match operands.as_slice() {
        [] => doc_list(json),
        ["guides"] => guides_list(json),
        ["guide", name] => guide_show(name, json),
        ["guide"] => {
            cli::usage("doc", ErrorKind::MissingRequiredArgument, "`guide` needs the NAME of a guide: `doc guide NAME`")
        }
        [target] => doc_target(target, json),
        _ => {
            cli::usage("doc", ErrorKind::TooManyValues, "too many arguments: `doc [PKG[.NAME] | guides | guide NAME]`")
        }
    }
}

/// A guide's text without the HTML comment that may start it (`docs/LANGUAGE.md` has one): the title line comes first.
fn without_top_comment(text: &str) -> &str {
    match text.strip_prefix("<!--") {
        Some(rest) => rest.split_once("-->").map_or(text, |(_, after)| after.trim_start_matches('\n')),
        None => text,
    }
}

/// The first paragraph after the `# Title` line of a guide, as one sentence (see `summary_of`).
fn guide_summary(text: &str) -> String {
    let body = without_top_comment(text).split_once('\n').map_or("", |(_, rest)| rest);
    let paragraph = body.trim_start().split("\n\n").next().unwrap_or("");
    summary_of(paragraph)
}

#[derive(Serialize)]
struct GuideSummary {
    name: String,
    summary: String,
}

#[derive(Serialize)]
struct GuideList {
    guides: Vec<GuideSummary>,
}

/// `kachel doc guides`: one line per guide, `NAME  SUMMARY`, in the order of `guides::GUIDES`.
fn guides_list(json: bool) -> ExitCode {
    let guides: Vec<GuideSummary> = guides::GUIDES
        .iter()
        .map(|(name, text)| GuideSummary { name: name.to_string(), summary: guide_summary(text) })
        .collect();
    let width = guides.iter().map(|g| g.name.len()).max().unwrap_or(0) + 2;
    print_answer(&GuideList { guides }, json, |out| {
        out.guides.iter().map(|g| format!("{:<width$}{}\n", g.name, g.summary)).collect()
    })
}

#[derive(Serialize)]
struct GuideText<'a> {
    name: &'a str,
    summary: String,
    text: &'a str,
}

/// `kachel doc guide NAME [--json]`: the Markdown of the guide as embedded. An unknown name is E0031.
fn guide_show(name: &str, json: bool) -> ExitCode {
    match guides::GUIDES.iter().find(|(guide, _)| *guide == name) {
        Some((guide, text)) => {
            let text = without_top_comment(text);
            let answer = GuideText { name: guide, summary: guide_summary(text), text };
            print_answer(&answer, json, |a| a.text.to_string())
        }
        None => {
            let names: Vec<&str> = guides::GUIDES.iter().map(|(guide, _)| *guide).collect();
            let mut diagnostic = query_error("E0031", "no such guide for kachel doc".into(), name);
            diagnostic.notes.push(format!("the guides are: {}", names.join(", ")));
            query_failed(vec![diagnostic], json)
        }
    }
}

/// The analysis of one embedded package and what it imports.
fn analyze_embedded(package: &str) -> Result<Analysis, ExitCode> {
    analyze_std(package).map_err(|e| {
        eprintln!("error[E0023]: cannot read a project directory: {e}");
        ExitCode::from(1)
    })
}

/// The first sentence of a package doc: its lines joined by spaces, up to the first `.` that ends a word.
fn summary_of(doc: &str) -> String {
    let flat = doc.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let end = flat
        .char_indices()
        .find(|&(i, c)| c == '.' && flat[i + 1..].chars().next().is_none_or(char::is_whitespace))
        .map_or(flat.len(), |(i, _)| i + 1);
    flat[..end].to_string()
}

#[derive(Serialize)]
struct PackageSummary {
    name: String,
    summary: String,
}

#[derive(Serialize)]
struct PackageList {
    packages: Vec<PackageSummary>,
}

/// `kachel doc`: one line per embedded package, `NAME  SUMMARY`, sorted by name.
fn doc_list(json: bool) -> ExitCode {
    let mut packages = Vec::new();
    for package in kachel_std::PACKAGES {
        let analysis = match analyze_embedded(package.path) {
            Ok(analysis) => analysis,
            Err(code) => return code,
        };
        let doc = Query::new(&analysis).package_doc(package.path).unwrap_or_default();
        packages.push(PackageSummary { name: package.path.to_string(), summary: summary_of(&doc) });
    }
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    let width = packages.iter().map(|p| p.name.len()).max().unwrap_or(0) + 2;
    print_answer(&PackageList { packages }, json, |out| {
        let mut text: String = out.packages.iter().map(|p| format!("{:<width$}{}\n", p.name, p.summary)).collect();
        text.push_str("The feature guides: `kachel doc guides` lists them, `kachel doc guide NAME` prints one, such as `kachel doc guide language`.\n");
        text
    })
}

/// The text of one item: its signature line, then its doc indented by two spaces. Empty doc lines stay empty.
fn item_text(item: &Symbol) -> String {
    let signature = item
        .signature
        .clone()
        .unwrap_or_else(|| format!("{} {}: {}", item.kind, item.name, item.ty.clone().unwrap_or_default()));
    let mut out = format!("{signature}\n");
    for line in item.doc.as_deref().unwrap_or("").lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&format!("  {line}\n"));
        }
    }
    // A function of `std/math` says whether a shader function runs it on the GPU (ADR 0083, M8-08).
    if let Some(gpu) = item.gpu {
        let answer = if gpu { "yes" } else { "no" };
        out.push_str(&format!("  runs on the GPU in a shader function: {answer}\n"));
    }
    out
}

#[derive(Serialize)]
struct PackageDoc<'a> {
    package: &'a str,
    doc: &'a str,
    items: &'a [Symbol],
}

#[derive(Serialize)]
struct ItemDoc<'a> {
    package: &'a str,
    item: &'a Symbol,
}

/// `kachel doc PKG` or `kachel doc PKG.NAME`.
fn doc_target(target: &str, json: bool) -> ExitCode {
    let (package, name) = match target.split_once('.') {
        Some((package, name)) => (package, Some(name)),
        None => (target, None),
    };
    let unknown =
        || query_failed(vec![query_error("E0027", "no such package or item for kachel doc".into(), target)], json);
    if !kachel_std::PACKAGES.iter().any(|p| p.path == package) {
        return unknown();
    }
    let analysis = match analyze_embedded(package) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    let query = Query::new(&analysis);
    let doc = query.package_doc(package).unwrap_or_default();
    // The `pub` items in source order; enum variants are part of their enum and have no doc of their own.
    let items: Vec<Symbol> = query
        .symbols(&|path: &str| path == package)
        .into_iter()
        .filter(|s| s.visibility == "pub" && s.kind != "variant")
        .collect();
    match name {
        None => {
            let mut text = String::new();
            let mut lines = doc.lines();
            text.push_str(&format!("{package}: {}\n", lines.next().unwrap_or("")));
            for line in lines {
                text.push_str(&format!("{line}\n"));
            }
            text.push('\n');
            for item in &items {
                text.push_str(&item_text(item));
                text.push('\n');
            }
            print_answer(&PackageDoc { package, doc: &doc, items: &items }, json, |_| text)
        }
        Some(name) => match items.iter().find(|s| s.name == name) {
            Some(item) => print_answer(&ItemDoc { package, item }, json, |_| item_text(item)),
            None => unknown(),
        },
    }
}

/// The stages `kachel dump --stage=STAGE` knows (ADR 0041, ADR 0044, ADR 0054).
const DUMP_STAGES: &str = "clif, mono, low, wgsl";

/// `kachel dump --stage=STAGE [--function NAME] [--json] PATH` (SPEC 11.3, ADR 0041): the IR of the program at one stage.
/// `clif` is the Cranelift IR of each function the JIT compiles from `main`, in compile order. The text is per function, a
/// line `; function NAME` and then the IR, a blank line between functions; the JSON is one line with a `functions` array.
fn dump_command(args: DumpArgs) -> ExitCode {
    let json = args.json;
    let stage = args.stage;
    let function = args.function;
    let path = args.path.as_str();

    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    match stage.as_deref() {
        Some("clif" | "mono" | "low" | "wgsl") => {}
        Some(name) => {
            let message = format!("unknown stage `{name}`; the stages are: {DUMP_STAGES}");
            report.diagnostics.push(driver_error("E0019", message, path));
            print_report(&report, json);
            return ExitCode::from(1);
        }
        None => {
            let message = format!("missing `--stage`; the stages are: {DUMP_STAGES}");
            report.diagnostics.push(driver_error("E0019", message, path));
            print_report(&report, json);
            return ExitCode::from(1);
        }
    }

    let mut analysis = match analyse(&[path], &mut report, Policy::Machine) {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    report.diagnostics.extend(std::mem::take(&mut analysis.diagnostics));
    // `dump --stage=wgsl` makes its own text, so that what naga refuses is printed too.
    if stage.as_deref() != Some("wgsl") {
        shader_step(&mut analysis, &mut report);
    }
    report.files_checked = analysis.files_checked;
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }
    if stage.as_deref() == Some("wgsl") {
        // The WGSL of each shader function (ADR 0083, M8-07): no `main` is needed.
        let generated = on_big_stack(move || {
            let program = lower(&analysis);
            program
                .shader_functions
                .iter()
                .map(|shader| {
                    let text = kachel_ir::generate_wgsl(&program, shader);
                    let refused = match &text {
                        Ok(text) => kachel_ir::wgsl::check(text, shader, &program).err(),
                        Err(_) => None,
                    };
                    (shader.clone(), text, refused)
                })
                .collect::<Vec<_>>()
        });
        return print_wgsl(generated, function, path, json, &mut report);
    }
    if stage.as_deref() == Some("low") {
        // The reference counts of each instance (ADR 0054, point 7). Rendered on the thread that makes the instances.
        let dumped = on_big_stack(move || {
            let program = lower(&analysis);
            let main = program.main?;
            let mono = kachel_ir::monomorphize(&program, &[main]);
            if let Some(refused) = mono.refused {
                let what = format!("the polymorphic recursion of `{}` (its types grow at each call)", refused.function);
                return Some(Err((what, refused.file, refused.span)));
            }
            Some(Ok(kachel_jit::dump_low(&mono)))
        });
        let instances = match dumped {
            None => {
                report.diagnostics.push(missing_main(path));
                print_report(&report, json);
                return ExitCode::from(1);
            }
            Some(Err((what, file, span))) => {
                report.diagnostics.push(jit_unsupported(kachel_jit::JitError::Unsupported { what, file, span }));
                print_report(&report, json);
                return ExitCode::from(1);
            }
            Some(Ok(instances)) => instances,
        };
        return print_low(instances, function, path, json, &mut report);
    }
    if stage.as_deref() == Some("mono") {
        // The instances hold reference-counted nodes, so they are rendered on the thread that makes them.
        let dumped = on_big_stack(move || {
            let program = lower(&analysis);
            let main = program.main?;
            let mono = kachel_ir::monomorphize(&program, &[main]);
            if let Some(refused) = mono.refused {
                let what = format!("the polymorphic recursion of `{}` (its types grow at each call)", refused.function);
                return Some(Err((what, refused.file, refused.span)));
            }
            Some(Ok(mono
                .instances
                .iter()
                .map(|instance| DumpedInstance {
                    function: instance.func.name.clone(),
                    name: instance.name.clone(),
                    type_args: instance.type_args.iter().map(|t| t.to_string()).collect(),
                    body: kachel_ir::body_lines(&instance.func.body),
                })
                .collect::<Vec<_>>()))
        });
        let instances = match dumped {
            None => {
                report.diagnostics.push(missing_main(path));
                print_report(&report, json);
                return ExitCode::from(1);
            }
            Some(Err((what, file, span))) => {
                report.diagnostics.push(jit_unsupported(kachel_jit::JitError::Unsupported { what, file, span }));
                print_report(&report, json);
                return ExitCode::from(1);
            }
            Some(Ok(instances)) => instances,
        };
        return print_mono(instances, function, path, json, &mut report);
    }
    // The JIT compiles the program on a thread with a large stack, as `run` does.
    let compiled = on_big_stack(move || {
        let program = lower(&analysis);
        let main = program.main?;
        let mono = kachel_ir::monomorphize(&program, &[main]);
        Some(kachel_jit::dump_clif(&mono))
    });
    let functions = match compiled {
        None => {
            report.diagnostics.push(missing_main(path));
            print_report(&report, json);
            return ExitCode::from(1);
        }
        Some(Ok(functions)) => functions,
        Some(Err(unsupported)) => {
            report.diagnostics.push(jit_unsupported(unsupported));
            print_report(&report, json);
            return ExitCode::from(1);
        }
    };
    let functions = match function {
        None => functions,
        Some(name) => {
            let kept: Vec<_> = functions.iter().filter(|f| f.name == name).cloned().collect();
            if kept.is_empty() {
                let mut names: Vec<&str> = Vec::new();
                for f in &functions {
                    if !names.contains(&f.name.as_str()) {
                        names.push(&f.name);
                    }
                }
                let message =
                    format!("no compiled function named `{name}`; the compiled functions are: {}", names.join(", "));
                report.diagnostics.push(driver_error("E0020", message, path));
                print_report(&report, json);
                return ExitCode::from(1);
            }
            kept
        }
    };

    if json {
        let entries: Vec<serde_json::Value> =
            functions.iter().map(|f| serde_json::json!({"name": f.name, "clif": f.clif})).collect();
        let value = serde_json::json!({"stage": "clif", "functions": entries});
        println!("{}", serde_json::to_string(&value).expect("the dump is JSON"));
    } else {
        let text: Vec<String> = functions.iter().map(|f| format!("; function {}\n{}", f.name, f.clif)).collect();
        print!("{}", text.join("\n"));
    }
    ExitCode::SUCCESS
}

/// One instance for `kachel dump --stage=mono`: its source function, its name, its type arguments and its body as lines.
struct DumpedInstance {
    function: String,
    name: String,
    type_args: Vec<String>,
    body: Vec<String>,
}

/// Prints the instances of `kachel dump --stage=mono` (ADR 0044), those of `--function NAME` only when it is given. The
/// text is one block per instance, `; instance NAME` and its body, a blank line between blocks; the JSON is one line with an
/// `instances` array whose bodies are strings of lines.
fn print_mono(
    instances: Vec<DumpedInstance>,
    function: Option<String>,
    path: &str,
    json: bool,
    report: &mut Report,
) -> ExitCode {
    let kept: Vec<&DumpedInstance> = match &function {
        None => instances.iter().collect(),
        Some(name) => instances.iter().filter(|i| &i.function == name).collect(),
    };
    if kept.is_empty() {
        let mut names: Vec<&str> = Vec::new();
        for i in &instances {
            if !names.contains(&i.function.as_str()) {
                names.push(&i.function);
            }
        }
        let name = function.unwrap_or_default();
        let message = format!("no compiled function named `{name}`; the compiled functions are: {}", names.join(", "));
        report.diagnostics.push(driver_error("E0020", message, path));
        print_report(report, json);
        return ExitCode::from(1);
    }
    if json {
        let entries: Vec<serde_json::Value> = kept
            .iter()
            .map(|i| serde_json::json!({"name": i.name, "type_args": i.type_args, "body": i.body.join("\n")}))
            .collect();
        let value = serde_json::json!({"stage": "mono", "instances": entries});
        println!("{}", serde_json::to_string(&value).expect("the dump is JSON"));
    } else {
        let blocks: Vec<String> =
            kept.iter().map(|i| format!("; instance {}\n{}\n", i.name, i.body.join("\n"))).collect();
        print!("{}", blocks.join("\n"));
    }
    ExitCode::SUCCESS
}

/// The WGSL of the shader functions (ADR 0083, M8-07): each under a comment line with its name, its use and its
/// parameters, without what `kachel-shader` appends. A function outside the subset is E0346 for each refusal and prints
/// nothing. WGSL that naga refuses is printed too, with E0026 (a defect of the compiler).
fn print_wgsl(
    generated: Vec<(kachel_ir::ShaderFunction, Result<String, Vec<kachel_ir::Refusal>>, Option<kachel_ir::Refusal>)>,
    function: Option<String>,
    path: &str,
    json: bool,
    report: &mut Report,
) -> ExitCode {
    let kept: Vec<_> = match &function {
        None => generated.iter().collect(),
        Some(name) => generated.iter().filter(|(s, _, _)| s.name.strip_prefix("fn ") == Some(name.as_str())).collect(),
    };
    if function.is_some() && kept.is_empty() {
        let mut names: Vec<&str> = generated.iter().map(|(s, _, _)| s.name.trim_start_matches("fn ")).collect();
        names.sort_unstable();
        let name = function.unwrap_or_default();
        let message = format!("no shader function named `{name}`; the shader functions are: {}", names.join(", "));
        report.diagnostics.push(driver_error("E0020", message, path));
        print_report(report, json);
        return ExitCode::from(1);
    }
    let refusals: Vec<&kachel_ir::Refusal> = kept.iter().filter_map(|(_, r, _)| r.as_ref().err()).flatten().collect();
    if !refusals.is_empty() {
        for r in refusals {
            report.diagnostics.push(refusal_diagnostic(r));
        }
        print_report(report, json);
        return ExitCode::from(1);
    }
    let params_text = |s: &kachel_ir::ShaderFunction| -> String {
        let list: Vec<String> = s.params.iter().map(|(name, ty)| format!("{name}: {ty}")).collect();
        format!("{{{}}}", list.join(", "))
    };
    let naga: Vec<&kachel_ir::Refusal> = kept.iter().filter_map(|(_, _, c)| c.as_ref()).collect();
    if json {
        let entries: Vec<serde_json::Value> = kept
            .iter()
            .filter_map(|(s, result, refused)| {
                let wgsl = result.as_ref().ok()?;
                let params: Vec<serde_json::Value> = s
                    .params
                    .iter()
                    .map(|(name, ty)| serde_json::json!({"name": name, "type": ty.to_string()}))
                    .collect();
                Some(serde_json::json!({
                    "function": s.name.trim_start_matches("fn "),
                    "use": s.use_name(),
                    "params": params,
                    "wgsl": wgsl,
                    "error": refused.as_ref().map(|r| r.message.clone()),
                }))
            })
            .collect();
        let value = serde_json::json!({"stage": "wgsl", "functions": entries});
        println!("{}", serde_json::to_string(&value).expect("the dump is JSON"));
    } else {
        for (s, result, _) in &kept {
            let Ok(wgsl) = result else { continue };
            println!("// {}: {}, {}", s.name.trim_start_matches("fn "), s.use_name(), params_text(s));
            print!("{wgsl}");
            println!();
        }
    }
    if naga.is_empty() {
        return ExitCode::SUCCESS;
    }
    if !json {
        for r in naga {
            report.diagnostics.push(refusal_diagnostic(r));
        }
        print_report(report, json);
    }
    ExitCode::from(1)
}

/// Prints the instances of `kachel dump --stage=low` (ADR 0054, point 7), those of `--function NAME` only when it is
/// given. The text is one block per instance: `; instance NAME`, the parameters the frame owns, the body, and the slots
/// released when it leaves; a blank line between blocks. The JSON is one line with an `instances` array whose bodies are
/// strings of lines.
fn print_low(
    instances: Vec<kachel_jit::LowInstance>,
    function: Option<String>,
    path: &str,
    json: bool,
    report: &mut Report,
) -> ExitCode {
    let kept: Vec<&kachel_jit::LowInstance> = match &function {
        None => instances.iter().collect(),
        Some(name) => instances.iter().filter(|i| &i.function == name).collect(),
    };
    if kept.is_empty() {
        let mut names: Vec<&str> = Vec::new();
        for i in &instances {
            if !names.contains(&i.function.as_str()) {
                names.push(&i.function);
            }
        }
        let name = function.unwrap_or_default();
        let message = format!("no compiled function named `{name}`; the compiled functions are: {}", names.join(", "));
        report.diagnostics.push(driver_error("E0020", message, path));
        print_report(report, json);
        return ExitCode::from(1);
    }
    let slots = |list: &[usize], mode: &str| -> String {
        if list.is_empty() {
            "none".to_string()
        } else {
            list.iter().map(|slot| format!("s{slot}{mode}")).collect::<Vec<_>>().join(", ")
        }
    };
    // The parameters, each `borrowed` or `owned` (ADR 0054, point 4).
    let params_text = |i: &kachel_jit::LowInstance| -> String {
        if i.params.is_empty() {
            return "none".to_string();
        }
        i.params
            .iter()
            .map(|slot| format!("s{slot} {}", if i.borrowed.contains(slot) { "borrowed" } else { "owned" }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if json {
        let entries: Vec<serde_json::Value> = kept
            .iter()
            .map(|i| {
                serde_json::json!({"name": i.name, "params": i.params, "borrowed": i.borrowed, "drops": i.drops, "body": i.body.join("\n")})
            })
            .collect();
        let value = serde_json::json!({"stage": "low", "instances": entries});
        println!("{}", serde_json::to_string(&value).expect("the dump is JSON"));
    } else {
        let blocks: Vec<String> = kept
            .iter()
            .map(|i| {
                format!(
                    "; instance {}\n; params: {}\n{}\n; exit: drop {}\n",
                    i.name,
                    params_text(i),
                    i.body.join("\n"),
                    slots(&i.drops, "")
                )
            })
            .collect();
        print!("{}", blocks.join("\n"));
    }
    ExitCode::SUCCESS
}

fn explain(args: ExplainArgs) -> ExitCode {
    let code = &args.code;
    match registry::lookup(code) {
        Some(info) => {
            print!("{}", info.explain);
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("error[E0024]: unknown code: {code}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jit_panic() -> kachel_jit::JitError {
        let at = Pos { line: 3, col: 5 };
        kachel_jit::JitError::Panic(Panic {
            code: "E0505",
            message: "lowering broke".into(),
            file: "lib.kl".into(),
            span: Span { start: at, end: at },
            stack: Vec::new(),
        })
    }

    #[test]
    fn a_jit_panic_where_a_refusal_is_expected_is_the_internal_error_e0026() {
        let diagnostic = jit_unsupported(jit_panic());
        assert_eq!(diagnostic.code, "E0026");
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(
            diagnostic.message,
            "internal error: the JIT returned a panic where only a refusal was expected: lowering broke"
        );
        assert_eq!((diagnostic.file.as_str(), diagnostic.span.start.line), ("lib.kl", 3));
    }

    #[test]
    fn a_jit_panic_on_a_fallback_run_is_reported_as_e0026_and_not_as_w0011() {
        let report = fallback_report(jit_panic());
        let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, ["E0026"]);
    }

    #[test]
    fn a_refused_construct_on_a_fallback_run_is_still_the_w0011_warning() {
        let at = Pos { line: 1, col: 1 };
        let refusal = kachel_jit::JitError::Unsupported {
            what: "a closure".into(),
            file: "main.kl".into(),
            span: Span { start: at, end: at },
        };
        let report = fallback_report(refusal);
        assert_eq!(report.diagnostics[0].code, "W0011");
        assert_eq!(report.diagnostics[0].severity, Severity::Warning);
    }

    #[test]
    fn a_panic_of_an_earlier_generation_is_kept_when_the_last_one_ends_otherwise() {
        let at = Pos { line: 1, col: 1 };
        let panic = Panic {
            code: "E0505",
            message: "boom".into(),
            file: "main.kl".into(),
            span: Span { start: at, end: at },
            stack: Vec::new(),
        };
        match keep_panics(Panics { kept: vec![panic.clone()], printed: false }, RunEnd::Display("no display".into())) {
            RunEnd::Earlier(kept, end) => {
                assert_eq!(kept.kept, vec![panic]);
                assert!(matches!(*end, RunEnd::Display(_)), "the last generation's end is kept");
            }
            _ => panic!("the earlier panic is kept"),
        }
        assert!(matches!(keep_panics(Panics::default(), RunEnd::Display("no display".into())), RunEnd::Display(_)));
    }
}
