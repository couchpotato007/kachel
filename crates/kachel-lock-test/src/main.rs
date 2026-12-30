//! `kachel-lock-test`: the session lock with the password `lock-test-7`, for the tests of the lock on a nested niri (#307).
//! This binary unlocks with a known password, so it is for the tests and is never packaged. It takes one optional argument,
//! the DIR of the program that shows the lock screen (as `kachel lock DIR` takes it), and no variables; it checks the
//! password with a fake checker, and never calls PAM.

use std::process::ExitCode;

fn main() -> ExitCode {
    let path = std::env::args().nth(1);
    kachel_cli::lock_on_display(false, path, |wake| kachel_lock::Checker::fake("lock-test-7", move || wake()))
}
