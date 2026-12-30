//! `kachel lock` (ADR 0117, #307, part 2a): the session lock. Until the display lock is built, only `--headless` with
//! `--fake lock=FILE` runs. The lock screen is the fallback program of the binary (`fallback.kl`), analysed from memory and
//! run like `kachel run`: the same fakes, the same backends and the same exit code, from `execute_run`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kachel_sema::{analyze_again, Arg, Cache, Overlay};

use crate::cli::LockArgs;
use crate::{
    default_backend, driver_error, execute_run, fakes_of, finish_report, font_policy, inspect_socket_of, print_report,
    Backend, Report, ShellRun, Snapshot,
};

/// The name of the fallback program: its overlay and its diagnostics name it.
const FALLBACK: &str = "lock-fallback.kl";
/// The text of the fallback program, analysed from memory in place of a file.
const FALLBACK_TEXT: &str = include_str!("fallback.kl");

/// `kachel lock`: refuses what part 2a does not build, else runs the fallback as a headless lock.
pub(crate) fn lock_command(args: LockArgs) -> ExitCode {
    let LockArgs { json, backend, headless, fake, fake_log, inspect_socket } = args;
    let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
    if !headless {
        let message = "`kachel lock` cannot lock a display yet: use `--headless` with `--fake lock=FILE`".to_string();
        return refused(report, json, message);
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
        project: FALLBACK.to_string(),
        reload: false,
        fallback,
        lock: true,
    };
    if let Err(diagnostic) = fakes_of(&run) {
        report.diagnostics.push(*diagnostic);
        print_report(&report, json);
        return ExitCode::from(1);
    }
    let mut overlay = Overlay::default();
    overlay.insert(Path::new(FALLBACK), FALLBACK_TEXT.to_string());
    let arg = Arg { display: FALLBACK.to_string(), path: PathBuf::from(FALLBACK) };
    let mut analysis = match analyze_again(&[arg], fonts, &overlay, &mut Cache::default()) {
        Ok(analysis) => analysis,
        Err(e) => {
            eprintln!("error[E0023]: cannot read a project directory: {e}");
            return ExitCode::from(1);
        }
    };
    finish_report(&mut analysis, &mut report);
    if report.has_errors() {
        print_report(&report, json);
        return ExitCode::from(1);
    }
    execute_run(analysis, report, run, backend, None)
}

/// Prints one E0010 about the command line, and exits with 1.
fn refused(mut report: Report, json: bool, message: String) -> ExitCode {
    report.diagnostics.push(driver_error("E0010", message, "lock"));
    print_report(&report, json);
    ExitCode::from(1)
}
