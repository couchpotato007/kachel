//! `kachel call` (ADR 0111): runs a function that a running shell offers with `calls.offer` and prints its result. The
//! other form, `kachel call --list`, prints the functions of the shell. The client of the inspector socket (SPEC 11.3),
//! as `kachel inspect` (`inspect.rs`): the same sockets, with the choice of the shell made here.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use crate::cli::CallArgs;
use crate::inspect::{fail, live_sockets, resolve_socket, Failure};
use clap::error::ErrorKind;
use serde_json::{json, Value as Json};

/// How long a shell may take to name its functions when the choice of the shell asks it (the probe).
const PROBE: Duration = Duration::from_millis(500);

/// How long a function may take before its answer (ADR 0111): after this the answer is E0049.
const WAIT: Duration = Duration::from_secs(5);

pub fn call_command(args: CallArgs) -> ExitCode {
    if args.list && !args.words.is_empty() {
        let message = "`--list` takes no TARGET and FUNCTION: `kachel call --list`";
        return crate::cli::usage("call", ErrorKind::ArgumentConflict, message);
    }
    if !args.list && args.words.is_empty() {
        let message = "a TARGET and a FUNCTION are missing: `kachel call TARGET FUNCTION [ARGS...]`";
        return crate::cli::usage("call", ErrorKind::MissingRequiredArgument, message);
    }
    if !args.list && args.words.len() == 1 {
        let message =
            format!("the FUNCTION of target `{}` is missing: `kachel call TARGET FUNCTION [ARGS...]`", args.words[0]);
        return crate::cli::usage("call", ErrorKind::MissingRequiredArgument, message);
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            if args.json {
                println!("{}", json!({"error": {"code": failure.code, "message": failure.message}}));
            } else {
                eprintln!("error[{}]: {}", failure.code, failure.message);
            }
            ExitCode::from(1)
        }
    }
}

/// The work of the command: choose the shell, then list its functions or call one, and print the answer.
fn run(args: &CallArgs) -> Result<(), Failure> {
    let socket = choose_socket(args)?;
    if args.list {
        let answer = list_of(&socket, WAIT).map_err(|f| no_answer(f, "the shell does not answer within 5 s"))?;
        if args.json {
            println!("{answer}");
        } else {
            print!("{}", list_text(&answer));
        }
        return Ok(());
    }
    let (target, name) = (&args.words[0], &args.words[1]);
    let given: Vec<Json> = args.words[2..].iter().map(|word| Json::String(word.clone())).collect();
    let params = json!({"target": target, "name": name, "args": given});
    let response = request(&socket, "call", params, WAIT).map_err(|f| {
        if f.code == "E0049" {
            let message = format!("the function `{target}.{name}` did not answer within 5 s: it may still be running");
            fail("E0049", message)
        } else {
            f
        }
    })?;
    if let Some(error) = response.get("error") {
        let code = error.pointer("/data/code").and_then(Json::as_str).unwrap_or("E0025");
        let message = error.pointer("/data/message").or_else(|| error.get("message")).and_then(Json::as_str);
        let failure = fail(code, message.unwrap_or("").to_string());
        return Err(failure);
    }
    // The method answers `{"result": VALUE}` (ADR 0111): VALUE is the function's result, null for `()`.
    let value = response["result"]["result"].clone();
    if args.json {
        println!("{}", json!({"result": value}));
        return Ok(());
    }
    match &value {
        Json::Null => {
            // `()` prints nothing, and so does the `Ok(())` of a `Result` (#400); a null of another type (a float that is not
            // finite, which JSON writes as null) is shown.
            let unit = result_type(&socket, target, name).is_some_and(|ty| ty == "()" || ty.starts_with("Result[(), "));
            if !unit {
                println!("null");
            }
        }
        Json::String(text) => println!("{text}"),
        other => println!("{other}"),
    }
    Ok(())
}

/// The socket of the shell the call goes to (ADR 0111, point 4): the one named, the one of `--pid`, the one whose program
/// is `--shell`, or the only one running. Several shells without a choice are E0012, and none is E0011.
fn choose_socket(args: &CallArgs) -> Result<PathBuf, Failure> {
    if let Some(path) = &args.socket {
        return Ok(path.clone());
    }
    if let Some(pid) = args.pid {
        return resolve_socket(None, Some(pid));
    }
    let dir = kachel_ui::socket_dir();
    let running = live_sockets(&dir);
    if let Some(shell) = &args.shell {
        let wanted = std::fs::canonicalize(shell).unwrap_or_else(|_| shell.clone());
        let matching: Vec<PathBuf> = running
            .iter()
            .filter(|socket| listed_program(socket).is_some_and(|program| runs_program(&program, &wanted)))
            .cloned()
            .collect();
        return match matching.len() {
            1 => Ok(matching[0].clone()),
            0 => Err(fail(
                "E0011",
                format!("no shell runs `{}`: running shells are {}", shell.display(), describe(&running)),
            )),
            _ => Err(fail("E0012", format!("several shells run `{}`: name one with `--pid PID`", shell.display()))),
        };
    }
    match running.len() {
        0 => resolve_socket(None, None),
        1 => Ok(running[0].clone()),
        _ => Err(fail(
            "E0012",
            format!("several shells run: {}: name one with `--shell PATH` or `--pid PID`", describe(&running)),
        )),
    }
}

/// Whether the program of a shell (its path as given to `kachel run`) is `wanted`, or a file of the project `wanted` is: a
/// directory matches the program whose project is that directory, as `kachel run DIR` reads it.
fn runs_program(program: &str, wanted: &Path) -> bool {
    let Ok(program) = std::fs::canonicalize(program) else {
        return false;
    };
    if program == wanted {
        return true;
    }
    let root =
        if program.is_dir() { program.clone() } else { program.parent().map(Path::to_path_buf).unwrap_or_default() };
    wanted.is_dir() && root == wanted
}

/// The program of a shell, from its `call.list`, within `PROBE`; None when it does not answer.
fn listed_program(socket: &Path) -> Option<String> {
    let answer = list_of(socket, PROBE).ok()?;
    answer["shell"].as_str().map(str::to_string)
}

/// `pid N at PROGRAM` for each socket; a shell that does not answer within `PROBE` is named by its pid alone.
fn describe(sockets: &[PathBuf]) -> String {
    let parts: Vec<String> = sockets
        .iter()
        .map(|socket| {
            let pid = socket.file_stem().and_then(|stem| stem.to_str()).unwrap_or("?");
            match listed_program(socket) {
                Some(program) => format!("pid {pid} at {program}"),
                None => format!("pid {pid}"),
            }
        })
        .collect();
    parts.join(", ")
}

/// The answer of `call.list` of the shell at `socket`.
fn list_of(socket: &Path, within: Duration) -> Result<Json, Failure> {
    let response = request(socket, "call.list", json!({}), within)?;
    Ok(response.get("result").cloned().unwrap_or(Json::Null))
}

/// The result type of the function `target.name`, as `call.list` names it; None when it is not listed.
fn result_type(socket: &Path, target: &str, name: &str) -> Option<String> {
    let answer = list_of(socket, PROBE).ok()?;
    answer["functions"]
        .as_array()?
        .iter()
        .find(|function| function["target"] == target && function["name"] == name)
        .and_then(|function| function["result"].as_str().map(str::to_string))
}

/// A failure that the shell did not answer in time (E0049 from `request`) becomes `code` with `message`.
fn no_answer(failure: Failure, message: &str) -> Failure {
    if failure.code == "E0049" {
        fail("E0013", message.to_string())
    } else {
        failure
    }
}

/// The text of `--list`: one line per function, `TARGET NAME(PARAM: TYPE, ...): RESULT` (ADR 0111). A parameter has no name
/// when its name is null; a function without parameters has no parentheses; a `()` result has no `: RESULT`.
fn list_text(answer: &Json) -> String {
    let mut text = String::new();
    for function in answer["functions"].as_array().into_iter().flatten() {
        let mut line =
            format!("{} {}", function["target"].as_str().unwrap_or("?"), function["name"].as_str().unwrap_or("?"));
        let params: Vec<String> = function["params"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|param| {
                let ty = param["type"].as_str().unwrap_or("?");
                match param["name"].as_str() {
                    Some(name) => format!("{name}: {ty}"),
                    None => ty.to_string(),
                }
            })
            .collect();
        if !params.is_empty() {
            line.push_str(&format!("({})", params.join(", ")));
        }
        let result = function["result"].as_str().unwrap_or("()");
        if result != "()" {
            line.push_str(&format!(": {result}"));
        }
        text.push_str(&line);
        text.push('\n');
    }
    text
}

/// Sends one request on the socket and reads the answer line within `within`. A socket that does not answer in time is
/// E0049 (the caller says what that means); one that refuses or closes is E0013.
fn request(path: &Path, method: &str, params: Json, within: Duration) -> Result<Json, Failure> {
    let refused = |e: std::io::Error| fail("E0013", format!("cannot talk to {}: {e}", path.display()));
    let mut stream = UnixStream::connect(path).map_err(refused)?;
    stream.set_read_timeout(Some(within)).map_err(refused)?;
    stream.set_write_timeout(Some(within)).map_err(refused)?;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    writeln!(stream, "{request}").map_err(refused)?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(|e| {
        if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
            fail("E0049", format!("no answer from {} within {} ms", path.display(), within.as_millis()))
        } else {
            refused(e)
        }
    })?;
    serde_json::from_str(&line).map_err(|e| fail("E0013", format!("the answer of {} is not JSON: {e}", path.display())))
}
