//! `kachel-lock-test`: the session lock with the password `lock-test-7`, for the tests of the lock on a nested niri (#307).
//! This binary unlocks with a known password, so it is for the tests and is never packaged. It takes no arguments and no
//! variables; it checks the password with a fake checker, and never calls PAM.

use std::process::ExitCode;

fn main() -> ExitCode {
    kachel_cli::lock_on_display(false, |wake| kachel_lock::Checker::fake("lock-test-7", move || wake()))
}
