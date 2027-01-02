//! `kachel lock` (ADR 0117, #307): the session lock. `--headless` runs the fallback program of the binary (`fallback.kl`) with
//! `--fake lock=FILE`, as `kachel run` does. On a display the same fallback runs on the locked session: `lock_on_display` takes
//! the session first, then analyses and runs the fallback with the render side of the lock.

use std::cell::RefCell;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use kachel_ir::pulse::{now_ms, watchdog_reason, Pulse};
use kachel_ir::{system_bus_address, LockedHint};
use kachel_lock::Checker;
use kachel_sema::{analyze_again, Arg, Cache, Overlay, Policy};
use kachel_ui::Render;
use kachel_wayland::{BackendError, LockError, WaylandBackend};

use crate::cli::LockArgs;
use crate::{
    analyse_program, default_backend, driver_error, end_run, eprint_report, execute_run, fakes_of, finish_report,
    font_policy, inspect_socket_of, on_stack, print_report, render_settings, render_stack, rescue_report, run_shell,
    Analysed, Backend, Report, RunEnd, ShellRun, Snapshot,
};

/// The name of the fallback program: its overlay and its diagnostics name it.
const FALLBACK: &str = "lock-fallback.kl";
/// The text of the fallback program, analysed from memory in place of a file.
const FALLBACK_TEXT: &str = include_str!("fallback.kl");

/// The checker of a display lock, made from the wake of its thread (`Runtime::lock_with`). Each generation makes its own,
/// so a rescue (ADR 0117, #309) gets one for the fallback too.
pub(crate) type LockMake = Box<dyn Fn(Arc<dyn Fn() + Send + Sync>) -> Checker + Send>;

/// The built-in fallback as a program, for the rescue of a failed lock program (ADR 0117, #309). It is checked from the binary's
/// text, so it has no errors; a failure to analyse it is a bug of kachel and panics.
pub(crate) fn fallback_program() -> kachel_ir::Program {
    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    let mut analysed = analyse_fallback(font_policy(false, false, false), &mut report).expect("the fallback is read");
    assert!(!report.has_errors(), "the built-in lock screen checks");
    analysed.program()
}

/// `kachel lock`: on a display it checks the password first and locks, else it runs the fallback as a headless lock.
/// On a display the command is a parent that starts the child which locks (ADR 0117, #309), unless it is the child itself.
pub(crate) fn lock_command(args: LockArgs) -> ExitCode {
    let LockArgs { json, backend, headless, fake, fake_log, inspect_socket, child, path } = args;
    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    if !headless {
        if let Some(message) = display_refusal(&fake, fake_log.is_some(), inspect_socket.is_some(), backend.is_some()) {
            return refused(report, json, message);
        }
        return match child.as_deref() {
            Some(mode) => display_child(json, mode, path),
            None => {
                // The arguments are written anew, not copied: after a `--` of the user an added `--child` would be a path.
                supervise(json, path.as_deref(), |mode| {
                    let mut command = Command::new("/proc/self/exe");
                    command.args(child_args(json, mode, path.as_deref()));
                    command
                })
            }
        };
    }
    if child.is_some() {
        return refused(report, json, "`--child` is for the lock on a display: it takes no `--headless`".to_string());
    }
    if !fake.iter().any(|fake| fake.starts_with("lock=")) {
        return refused(report, json, "`kachel lock --headless` needs `--fake lock=FILE`".to_string());
    }
    let (backend, fallback) = default_backend(backend);
    if backend == Backend::Both {
        let message = "`kachel lock` runs on one backend: `--backend=both` is not built for the lock yet".to_string();
        return refused(report, json, message);
    }
    let fonts = font_policy(true, false, true);
    let inspect = match inspect_socket_of(inspect_socket.as_deref(), "lock") {
        Ok(inspect) => inspect,
        Err(diagnostic) => {
            report.diagnostics.push(*diagnostic);
            print_report(&report, json);
            return ExitCode::from(1);
        }
    };
    let run = ShellRun {
        fake_args: fake,
        fake_log,
        real: Vec::new(),
        headless: true,
        snapshot: Snapshot::None,
        inspect,
        json,
        project: path.clone().unwrap_or_else(|| FALLBACK.to_string()),
        reload: false,
        fallback,
        lock: true,
        lock_make: None,
        lock_program: path.is_some(),
        fallback_reason: RefCell::new(None),
        pulse: None,
        checked: RefCell::new(None),
    };
    if let Err(diagnostic) = fakes_of(&run) {
        report.diagnostics.push(*diagnostic);
        print_report(&report, json);
        return ExitCode::from(1);
    }
    // The program is the one of the path, analysed as `kachel run` analyses it; without a path it is the fallback.
    let analysed = match &path {
        Some(path) => analyse_program(path, &mut report, fonts),
        None => analyse_fallback(fonts, &mut report),
    };
    let analysed = match analysed {
        Ok(analysed) => analysed,
        Err(code) => return code,
    };
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }
    execute_run(analysed, report, run, backend, None)
}

/// The arguments that start the child of a display lock in `mode` (ADR 0117, #309).
fn child_args(json: bool, mode: ChildMode, path: Option<&str>) -> Vec<String> {
    let mut args = vec!["lock".to_string(), "--child".to_string(), mode.name().to_string()];
    if json {
        args.push("--json".to_string());
    }
    if let (ChildMode::Program, Some(path)) = (mode, path) {
        args.extend(["--".to_string(), path.to_string()]);
    }
    args
}

/// The child of a display lock (ADR 0117, #309), started by `supervise` with `--child MODE`: it checks that the lock is possible,
/// then runs `lock_on_display`. `fallback` ignores the DIR.
fn display_child(json: bool, mode: &str, path: Option<String>) -> ExitCode {
    // Nothing is locked when the password cannot be checked here: `error[E0519]`. This is the only check before the lock.
    if let Err(refusal) = kachel_lock::ready() {
        let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
        report.diagnostics.push(driver_error("E0519", refusal.text().to_string(), "lock"));
        print_report(&report, json);
        return ExitCode::from(1);
    }
    let path = if mode == "program" { path } else { None };
    lock_on_display(json, path, |wake| Checker::new(move || wake()))
}

/// The mode of a child of a display lock: the program of the DIR, or the built-in fallback (ADR 0117, #309).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildMode {
    Program,
    Fallback,
}

impl ChildMode {
    /// The word of `--child` for this mode.
    pub fn name(self) -> &'static str {
        match self {
            ChildMode::Program => "program",
            ChildMode::Fallback => "fallback",
        }
    }
}

/// How a child of a display lock ended, as the parent sees it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Code(i32),
    Signal(i32),
    NotStarted(String),
}

/// What the parent does after a child ended (ADR 0117, #309). `reason` is the W0030 it prints: None for code 3, which the
/// child has already printed. `wait` is set when the child lived less than a second.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    Exit(u8),
    Fallback { reason: Option<String>, wait: bool },
}

/// The exit code of a child that could not reach the display (E0016). Only the parent sees it: it ends with 1.
const NO_DISPLAY: i32 = 4;

/// The decision of the parent after a child (ADR 0117, #309): 0 is passed on, and a child without a display ends the parent too: the
/// session is over. 1 is passed on from the first child only: nothing was locked. Once a child failed, the session may be locked
/// without a screen, so a refusal (the compositor still knows the dead lock, or another program holds it) is tried again. 3 and every other end start the
/// fallback, a code other than 3 or a signal with its reason, and a child that lived less than a second waits a second.
pub(crate) fn after(status: Status, lived: Duration, first: bool) -> Next {
    let wait = lived < Duration::from_secs(1);
    match status {
        Status::Code(0) => Next::Exit(0),
        Status::Code(NO_DISPLAY) => Next::Exit(1),
        Status::Code(1) if first => Next::Exit(1),
        // The child has printed its error.
        Status::Code(1) => Next::Fallback { reason: None, wait: true },
        Status::Code(3) => Next::Fallback { reason: None, wait },
        Status::Code(code) => Next::Fallback { reason: Some(format!("the process ended with code {code}")), wait },
        Status::Signal(signal) => {
            Next::Fallback { reason: Some(format!("the process ended by signal {signal}")), wait }
        }
        Status::NotStarted(message) => Next::Fallback { reason: Some(message), wait: true },
    }
}

/// The parent of a display lock (ADR 0117, #309): it starts a child with `command` in the mode of `path` (the program when there
/// is a DIR, else the fallback), and waits for it. It passes on the codes 0 and 1; any other end starts the built-in fallback in
/// the next child, with a warning W0030 that names the reason. It never gives up. The parent loads no renderer and no Wayland.
pub fn supervise(json: bool, path: Option<&str>, command: impl Fn(ChildMode) -> Command) -> ExitCode {
    let project = path.unwrap_or(FALLBACK);
    let mut mode = if path.is_some() { ChildMode::Program } else { ChildMode::Fallback };
    let mut first = true;
    loop {
        let started = Instant::now();
        let status = match command(mode).spawn() {
            Ok(mut child) => match child.wait() {
                Ok(status) => match (status.code(), status.signal()) {
                    (Some(code), _) => Status::Code(code),
                    (None, Some(signal)) => Status::Signal(signal),
                    (None, None) => {
                        Status::NotStarted("the process ended with neither a code nor a signal".to_string())
                    }
                },
                Err(error) => Status::NotStarted(format!("the process could not be waited for: {error}")),
            },
            Err(error) => Status::NotStarted(format!("the process could not be started: {error}")),
        };
        match after(status, started.elapsed(), first) {
            Next::Exit(code) => return ExitCode::from(code),
            Next::Fallback { reason, wait } => {
                if let Some(reason) = reason {
                    eprint_report(&rescue_report(&reason, project), json);
                }
                if wait {
                    sleep(Duration::from_secs(1));
                }
                mode = ChildMode::Fallback;
                first = false;
            }
        }
    }
}

/// `kachel lock` on a display (ADR 0117): the child of the parent. The session is locked by `connect_lock` on the render thread,
/// then the program of `path` (or the fallback without one) runs on the lock with the checker that `make` gives (`Checker::new`
/// for the command; a fake in the tests of the lock). A granted check unlocks the session at once, and nothing else unlocks it.
/// `KACHEL_LOCK_LOG=1` prints the time to `locked` on stderr.
///
/// The exit code is the one of the child (ADR 0117, #309): 0 when the session was unlocked (also when callbacks panicked),
/// 1 when nothing was locked (4 when the display could not be reached), 3 when the session is locked and the run ended without an unlock. A 3 prints W0030 with the reason.
///
/// The session is locked first, before the program is read: whatever fails after that leaves it locked. A program with errors,
/// or one that does not exist, is reported and the fallback runs instead, so that the session never stays without a screen.
pub fn lock_on_display(
    json: bool,
    path: Option<String>,
    make: impl Fn(Arc<dyn Fn() + Send + Sync>) -> Checker + Send + 'static,
) -> ExitCode {
    let started = Instant::now();
    kachel_render::choose_vulkan_drivers();
    let ended = on_stack(render_stack(Backend::Interp), move || {
        let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
        let render = match Render::thread(render_settings(), WaylandBackend::connect_lock) {
            Ok(render) => render,
            Err(error) => return Ok((report, Some(lock_error_end(error)), FALLBACK.to_string(), false)),
        };
        if std::env::var_os("KACHEL_LOCK_LOG").is_some_and(|value| value == "1") {
            eprintln!("lock: locked after {} ms", started.elapsed().as_millis());
        }
        // The LockedHint (ADR 0117, #307): true while the session is locked, false once it is unlocked. Nothing waits for it.
        let hint = LockedHint::start(system_bus_address());
        hint.set(true);
        // The watchdog of a lock program starts now, before the program is read (ADR 0117, #309): a program that hangs there too.
        let pulse = path.as_ref().map(|path| {
            let pulse = Pulse::new();
            // The outputs of the connection are not sent again: a program that shows nothing learns them here (#309).
            if render.has_outputs() {
                pulse.output();
            }
            watchdog(Arc::clone(&pulse), json, path.clone());
            pulse
        });
        // A program with errors gave way to the fallback here already: the rescue is for a program that runs (#309).
        // Everything from here on leaves the session locked when it fails: its end is a 3 (ADR 0117, #309).
        let (mut analysed, project, lock_program) =
            match path.as_deref().and_then(|path| display_program(path, &mut report, json)) {
                Some(analysed) => (analysed, path.clone().unwrap_or_default(), true),
                None => match read_fallback(font_policy(false, false, false), &mut report) {
                    Ok(analysed) => (analysed, FALLBACK.to_string(), false),
                    Err(message) => {
                        let diagnostic = driver_error("E0023", message, FALLBACK);
                        return Ok((report, Some(RunEnd::Driver(Box::new(diagnostic))), FALLBACK.to_string(), true));
                    }
                },
            };
        // The fallback has no watchdog (ADR 0117, #309).
        let pulse = if lock_program {
            pulse
        } else {
            if let Some(pulse) = &pulse {
                pulse.off();
            }
            None
        };
        if report.has_errors() {
            return Ok((
                report,
                Some(RunEnd::Lock("the built-in lock screen has errors".to_string())),
                FALLBACK.to_string(),
                true,
            ));
        }
        let program = Arc::new(analysed.program());
        let run = ShellRun {
            fake_args: Vec::new(),
            fake_log: None,
            real: Vec::new(),
            headless: false,
            snapshot: Snapshot::None,
            inspect: None,
            json,
            project: project.clone(),
            reload: false,
            fallback: false,
            lock: true,
            lock_make: Some(Box::new(make)),
            lock_program,
            fallback_reason: RefCell::new(None),
            pulse: pulse.clone(),
            checked: RefCell::new(Some(analysed.analysis)),
        };
        let end = run_shell(program, &mut std::io::stdout().lock(), &run, render, Backend::Interp);
        // The run is over: the watchdog must not end the process while the outcome is reported (ADR 0117, #309).
        if let Some(pulse) = &pulse {
            pulse.off();
        }
        // `RunEnd::Done` is the only end after an unlock: any other end leaves the session locked, and the hint stays true.
        if matches!(end, RunEnd::Done(..)) {
            hint.set(false);
            hint.finish();
        }
        Ok((report, Some(end), project, true))
    });
    let (report, outcome, project, locked) = match ended {
        Ok(ended) => ended,
        Err(code) => return code,
    };
    let unlocked = matches!(outcome, Some(RunEnd::Done(..)));
    let reason = match &outcome {
        Some(end) if locked && !unlocked => Some(lock_end_reason(end)),
        None if locked => Some("the program has no main".to_string()),
        _ => None,
    };
    let no_display = matches!(outcome, Some(RunEnd::Display(_)));
    let code = end_run(outcome, report, json, &project, None);
    if unlocked {
        return ExitCode::SUCCESS;
    }
    if !locked {
        return if no_display { ExitCode::from(NO_DISPLAY as u8) } else { code };
    }
    // The child ends with 3 and names the reason: the parent prints no second W0030 for a 3 (ADR 0117, #309).
    eprint_report(&rescue_report(&reason.unwrap_or_default(), &project), json);
    ExitCode::from(3)
}

/// Why a display lock that is locked ended without an unlock: the reason of its W0030 (ADR 0117, #309).
fn lock_end_reason(end: &RunEnd) -> String {
    match end {
        RunEnd::Done(..) => "the session was unlocked".to_string(),
        RunEnd::Panic(_) => "the program panicked".to_string(),
        RunEnd::Snapshot(message) | RunEnd::Display(message) | RunEnd::Library(message) | RunEnd::Lock(message) => {
            message.clone()
        }
        RunEnd::Driver(diagnostic) => diagnostic.message.clone(),
        RunEnd::Earlier(_, inner) => lock_end_reason(inner),
        RunEnd::Compared(_) => "the run ended on the two backends".to_string(),
    }
}

/// The watchdog of a lock program on a display (ADR 0117, #309): every 100 ms it reads the pulse, and a reason ends the process
/// with code 3 after the W0030 that names it. It is over when the pulse is off (a rescue, the end of the run).
fn watchdog(pulse: Arc<Pulse>, json: bool, project: String) {
    let watch_from = now_ms();
    std::thread::spawn(move || loop {
        sleep(Duration::from_millis(100));
        if pulse.is_off() {
            return;
        }
        if let Some(reason) = watchdog_reason(&pulse.state(), now_ms(), watch_from) {
            eprint_report(&rescue_report(&reason, &project), json);
            // SAFETY: `_exit` ends the process without running destructors: the driver threads may be the ones that hang.
            unsafe { libc::_exit(3) };
        }
    });
}

/// The program of a display lock at `path`, analysed as `kachel run` analyses it, with its warnings in `report`. None when it
/// has errors or cannot be read: its report is printed then, and the fallback runs instead (ADR 0117).
fn display_program(path: &str, report: &mut Report, json: bool) -> Option<Analysed> {
    let mut program = Report { diagnostics: Vec::new(), files_checked: 0 };
    let analysed = analyse_program(path, &mut program, font_policy(false, false, false)).ok()?;
    if program.has_errors() {
        print_report(&program, json);
        return None;
    }
    report.diagnostics.extend(program.diagnostics);
    report.files_checked = program.files_checked;
    Some(analysed)
}

/// Analyses the fallback program from its text in the binary. Its errors are in `report`; a failure to analyse ends the command.
fn analyse_fallback(fonts: Policy, report: &mut Report) -> Result<Analysed, ExitCode> {
    read_fallback(fonts, report).map_err(|message| {
        eprintln!("error[E0023]: {message}");
        ExitCode::from(1)
    })
}

/// The fallback analysed from its text, as `analyse_fallback`; a failure is the message of its E0023 (ADR 0117, #309).
fn read_fallback(fonts: Policy, report: &mut Report) -> Result<Analysed, String> {
    let mut overlay = Overlay::default();
    overlay.insert(Path::new(FALLBACK), FALLBACK_TEXT.to_string());
    let arg = Arg { display: FALLBACK.to_string(), path: PathBuf::from(FALLBACK) };
    let mut analysis = analyze_again(&[arg], fonts, &overlay, &mut Cache::without_queries())
        .map_err(|e| format!("cannot read a project directory: {e}"))?;
    let lowered = finish_report(&mut analysis, report);
    Ok(Analysed { analysis, lowered })
}

/// The E0010 of an option that only `--headless` takes, on a display: the first one given, or None when there is none.
pub(crate) fn display_refusal(fake: &[String], fake_log: bool, inspect: bool, backend: bool) -> Option<String> {
    if fake.iter().any(|fake| fake.starts_with("lock=")) {
        return Some("`--fake lock=FILE` needs `--headless`: a lock on a display takes no fake".to_string());
    }
    if !fake.is_empty() {
        return Some("`--fake` needs `--headless`: a lock on a display takes no fake".to_string());
    }
    if fake_log {
        return Some("`--fake-log` needs `--headless`: a lock on a display has no fake log".to_string());
    }
    if inspect {
        return Some("`--inspect-socket` needs `--headless`: a lock on a display has no inspector".to_string());
    }
    if backend {
        return Some("`--backend` needs `--headless`: a lock on a display runs the interpreter".to_string());
    }
    None
}

/// How a display that could not be locked ends: the codes E0016 and E0030 of a display or library error, E0520 for a
/// compositor that does not let the program lock.
pub(crate) fn lock_error_end(error: LockError) -> RunEnd {
    match error {
        LockError::Backend(BackendError::Display(message)) => RunEnd::Display(message),
        LockError::Backend(BackendError::Library(message)) => RunEnd::Library(message),
        LockError::Unsupported => RunEnd::Lock(
            "the compositor has no ext_session_lock_manager_v1: it does not let this program lock".to_string(),
        ),
        LockError::Taken => {
            RunEnd::Lock("another program holds the session lock: it does not let this program lock".to_string())
        }
    }
}

/// Prints one E0010 about the command line, and exits with 1.
fn refused(mut report: Report, json: bool, message: String) -> ExitCode {
    report.diagnostics.push(driver_error("E0010", message, "lock"));
    print_report(&report, json);
    ExitCode::from(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The warning of a rescue names the reason and the fallback, as W0030 says it (ADR 0117, #309).
    #[test]
    fn the_rescue_warning_names_the_reason() {
        let report = crate::rescue_report("Ctrl+Alt+Escape was pressed", "lock");
        let diagnostic = &report.diagnostics[0];
        assert_eq!(diagnostic.code, "W0030");
        assert_eq!(
            diagnostic.message,
            "the lock program failed: Ctrl+Alt+Escape was pressed; the built-in lock screen is shown"
        );
        assert!(!report.has_errors(), "a warning is no error");
    }

    /// The parent passes on 0 and 1; a 3 starts the fallback without a second W0030 (the child printed it); any other code and
    /// a signal start it with their reason. A child that lived less than a second waits a second before the next start (#309).
    #[test]
    fn the_parent_passes_on_0_and_1_and_rescues_the_rest() {
        let long = Duration::from_secs(5);
        let short = Duration::from_millis(200);
        assert_eq!(after(Status::Code(0), long, true), Next::Exit(0));
        assert_eq!(after(Status::Code(1), short, true), Next::Exit(1));
        assert_eq!(after(Status::Code(3), long, true), Next::Fallback { reason: None, wait: false });
        assert_eq!(after(Status::Code(3), short, true), Next::Fallback { reason: None, wait: true });
        assert_eq!(
            after(Status::Code(101), long, true),
            Next::Fallback { reason: Some("the process ended with code 101".to_string()), wait: false }
        );
        assert_eq!(
            after(Status::Signal(9), long, true),
            Next::Fallback { reason: Some("the process ended by signal 9".to_string()), wait: false }
        );
        assert_eq!(
            after(
                Status::NotStarted("the process could not be started: no such file".to_string()),
                Duration::ZERO,
                true
            ),
            Next::Fallback { reason: Some("the process could not be started: no such file".to_string()), wait: true }
        );
        // After a child that failed, a refusal is tried again; only a display that is gone ends the parent (#309).
        assert_eq!(after(Status::Code(1), long, false), Next::Fallback { reason: None, wait: true });
        assert_eq!(after(Status::Code(NO_DISPLAY), short, false), Next::Exit(1));
        assert_eq!(after(Status::Code(NO_DISPLAY), short, true), Next::Exit(1));
    }

    /// The child's arguments parse as the command line of the child, also for a path that begins with a dash (#309).
    #[test]
    fn the_child_gets_its_mode_and_the_path_after_a_double_dash() {
        assert_eq!(
            child_args(true, ChildMode::Program, Some("-odd")),
            ["lock", "--child", "program", "--json", "--", "-odd"]
        );
        assert_eq!(child_args(false, ChildMode::Fallback, Some("dir")), ["lock", "--child", "fallback"]);
    }

    /// The W0030 of a rescue is one line of JSON with `--json`, as the parent and the child print it (ADR 0117, #309).
    #[test]
    fn the_rescue_warning_is_one_json_line() {
        let report = crate::rescue_report("the process ended by signal 9", "lock");
        let json = kachel_diag::report_to_json(&report);
        assert!(!json.contains('\n'), "one line: {json}");
        let value: serde_json::Value = serde_json::from_str(&json).expect("the warning is JSON");
        assert_eq!(value["diagnostics"][0]["code"], "W0030");
        assert!(value["diagnostics"][0]["message"].as_str().unwrap_or_default().contains("signal 9"));
    }

    /// Each way a locked session can end without an unlock has its reason; an unlock is no reason (ADR 0117, #309).
    #[test]
    fn a_locked_end_names_its_reason() {
        assert_eq!(lock_end_reason(&RunEnd::Lock("no grant".to_string())), "no grant");
        let earlier = RunEnd::Earlier(crate::Panics::default(), Box::new(RunEnd::Display("no screen".to_string())));
        assert_eq!(lock_end_reason(&earlier), "no screen");
        assert_eq!(lock_end_reason(&RunEnd::Done(crate::Panics::default(), 0)), "the session was unlocked");
    }

    /// On a display every option of the headless lock is refused (E0010), the first one given by its name; none is no refusal.
    #[test]
    fn a_display_lock_refuses_each_option_of_the_headless_one() {
        let fake = ["lock=fake.json".to_string()];
        assert!(display_refusal(&fake, false, false, false).expect("refused").contains("--fake lock=FILE"));
        let fake = ["niri=niri.json".to_string()];
        assert!(display_refusal(&fake, false, false, false).expect("refused").contains("`--fake`"));
        assert!(display_refusal(&[], true, false, false).expect("refused").contains("--fake-log"));
        assert!(display_refusal(&[], false, true, false).expect("refused").contains("--inspect-socket"));
        assert!(display_refusal(&[], false, false, true).expect("refused").contains("--backend"));
        assert_eq!(display_refusal(&[], false, false, false), None);
    }

    /// Each way a session cannot be locked has its end: a display or library error keeps its code, the rest is E0520.
    #[test]
    fn each_lock_error_has_its_end() {
        let display = LockError::Backend(BackendError::Display("no display".to_string()));
        assert!(matches!(lock_error_end(display), RunEnd::Display(message) if message == "no display"));
        let library = LockError::Backend(BackendError::Library("no library".to_string()));
        assert!(matches!(lock_error_end(library), RunEnd::Library(message) if message == "no library"));
        assert!(
            matches!(lock_error_end(LockError::Unsupported), RunEnd::Lock(m) if m.contains("ext_session_lock_manager_v1"))
        );
        assert!(matches!(lock_error_end(LockError::Taken), RunEnd::Lock(m) if m.contains("holds the session lock")));
    }
}
