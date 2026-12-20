//! What the integration tests share: the backends a test runs on (ADR 0049). Every test that runs a shell or a session runs
//! on each of them, and both must give the same result.

/// The backends of the integration tests: the interpreter and the JIT (`--backend=NAME`).
#[allow(dead_code)]
pub const BACKENDS: [&str; 2] = ["interp", "jit"];

/// The `--backend` flag of `backend`.
#[allow(dead_code)]
pub fn flag(backend: &str) -> String {
    format!("--backend={backend}")
}

/// A `kachel` command that never reaches the developer's desktop: the niri socket and the Wayland display of the
/// session running the tests are removed, as the golden harness does. Without this, a test run inside niri or another
/// Wayland compositor talks to it, and a program waiting on its event stream never ends.
#[allow(dead_code)]
pub fn kachel() -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kachel"));
    command.env_remove("NIRI_SOCKET").env_remove("WAYLAND_DISPLAY");
    command
}

/// Sets the variables of a golden case's `env` file (one `NAME=VALUE` per line) on `command`, as the golden harness does.
#[allow(dead_code)]
pub fn case_env(command: &mut std::process::Command, case_dir: &std::path::Path) {
    if let Ok(env) = std::fs::read_to_string(case_dir.join("env")) {
        for line in env.lines().filter(|line| !line.trim().is_empty()) {
            let (name, value) = line.split_once('=').expect("an env line is NAME=VALUE");
            command.env(name, value);
        }
    }
}
