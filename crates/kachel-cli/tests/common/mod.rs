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

/// The lavapipe ICD file of the devshell (`KACHEL_LAVAPIPE_ICD`): every `kachel` child of the suite draws on it, so that
/// the GPU is the same on every machine (ADR 0037). It panics when the variable is missing: run the suite in the devshell.
#[allow(dead_code)]
pub fn lavapipe_icd() -> String {
    std::env::var("KACHEL_LAVAPIPE_ICD")
        .expect("KACHEL_LAVAPIPE_ICD is not set: run the suite with `nix develop -c cargo test`")
}

/// A `kachel` command that never reaches the developer's desktop: the niri socket and the Wayland display of the
/// session running the tests are removed, as the golden harness does. Without this, a test run inside niri or another
/// Wayland compositor talks to it, and a program waiting on its event stream never ends.
#[allow(dead_code)]
pub fn kachel() -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kachel"));
    command.env_remove("NIRI_SOCKET").env_remove("WAYLAND_DISPLAY");
    command.env("VK_ICD_FILENAMES", lavapipe_icd());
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

/// One fenced code block of a Markdown text (or of a doc comment): its opening line (1-based), its info string and its
/// body.
#[allow(dead_code)]
pub struct Block {
    pub line: usize,
    pub info: String,
    pub body: String,
}

/// The fenced code blocks of `text`, in order. A block that is never closed runs to the end of the text.
#[allow(dead_code)]
pub fn blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        let Some(info) = line.trim_start().strip_prefix("```") else {
            continue;
        };
        let mut body = String::new();
        for (_, body_line) in lines.by_ref() {
            if body_line.trim_end() == "```" {
                break;
            }
            body.push_str(body_line);
            body.push('\n');
        }
        blocks.push(Block { line: index + 1, info: info.trim().to_string(), body });
    }
    blocks
}

/// Runs `kachel ARGS FILE`, returning (exit code, stdout).
#[allow(dead_code)]
pub fn kachel_on(args: &[&str], file: &std::path::Path) -> (i32, String) {
    let output = kachel().args(args).arg(file).output().expect("kachel runs");
    (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs `kachel ARGS FILE` (a `run` with its flags) on the JIT, the default backend (ADR 0059), and on the interpreter
/// (ADR 0048). Both must exit 0 and print `expected`. Returns one message for each run that does not.
#[allow(dead_code)]
pub fn run_on_both_backends(args: &[&str], file: &std::path::Path, expected: &str) -> Vec<String> {
    let interp_args: Vec<&str> = args.iter().copied().chain(["--backend=interp"]).collect();
    let mut problems = Vec::new();
    let (code, stdout) = kachel_on(args, file);
    if code != 0 {
        problems.push(format!("`kachel run` exits with {code}"));
    } else if stdout != expected {
        problems.push(format!("output differs:\n--- expected\n{expected}--- actual\n{stdout}"));
    }
    let (code, stdout) = kachel_on(&interp_args, file);
    if code != 0 {
        problems.push(format!("`kachel run --backend=interp` exits with {code}"));
    } else if stdout != expected {
        problems.push(format!("interpreter output differs:\n--- expected\n{expected}--- actual\n{stdout}"));
    }
    problems
}
