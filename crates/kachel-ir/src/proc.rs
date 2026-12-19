//! `std/proc` at run time (M2 ticket #25, SPEC 9.3, ADR 0026). A command is an argv array run as a child process, without
//! a shell. The child is started on the program thread, so that a missing executable is reported at once; its pipes are
//! read on worker threads, which post what they read to the event loop (`event.rs`). Program code never blocks on them.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::thread;

use calloop::channel::Sender;

use crate::interp::Value;
use crate::Program;

/// The text of a finished process: stdout and stderr, and the status (the exit code, or `-N` for a signal N).
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub status: i64,
}

/// What a worker posts to the loop about its process. It holds no values, so it can cross threads.
#[derive(Debug, Clone)]
pub enum Event {
    /// A line of stdout of a `lines` source (decoded lossily).
    Line(String),
    /// The process has ended. A one-shot run gets its output, or an error (a missing executable is reported before the
    /// worker starts; a non-UTF-8 output is reported here). A `lines` source needs only the exit.
    Done(Result<Output, String>),
}

/// A command to run: its argv (not empty), the stdin text, the extra environment, and the working directory (None is
/// the current one).
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub argv: Vec<String>,
    pub stdin: String,
    pub env: Vec<(String, String)>,
    pub cwd: Option<String>,
}

/// The spec of the leading four arguments of a `*_raw` call: argv, stdin, environment and working directory.
pub fn spec(args: &[Value]) -> Spec {
    let Value::Array(argv) = &args[0] else {
        unreachable!("sema checks that argv is an array")
    };
    let Value::Str(stdin) = &args[1] else {
        unreachable!("sema checks that stdin is a string")
    };
    let Value::Array(env) = &args[2] else {
        unreachable!("sema checks that env is an array")
    };
    let Value::Str(cwd) = &args[3] else {
        unreachable!("sema checks that cwd is a string")
    };
    Spec {
        argv: argv.iter().map(text).collect(),
        stdin: stdin.to_string(),
        env: env
            .iter()
            .map(|pair| {
                let Value::Tuple(items) = pair else {
                    unreachable!("sema checks that env is a list of pairs")
                };
                (text(&items[0]), text(&items[1]))
            })
            .collect(),
        cwd: (!cwd.is_empty()).then(|| cwd.to_string()),
    }
}

fn text(v: &Value) -> String {
    let Value::Str(s) = v else {
        unreachable!("sema checks that the value is a string")
    };
    s.to_string()
}

/// Starts the child of `spec` with its pipes. A `lines` source discards stderr. Errors are the message of `proc.run`'s
/// `Err`: `proc: <argv0>: <OS error text>`, or `proc: empty command`.
pub fn start(spec: &Spec, lines: bool) -> Result<Child, String> {
    let Some(argv0) = spec.argv.first() else {
        return Err("proc: empty command".to_string());
    };
    let mut command = Command::new(argv0);
    command
        .args(&spec.argv[1..])
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if lines { Stdio::null() } else { Stdio::piped() });
    if let Some(dir) = &spec.cwd {
        command.current_dir(dir);
    }
    command.spawn().map_err(|e| format!("proc: {argv0}: {e}"))
}

/// Hands a started child to worker threads: stdin is written and closed, and the output is read. Each event is posted as
/// `(id, event)` to the loop; a lines source gets one `Line` per line, then `Done` when the child has exited. A send that
/// fails means the loop is gone, and the worker stops.
pub fn supervise(mut child: Child, spec: &Spec, lines: bool, id: u64, tx: Sender<(u64, Event)>) {
    let stdin = spec.stdin.clone();
    let argv0 = spec.argv[0].clone();
    thread::spawn(move || {
        if let Some(mut pipe) = child.stdin.take() {
            // A child that exits before reading its stdin makes this write fail, which is not an error.
            thread::spawn(move || {
                let _ = pipe.write_all(stdin.as_bytes());
            });
        }
        let (stdout, stderr) = if lines {
            read_lines(child.stdout.take(), id, &tx);
            (Vec::new(), Vec::new())
        } else {
            let out = child.stdout.take();
            let err = child.stderr.take();
            let out_reader = thread::spawn(move || read_all(out));
            let err_reader = thread::spawn(move || read_all(err));
            let out = out_reader.join().unwrap_or_default();
            let err = err_reader.join().unwrap_or_default();
            (out, err)
        };
        let status = child.wait().map_or(-1, status_of);
        let event = if lines {
            Ok(Output {
                stdout: String::new(),
                stderr: String::new(),
                status,
            })
        } else {
            match (String::from_utf8(stdout), String::from_utf8(stderr)) {
                (Ok(stdout), Ok(stderr)) => Ok(Output { stdout, stderr, status }),
                _ => Err(format!("proc: {argv0}: output is not UTF-8")),
            }
        };
        let _ = tx.send((id, Event::Done(event)));
    });
}

/// Reads a pipe to its end, on the worker thread. A missing pipe is empty.
fn read_all<R: Read>(pipe: Option<R>) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut bytes);
    }
    bytes
}

/// Posts each line of stdout (without its line break) to the loop, until the pipe ends. A lines source keeps its lines
/// in the loop, so nothing is returned.
fn read_lines<R: Read>(pipe: Option<R>, id: u64, tx: &Sender<(u64, Event)>) {
    let Some(pipe) = pipe else {
        return;
    };
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        }
        let line = Event::Line(String::from_utf8_lossy(&buf).into_owned());
        if tx.send((id, line)).is_err() {
            break;
        }
    }
}

/// The status of an exit: its code, or `-N` when killed by signal N.
fn status_of(status: std::process::ExitStatus) -> i64 {
    match (status.code(), status.signal()) {
        (Some(code), _) => i64::from(code),
        (None, Some(signal)) => -i64::from(signal),
        (None, None) => -1,
    }
}

/// Sends SIGTERM to a child (killing a `lines` source, or the children at the end of the run).
pub fn terminate(pid: u32) {
    // SAFETY: `kill` only sends a signal. A pid that has already been reaped and reused is the only risk, and the worker
    // reports the exit before the program can release the source, so the pid is still the child's.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

/// The value of a `Result` of the prelude: `Ok(v)` or `Err(v)`.
fn result(program: &Program, ok: bool, v: Value) -> Value {
    let tag = if ok { "Ok" } else { "Err" };
    let (enum_id, tag) = crate::json::prelude_variant(program, "Result", tag);
    Value::Variant {
        enum_id,
        tag,
        payload: Rc::from(vec![v]),
    }
}

/// The value of an `Async` of the prelude: `Pending`, or `Done(v)`.
pub fn pending(program: &Program) -> Value {
    let (enum_id, tag) = crate::json::prelude_variant(program, "Async", "Pending");
    Value::Variant {
        enum_id,
        tag,
        payload: Rc::from(Vec::new()),
    }
}

/// The `Result[Output, string]` of a finished process, as the program sees it.
pub fn result_value(program: &Program, outcome: Result<Output, String>) -> Value {
    match outcome {
        Ok(out) => {
            // Record fields are kept sorted by label (`status`, `stderr`, `stdout`).
            let record = Value::Record(Rc::new(vec![
                ("status".into(), Value::Int(out.status)),
                ("stderr".into(), Value::Str(out.stderr.into())),
                ("stdout".into(), Value::Str(out.stdout.into())),
            ]));
            result(program, true, record)
        }
        Err(message) => result(program, false, Value::Str(message.into())),
    }
}

/// The `Async` value of a one-shot run that has finished: `Done(result)`.
pub fn done(program: &Program, outcome: Result<Output, String>) -> Value {
    let (enum_id, tag) = crate::json::prelude_variant(program, "Async", "Done");
    Value::Variant {
        enum_id,
        tag,
        payload: Rc::from(vec![result_value(program, outcome)]),
    }
}
