//! `kachel call` (ADR 0111): the command that runs a function a running shell offers with `calls.offer`, driven with real
//! shells in the background. Each test has an `XDG_RUNTIME_DIR` of its own, so that no test sees the sockets of another.
//! Every shell is killed when its test ends, also when the test fails. Each test that runs a shell runs on every backend of
//! `BACKENDS` (ADR 0049).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{WithBackend, BACKENDS};
use serde_json::{json, Value as Json};

/// The program of the shells: every parameter type, a sign, a Result, no result, a panic, and a function that does not end
/// (`spin`). `total` is the state the bar shows.
const PROGRAM: &str = r#"import "kachel/shell"
import "kachel/calls"

state total = 0

fn sum(a: int, b: int): int
  total += a + b
  total
end

fn greet(who: string): string
  "hi {who}"
end

fn scale(x: float, double: bool): float
  if double then x * 2.0 else x end
end

fn big(n: int): bool
  n > 10
end

fn check(n: int): Result[int, string]
  if n > 0 then Ok(n) else Err("not positive") end
end

fn reset()
  total = 0
end

fn apply(): Result[(), string]
  Ok(())
end

fn divide(n: int): int
  10 / n
end

fn spin(): int
  var r = 0
  while r == 0 do
    r = r
  end
  r
end

component Bar()
  Text { id = "total", text = "total {total}" }
end

pub fn main()
  calls.offer("kachel", "sum", sum)
  calls.offer("kachel", "greet", greet)
  calls.offer("kachel", "scale", scale)
  calls.offer("kachel", "big", big)
  calls.offer("kachel", "check", check)
  calls.offer("kachel", "reset", reset)
  calls.offer("kachel", "apply", apply)
  calls.offer("kachel", "divide", divide)
  calls.offer("kachel", "spin", spin)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
end
"#;

/// The clock of a shell with `--fake time=`: a reload is due 100 ms after an edit on the fake clock (hot_reload.rs).
const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:05Z"}"#;

/// A scratch directory of one test. Its name is short: a Unix socket path has a length limit of 108 bytes.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kc-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// A running headless shell of `program` in `dir` (its file is `dir/main.kl`), with the socket of its pid in `runtime`.
/// The shell is killed and reaped on drop.
struct Shell {
    child: Child,
    dir: PathBuf,
    runtime: PathBuf,
}

impl Shell {
    fn start(runtime: &Path, dir: &Path, program: &str, backend: &str) -> Shell {
        fs::create_dir_all(dir).expect("the program directory");
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        let child = common::kachel()
            .env("XDG_RUNTIME_DIR", runtime)
            .args(["run", "--headless"])
            .with_backend(backend)
            .arg(dir.join("main.kl"))
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut shell = Shell { child, dir: dir.to_path_buf(), runtime: runtime.to_path_buf() };
        let socket = shell.socket();
        common::wait_for_connection(&socket, Duration::from_secs(30), || {
            if let Ok(Some(status)) = shell.child.try_wait() {
                panic!("the shell exited before it opened its socket ({status})");
            }
        });
        shell
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The socket of this shell: `runtime/kachel/PID.sock` (ADR 0031).
    fn socket(&self) -> PathBuf {
        self.runtime.join("kachel").join(format!("{}.sock", self.pid()))
    }

    /// The program's absolute path, as the shell gives it in `call.list`.
    fn program(&self) -> PathBuf {
        fs::canonicalize(self.dir.join("main.kl")).expect("the program exists")
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `kachel call ARGS` with the socket directory `runtime`, and the rest of the environment of the tests.
fn call_in(runtime: &Path, args: &[&str]) -> Command {
    let mut command = common::kachel();
    command.env("XDG_RUNTIME_DIR", runtime).arg("call").args(args);
    command
}

/// Runs `kachel call ARGS` in `runtime` and returns the output.
fn call(runtime: &Path, args: &[&str]) -> Output {
    call_in(runtime, args).output().expect("kachel call runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The runtime directory of one test.
fn runtime_of(dir: &Path) -> PathBuf {
    let runtime = dir.join("run");
    fs::create_dir_all(&runtime).expect("the runtime directory");
    runtime
}

/// A call of `sum 2 3` in `runtime` is printed as `5` (the first call of a fresh shell).
#[test]
fn a_call_prints_the_result_of_an_int_function() {
    for backend in BACKENDS {
        let dir = scratch(&format!("int-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["kachel", "sum", "2", "3"]);
        assert_eq!(out.status.code(), Some(0), "{backend}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "5\n", "{backend}");
        assert_eq!(text(&out.stderr), "", "{backend}");
    }
}

/// A value written with a sign, and a float text, are read as their types: `-5`, `+2`, `-0.5` need no `--`.
#[test]
fn signed_numbers_are_values_without_a_double_dash() {
    for backend in BACKENDS {
        let dir = scratch(&format!("sign-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["kachel", "sum", "-5", "+2"]);
        assert_eq!(text(&out.stdout), "-3\n", "{backend}: {}", text(&out.stderr));
        let out = call(&runtime, &["kachel", "scale", "-0.5", "false"]);
        assert_eq!(text(&out.stdout), "-0.5\n", "{backend}: {}", text(&out.stderr));
    }
}

/// A string result is printed as it is, and a text that starts with `-` is an argument after `--`.
#[test]
fn a_string_result_is_printed_as_it_is() {
    for backend in BACKENDS {
        let dir = scratch(&format!("text-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["kachel", "greet", "Ana"]);
        assert_eq!(text(&out.stdout), "hi Ana\n", "{backend}");
        let out = call(&runtime, &["kachel", "greet", "--", "-x"]);
        assert_eq!(text(&out.stdout), "hi -x\n", "{backend}: {}", text(&out.stderr));
    }
}

/// A float and a bool are printed as Kachel prints them: `1.5` and `true`.
#[test]
fn a_float_and_a_bool_are_printed_as_kachel_prints_them() {
    for backend in BACKENDS {
        let dir = scratch(&format!("fb-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["kachel", "scale", "1.5", "false"]);
        assert_eq!(text(&out.stdout), "1.5\n", "{backend}: {}", text(&out.stderr));
        let out = call(&runtime, &["kachel", "big", "11"]);
        assert_eq!(text(&out.stdout), "true\n", "{backend}: {}", text(&out.stderr));
    }
}

/// A function with the result `()`, or `Ok(())` of a `Result` (#400), prints nothing and exits with 0.
#[test]
fn a_unit_result_prints_nothing() {
    for backend in BACKENDS {
        let dir = scratch(&format!("unit-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        for function in ["reset", "apply"] {
            let out = call(&runtime, &["kachel", function]);
            assert_eq!(out.status.code(), Some(0), "{backend} {function}: {}", text(&out.stderr));
            assert_eq!(text(&out.stdout), "", "{backend} {function}");
            assert_eq!(text(&out.stderr), "", "{backend} {function}");
        }
    }
}

/// An `Err` is an error with its code on stderr and exit code 1; the shell goes on.
#[test]
fn an_error_of_a_result_is_on_stderr_with_its_code() {
    for backend in BACKENDS {
        let dir = scratch(&format!("err-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["kachel", "check", "-1"]);
        assert_eq!(out.status.code(), Some(1), "{backend}");
        assert_eq!(text(&out.stdout), "", "{backend}");
        assert_eq!(text(&out.stderr), "error[E0048]: not positive\n", "{backend}");
        let out = call(&runtime, &["kachel", "check", "4"]);
        assert_eq!(text(&out.stdout), "4\n", "{backend}: {}", text(&out.stderr));
    }
}

/// With `--json` the answer is `{"result": VALUE}` on stdout, and an error is `{"error": {"code", "message"}}` on stdout.
#[test]
fn json_prints_the_answer_or_the_error_on_stdout() {
    for backend in BACKENDS {
        let dir = scratch(&format!("json-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["--json", "kachel", "sum", "2", "3"]);
        assert_eq!(out.status.code(), Some(0), "{backend}: {}", text(&out.stderr));
        assert_eq!(serde_json::from_slice::<Json>(&out.stdout).expect("JSON"), json!({"result": 5}), "{backend}");
        let out = call(&runtime, &["--json", "kachel", "check", "-1"]);
        assert_eq!(out.status.code(), Some(1), "{backend}");
        assert_eq!(text(&out.stderr), "", "{backend}");
        let answer: Json = serde_json::from_slice(&out.stdout).expect("JSON");
        assert_eq!(answer, json!({"error": {"code": "E0048", "message": "not positive"}}), "{backend}");
    }
}

/// The options go before or after the words: `--json` is an option wherever it stands.
#[test]
fn options_go_before_and_after_the_words() {
    let dir = scratch("opts");
    let runtime = runtime_of(&dir);
    let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, "interp");
    // `greet` keeps no state, so the two calls give the same answer (`sum` would add to its total).
    let before = call(&runtime, &["--json", "kachel", "greet", "Ana"]);
    let after = call(&runtime, &["kachel", "greet", "Ana", "--json"]);
    assert_eq!(text(&before.stdout), text(&after.stdout));
    assert_eq!(text(&after.stdout), "{\"result\":\"hi Ana\"}\n");
}

/// A panic of the function is an error with its code, and the next good call runs: the shell goes on.
#[test]
fn a_panic_is_an_error_and_the_next_call_runs() {
    for backend in BACKENDS {
        let dir = scratch(&format!("panic-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let out = call(&runtime, &["kachel", "divide", "0"]);
        assert_eq!(out.status.code(), Some(1), "{backend}");
        assert!(text(&out.stderr).starts_with("error[E0502]: "), "{backend}: {}", text(&out.stderr));
        let out = call(&runtime, &["kachel", "divide", "5"]);
        assert_eq!(text(&out.stdout), "2\n", "{backend}: {}", text(&out.stderr));
    }
}

/// `--list` prints one line per function: `TARGET NAME(PARAM: TYPE, ...): RESULT`, the parameter name left out when it is
/// null, and `: RESULT` left out for `()`.
#[test]
fn list_prints_one_line_per_function() {
    let dir = scratch("list");
    let runtime = runtime_of(&dir);
    let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, "interp");
    let out = call(&runtime, &["--list"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let expected = "\
kachel sum(a: int, b: int): int
kachel greet(who: string): string
kachel scale(x: float, double: bool): float
kachel big(n: int): bool
kachel check(n: int): Result[int, string]
kachel reset
kachel apply: Result[(), string]
kachel divide(n: int): int
kachel spin: int
";
    assert_eq!(text(&out.stdout), expected);
}

/// `--list --json` is the answer of `call.list`: the pid, the program's absolute path and the functions.
#[test]
fn list_json_is_the_answer_of_call_list() {
    let dir = scratch("listjson");
    let runtime = runtime_of(&dir);
    let shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, "interp");
    let out = call(&runtime, &["--list", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let answer: Json = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(answer["pid"], json!(shell.pid()));
    assert_eq!(answer["shell"], json!(shell.program().display().to_string()));
    assert_eq!(answer["functions"][0]["name"], json!("sum"));
    assert_eq!(answer["functions"][0]["params"][0], json!({"name": "a", "type": "int"}));
}

/// Without a shell, a call is E0011 and exit code 1: the message says how to start one.
#[test]
fn no_shell_is_e0011() {
    let dir = scratch("noshell");
    let runtime = runtime_of(&dir);
    let out = call(&runtime, &["kachel", "sum", "1", "2"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).starts_with("error[E0011]: "), "{}", text(&out.stderr));
}

/// With two shells a call without `--shell` or `--pid` is E0012: it lists the pid and the program of each, and names
/// `--shell`. `--pid` picks one of them; the other program answers differently to show which one ran.
#[test]
fn two_shells_are_e0012_until_one_is_named() {
    let dir = scratch("two");
    let runtime = runtime_of(&dir);
    let first = Shell::start(&runtime, &dir.join("a"), PROGRAM, "interp");
    let other = PROGRAM.replace("\"hi {who}\"", "\"yo {who}\"");
    let second = Shell::start(&runtime, &dir.join("b"), &other, "interp");
    let out = call(&runtime, &["kachel", "greet", "Ana"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(stderr.starts_with("error[E0012]: "), "{stderr}");
    assert!(stderr.contains(&first.pid().to_string()) && stderr.contains(&second.pid().to_string()), "{stderr}");
    assert!(stderr.contains("--shell"), "{stderr}");
    let out = call(&runtime, &["--pid", &second.pid().to_string(), "kachel", "greet", "Ana"]);
    assert_eq!(text(&out.stdout), "yo Ana\n", "{}", text(&out.stderr));
}

/// `--shell` names the shell by the path of its program or by the directory of the program (as `kachel run DIR` does).
/// A path that no program has is E0011, and the message lists the shells.
#[test]
fn shell_names_the_program_by_its_path_or_its_directory() {
    let dir = scratch("shellflag");
    let runtime = runtime_of(&dir);
    let _first = Shell::start(&runtime, &dir.join("a"), PROGRAM, "interp");
    let other = PROGRAM.replace("\"hi {who}\"", "\"yo {who}\"");
    let _second = Shell::start(&runtime, &dir.join("b"), &other, "interp");
    let out = call(&runtime, &["--shell", dir.join("a").to_str().unwrap(), "kachel", "greet", "Ana"]);
    assert_eq!(text(&out.stdout), "hi Ana\n", "{}", text(&out.stderr));
    let file = dir.join("b").join("main.kl");
    let out = call(&runtime, &["--shell", file.to_str().unwrap(), "kachel", "greet", "Ana"]);
    assert_eq!(text(&out.stdout), "yo Ana\n", "{}", text(&out.stderr));
    let missing = dir.join("c");
    let out = call(&runtime, &["--shell", missing.to_str().unwrap(), "kachel", "greet", "Ana"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).starts_with("error[E0011]: "), "{}", text(&out.stderr));
}

/// Two shells of one program match `--shell` both: E0012, naming `--pid`.
#[test]
fn two_shells_of_one_program_are_e0012_for_shell() {
    let dir = scratch("samedir");
    let runtime = runtime_of(&dir);
    let _first = Shell::start(&runtime, &dir.join("p"), PROGRAM, "interp");
    let _second = Shell::start(&runtime, &dir.join("p"), PROGRAM, "interp");
    let out = call(&runtime, &["--shell", dir.join("p").to_str().unwrap(), "kachel", "sum", "1", "1"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(stderr.starts_with("error[E0012]: ") && stderr.contains("--pid"), "{stderr}");
}

/// The usage errors: `--list` with words, no words without `--list`, only a target, and two of `--shell`, `--pid` and
/// `--socket`. Each is exit code 2 with E0024, as the other commands.
#[test]
fn usage_errors_are_exit_code_2() {
    let dir = scratch("usage");
    let runtime = runtime_of(&dir);
    for args in [
        vec!["--list", "kachel", "sum"],
        vec![],
        vec!["kachel"],
        vec!["--pid", "1", "--shell", "/tmp", "kachel", "sum"],
        vec!["--socket", "/tmp/x.sock", "--pid", "1", "kachel", "sum"],
    ] {
        let out = call(&runtime, &args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out.stderr));
        assert!(text(&out.stderr).starts_with("error[E0024]: "), "{args:?}: {}", text(&out.stderr));
    }
}

/// The socket directory of a shell is private: mode 0700 (ADR 0031).
#[test]
fn the_socket_directory_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("mode");
    let runtime = runtime_of(&dir);
    let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, "interp");
    let mode = fs::metadata(runtime.join("kachel")).expect("the socket directory").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

/// A function that does not end is E0049 after 5 s: the shell may still be running it, and the message says so.
#[test]
fn a_function_that_does_not_end_is_e0049_after_five_seconds() {
    for backend in BACKENDS {
        let dir = scratch(&format!("spin-{backend}"));
        let runtime = runtime_of(&dir);
        let _shell = Shell::start(&runtime, &dir.join("p"), PROGRAM, backend);
        let started = Instant::now();
        let out = call(&runtime, &["kachel", "spin"]);
        let waited = started.elapsed();
        assert_eq!(out.status.code(), Some(1), "{backend}");
        let stderr = text(&out.stderr);
        assert!(stderr.starts_with("error[E0049]: "), "{backend}: {stderr}");
        assert!(stderr.contains("may still be running"), "{backend}: {stderr}");
        assert!(waited >= Duration::from_secs(5) && waited < Duration::from_secs(15), "{backend}: waited {waited:?}");
    }
}

/// A call made after an edit that reloads the shell is answered by the generation that runs when the call arrives: the
/// old one before the reload, the new one after it (ADR 0034, ADR 0110).
#[test]
fn a_call_after_a_reload_is_answered_by_the_new_program() {
    let dir = scratch("reload");
    let runtime = runtime_of(&dir);
    let project = dir.join("p");
    fs::create_dir_all(&project).expect("the program directory");
    fs::write(project.join("clock.json"), CLOCK).expect("the clock is written");
    fs::write(project.join("main.kl"), PROGRAM).expect("the program is written");
    let socket = dir.join("s.sock");
    let shell = common::kachel()
        .env("XDG_RUNTIME_DIR", &runtime)
        .current_dir(&project)
        .args(["run", "--headless", "--inspect-socket"])
        .arg(&socket)
        .args(["--fake", "time=clock.json"])
        .arg(".")
        .stdout(Stdio::null())
        .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
        .spawn();
    let mut shell = ChildGuard(shell.expect("the shell starts"));
    common::wait_for_connection(&socket, Duration::from_secs(30), || {
        if let Ok(Some(status)) = shell.0.try_wait() {
            panic!("the shell exited before it opened its socket ({status})");
        }
    });
    let before = call(&runtime, &["--socket", socket.to_str().unwrap(), "kachel", "greet", "Ana"]);
    assert_eq!(text(&before.stdout), "hi Ana\n", "{}", text(&before.stderr));
    fs::write(project.join("main.kl"), PROGRAM.replace("\"hi {who}\"", "\"yo {who}\"")).expect("the edit");
    let generation = inspect(&socket, &["reload.status"])["generation"].as_u64().expect("a generation");
    wait_until(|| inspect(&socket, &["reload.status"])["pending"] == true, "the edit is seen");
    inspect(&socket, &["clock.advance", "by=100"]);
    wait_until(|| inspect(&socket, &["reload.status"])["generation"].as_u64() != Some(generation), "the reload runs");
    let after = call(&runtime, &["--socket", socket.to_str().unwrap(), "kachel", "greet", "Ana"]);
    assert_eq!(text(&after.stdout), "yo Ana\n", "{}", text(&after.stderr));
    shell.0.kill().expect("the shell is killed");
}

/// Kills and reaps a child when it is dropped.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `kachel inspect --socket SOCKET ARGS --json`: the result of the method, which `--json` prints as it is.
fn inspect(socket: &Path, args: &[&str]) -> Json {
    let out = common::kachel()
        .arg("inspect")
        .arg("--socket")
        .arg(socket)
        .arg("--json")
        .args(args)
        .output()
        .expect("kachel inspect runs");
    serde_json::from_slice(&out.stdout).expect("JSON")
}

fn wait_until(condition: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "{what} within 10 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}
