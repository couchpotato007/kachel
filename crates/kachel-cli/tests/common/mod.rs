//! What the integration tests share: the backends a test runs on (ADR 0049). Every test that runs a shell or a session runs
//! on each of them, and both must give the same result.

/// The backends of the integration tests: the interpreter and the JIT (`--backend=NAME`).
pub const BACKENDS: [&str; 2] = ["interp", "jit"];

/// The `--backend` flag of `backend`.
pub fn flag(backend: &str) -> String {
    format!("--backend={backend}")
}
