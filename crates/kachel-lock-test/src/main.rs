//! `kachel-lock-test`: the session lock with the password `lock-test-7`, for the tests of the lock on a nested niri (#307).
//! This binary unlocks with a known password, so it is for the tests and is never packaged. It takes the optional arguments
//! `[--child program|fallback] [DIR]`: without `--child` it is the parent of the lock (ADR 0117, #309), which starts itself as
//! the child with `--child`; the child locks, with the DIR as the program that shows the lock screen (as `kachel lock DIR`
//! takes it). It checks the password with a fake checker, and never calls PAM.

use std::process::{Command, ExitCode};
use std::sync::Arc;

use kachel_cli::ChildMode;
use kachel_lock::Checker;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    let mut mode = None;
    if args.peek().is_some_and(|arg| arg == "--child") {
        args.next();
        mode = Some(args.next().unwrap_or_default());
    }
    let path = args.next();
    match mode.as_deref() {
        None => kachel_cli::supervise(false, path.as_deref(), |mode| {
            let mut command = Command::new("/proc/self/exe");
            command.arg("--child").arg(mode.name());
            if mode == ChildMode::Program {
                command.args(path.iter());
            }
            command
        }),
        Some("program") => kachel_cli::lock_on_display(false, path, checker),
        Some("fallback") => kachel_cli::lock_on_display(false, None, checker),
        Some(other) => {
            eprintln!("error[E0010]: `--child` takes `program` or `fallback`, not `{other}`");
            ExitCode::from(1)
        }
    }
}

/// The checker of the tests: it grants `lock-test-7` and nothing else.
fn checker(wake: Arc<dyn Fn() + Send + Sync>) -> Checker {
    Checker::fake("lock-test-7", move || wake())
}
