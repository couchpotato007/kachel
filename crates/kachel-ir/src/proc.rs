//! `std/proc` at run time (M2 ticket #25, SPEC 9.3, ADR 0026). A command is an argv array run as a child process, without
//! a shell. The child is started on the program thread, so that a missing executable is reported at once; its pipes are
//! read on worker threads, which post what they read to the event loop (`event.rs`). Program code never blocks on them.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use calloop::channel::Sender;

use kachel_rt::build::{record, variant};
use kachel_rt::{array_words, str_get, str_new, type_info, Owned, Part};
use kachel_sema::Ty;

use crate::Program;

/// The lines a `lines` source may have waiting in the loop (ADR 0026).
pub const LINE_CAPACITY: usize = 1024;

/// The longest line a `lines` source posts, in bytes: the rest of a longer line is dropped (ADR 0026).
pub const MAX_LINE: usize = 64 * 1024;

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

/// The types of the leading four arguments of a `*_raw` call: argv, stdin, environment and working directory.
pub fn arg_types() -> [Ty; 4] {
    [
        Ty::Array(Box::new(Ty::Str)),
        Ty::Str,
        Ty::Array(Box::new(Ty::Tuple(vec![Ty::Str, Ty::Str]))),
        Ty::Str,
    ]
}

/// The spec of the leading four arguments of a `*_raw` call, read from their words (`arg_types`).
pub fn spec(args: &[Owned]) -> Spec {
    let [argv, stdin, env, cwd] = args else {
        unreachable!("a `*_raw` call has four leading arguments")
    };
    // SAFETY: each word is the one of its argument type (`arg_types`), a live object while `args` lives.
    unsafe {
        let strings = |p: u64| -> Vec<String> {
            array_words(p).iter().map(|&s| str_get(s).to_string()).collect()
        };
        let pairs = array_words(env.words()[0]);
        Spec {
            argv: strings(argv.words()[0]),
            stdin: str_get(stdin.words()[0]).to_string(),
            // A pair is two string words, unboxed.
            env: pairs.chunks(2).map(|p| (str_get(p[0]).to_string(), str_get(p[1]).to_string())).collect(),
            cwd: {
                let cwd = str_get(cwd.words()[0]);
                (!cwd.is_empty()).then(|| cwd.to_string())
            },
        }
    }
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
    // The child leads its own process group, so that SIGTERM reaches its grandchildren too (ADR 0026).
    command.process_group(0);
    command.spawn().map_err(|e| format!("proc: {argv0}: {e}"))
}

/// Hands a started child to worker threads: stdin is written and closed, and the output is read. Each event is posted as
/// `(id, event)` to the loop; a lines source gets one `Line` per line, then `Done` when the child has exited. A send that
/// fails means the loop is gone, and the worker stops.
pub fn supervise(
    mut child: Child,
    spec: &Spec,
    lines: Option<Credits>,
    reaped: Arc<AtomicBool>,
    id: u64,
    tx: Sender<(u64, Event)>,
) {
    let stdin = spec.stdin.clone();
    let argv0 = spec.argv[0].clone();
    let is_lines = lines.is_some();
    thread::spawn(move || {
        if let Some(mut pipe) = child.stdin.take() {
            // A child that exits before reading its stdin makes this write fail, which is not an error.
            thread::spawn(move || {
                let _ = pipe.write_all(stdin.as_bytes());
            });
        }
        let (stdout, stderr) = if let Some(credits) = lines {
            read_lines(child.stdout.take(), &credits, |event| tx.send((id, event)).is_ok());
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
        // From here on the pid may be reused, so `Running::terminate` must not signal it (ADR 0026).
        reaped.store(true, Ordering::SeqCst);
        let event = if is_lines {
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

/// Posts each line of stdout (without its line break) to the loop, until the pipe ends or `post` refuses a line. A line
/// keeps at most `MAX_LINE` bytes: the rest of it is dropped up to the line break. Each line waits for a credit first.
fn read_lines<R: Read>(pipe: Option<R>, credits: &Credits, mut post: impl FnMut(Event) -> bool) {
    let Some(pipe) = pipe else {
        return;
    };
    let mut reader = BufReader::new(pipe);
    loop {
        let mut line: Vec<u8> = Vec::new();
        let mut terminated = false;
        loop {
            let (used, found) = match reader.fill_buf() {
                Ok(chunk) if !chunk.is_empty() => {
                    let end = chunk.iter().position(|&b| b == b'\n');
                    let take = end.unwrap_or(chunk.len());
                    let room = MAX_LINE - line.len();
                    line.extend_from_slice(&chunk[..take.min(room)]);
                    (end.map_or(chunk.len(), |i| i + 1), end.is_some())
                }
                Ok(_) => break,
                Err(_) => return,
            };
            reader.consume(used);
            if found {
                terminated = true;
                break;
            }
        }
        if line.is_empty() && !terminated {
            return;
        }
        if terminated && line.last() == Some(&b'\r') {
            line.pop();
        }
        credits.take();
        if !post(Event::Line(String::from_utf8_lossy(&line).into_owned())) {
            return;
        }
    }
}

/// The lines a `lines` source may have waiting in the loop (ADR 0026): a worker takes a credit for each line and waits
/// while none is left; the loop gives one back when it handles the line. Closing frees a waiting worker.
#[derive(Debug, Clone)]
pub struct Credits(Arc<(Mutex<CreditState>, Condvar)>);

#[derive(Debug)]
struct CreditState {
    available: usize,
    closed: bool,
}

impl Credits {
    pub fn new(capacity: usize) -> Self {
        Credits(Arc::new((
            Mutex::new(CreditState {
                available: capacity,
                closed: false,
            }),
            Condvar::new(),
        )))
    }

    /// Takes a credit, waiting while none is left. A closed source never waits.
    pub fn take(&self) {
        let (state, wake) = &*self.0;
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        while st.available == 0 && !st.closed {
            st = wake.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        st.available = st.available.saturating_sub(1);
    }

    /// Gives a credit back: a line was handled.
    pub fn give(&self) {
        let (state, wake) = &*self.0;
        state.lock().unwrap_or_else(|e| e.into_inner()).available += 1;
        wake.notify_one();
    }

    /// Ends the source: its waiting worker is freed, and no worker waits again.
    pub fn close(&self) {
        let (state, wake) = &*self.0;
        state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        wake.notify_all();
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

/// A started child (ADR 0026): its pid, and the flag that the worker sets once it has reaped the child.
#[derive(Debug, Clone)]
pub struct Running {
    pub pid: u32,
    pub reaped: Arc<AtomicBool>,
}

impl Running {
    /// Sends SIGTERM to the child's process group (a child that is still running, or its grandchildren).
    pub fn terminate(&self) {
        if self.reaped.load(Ordering::SeqCst) {
            return;
        }
        // SAFETY: `kill` only sends a signal. The group is the child's own, made by `process_group(0)` in `start`, and
        // the worker sets `reaped` right after it reaps the child, so the pid is not reused while the flag is unset.
        unsafe {
            libc::kill(-(self.pid as libc::pid_t), libc::SIGTERM);
        }
    }
}

/// The type of the output of a finished process: a record with the fields `status`, `stderr` and `stdout`.
pub fn output_ty() -> Ty {
    Ty::Record(
        vec![("status".to_string(), Ty::Int), ("stderr".to_string(), Ty::Str), ("stdout".to_string(), Ty::Str)],
        None,
    )
}

/// The type `Result[Output, string]` of a finished process, with the global id of the prelude's `Result`.
pub fn result_ty(program: &Program) -> Ty {
    Ty::Enum { id: prelude_id(program, "Result"), name: "Result".to_string(), args: vec![output_ty(), Ty::Str] }
}

/// The type `Async[Result[Output, string]]` of a one-shot run, with the global id of the prelude's `Async`.
pub fn async_ty(program: &Program) -> Ty {
    Ty::Enum { id: prelude_id(program, "Async"), name: "Async".to_string(), args: vec![result_ty(program)] }
}

/// The global id of a prelude enum.
fn prelude_id(program: &Program, name: &str) -> usize {
    let index = program
        .enums
        .iter()
        .position(|d| d.prelude && d.name == name)
        .expect("the prelude declares Result and Async");
    program.enums[index].id
}

/// The words of `Pending` of the `Async` type: the value of a `proc.run` source before its process ends.
pub fn pending(program: &Program) -> Owned {
    let ty = async_ty(program);
    let info = type_info(&ty);
    let (_, tag) = crate::json::prelude_variant(program, "Async", "Pending");
    Owned::new(variant(info, tag as u64, Vec::new(), &[]), info.layout().clone())
}

/// The `Result[Output, string]` of a finished process, as words (ADR 0036, "Services (M3-06)").
pub fn result_of(program: &Program, outcome: Result<Output, String>) -> Owned {
    let ty = result_ty(program);
    let info = type_info(&ty);
    let (_, ok) = crate::json::prelude_variant(program, "Result", "Ok");
    let (_, err) = crate::json::prelude_variant(program, "Result", "Err");
    let words = match outcome {
        Ok(out) => {
            let output = output_ty();
            let fields = record(
                type_info(&output),
                vec![
                    ("status", vec![out.status as u64]),
                    ("stderr", vec![str_new(&out.stderr)]),
                    ("stdout", vec![str_new(&out.stdout)]),
                ],
            );
            variant(info, ok as u64, vec![part_of(&output)], &fields)
        }
        Err(message) => variant(info, err as u64, vec![part_of(&Ty::Str)], &[str_new(&message)]),
    };
    Owned::new(words, info.layout().clone())
}

/// The words of `Done(result)` of the `Async` type: a one-shot run that has finished.
pub fn done(program: &Program, outcome: Result<Output, String>) -> Owned {
    let ty = async_ty(program);
    let info = type_info(&ty);
    let (_, tag) = crate::json::prelude_variant(program, "Async", "Done");
    let result = result_of(program, outcome);
    let words = variant(info, tag as u64, vec![part_of(&result_ty(program))], &result.into_words());
    Owned::new(words, info.layout().clone())
}

/// A part of a value: its type and its pointer mask.
fn part_of(ty: &Ty) -> Part {
    (ty.clone(), type_info(ty).layout().ptrs().to_vec())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn sleep_spec(seconds: &str) -> Spec {
        Spec {
            argv: vec!["sleep".into(), seconds.into()],
            stdin: String::new(),
            env: Vec::new(),
            cwd: None,
        }
    }

    /// The lines a `lines` source would post for the bytes `input`.
    fn posted(input: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        read_lines(Some(input), &Credits::new(LINE_CAPACITY), |event| {
            if let Event::Line(line) = event {
                lines.push(line);
            }
            true
        });
        lines
    }

    #[test]
    fn a_reaped_child_is_not_signalled() {
        let mut child = start(&sleep_spec("30"), false).expect("sleep starts");
        let reaped = Arc::new(AtomicBool::new(true));
        let running = Running {
            pid: child.id(),
            reaped: Arc::clone(&reaped),
        };
        running.terminate();
        std::thread::sleep(Duration::from_millis(100));
        assert!(child.try_wait().expect("the status is read").is_none(), "a reaped child is left alone");
        reaped.store(false, Ordering::SeqCst);
        running.terminate();
        let status = child.wait().expect("the child ends");
        assert_eq!(status.signal(), Some(libc::SIGTERM), "a child that is not reaped is signalled");
    }

    #[test]
    fn an_over_long_line_is_cut_and_the_next_line_is_kept() {
        let mut input = vec![b'a'; MAX_LINE + 500];
        input.extend_from_slice(b"\nnext\r\nlast");
        let lines = posted(&input);
        assert_eq!(lines.len(), 3, "a line without a break at the end is still posted");
        assert_eq!(lines[0], "a".repeat(MAX_LINE));
        assert_eq!(lines[1], "next");
        assert_eq!(lines[2], "last");
    }

    #[test]
    fn a_line_source_waits_for_a_credit_until_one_is_given_back() {
        let credits = Credits::new(1);
        credits.take();
        let waiting = credits.clone();
        let worker = std::thread::spawn(move || waiting.take());
        std::thread::sleep(Duration::from_millis(50));
        assert!(!worker.is_finished(), "no credit is left");
        credits.give();
        worker.join().expect("the worker gets its credit");
    }
}
