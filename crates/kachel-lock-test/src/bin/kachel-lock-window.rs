//! `kachel-lock-window`: the whole `kachel`, for the window that the lock of the tests must hide. Cargo gives a test only the
//! binaries of its own package, so the tests of `kachel-lock-test` start `kachel` through this binary. It is never packaged.

use std::process::ExitCode;

fn main() -> ExitCode {
    kachel_cli::main()
}
