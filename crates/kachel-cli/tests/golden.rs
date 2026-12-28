//! Golden tests at the CLI seam. Every directory under `tests/golden/` (repo root) that contains a
//! file `cmd` is a case: `cmd` holds one line of arguments for `kachel`, run with the case directory
//! as working directory. The expected `stdout`, `stderr` and `exit` files next to it are compared
//! with the actual output. A missing expected file means empty output (`stdout`, `stderr`) or exit
//! code 0 (`exit`). With `UPDATE_GOLDEN=1` the expected files are rewritten instead.
//!
//! There are three passes over a case (ADR 0080, ADR 0110). The first pass is the case's own run. It runs on the JIT
//! (`--backend=jit`) when the case is a shell run: a `run` with `--headless`, `--snapshot` or `--inspect-socket`, or an `mcp`
//! with `--headless`. A shell without a flag starts on the interpreter and changes to compiled code (ADR 0110), so a shell
//! case would not test the JIT from its start. Every other case runs without a flag. A case with a file `default_backend`
//! runs without a flag too, because its subject is the default run (its file holds the reason, like `interp_skip`).
//! The second pass is the differential pass (M3-01): every case that runs a program (`run`, `test`, `render`, with or
//! without `steps` or `env`) runs a second time with `--backend=interp`, the oracle, against the same expected files. Left
//! out are a case with a `--backend` flag and a case with a file `interp_skip`, which holds the reason. The expected `stderr`
//! of such a run may hold W0011 (the JIT refused a construct and the run fell back to the interpreter, ADR 0059, point 2):
//! the interpreter does not print it, so those lines are left out of the comparison. The interpreter pass only compares;
//! blessing never runs it, so it never writes its output.
//! The third pass is `golden_cases_with_a_change`: every stepped case that has a second pass runs without a flag and with
//! `KACHEL_CHANGE_AT=turn:2`, so that the shell changes from the interpreter to compiled code in the middle of its steps,
//! against the same expected files. It never blesses. After the steps the shell is asked for its `backend`: the change must
//! be `done` (asked before the first `reload` step, as a reload starts a generation on the JIT). A case is not held to it
//! only when it is listed in `CHANGE_EXEMPT` with its reason. A case that differs is reported with its cause.
//!
//! A case may have a `stdin` file (ADR 0074): it is piped to the command, which then sees its end. The MCP server cases
//! (`mcp`) use it for their requests; an `mcp --headless` case with a `stdin` file takes part in the interpreter pass too.
//!
//! A case may have an `expect` file (ADR 0080): targeted expectations on a JSON file the command writes, on its stdout or on
//! one step's stdout. A targeted JSON file is deleted after the check and is not an artifact (nor the PNG `render`
//! writes beside it); a `stdout` file that exists is compared whole unless an expectation names `stdout`.
//! Blessing never writes `expect`.
//!
//! A line of a `steps` file is `COMMAND`, `! COMMAND` (it must fail) or either with a name before it (`NAME: ! COMMAND`), which
//! an expectation addresses as `step:NAME`.
//!
//! A case whose name does not end in `_format` must not keep a whole scene (ADR 0080, `scene_problems`).
//!
//! `GOLDEN_FILTER=TEXT` runs only the cases whose path below `tests/golden/` contains TEXT. `GOLDEN_TIMES=1` with
//! `--nocapture` prints how long each case took.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[path = "common/mod.rs"]
mod common;

#[path = "golden/expect.rs"]
mod expect;
#[path = "golden/scene.rs"]
mod scene;
use expect::{Expectation, Target};

const GOLDEN_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden");

/// Applied to stdout and stderr before comparing, on both sides. It masks the timings of the JSON outputs: the number after
/// `"duration_ms": ` (`kachel test --json`), or after `"compile_ms": `, `"min": ` and `"median": ` (`kachel bench --json`)
/// becomes 0.
fn normalize(output: &str) -> String {
    const KEYS: &[&str] = &["\"duration_ms\":", "\"compile_ms\":", "\"min\":", "\"median\":"];
    let mut out = String::with_capacity(output.len());
    let mut rest = output;
    while let Some((at, key)) = KEYS.iter().filter_map(|key| rest.find(key).map(|at| (at, *key))).min() {
        let (head, tail) = rest.split_at(at + key.len());
        out.push_str(head);
        // The spacing after the colon stays as it is (pretty or compact JSON).
        let value = tail.trim_start_matches(' ');
        out.push_str(&tail[..tail.len() - value.len()]);
        out.push('0');
        rest = value.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    }
    out.push_str(rest);
    out
}

/// The actual result of one case.
struct Actual {
    stdout: String,
    stderr: String,
    /// The exit code as text, without a newline.
    exit: String,
    /// The steps of a `steps` file that did not match their expectation (see `step_mismatch`).
    step_problems: Vec<String>,
    /// The name and the stdout of each step that runs, in order (for `step:` targets).
    step_outputs: Vec<(Option<String>, String)>,
    /// The state of the change of a stepped run with a change, asked (`backend`) before the first `reload` step, or else after
    /// the last step and before the shell is killed: `done` when the shell changed to compiled code. None for every other
    /// run; `ended ...` when the shell did not answer.
    change_state: Option<String>,
}

/// One line of a `steps` file: `[NAME: ][! ]COMMAND`.
#[derive(Debug, PartialEq)]
struct Step<'a> {
    name: Option<&'a str>,
    /// The `! ` prefix marks a step whose error is the expected result (an error test of the shell): without it, a failing
    /// step fails the case.
    fails: bool,
    command: &'a str,
}

fn parse_step(line: &str) -> Step<'_> {
    let trimmed = line.trim();
    let (name, rest) = match trimmed.split_once(": ") {
        Some((name, rest)) if expect::is_step_name(name) => (Some(name), rest.trim_start()),
        _ => (None, trimmed),
    };
    match rest.strip_prefix("! ") {
        Some(command) => {
            let command = command.trim_start();
            // `! NAME: COMMAND` would run `NAME:` as the command: that always fails, so the step would pass and check nothing.
            let misplaced = command.split_once(": ").is_some_and(|(word, _)| expect::is_step_name(word));
            assert!(!misplaced, "the name of a step comes before the `!` (`NAME: ! COMMAND`): `{trimmed}`");
            Step { name, fails: true, command }
        }
        None => Step { name, fails: false, command: rest },
    }
}

/// The `kachel inspect` line that a step line runs. `advance DURATION` (`100ms`, `2s`) is `clock.advance by=N`, and `settle`
/// is `clock.advance settle=true` (ADR 0067), and `key ARGS` is `key ARGS` of the inspector (#115); any other line is run as
/// it is written.
fn step_command(command: &str) -> String {
    if let Some(duration) = command.strip_prefix("advance ") {
        let duration = duration.trim();
        let ms = match duration.strip_suffix("ms") {
            Some(ms) => ms.parse::<i64>().expect("a duration in ms"),
            None => {
                duration.strip_suffix('s').expect("a duration in ms or s").parse::<i64>().expect("a duration in s")
                    * 1000
            }
        };
        return format!("inspect --socket {{socket}} clock.advance by={ms}");
    }
    if command == "settle" {
        return "inspect --socket {socket} clock.advance settle=true".to_string();
    }
    if let Some(args) = command.strip_prefix("key ") {
        return format!("inspect --socket {{socket}} key {}", args.trim());
    }
    command.to_string()
}

/// Whether a step failed: a non-zero exit, or an error (`error[`) printed on either stream.
fn step_failed(success: bool, output: &str) -> bool {
    !success || output.contains("error[")
}

/// Whether a step contradicts its expectation: a step marked `!` must fail, any other step must not.
fn step_mismatch(expect_failure: bool, failed: bool) -> bool {
    expect_failure != failed
}

fn collect_cases(dir: &Path, cases: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.expect("readable directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.join("cmd").is_file() {
                cases.push(path.clone());
            }
            collect_cases(&path, cases);
        }
    }
}

/// The lavapipe ICD file of the devshell: every `kachel` process of the suite draws on it (ADR 0037). It panics when the
/// variable is missing, which only happens outside the devshell.
fn lavapipe_icd() -> String {
    std::env::var("KACHEL_LAVAPIPE_ICD")
        .expect("KACHEL_LAVAPIPE_ICD is not set: run the suite with `nix develop -c cargo test`")
}

/// Whether a command runs the aarch64 cross check (ADR 0059, point 3). It is the same work for the same program, so a program
/// that cases share (a path that leaves the case directory, such as `examples/bar`) is checked once per subcommand and
/// process; every other command is checked.
fn cross_checks(dir: &Path, args: &[String]) -> bool {
    static CHECKED: std::sync::Mutex<BTreeSet<(String, PathBuf)>> = std::sync::Mutex::new(BTreeSet::new());
    let Some(program) = args.iter().skip(1).find(|arg| arg.starts_with("../")) else {
        return true;
    };
    // The interpreter pass generates no code: it must not take the check from the run on the JIT.
    if args.iter().any(|arg| arg.contains("interp")) {
        return true;
    }
    let program = fs::canonicalize(dir.join(program)).unwrap_or_else(|_| dir.join(program));
    CHECKED.lock().expect("the set of checked programs").insert((args[0].clone(), program))
}

/// A `kachel` command for a case: its arguments, run in the case directory with the variables of its `env` file.
fn case_command(dir: &Path, args: &[String], change: Option<&str>) -> Command {
    // A case never reaches the niri of the developer's session: without a socket the niri service has no backend (W0002).
    // A case may name its own variables in an `env` file, one `NAME=VALUE` per line (for example a socket that does not exist).
    // `LD_LIBRARY_PATH=/nonexistent` hides libwayland and libvulkan where no system copy exists (the devshell, NixOS, the Debian
    // container), so that the run-time library error (E0030) can be checked. `WAYLAND_SOCKET=0` (an inherited fd, a valid one
    // here) makes wayland-client skip the socket path, which would fail first with E0016, and reach the library check.
    let mut command = Command::new(env!("CARGO_BIN_EXE_kachel"));
    // The display of the developer's session is not used either: a run without `--headless` shows its bars there (ADR 0032).
    // Every case runs with the leak check (ADR 0054, point 6): a run that ends with a heap object alive exits with 70.
    // Every program also runs the aarch64 cross check (`cross_checks`): a failing lowering is an unexpected stderr line.
    // Every process draws on the GPU, the lavapipe of the devshell (ADR 0037): a developer's shell does not decide.
    // The system fonts are those of the case's `env` file (M7-14): the fonts of the developer's machine are not read.
    command
        .args(args)
        .env("KACHEL_LEAK_CHECK", "1")
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("KACHEL_FONT_DIRS")
        .env_remove("KACHEL_ICON_DIRS")
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        // No case reaches a D-Bus bus of the machine: both addresses are paths that do not exist (ADR 0102, point 7).
        .env("DBUS_SESSION_BUS_ADDRESS", common::NO_BUS)
        .env("DBUS_SYSTEM_BUS_ADDRESS", common::NO_BUS)
        .current_dir(dir);
    if cross_checks(dir, args) {
        command.env("KACHEL_JIT_CROSS_CHECK", "1");
    }
    // No case reads or writes the state or the configuration of the person who runs the tests. A case that needs its own sets
    // the variables in its `env` file, or uses the fake disk (`--fake fs=DIR`).
    common::own_directories(&mut command);
    if let Ok(env) = fs::read_to_string(dir.join("env")) {
        for line in env.lines().filter(|line| !line.trim().is_empty()) {
            let (name, value) = line
                .split_once('=')
                .unwrap_or_else(|| panic!("a line of {} is not NAME=VALUE: {line}", dir.join("env").display()));
            command.env(name, value);
        }
    }
    // The change of the third pass (`golden_cases_with_a_change`) is set after the case's own `env` file.
    if let Some(at) = change {
        command.env("KACHEL_CHANGE_AT", at);
    }
    command
}

/// Kills the shell of an `inspect` case when it goes out of scope, also when the case fails (ADR 0031).
struct Shell(Child);

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The socket of the shell of an `inspect` case: a short path in the temporary directory (Unix socket paths are short).
/// Every call gets its own directory, as the cases run in parallel.
fn case_socket() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("kachel-golden-{}-{n}", std::process::id())).join("s.sock")
}

/// An `inspect` case (`steps` file, ADR 0031). `cmd` starts a shell with `{socket}` for its socket, in the background. The
/// steps (one `kachel` argument line each, `{socket}` replaced) run in order; their transcript is the stdout. The stderr of
/// the shell is the stderr. The shell is killed at the end, also on failure. What the shell prints is not in the
/// transcript: its timers print at no fixed point between the steps, so the output is read by a `logs` step (ADR 0031).
fn run_steps(dir: &Path, cmd: &str, steps: &str, change: Option<&str>) -> Actual {
    let socket = case_socket();
    let scratch = socket.parent().expect("the socket has a directory").to_path_buf();
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).expect("a scratch directory for the socket");
    let substitute = |line: &str| line.replace("{socket}", &socket.display().to_string());
    let shell_args: Vec<String> = substitute(cmd).split_whitespace().map(str::to_string).collect();
    let shell_err = fs::File::create(scratch.join("shell.err")).expect("a file for the stderr of the shell");
    let child = case_command(dir, &shell_args, change)
        .stdout(Stdio::null())
        .stderr(shell_err)
        .spawn()
        .expect("the shell starts");
    let mut shell = Shell(child);
    // The file is there after `bind`, but a connection is refused until `listen`: only a connection shows that it is open.
    common::wait_for_connection(&socket, Duration::from_secs(30), || {
        if let Ok(Some(status)) = shell.0.try_wait() {
            panic!("the shell exited before it opened its socket ({status})");
        }
    });
    let mut transcript = String::new();
    let mut step_problems = Vec::new();
    let mut step_outputs: Vec<(Option<String>, String)> = Vec::new();
    // The change of the first generation, asked before the first `reload` step: a reload starts a generation that compiles
    // before `main` (ADR 0110), so the answer after it is the answer of that generation.
    let mut change_before_reload: Option<String> = None;
    for line in steps.lines().filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#')) {
        let Step { name, fails, command } = parse_step(line);
        if name.is_some_and(|name| step_outputs.iter().any(|(other, _)| other.as_deref() == Some(name))) {
            step_problems.push(format!("  two steps are named `{}`", name.unwrap_or_default()));
        }
        let run = step_command(command);
        let args: Vec<String> = substitute(&run).split_whitespace().map(str::to_string).collect();
        if change.is_some() && change_before_reload.is_none() && args.iter().any(|arg| arg == "reload") {
            change_before_reload = Some(ask_change_state(dir, &socket));
        }
        let output = case_command(dir, &args, change).output().expect("kachel runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        step_outputs.push((name.map(str::to_string), stdout.to_string()));
        transcript.push_str(&format!("$ {command}\n"));
        transcript.push_str(&stdout);
        transcript.push_str(&stderr);
        if !output.status.success() {
            transcript.push_str(&format!("exit {}\n", output.status.code().unwrap_or(-1)));
        }
        let failed = step_failed(output.status.success(), &format!("{stdout}{stderr}"));
        if step_mismatch(fails, failed) {
            let expectation = if fails { "was marked `!` and should fail" } else { "failed" };
            step_problems.push(format!("  step `{command}` {expectation}"));
            step_problems.extend(format!("{stdout}{stderr}").lines().map(|line| format!("    {line}")));
        }
    }
    let change_state = change.map(|_| change_before_reload.unwrap_or_else(|| ask_change_state(dir, &socket)));
    shell.0.kill().expect("the shell is killed");
    shell.0.wait().expect("the shell is reaped");
    let stderr = fs::read_to_string(scratch.join("shell.err")).unwrap_or_default();
    let _ = fs::remove_dir_all(&scratch);
    drop(shell);
    Actual {
        stdout: normalize(&transcript),
        stderr: normalize(&stderr),
        exit: "0".to_string(),
        step_problems,
        step_outputs,
        change_state,
    }
}

/// The `change` of the shell's `backend` answer, asked over `socket` with `kachel inspect` (the same socket the steps use).
/// Any failure to get the answer is text that starts with `ended`: the shell is not running, or does not answer.
fn ask_change_state(dir: &Path, socket: &Path) -> String {
    let socket = socket.display().to_string();
    let args = ["inspect", "--socket", socket.as_str(), "--json", "backend"].map(str::to_string);
    let output = case_command(dir, &args, None).output().expect("kachel runs");
    if !output.status.success() {
        return format!("ended: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    match serde_json::from_slice::<serde_json::Value>(&output.stdout) {
        Ok(answer) => {
            answer["change"].as_str().map_or_else(|| format!("ended: no `change` in {answer}"), str::to_string)
        }
        Err(error) => format!("ended: the answer is not JSON ({error})"),
    }
}

/// The flag of the first pass of a case (see the module comment): `--backend=jit` for a shell run, none otherwise. A case
/// with a `default_backend` file, or one that names its own `--backend`, gets none.
fn first_pass_flag(dir: &Path) -> Option<&'static str> {
    if dir.join("default_backend").exists() {
        return None;
    }
    let cmd = fs::read_to_string(dir.join("cmd")).unwrap_or_default();
    let words: Vec<&str> = cmd.split_whitespace().collect();
    if words.iter().any(|word| word.starts_with("--backend")) {
        return None;
    }
    let shell_run = match words.first() {
        Some(&"run") => words.iter().any(|word| matches!(*word, "--headless" | "--snapshot" | "--inspect-socket")),
        Some(&"mcp") => words.contains(&"--headless"),
        _ => false,
    };
    shell_run.then_some("--backend=jit")
}

/// Runs a case. `backend` is a flag inserted right after the subcommand (the first pass passes `--backend=jit` for a shell,
/// the interpreter pass `--backend=interp`). `change` sets `KACHEL_CHANGE_AT` (the third pass).
fn run_case(dir: &Path, backend: Option<&str>, change: Option<&str>) -> Actual {
    let cmd =
        fs::read_to_string(dir.join("cmd")).unwrap_or_else(|e| panic!("cannot read cmd in {}: {e}", dir.display()));
    let mut args: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
    if let Some(flag) = backend {
        args.insert(1, flag.to_string());
    }
    if let Ok(steps) = fs::read_to_string(dir.join("steps")) {
        return run_steps(dir, &args.join(" "), &steps, change);
    }
    let mut command = case_command(dir, &args, change);
    if let Ok(stdin) = fs::File::open(dir.join("stdin")) {
        command.stdin(Stdio::from(stdin));
    }
    let output = command.output().expect("kachel runs");
    Actual {
        stdout: normalize(&String::from_utf8_lossy(&output.stdout)),
        stderr: normalize(&String::from_utf8_lossy(&output.stderr)),
        exit: output.status.code().unwrap_or(-1).to_string(),
        step_problems: Vec::new(),
        step_outputs: Vec::new(),
        change_state: None,
    }
}

/// The expectations of a case (its `expect` file, ADR 0080); no file means none. A broken file is a bug of the case.
fn read_expectations(case: &Path) -> Vec<Expectation> {
    let Ok(text) = fs::read_to_string(case.join("expect")) else {
        return Vec::new();
    };
    expect::parse(&text).unwrap_or_else(|message| panic!("{}: {message}", case.display()))
}

/// The problems of a result against the expectations of a case. A JSON target is read from the case directory, the stdout of
/// the command, or the stdout of one step; each expectation is checked against its document.
fn expect_problems(case: &Path, actual: &Actual, expectations: &[Expectation]) -> Vec<String> {
    expectations
        .iter()
        .filter_map(|e| {
            let document: Result<serde_json::Value, String> = match &e.target {
                Target::File(name) => match fs::read_to_string(case.join(name)) {
                    Ok(text) => serde_json::from_str(&text).map_err(|err| format!("{name} is not JSON: {err}")),
                    Err(err) => Err(format!("{name} cannot be read: {err}")),
                },
                Target::Stdout => {
                    serde_json::from_str(&actual.stdout).map_err(|err| format!("stdout is not JSON: {err}"))
                }
                Target::Step(name) => match actual.step_outputs.iter().find(|(step, _)| step.as_ref() == Some(name)) {
                    Some((_, text)) => {
                        serde_json::from_str(text).map_err(|err| format!("step:{name} is not JSON: {err}"))
                    }
                    None => Err(format!("no step is named `{name}`")),
                },
            };
            match document {
                Ok(doc) => expect::check(e, &doc).err().map(|message| vec![message]),
                Err(reason) => Some(vec![format!("  expect line {}: `{}`: {reason}", e.line, e.text)]),
            }
        })
        .flatten()
        .collect()
}

/// Deletes the JSON files that the expectations name (ADR 0080): the command writes them, the harness reads and deletes
/// them, so they never show up in `git status`. For a target `X.json`, `X.png` goes too when it is not an artifact (`render`
/// always writes both). Errors are ignored.
fn remove_targets(case: &Path, expectations: &[Expectation], artifacts: &[(String, Option<Vec<u8>>)]) {
    for e in expectations {
        let Target::File(name) = &e.target else {
            continue;
        };
        let _ = fs::remove_file(case.join(name));
        if let Some(stem) = name.strip_suffix(".json") {
            let png = format!("{stem}.png");
            if !artifacts.iter().any(|(file, _)| *file == png) {
                let _ = fs::remove_file(case.join(png));
            }
        }
    }
}

/// Whether the stdout of the command is not compared whole: an expectation names `stdout`, or the case has step
/// expectations and no `stdout` file (a kept file is always compared, so a stale one fails; ADR 0080).
fn stdout_is_targeted(expectations: &[Expectation], case: &Path) -> bool {
    let steps = expectations.iter().any(|e| matches!(e.target, Target::Step(_)));
    expectations.iter().any(|e| matches!(e.target, Target::Stdout)) || (steps && !case.join("stdout").exists())
}

/// The guard of ADR 0080: a case keeps a whole scene only when its name ends in `_format`. Looked at is what the case keeps:
/// its JSON artifacts, and its stdout or the output of its steps when no expectation targets them.
fn scene_problems(case: &Path, actual: &Actual, artifacts: &[String], stdout_targeted: bool) -> Vec<String> {
    let name = case.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with("_format") {
        return Vec::new();
    }
    let mut places = Vec::new();
    for file in artifacts.iter().filter(|file| file.ends_with(".json")) {
        if fs::read_to_string(case.join(file)).is_ok_and(|text| scene::holds_scene(&text)) {
            places.push(format!("the artifact {file}"));
        }
    }
    if !stdout_targeted {
        if actual.step_outputs.is_empty() && scene::holds_scene(&actual.stdout) {
            places.push("its stdout".to_string());
        }
        for (at, (step, text)) in actual.step_outputs.iter().enumerate() {
            if scene::holds_scene(text) {
                let step = step.as_ref().map_or_else(|| format!("step {}", at + 1), |step| format!("step `{step}`"));
                places.push(format!("the output of {step}"));
            }
        }
    }
    places
        .into_iter()
        .map(|place| {
            format!(
                "  case `{name}` keeps a whole scene in {place}: only a `*_format` case does (ADR 0080). Check the values that \
                 show the behaviour in an `expect` file."
            )
        })
        .collect()
}

fn read_expected(dir: &Path, name: &str, default: &str) -> String {
    match fs::read_to_string(dir.join(name)) {
        Ok(text) => normalize(&text),
        Err(_) => default.to_string(),
    }
}

/// Appends a description of the differences between `expected` and `actual` to `problems`.
fn compare(problems: &mut Vec<String>, channel: &str, expected: &str, actual: &str) {
    if expected == actual {
        return;
    }
    problems.push(format!("  {channel} differs:"));
    let exp_lines: Vec<&str> = expected.lines().collect();
    let act_lines: Vec<&str> = actual.lines().collect();
    for i in 0..exp_lines.len().max(act_lines.len()) {
        let exp = exp_lines.get(i);
        let act = act_lines.get(i);
        if exp != act {
            if let Some(line) = exp {
                problems.push(format!("    -{line}"));
            }
            if let Some(line) = act {
                problems.push(format!("    +{line}"));
            }
        }
    }
}

/// The files a case compares byte for byte: the names in its `artifacts` file (one per line, such as `out.png`), with
/// the contents they have before the command runs. A missing file has `None`. With `UPDATE_GOLDEN=1` the command
/// writes them, which blesses them.
fn read_artifacts(dir: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let Ok(names) = fs::read_to_string(dir.join("artifacts")) else {
        return Vec::new();
    };
    names
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| (name.to_string(), fs::read(dir.join(name)).ok()))
        .collect()
}

/// Whether blessing writes an `exit` file: when the case has one already, or when the exit code is not 0. A missing `exit`
/// file means exit code 0 (`compare`), so a case that exits 0 without the file keeps having none.
fn exit_file_wanted(has_file: bool, exit: &str) -> bool {
    has_file || exit.trim() != "0"
}

/// Blessing writes the expected files. `stdout_targeted`: no `stdout` file is written (the expectations check it).
fn write_expected(dir: &Path, actual: &Actual, stdout_targeted: bool) {
    if !stdout_targeted && (!actual.stdout.is_empty() || dir.join("stdout").exists()) {
        fs::write(dir.join("stdout"), &actual.stdout).expect("write stdout");
    }
    if !actual.stderr.is_empty() || dir.join("stderr").exists() {
        fs::write(dir.join("stderr"), &actual.stderr).expect("write stderr");
    }
    if exit_file_wanted(dir.join("exit").exists(), &actual.exit) {
        fs::write(dir.join("exit"), format!("{}\n", actual.exit)).expect("write exit");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        check_case, exit_file_wanted, first_pass_flag, parse_step, scene_problems, step_failed, step_mismatch, Actual,
        Step,
    };
    use std::path::PathBuf;

    /// A `!` prefix marks a step that is expected to fail, a `NAME: ` before it names the step; the command has neither.
    #[test]
    fn a_step_has_an_optional_name_and_an_optional_bang() {
        let tree = "inspect --socket {socket} tree";
        assert_eq!(parse_step(tree), Step { name: None, fails: false, command: tree });
        assert_eq!(parse_step(&format!("  ! {tree}  ")), Step { name: None, fails: true, command: tree });
        assert_eq!(
            parse_step(&format!("at_rest: {tree}")),
            Step { name: Some("at_rest"), fails: false, command: tree }
        );
        assert_eq!(parse_step(&format!("gone: ! {tree}")), Step { name: Some("gone"), fails: true, command: tree });
        // Text with a colon in an argument is no name.
        assert_eq!(parse_step("inspect find text=a: b").name, None);
    }

    /// Regression: `! NAME: COMMAND` ran `NAME:` as the command, and its failure passed for the expected one (#157).
    #[test]
    #[should_panic(expected = "the name of a step comes before the `!`")]
    fn a_name_after_the_bang_is_refused() {
        parse_step("! gone: inspect --socket {socket} tree");
    }

    /// A case directory with the given files, for a test of the harness itself.
    fn case_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-harness-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    const SHELL: (&str, &str) = ("cmd", "run --headless --inspect-socket {socket} main.kl\n");
    /// A shell that logs `2`. With `KACHEL_JIT_FAULT=print_plus_one` the JIT logs `3`.
    const PRINTS: (&str, &str) = (
        "main.kl",
        "import \"kachel/shell\"\n\ncomponent Bar()\n  Text { text = \"x\" }\nend\n\npub fn main()\n  print(2)\n  \
         shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 20px}, Bar {})\nend\n",
    );

    /// A stepped case runs on the interpreter too, with its `env` file: a difference between the backends fails it.
    #[test]
    fn a_stepped_case_that_differs_between_the_backends_fails() {
        let logs = ("steps", "said: inspect --socket {socket} --json logs\n");
        let jit_value = ("expect", "step:said . entries[0].text = \"3\"\n");
        let fault = ("env", "KACHEL_JIT_FAULT=print_plus_one\n");
        let failures = check_case(&case_dir("differs", &[SHELL, PRINTS, logs, jit_value, fault]), "differs", false);
        assert_eq!(failures.len(), 1, "{failures:?}");
        for part in ["case differs on the interpreter", "expect line 1", "step:said", "expected \"3\", got \"2\""] {
            assert!(failures[0].contains(part), "no `{part}` in {}", failures[0]);
        }
        // The same case without the fault is the same on both, and wrong on both.
        let failures = check_case(&case_dir("same", &[SHELL, PRINTS, logs, jit_value]), "same", false);
        assert_eq!(failures.len(), 2, "{failures:?}");
        assert!(failures[0].contains("case same on the JIT"), "{}", failures[0]);
        // A case that says why it cannot run on the interpreter does not.
        let skip = ("interp_skip", "the fault is on the JIT only\n");
        let files = [SHELL, PRINTS, logs, jit_value, fault, skip];
        assert_eq!(check_case(&case_dir("skipped", &files), "skipped", false), Vec::<String>::new());
    }

    /// The first pass runs a shell on the JIT (`--backend=jit`), and the default run only where the case says so.
    #[test]
    fn the_first_pass_runs_a_shell_on_the_jit_unless_the_case_is_the_default_run() {
        let headless = case_dir("first_headless", &[SHELL]);
        assert_eq!(first_pass_flag(&headless), Some("--backend=jit"));
        let mcp = case_dir("first_mcp", &[("cmd", "mcp --headless main.kl\n")]);
        assert_eq!(first_pass_flag(&mcp), Some("--backend=jit"));
        let plain = case_dir("first_plain", &[("cmd", "run main.kl\n")]);
        assert_eq!(first_pass_flag(&plain), None, "a plain run is no shell run");
        let named = case_dir("first_named", &[("cmd", "run --headless --backend=both main.kl\n")]);
        assert_eq!(first_pass_flag(&named), None, "a case that names its backend keeps it");
        let default = case_dir("first_default", &[SHELL, ("default_backend", "the subject is the default run\n")]);
        assert_eq!(first_pass_flag(&default), None);
    }

    /// An expectation on a step that is not there and a name used twice fail the case with a message that says so.
    #[test]
    fn unknown_and_repeated_step_names_fail_the_case() {
        let steps = ("steps", "a: inspect --socket {socket} --json logs\na: inspect --socket {socket} --json logs\n");
        let expect = ("expect", "step:b . entries[0].text = \"2\"\n");
        let failures = check_case(&case_dir("names", &[SHELL, PRINTS, steps, expect]), "names", false).join("\n");
        assert!(failures.contains("no step is named `b`"), "{failures}");
        assert!(failures.contains("two steps are named `a`"), "{failures}");
    }

    const SCENE: &str = r#"{"size": {"w": 1}, "root": {"type": "Bar", "bounds": {"x": 0}, "children": []}}"#;

    fn printed(stdout: &str, steps: &[(Option<&str>, &str)]) -> Actual {
        Actual {
            change_state: None,
            stdout: stdout.to_string(),
            stderr: String::new(),
            exit: "0".to_string(),
            step_problems: Vec::new(),
            step_outputs: steps.iter().map(|(name, text)| (name.map(str::to_string), text.to_string())).collect(),
        }
    }

    /// A stepped case with an expectation on a step and a kept `stdout` file compares the file whole: a stale one fails
    /// (ADR 0080). Without the file the step expectation alone decides.
    #[test]
    fn a_kept_stdout_of_a_stepped_case_is_compared_whole() {
        let logs = ("steps", "said: inspect --socket {socket} --json logs\n");
        let jit_value = ("expect", "step:said . entries[0].text = \"2\"\n");
        let stale =
            check_case(&case_dir("stale", &[SHELL, PRINTS, logs, jit_value, ("stdout", "stale\n")]), "stale", false);
        assert!(!stale.is_empty() && stale.iter().all(|f| f.contains("stdout")), "{stale:?}");
        let alone = check_case(&case_dir("alone", &[SHELL, PRINTS, logs, jit_value]), "alone", false);
        assert!(alone.is_empty(), "{alone:?}");
    }

    /// The guard (ADR 0080) refuses a whole scene in each of the three places and names the case, the place and the rule; a
    /// `*_format` case may keep it.
    #[test]
    fn a_whole_scene_is_kept_only_in_a_format_case() {
        let theme = case_dir("guard_theme", &[("out.json", SCENE)]);
        let format = case_dir("guard_format", &[("out.json", SCENE)]);
        let artifacts = ["out.json".to_string()];
        let nothing = printed("", &[]);
        let stdout = printed(SCENE, &[]);
        let steps = printed(SCENE, &[(None, "clicked"), (Some("open"), SCENE), (None, SCENE)]);
        let refused = |actual: &Actual, artifacts: &[String]| scene_problems(&theme, actual, artifacts, false);

        let in_artifact = refused(&nothing, &artifacts);
        assert_eq!(in_artifact.len(), 1);
        for part in ["guard_theme", "the artifact out.json", "`*_format`", "ADR 0080"] {
            assert!(in_artifact[0].contains(part), "{part}: {}", in_artifact[0]);
        }
        assert!(refused(&stdout, &[])[0].contains("in its stdout"));
        let in_steps = refused(&steps, &[]);
        assert_eq!(in_steps.len(), 2);
        assert!(in_steps[0].contains("the output of step `open`") && in_steps[1].contains("the output of step 3"));

        for actual in [&nothing, &stdout, &steps] {
            assert!(scene_problems(&format, actual, &artifacts, false).is_empty());
        }
        // Expectations on the stdout or a step: the case keeps no output.
        assert!(scene_problems(&theme, &steps, &[], true).is_empty());
    }

    /// A step fails on a non-zero exit or on an `error[` line of either stream, and only then.
    #[test]
    fn a_step_fails_on_exit_or_on_an_error_line() {
        assert!(!step_failed(true, "tree\n"));
        assert!(step_failed(false, "no node\n"));
        assert!(step_failed(true, "error[E0025]: no node at `0/9`\n"));
    }

    /// A step without `!` must succeed; a step with `!` must fail. Both other combinations are a mismatch.
    #[test]
    fn a_step_must_fail_exactly_when_it_is_marked() {
        assert!(!step_mismatch(false, false));
        assert!(!step_mismatch(true, true));
        assert!(step_mismatch(false, true));
        assert!(step_mismatch(true, false));
    }

    /// Blessing writes `exit` only where a case has one or the code is not 0; a case without the file and exit 0 stays so.
    #[test]
    fn exit_file_is_written_only_when_it_exists_or_the_code_is_not_zero() {
        assert!(!exit_file_wanted(false, "0"));
        assert!(!exit_file_wanted(false, "0\n"));
        assert!(exit_file_wanted(true, "0"));
        assert!(exit_file_wanted(false, "1"));
        assert!(exit_file_wanted(false, "70"));
        assert!(exit_file_wanted(true, "2"));
    }
}

/// Whether a case takes part in the interpreter pass: it runs a program (`run`, `test`, `render`, also with `steps`, or an
/// `mcp --headless` with a `stdin`), it names no backend itself, and it has no `interp_skip` file, which holds the reason why
/// it cannot run there (ADR 0080).
fn has_interp_pass(dir: &Path) -> bool {
    let Ok(cmd) = fs::read_to_string(dir.join("cmd")) else {
        return false;
    };
    // An `mcp --headless` case runs its program in a child shell, so it has the same two backends (ADR 0074).
    let runs_program = match cmd.split_whitespace().next() {
        Some("run" | "test" | "render") => true,
        Some("mcp") => cmd.split_whitespace().any(|word| word == "--headless") && dir.join("stdin").exists(),
        _ => false,
    };
    if let Ok(reason) = fs::read_to_string(dir.join("interp_skip")) {
        assert!(!reason.trim().is_empty(), "{}: `interp_skip` gives no reason", dir.display());
        return false;
    }
    runs_program && !cmd.split_whitespace().any(|word| word.starts_with("--backend"))
}

/// The bytes now in the case directory of each named artifact (`None` for a missing file).
fn artifact_bytes(case: &Path, names: &[String]) -> Vec<Option<Vec<u8>>> {
    names.iter().map(|name| fs::read(case.join(name)).ok()).collect()
}

/// The artifacts (`read_artifacts`) that differ from the files now in the case directory, byte for byte.
fn artifact_differences(case: &Path, artifacts: &[(String, Option<Vec<u8>>)]) -> Vec<String> {
    artifacts
        .iter()
        .filter(|(file, expected)| fs::read(case.join(file)).ok() != *expected)
        .map(|(file, _)| format!("  artifact {file} differs (byte for byte)"))
        .collect()
}

/// The W0011 lines (text or JSON) of an expected stderr are the fallback of the JIT (ADR 0059), which the interpreter does not print.
fn without_fallback_warnings(text: &str) -> String {
    text.lines().filter(|line| !line.contains("W0011")).map(|line| format!("{line}\n")).collect()
}

/// The differences of a result from the expected stdout, stderr and exit code of a case (artifacts are not compared).
/// `interp` compares with the expected stderr of the interpreter, which has no fallback warnings. `stdout_targeted`: the
/// stdout is checked by the expectations (`stdout_is_targeted`), not compared whole.
fn differences(case: &Path, actual: &Actual, interp: bool, stdout_targeted: bool) -> Vec<String> {
    let mut problems = actual.step_problems.clone();
    let mut expected_stderr = read_expected(case, "stderr", "");
    if interp {
        expected_stderr = without_fallback_warnings(&expected_stderr);
    }
    if !stdout_targeted {
        compare(&mut problems, "stdout", &read_expected(case, "stdout", ""), &normalize(&actual.stdout));
    }
    compare(&mut problems, "stderr", &expected_stderr, &normalize(&actual.stderr));
    let expected_exit = read_expected(case, "exit", "0");
    if expected_exit.trim() != actual.exit {
        problems.push(format!("  exit: expected {}, got {}", expected_exit.trim(), actual.exit));
    }
    problems
}

#[test]
fn golden_cases() {
    let update = std::env::var_os("UPDATE_GOLDEN").is_some();
    let mut all = Vec::new();
    collect_cases(Path::new(GOLDEN_ROOT), &mut all);
    assert!(!all.is_empty(), "no golden cases found under {GOLDEN_ROOT}");
    let failures = for_each_case(|_| true, |case, name| check_case(case, name, update));
    assert!(
        failures.is_empty(),
        "{} golden case(s) differ (run with UPDATE_GOLDEN=1 to accept):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The third pass (ADR 0110): every stepped case with a second pass runs without a flag and with `KACHEL_CHANGE_AT=turn:2`,
/// so that the shell changes to compiled code in the middle of its steps. It compares with the same expected files and never
/// blesses (blessing skips it). A case that differs is reported with its cause: it is not blessed and not skipped.
#[test]
fn golden_cases_with_a_change() {
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        return;
    }
    CHANGED_CASES.store(0, std::sync::atomic::Ordering::Relaxed);
    let failures = for_each_case(|case| has_interp_pass(case) && case.join("steps").exists(), check_change_case);
    eprintln!(
        "{} stepped golden case(s) changed to compiled code; {} listed in CHANGE_EXEMPT",
        CHANGED_CASES.load(std::sync::atomic::Ordering::Relaxed),
        CHANGE_EXEMPT.len()
    );
    assert!(
        failures.is_empty(),
        "{} stepped golden case(s) differ when the shell changes at turn 2:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The cases under `tests/golden/` that `select` takes (and `GOLDEN_FILTER` allows), checked by `check` on one thread per core.
/// The failures come in the order of the cases.
fn for_each_case(select: impl Fn(&Path) -> bool, check: impl Fn(&Path, &str) -> Vec<String> + Sync) -> Vec<String> {
    let mut cases = Vec::new();
    collect_cases(Path::new(GOLDEN_ROOT), &mut cases);
    if let Ok(filter) = std::env::var("GOLDEN_FILTER") {
        let path = |case: &PathBuf| case.strip_prefix(GOLDEN_ROOT).unwrap_or(case).display().to_string();
        cases.retain(|case| path(case).contains(&filter));
    }
    cases.retain(|case| select(case));

    let names: Vec<String> =
        cases.iter().map(|case| case.strip_prefix(GOLDEN_ROOT).unwrap_or(case).display().to_string()).collect();
    // The cases are independent (each writes only in its own directory and has its own socket): they run on one thread per
    // core, and the failures are reported in the order of the cases.
    let times = std::env::var_os("GOLDEN_TIMES").is_some();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut results: Vec<(usize, Vec<String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(case) = cases.get(at) else { break };
                        let start = std::time::Instant::now();
                        done.push((at, check(case, &names[at])));
                        if times {
                            eprintln!("{:6.1} s  {}", start.elapsed().as_secs_f32(), names[at]);
                        }
                    }
                    done
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().expect("a golden worker")).collect()
    });
    results.sort_by_key(|(at, _)| *at);
    results.into_iter().flat_map(|(_, failures)| failures).collect()
}

/// The stepped cases that the third pass does not hold to a change, each with its reason. A stepped case is listed when its
/// shell has fewer than two turns, so that the change at turn 2 never happens (the answer of `backend` is `none`), or when
/// it ends before the change (the answer is `ended`). The entries below are a bug that is reported and not fixed: their
/// shells answer `none` at once, because `first_plan` finds no component. Every other stepped case must answer `done`; a
/// listed case that does change is a stale entry and fails.
const CHANGE_EXEMPT: [(&str, &str); 19] = [
    ("inspect/advance_needs_fake", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("inspect/dbus_serve", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("inspect/fs_write_in_prop", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("inspect/icons_set_theme_binding", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("inspect/media_idle", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("inspect/media_position", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("inspect/record_needs_fake", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/media_players", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_contents", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_history", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_keep", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_limit", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_many_actions", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_rules", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/notifications_time", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/tray_clicks", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/tray_items", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/tray_menu", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
    ("run/tray_watcher", "a bug, not a timing: the bar is an inline element of `main` (no `component`), so `first_plan` finds no shell and the first generation keeps the JIT (ADR 0110, point 7 wants a shell to change); a shell is not yet known before `main` runs"),
];

/// The stepped cases of the last run of `golden_cases_with_a_change` whose shell changed (`backend` answered `done`).
static CHANGED_CASES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The third pass of one stepped case (`golden_cases_with_a_change`): its stdout, stderr, exit code and expectations, as the
/// first pass gives them, with the shell changed at turn 2. Its `backend` answer must be `done`, unless the case is listed in
/// `CHANGE_EXEMPT`.
fn check_change_case(case: &Path, name: &str) -> Vec<String> {
    let expectations = read_expectations(case);
    let targeted = stdout_is_targeted(&expectations, case);
    let actual = run_case(case, None, Some("turn:2"));
    let mut problems = differences(case, &actual, false, targeted);
    problems.extend(expect_problems(case, &actual, &expectations));
    if let Some(state) = actual.change_state.as_deref() {
        let listed = CHANGE_EXEMPT.iter().any(|(listed, _)| *listed == name);
        match (state, listed) {
            ("done", false) => {
                CHANGED_CASES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            ("done", true) => {
                problems.push("  listed in CHANGE_EXEMPT but the shell changed: remove the entry".to_string())
            }
            (_, false) => {
                problems.push(format!("  the shell did not change to compiled code: `backend` answers `{state}`"))
            }
            (_, true) => {}
        }
    }
    let artifacts = read_artifacts(case);
    remove_targets(case, &expectations, &artifacts);
    if problems.is_empty() {
        Vec::new()
    } else {
        vec![format!("case {name} when the shell changes at turn 2\n{}", problems.join("\n"))]
    }
}

/// Runs one case (and its interpreter pass and determinism run) and returns its failures; with `update` it blesses instead.
fn check_case(case: &Path, name: &str, update: bool) -> Vec<String> {
    let mut failures = Vec::new();
    // The expected artifacts are read before the command, which overwrites them.
    let artifacts = read_artifacts(case);
    let expectations = read_expectations(case);
    let targeted = stdout_is_targeted(&expectations, case);
    let flag = first_pass_flag(case);
    let actual = run_case(case, flag, None);
    if update {
        // Blessing takes the output of the default backend; the interpreter pass below never writes.
        write_expected(case, &actual, targeted);
    } else {
        let mut problems = artifact_differences(case, &artifacts);
        problems.extend(differences(case, &actual, false, targeted));
        problems.extend(expect_problems(case, &actual, &expectations));
        // Two runs of a case with PNG artifacts must write the same bytes (ADR 0060). The interpreter pass below is the
        // second run where there is one: it is compared with the same expected bytes.
        let names: Vec<String> = artifacts.iter().map(|(file, _)| file.clone()).collect();
        let has_png = names.iter().any(|file| file.ends_with(".png"));
        if has_png && !has_interp_pass(case) && actual.exit.trim() == "0" {
            let first = artifact_bytes(case, &names);
            run_case(case, flag, None);
            if artifact_bytes(case, &names) != first {
                problems.push("  the two runs write different artifacts (determinism, ADR 0060)".to_string());
            }
        }
        if !problems.is_empty() {
            let backend = if has_interp_pass(case) { " on the JIT" } else { "" };
            failures.push(format!("case {name}{backend}\n{}", problems.join("\n")));
        }
    }

    // Blessing does not run the interpreter pass: its command would overwrite the artifacts that were just blessed.
    if !update && has_interp_pass(case) {
        let interp = run_case(case, Some("--backend=interp"), None);
        // The artifacts the default run read are the expected ones: the interpreter must write the same bytes.
        let mut problems = artifact_differences(case, &artifacts);
        problems.extend(differences(case, &interp, true, targeted));
        problems.extend(expect_problems(case, &interp, &expectations));
        if !problems.is_empty() {
            failures.push(format!(
                "case {name} on the interpreter (the oracle; it must give what the JIT gives):\n{}",
                problems.join("\n")
            ));
        }
    }
    // Also when blessing: a whole scene must not come back that way.
    let names: Vec<String> = artifacts.iter().map(|(file, _)| file.clone()).collect();
    let scenes = scene_problems(case, &actual, &names, targeted);
    if !scenes.is_empty() {
        failures.push(format!("case {name}\n{}", scenes.join("\n")));
    }
    // The targeted JSON files are the command's output, read above and not kept in the case (ADR 0080).
    remove_targets(case, &expectations, &artifacts);
    failures
}

/// The files a case writes with `--out`, in its `cmd` or in a step (#125): `--out NAME` or `--out=NAME`.
fn written_files(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    for (at, word) in words.iter().enumerate() {
        if *word == "--out" {
            out.extend(words.get(at + 1).map(|name| name.to_string()));
        } else if let Some(name) = word.strip_prefix("--out=") {
            out.push(name.to_string());
        }
    }
    out
}

/// A case whose command or steps write files (`--out`) and whose expected exit code is 0 must list every one of them in an
/// `artifacts` file: otherwise its PNG and JSON files are never compared (the M4-05 defect, #125).
#[test]
fn cases_that_write_files_list_them_as_artifacts() {
    let mut cases = Vec::new();
    collect_cases(Path::new(GOLDEN_ROOT), &mut cases);
    let mut missing = Vec::new();
    for case in &cases {
        let cmd = fs::read_to_string(case.join("cmd")).unwrap_or_default();
        let steps = fs::read_to_string(case.join("steps")).unwrap_or_default();
        let expected_exit = read_expected(case, "exit", "0");
        if expected_exit.trim() != "0" {
            continue;
        }
        let listed = fs::read_to_string(case.join("artifacts")).unwrap_or_default();
        let listed: Vec<&str> = listed.split_whitespace().collect();
        // A JSON file that an expectation names is checked by it, not listed (ADR 0080); so is the PNG beside it.
        let targets: Vec<String> = match fs::read_to_string(case.join("expect")) {
            Ok(text) => expect::parse(&text)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|e| match e.target {
                    Target::File(name) => Some(name),
                    _ => None,
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        let is_listed = |file: &str| {
            listed.contains(&file)
                || targets.iter().any(|target| {
                    target == file || file.strip_suffix(".png").is_some_and(|stem| *target == format!("{stem}.json"))
                })
        };
        let name = case.strip_prefix(GOLDEN_ROOT).unwrap_or(case).display().to_string();
        let writes = written_files(&cmd).into_iter().chain(written_files(&steps));
        let unlisted: Vec<String> = writes.filter(|file| !is_listed(file)).collect();
        if !unlisted.is_empty() {
            missing.push(format!("{name}: {}", unlisted.join(", ")));
        }
    }
    assert!(
        missing.is_empty(),
        "{} case(s) write files with --out that their `artifacts` file does not list:\n  {}",
        missing.len(),
        missing.join("\n  ")
    );
}

#[test]
fn written_files_reads_both_forms_of_out() {
    assert_eq!(written_files("inspect screenshot surface=x --out a.png"), vec!["a.png".to_string()]);
    assert_eq!(written_files("run --out=b.json main.kl"), vec!["b.json".to_string()]);
    assert!(written_files("inspect tree").is_empty());
}
