//! What the integration tests share: the backends a test runs on (ADR 0049). Every test that runs a shell or a session runs
//! on each of them, and both must give the same result.

/// The sway and nested-niri helpers (ADR 0032, #260).
pub mod sway;
pub mod wayland;

/// The private `dbus-daemon` of a test and the helpers beside it (ADR 0102, point 7).
pub mod bus;

/// A StatusNotifierItem that a test offers on a bus (ADR 0105, #271). Not every test binary offers one.
#[allow(dead_code)]
pub mod item;

/// A media player that a test offers on a bus (ADR 0104, #273). Not every test binary offers one.
#[allow(dead_code)]
pub mod player;

/// The modes of the integration tests: the interpreter and the JIT (`--backend=NAME`), and `change`: no `--backend` flag, and
/// `KACHEL_CHANGE_AT=turn:2`, so that a shell that starts on the interpreter changes to compiled code at its second turn
/// (ADR 0110). A program without a shell does not change: it runs as it runs by default.
#[allow(dead_code)]
pub const BACKENDS: [&str; 3] = ["interp", "jit", "change"];

/// The modes of a test that runs only programs without a shell: such a program does not change, so `change` would run it
/// exactly as `jit` does, and the test keeps the two flags.
#[allow(dead_code)]
pub const PROGRAM_BACKENDS: [&str; 2] = ["interp", "jit"];

/// Prepares a `kachel` command for a mode of `BACKENDS`: the `--backend` flag of the mode, or for `change` the environment
/// variable that changes the shell at turn 2. The flag goes wherever the arguments are; the variable is set on the command.
#[allow(dead_code)]
pub trait WithBackend {
    fn with_backend(&mut self, mode: &str) -> &mut Self;
}

impl WithBackend for std::process::Command {
    fn with_backend(&mut self, mode: &str) -> &mut Self {
        match mode {
            "change" => self.env("KACHEL_CHANGE_AT", "turn:2"),
            backend => self.arg(format!("--backend={backend}")),
        }
    }
}

/// The inspector socket that a test holds on a headless shell (ADR 0110, #277).
#[allow(dead_code)]
pub mod live;

/// The setup of `scripts/nested-niri.sh` for the tests on a nested niri (ADR 0032 amendment, #260).
#[allow(dead_code)]
pub mod nested;

/// The lavapipe ICD file of the devshell (`KACHEL_LAVAPIPE_ICD`): every `kachel` child of the suite draws on it, so that
/// the GPU is the same on every machine (ADR 0037). It panics when the variable is missing: run the suite in the devshell.
#[allow(dead_code)]
pub fn lavapipe_icd() -> String {
    std::env::var("KACHEL_LAVAPIPE_ICD")
        .expect("KACHEL_LAVAPIPE_ICD is not set: run the suite with `nix develop -c cargo test`")
}

/// The directories that `own_directories` made on this thread. Each test runs on a thread of its own, and the golden
/// workers run their cases on threads too: when the thread ends, its directories are removed, so no run leaves them
/// behind in the temporary directory. Errors are ignored; a process that still runs in them is not waited for.
struct OwnDirectories(std::cell::RefCell<Vec<std::path::PathBuf>>);

impl Drop for OwnDirectories {
    fn drop(&mut self) {
        for dir in self.0.get_mut().iter() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

thread_local! {
    static MADE: OwnDirectories = const { OwnDirectories(std::cell::RefCell::new(Vec::new())) };
}

/// Gives a run of a `kachel` process its own, empty `XDG_STATE_HOME` and `XDG_CONFIG_HOME` below the temporary directory. The example bar
/// keeps the choices of its user in the one and writes files for niri into the other (ADR 0095): no test reads or writes the files of
/// the person who runs the tests. Every call makes directories of its own. They are removed when the thread that made
/// them ends (`OwnDirectories`), so a command must run on the thread that made it, or before that thread ends.
#[allow(dead_code)]
pub fn own_directories(command: &mut std::process::Command) -> &mut std::process::Command {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kachel-home-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, sub) in [("XDG_STATE_HOME", "state"), ("XDG_CONFIG_HOME", "config")] {
        std::fs::create_dir_all(dir.join(sub)).expect("the directory is created");
        command.env(name, dir.join(sub));
    }
    MADE.with(|made| made.0.borrow_mut().push(dir));
    command
}

/// The address of both buses in the tests that run `kachel` without a bus of their own: a path that does not exist, so
/// a call that connects fails and never reaches the bus of the machine (ADR 0102, point 7).
#[allow(dead_code)]
pub const NO_BUS: &str = "unix:path=/nonexistent/kachel-test-no-bus";

/// A `kachel` command that never reaches the developer's desktop: the niri socket and the Wayland display of the
/// session running the tests are removed, as the golden harness does. Without this, a test run inside niri or another
/// Wayland compositor talks to it, and a program waiting on its event stream never ends. It has its own
/// directories (`own_directories`), so the files of the person who runs the tests are not touched.
#[allow(dead_code)]
pub fn kachel() -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kachel"));
    // The zone of a real clock is UTC unless a test sets one: no expectation depends on the zone of the machine (ADR 0025).
    command
        .env("TZ", "UTC")
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("KACHEL_CHANGE_AT")
        .env("DBUS_SESSION_BUS_ADDRESS", NO_BUS)
        .env("DBUS_SYSTEM_BUS_ADDRESS", NO_BUS);
    command.env("VK_ICD_FILENAMES", lavapipe_icd());
    own_directories(&mut command);
    command
}

/// Waits until a connection to `socket` succeeds, polling every 20 ms for at most `within`. The file of a socket is there
/// before the shell listens, so the file alone proves nothing: only a connection shows that the shell answers. `while_waiting`
/// runs before each poll (a test checks there that the shell is still running). Panics when the time is up.
#[allow(dead_code)]
pub fn wait_for_connection(socket: &std::path::Path, within: std::time::Duration, mut while_waiting: impl FnMut()) {
    let deadline = std::time::Instant::now() + within;
    while std::os::unix::net::UnixStream::connect(socket).is_err() {
        while_waiting();
        assert!(
            std::time::Instant::now() < deadline,
            "{} did not accept a connection within {within:?}",
            socket.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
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

/// Checks the fenced code blocks of `text`, a Markdown document called `label` in the messages (ADR 0061). A block whose
/// info string starts with `kachel` needs a mode: `kachel check` (clean), `kachel error=CODES` (the codes of
/// `check --json`) or `kachel run`, which must be followed by an `output` block and passes on both backends
/// (`run_on_both_backends`). A `kachel run fake=NAME` block also gets `--fake NAME=FILE`, where FILE is written from the
/// nearest preceding `json fake=NAME` block. The block files go to `dir`, named after `label`. Returns one message for each
/// failing block.
#[allow(dead_code)]
pub fn check_blocks(label: &str, text: &str, dir: &std::path::Path) -> Vec<String> {
    let blocks = blocks(text);
    let stem: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let mut failures = Vec::new();
    // The files of a guide live in a directory of their own, so that `Shader("NAME")` finds the `wgsl file=NAME` block
    // of the same guide and no other guide's file of that name.
    let dir = dir.join(&stem);
    std::fs::create_dir_all(&dir).expect("the guide directory");
    let mut written: Vec<String> = Vec::new();
    for block in &blocks {
        let words: Vec<&str> = block.info.split_whitespace().collect();
        // A `png file=NAME from=PATH` (or `svg`, M7-11, or `ttf` and `otf`, M7-13) block copies the file PATH of the
        // repository (relative to its root) to NAME, so that `Image("NAME")` finds it (M7-10) and `font = "..."` finds
        // the face in `fonts/NAME` (M7-13). A guide has no picture or font of its own, so it names one of a golden
        // case.
        if matches!(words.first(), Some(&"png") | Some(&"svg") | Some(&"ttf") | Some(&"otf")) {
            let name = words.iter().find_map(|w| w.strip_prefix("file="));
            let from = words.iter().find_map(|w| w.strip_prefix("from="));
            let (Some(name), Some(from)) = (name, from) else {
                failures.push(format!("{label}:{}: a `{}` block needs `file=NAME from=PATH`", block.line, words[0]));
                continue;
            };
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(from);
            let target = dir.join(name);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).expect("the directory of the guide's file");
            }
            if let Err(error) = std::fs::copy(&source, &target) {
                failures.push(format!("{label}:{}: `{from}` cannot be copied: {error}", block.line));
            }
            continue;
        }
        if words.first() != Some(&"wgsl") {
            continue;
        }
        // A `wgsl` block without `file=` is documentation only; with it, its text is the file of that name.
        let Some(name) = words.iter().find_map(|w| w.strip_prefix("file=")) else {
            continue;
        };
        if written.iter().any(|w| w == name) {
            failures.push(format!("{label}:{}: `{name}` is written by two `wgsl` blocks", block.line));
            continue;
        }
        std::fs::write(dir.join(name), &block.body).expect("write the shader file");
        written.push(name.to_string());
    }
    for (i, block) in blocks.iter().enumerate() {
        let words: Vec<&str> = block.info.split_whitespace().collect();
        if words.first() != Some(&"kachel") {
            continue;
        }
        let file = dir.join(format!("{stem}_line_{}.kl", block.line));
        std::fs::write(&file, &block.body).expect("write block file");
        let fail = |msg: String| format!("{label}:{}: {msg}", block.line);

        match words.get(1).copied() {
            Some("check") => {
                let (code, stdout) = kachel_on(&["check"], &file);
                if code != 0 || !stdout.is_empty() {
                    failures.push(fail(format!("`kachel check` should be clean, got:\n{stdout}")));
                }
            }
            Some(mode) if mode.starts_with("error=") => {
                let mut expected: Vec<String> = mode["error=".len()..].split(',').map(str::to_string).collect();
                expected.sort();
                let (_, stdout) = kachel_on(&["check", "--json"], &file);
                let actual = check_codes(&stdout);
                if actual != expected {
                    failures.push(fail(format!("expected codes {expected:?}, got {actual:?}")));
                }
            }
            Some("run") => {
                let output_block = blocks.get(i + 1).filter(|b| b.info == "output");
                // `fake=NAME` gives `--fake NAME=FILE`, where FILE is written from the nearest preceding `json fake=NAME`
                // block. The file lives next to the block files, so the example needs no file of its own.
                let mut run_args: Vec<String> = vec!["run".into()];
                for name in words.iter().filter_map(|w| w.strip_prefix("fake=")) {
                    let info = format!("json fake={name}");
                    match blocks[..i].iter().rev().find(|b| b.info == info) {
                        Some(json) => {
                            let path = dir.join(format!("{stem}_fake_{name}_{}.json", block.line));
                            std::fs::write(&path, &json.body).expect("write fake file");
                            run_args.extend(["--fake".into(), format!("{name}={}", path.display())]);
                        }
                        None => {
                            failures.push(fail(format!("`fake={name}` needs a `json fake={name}` block before it")))
                        }
                    }
                }
                let run_args: Vec<&str> = run_args.iter().map(String::as_str).collect();
                match output_block {
                    None => failures.push(fail("`kachel run` must be followed directly by an `output` block".into())),
                    Some(expected) => {
                        for problem in run_on_both_backends(&run_args, &file, &expected.body) {
                            failures.push(fail(problem));
                        }
                    }
                }
            }
            _ => failures.push(fail(
                "a `kachel` block needs a mode: `kachel check`, `kachel error=CODES` or `kachel run`".into(),
            )),
        }
    }
    failures
}

/// The codes of the diagnostics in `kachel check --json` output, sorted.
#[allow(dead_code)]
pub fn check_codes(json: &str) -> Vec<String> {
    let value: serde_json::Value = serde_json::from_str(json).expect("check --json prints JSON");
    let mut codes: Vec<String> = value["diagnostics"]
        .as_array()
        .expect("a diagnostics array")
        .iter()
        .map(|d| d["code"].as_str().expect("a code").to_string())
        .collect();
    codes.sort();
    codes
}
