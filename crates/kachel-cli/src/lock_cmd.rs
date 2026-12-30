//! `kachel lock` (ADR 0117, #307): the session lock. `--headless` runs the fallback program of the binary (`fallback.kl`) with
//! `--fake lock=FILE`, as `kachel run` does. On a display the same fallback runs on the locked session: `lock_on_display` takes
//! the session first, then analyses and runs the fallback with the render side of the lock.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use kachel_ir::{system_bus_address, LockedHint};
use kachel_lock::Checker;
use kachel_sema::{analyze_again, Analysis, Arg, Cache, Overlay, Policy};
use kachel_ui::Render;
use kachel_wayland::{BackendError, LockError, WaylandBackend};

use crate::cli::LockArgs;
use crate::{
    analyse_program, default_backend, driver_error, end_run, execute_run, fakes_of, finish_report, font_policy,
    inspect_socket_of, lower, on_stack, print_report, render_settings, render_stack, run_shell, Backend, Report,
    RunEnd, ShellRun, Snapshot,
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
    let analysis = analyse_fallback(font_policy(false, false, false), &mut report).expect("the fallback is read");
    assert!(!report.has_errors(), "the built-in lock screen checks");
    lower(&analysis)
}

/// `kachel lock`: on a display it checks the password first and locks, else it runs the fallback as a headless lock.
pub(crate) fn lock_command(args: LockArgs) -> ExitCode {
    let LockArgs { json, backend, headless, fake, fake_log, inspect_socket, path } = args;
    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    if !headless {
        if let Some(message) = display_refusal(&fake, fake_log.is_some(), inspect_socket.is_some(), backend.is_some()) {
            return refused(report, json, message);
        }
        // Nothing is locked when the password cannot be checked here: `error[E0519]`. This is the only check before the lock.
        if let Err(refusal) = kachel_lock::ready() {
            let message = refusal.text().to_string();
            report.diagnostics.push(driver_error("E0519", message, "lock"));
            print_report(&report, json);
            return ExitCode::from(1);
        }
        return lock_on_display(json, path, |wake| Checker::new(move || wake()));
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
    };
    if let Err(diagnostic) = fakes_of(&run) {
        report.diagnostics.push(*diagnostic);
        print_report(&report, json);
        return ExitCode::from(1);
    }
    // The program is the one of the path, analysed as `kachel run` analyses it; without a path it is the fallback.
    let analysis = match &path {
        Some(path) => analyse_program(path, &mut report, fonts),
        None => analyse_fallback(fonts, &mut report),
    };
    let analysis = match analysis {
        Ok(analysis) => analysis,
        Err(code) => return code,
    };
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }
    execute_run(analysis, report, run, backend, None)
}

/// `kachel lock` on a display (ADR 0117): the session is locked by `connect_lock` on the render thread, then the program of
/// `path` (or the fallback without one) runs on the lock with the checker that `make` gives (`Checker::new` for the command; a
/// fake in the tests of the lock). A granted check unlocks the session at once, and nothing else unlocks it.
/// `KACHEL_LOCK_LOG=1` prints the time to `locked` on stderr.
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
            Err(error) => return Ok((report, Some(lock_error_end(error)), FALLBACK.to_string())),
        };
        if std::env::var_os("KACHEL_LOCK_LOG").is_some_and(|value| value == "1") {
            eprintln!("lock: locked after {} ms", started.elapsed().as_millis());
        }
        // The LockedHint (ADR 0117, #307): true while the session is locked, false once it is unlocked. Nothing waits for it.
        let hint = LockedHint::start(system_bus_address());
        hint.set(true);
        // A program with errors gave way to the fallback here already: the rescue is for a program that runs (#309).
        let (analysis, project, lock_program) =
            match path.as_deref().and_then(|path| display_program(path, &mut report, json)) {
                Some(analysis) => (analysis, path.clone().unwrap_or_default(), true),
                None => (analyse_fallback(font_policy(false, false, false), &mut report)?, FALLBACK.to_string(), false),
            };
        if report.has_errors() {
            print_report(&report, json);
            return Err(ExitCode::from(1));
        }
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
        };
        let end = run_shell(Arc::new(lower(&analysis)), &mut std::io::stdout().lock(), &run, render, Backend::Interp);
        // `RunEnd::Done` is the only end after an unlock: any other end leaves the session locked, and the hint stays true.
        if matches!(end, RunEnd::Done(..)) {
            hint.set(false);
            hint.finish();
        }
        Ok((report, Some(end), project))
    });
    match ended {
        Ok((report, outcome, project)) => end_run(outcome, report, json, &project, None),
        Err(code) => code,
    }
}

/// The program of a display lock at `path`, analysed as `kachel run` analyses it, with its warnings in `report`. None when it
/// has errors or cannot be read: its report is printed then, and the fallback runs instead (ADR 0117).
fn display_program(path: &str, report: &mut Report, json: bool) -> Option<Analysis> {
    let mut program = Report { diagnostics: Vec::new(), files_checked: 0 };
    let analysis = analyse_program(path, &mut program, font_policy(false, false, false)).ok()?;
    if program.has_errors() {
        print_report(&program, json);
        return None;
    }
    report.diagnostics.extend(program.diagnostics);
    report.files_checked = program.files_checked;
    Some(analysis)
}

/// Analyses the fallback program from its text in the binary. Its errors are in `report`; a failure to analyse ends the command.
fn analyse_fallback(fonts: Policy, report: &mut Report) -> Result<Analysis, ExitCode> {
    let mut overlay = Overlay::default();
    overlay.insert(Path::new(FALLBACK), FALLBACK_TEXT.to_string());
    let arg = Arg { display: FALLBACK.to_string(), path: PathBuf::from(FALLBACK) };
    let mut analysis = analyze_again(&[arg], fonts, &overlay, &mut Cache::default()).map_err(|e| {
        eprintln!("error[E0023]: cannot read a project directory: {e}");
        ExitCode::from(1)
    })?;
    finish_report(&mut analysis, report);
    Ok(analysis)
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
