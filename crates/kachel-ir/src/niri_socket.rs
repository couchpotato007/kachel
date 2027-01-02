//! The real niri backend (ADR 0029): the IPC socket named by `$NIRI_SOCKET`, speaking niri-ipc's JSON lines. The event stream
//! is a source of the loop, read without blocking. Requests (outputs, actions) run on worker threads with a connection of
//! their own, and their answers come back to the loop, so program code never waits for niri. A connection that cannot be
//! made or ends is reported once per outage (W0004) and retried after a backoff: 1s, doubled up to 30s, and back to 1s
//! after a connection that worked.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;
use std::thread;
use std::time::Duration;

use calloop::generic::Generic;
use calloop::{Interest, Mode, PostAction};
use niri_ipc::{Action as NiriAction, Event, Output, OutputConfigChanged, Reply, Request, Response};

use crate::event::{Action, Queue, Sched};
use crate::niri::{Answer, Backend};
use crate::niri_change::{admit, unknown, Changes};

/// How long a request or the start of the event stream waits for niri.
const TIMEOUT: Duration = Duration::from_secs(2);
/// The first retry delay and the largest one, in ms (ADR 0029).
const BACKOFF_MIN: i64 = 1_000;
const BACKOFF_MAX: i64 = 30_000;
/// When the outputs are read after a change of a monitor, in ms: niri answers before it applies the change, and a new mode may take a
/// moment (ADR 0094).
const AFTER_CHANGE: [i64; 2] = [100, 1_000];

/// The backend that talks to niri's socket. `path` is None when `$NIRI_SOCKET` is not set: the service then has no backend,
/// and nothing is retried (W0002).
pub(crate) struct SocketBackend {
    path: Option<PathBuf>,
    connected: bool,
    /// Whether the warning of the current outage was printed.
    outage: bool,
    /// The delay of the next retry, in ms.
    backoff: i64,
    /// Whether a request for the outputs is on its way, and whether they may have changed since it was sent. One request
    /// runs at a time, so the last answer is never older than the last change (ADR 0094).
    asking: bool,
    ask_again: bool,
    /// Whether the changes of a call of `change_monitor` are being sent, and the calls that wait for them.
    changing: bool,
    waiting: VecDeque<(u64, String, Changes)>,
}

impl SocketBackend {
    /// The backend for the socket that `$NIRI_SOCKET` names. It does not connect until the service is first used.
    pub(crate) fn from_env() -> Self {
        SocketBackend {
            path: std::env::var_os("NIRI_SOCKET").map(PathBuf::from),
            connected: false,
            outage: false,
            backoff: BACKOFF_MIN,
            asking: false,
            ask_again: false,
            changing: false,
            waiting: VecDeque::new(),
        }
    }

    /// Opens the connection now, or schedules a retry (see `failed`).
    fn connect(&mut self, sched: &mut Sched) {
        let Some(path) = self.path.clone() else {
            return;
        };
        match open(&path, sched) {
            Ok(()) => {
                self.connected = true;
                self.outage = false;
                self.backoff = BACKOFF_MIN;
            }
            Err(message) => self.failed(sched, &message),
        }
    }

    /// Records a failed connection: the warning is printed once per outage, and the next try is scheduled on the loop.
    fn failed(&mut self, sched: &mut Sched, message: &str) {
        self.connected = false;
        sched.fail_layout_switches();
        if !self.outage {
            self.outage = true;
            crate::logged_eprintln!("warning[W0004]: niri: {message}; retrying");
        }
        sched.schedule(self.backoff, Action::NiriRetry);
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
    }

    /// The path of the socket, for messages. Only called when there is one.
    fn shown(&self) -> String {
        self.path.as_deref().map(|p| p.display().to_string()).unwrap_or_default()
    }
}

impl Backend for SocketBackend {
    fn start(&mut self, sched: &mut Sched) {
        if self.path.is_none() {
            // Once per process: `kachel test` starts a session per test, and each would say the same (#409).
            static WARNED: Once = Once::new();
            WARNED.call_once(|| {
                crate::logged_eprintln!(
                    "warning[W0002]: the service `niri` has no backend: `NIRI_SOCKET` is not set, so its sources are empty and its actions do nothing"
                );
            });
            return;
        }
        self.connect(sched);
    }

    fn connected(&self) -> bool {
        self.connected
    }

    fn takes_actions(&self) -> bool {
        self.path.is_some()
    }

    fn layouts_to_come(&self) -> bool {
        self.connected
    }

    fn act(&mut self, sched: &mut Sched, action: NiriAction) -> Vec<Event> {
        let Some(path) = self.path.clone() else {
            return Vec::new();
        };
        sched.niri_inflight += 1;
        let answers = sched.reply.clone();
        thread::spawn(move || {
            let answer = match request(&path, &Request::Action(action)) {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(message)) => Err(format!("niri rejected the action: {message}")),
                Err(message) => Err(format!("cannot send the action to $NIRI_SOCKET ({}): {message}", path.display())),
            };
            let _ = answers.send(Answer::Action(answer));
        });
        Vec::new()
    }

    fn outputs_changed(&mut self, sched: &mut Sched) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.asking {
            self.ask_again = true;
            return;
        }
        self.asking = true;
        sched.niri_inflight += 1;
        let answers = sched.reply.clone();
        thread::spawn(move || {
            let _ = answers.send(Answer::Outputs(outputs(&path)));
        });
    }

    fn outputs_answered(&mut self, sched: &mut Sched) {
        self.asking = false;
        if std::mem::take(&mut self.ask_again) {
            self.outputs_changed(sched);
        }
    }

    fn change_monitor(&mut self, sched: &mut Sched, id: u64, name: String, changes: Changes) {
        let Some(path) = self.path.clone() else {
            let result = Err("niri: `NIRI_SOCKET` is not set".to_string());
            sched.schedule(0, Action::NiriAnswer(Answer::Changed { id, result }));
            return;
        };
        if self.changing {
            self.waiting.push_back((id, name, changes));
            return;
        }
        self.changing = true;
        sched.niri_inflight += 1;
        let answers = sched.reply.clone();
        thread::spawn(move || {
            let result = change_monitor(&path, &name, changes);
            let _ = answers.send(Answer::Changed { id, result });
        });
    }

    fn change_answered(&mut self, sched: &mut Sched) {
        if !std::mem::take(&mut self.changing) {
            return;
        }
        for delay in AFTER_CHANGE {
            sched.schedule(delay, Action::NiriAsk);
        }
        if let Some((id, name, changes)) = self.waiting.pop_front() {
            self.change_monitor(sched, id, name, changes);
        }
    }

    fn retry(&mut self, sched: &mut Sched) {
        self.connect(sched);
    }

    fn lost(&mut self, sched: &mut Sched) {
        let message = format!("the connection to $NIRI_SOCKET ({}) is lost", self.shown());
        self.failed(sched, &message);
    }
}

/// Connects, reads the initial state and the outputs, and watches the event stream as a source of the loop. The events
/// that arrive before the loop watches the stream are applied now, so the state is complete when the program first reads
/// it. A failure is returned as the message of W0004.
fn open(path: &Path, sched: &mut Sched) -> Result<(), String> {
    let mut stream =
        UnixStream::connect(path).map_err(|e| format!("cannot connect to $NIRI_SOCKET ({}): {e}", path.display()))?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|_| stream.set_write_timeout(Some(TIMEOUT)))
        .map_err(|e| format!("cannot use the connection to $NIRI_SOCKET ({}): {e}", path.display()))?;
    let mut pending = Vec::new();
    send(&mut stream, &Request::EventStream)
        .map_err(|e| format!("cannot start the event stream of $NIRI_SOCKET ({}): {e}", path.display()))?;
    match read_reply(&mut stream, &mut pending) {
        Ok(Ok(Response::Handled)) => {}
        Ok(Ok(_)) => return Err("niri answered the event stream request with an unexpected reply".into()),
        Ok(Err(message)) => return Err(format!("niri refused the event stream: {message}")),
        Err(message) => return Err(format!("the event stream of $NIRI_SOCKET ({}) failed: {message}", path.display())),
    }

    // The initial state is niri's workspaces and windows, which it sends first: they are applied now, so that the program
    // reads them at its first read. Every line after them is an event of the loop, queued in order (the same run gives the
    // same output, however the bytes were read).
    let (mut workspaces, mut windows) = (false, false);
    loop {
        while let Some(line) = take_line(&mut pending) {
            let initial = workspaces && windows;
            match serde_json::from_str::<Event>(&line) {
                Ok(event) if initial => sched.queue.borrow_mut().push_back((None, Action::Niri(event))),
                Ok(event) => {
                    match event {
                        Event::WorkspacesChanged { .. } => workspaces = true,
                        Event::WindowsChanged { .. } => windows = true,
                        _ => {}
                    }
                    if !sched.niri.apply(event.clone()) {
                        crate::logged_eprintln!(
                            "warning[W0006]: niri sent an event the service cannot apply: {event:?}"
                        );
                    }
                }
                Err(e) => crate::logged_eprintln!("warning[W0006]: niri sent a line that is not an event: {e}"),
            }
        }
        if workspaces && windows {
            break;
        }
        match fill(&mut stream, &mut pending) {
            Ok(0) => {
                return Err(format!(
                    "the connection to $NIRI_SOCKET ({}) is closed before the initial state",
                    path.display()
                ))
            }
            Ok(_) => {}
            Err(e) if is_timeout(&e) => break,
            Err(e) => return Err(format!("the connection to $NIRI_SOCKET ({}) failed: {e}", path.display())),
        }
    }

    let outputs = outputs(path)?;
    sched.niri.set_monitors(outputs.clone());
    sched.niri.set_outputs(outputs);
    stream
        .set_nonblocking(true)
        .map_err(|e| format!("cannot watch the connection to $NIRI_SOCKET ({}): {e}", path.display()))?;
    let pending = Rc::new(RefCell::new(pending));
    let queue = Rc::clone(&sched.queue);
    sched
        .handle
        .insert_source(Generic::new(stream, Interest::READ, Mode::Level), move |_, stream, _| {
            Ok(read_events(stream, &pending, &queue))
        })
        .map_err(|e| format!("cannot watch the connection to $NIRI_SOCKET ({}): {}", path.display(), e.error))?;
    Ok(())
}

/// The longest incomplete line the stream may hold: a longer one without a line break is a lost connection (ADR 0029).
const MAX_PENDING: usize = 1 << 20;

/// The loop's callback of the event stream: every complete line becomes an event of the loop, in order. The stream ending
/// or failing, or a line that grows past `MAX_PENDING`, is queued as `NiriLost` (W0004, then a retry), and the source is
/// removed.
fn read_events(mut stream: &UnixStream, pending: &RefCell<Vec<u8>>, queue: &RefCell<Queue>) -> PostAction {
    loop {
        {
            let mut buf = pending.borrow_mut();
            while let Some(line) = take_line(&mut buf) {
                match serde_json::from_str::<Event>(&line) {
                    Ok(event) => queue.borrow_mut().push_back((None, Action::Niri(event))),
                    Err(e) => crate::logged_eprintln!("warning[W0006]: niri sent a line that is not an event: {e}"),
                }
            }
            // Every complete line is taken, so what is left is one incomplete line.
            if buf.len() > MAX_PENDING {
                return lost(queue);
            }
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => return lost(queue),
            Ok(n) => pending.borrow_mut().extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return PostAction::Continue,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return lost(queue),
        }
    }
}

fn lost(queue: &RefCell<Queue>) -> PostAction {
    queue.borrow_mut().push_back((None, Action::NiriLost));
    PostAction::Remove
}

/// The outputs of niri, by name. The message is complete (W0004).
fn outputs(path: &Path) -> Result<BTreeMap<String, Output>, String> {
    match request(path, &Request::Outputs) {
        Ok(Ok(Response::Outputs(outputs))) => Ok(outputs.into_iter().collect()),
        Ok(Ok(_)) => Err(format!("niri answered the outputs request ({}) with an unexpected reply", path.display())),
        Ok(Err(message)) => Err(format!("niri refused to list the outputs: {message}")),
        Err(message) => Err(format!("cannot read the outputs of $NIRI_SOCKET ({}): {message}", path.display())),
    }
}

/// Sends the changes of the monitor `name` in order, until one is refused (ADR 0094). niri keeps a change for a monitor that is not
/// connected, so the monitor is looked up first.
fn change_monitor(path: &Path, name: &str, changes: Changes) -> Result<(), String> {
    let outputs = outputs(path).map_err(|message| format!("niri: {message}"))?;
    let output = outputs.get(name).ok_or_else(|| unknown(name))?;
    for change in changes {
        let action = admit(output, change)?;
        match request(path, &Request::Output { output: name.to_string(), action }) {
            Ok(Ok(Response::OutputConfigChanged(OutputConfigChanged::OutputWasMissing))) => return Err(unknown(name)),
            Ok(Ok(_)) => {}
            Ok(Err(message)) => return Err(crate::niri_change::refused(&message)),
            Err(message) => {
                return Err(format!("niri: cannot send the change to $NIRI_SOCKET ({}): {message}", path.display()))
            }
        }
    }
    Ok(())
}

/// One request on a connection of its own. The outer error is the connection, the inner one is niri's reply.
fn request(path: &Path, request: &Request) -> Result<Reply, String> {
    let mut stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(TIMEOUT)).and_then(|_| stream.set_write_timeout(Some(TIMEOUT))).map_err(io_message)?;
    send(&mut stream, request)?;
    read_reply(&mut stream, &mut Vec::new())
}

fn send(stream: &mut UnixStream, request: &Request) -> Result<(), String> {
    let mut line = serde_json::to_string(request).expect("a request is JSON");
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(io_message)
}

/// The reply to the request just sent. Lines after it stay in `pending`.
fn read_reply(stream: &mut UnixStream, pending: &mut Vec<u8>) -> Result<Reply, String> {
    loop {
        if let Some(line) = take_line(pending) {
            return serde_json::from_str::<Reply>(&line)
                .map_err(|e| format!("niri sent a reply that is not valid: {e}"));
        }
        match fill(stream, pending) {
            Ok(0) => return Err("the connection is closed".into()),
            Ok(_) => {}
            Err(e) => return Err(io_message(e)),
        }
    }
}

/// Reads one chunk of the connection into `buf`. Returns the number of bytes; 0 is the end of the connection.
fn fill(stream: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<usize> {
    let mut chunk = [0u8; 4096];
    let n = stream.read(&mut chunk)?;
    buf.extend_from_slice(&chunk[..n]);
    Ok(n)
}

/// The first complete line of `buf` (without its newline), removed from `buf`.
fn take_line(buf: &mut Vec<u8>) -> Option<String> {
    let at = buf.iter().position(|b| *b == b'\n')?;
    let line: Vec<u8> = buf.drain(..=at).collect();
    Some(String::from_utf8_lossy(&line[..line.len() - 1]).into_owned())
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

fn io_message(e: io::Error) -> String {
    if is_timeout(&e) {
        "niri did not answer in time".into()
    } else {
        e.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn a_line_longer_than_a_mebibyte_loses_the_connection() {
        let (reader, mut writer) = UnixStream::pair().expect("a socket pair");
        reader.set_nonblocking(true).expect("a nonblocking reader");
        // The writer stops being read once the reader has given up, so its error is not an error of the test.
        thread::spawn(move || {
            let _ = writer.write_all(&vec![b'a'; 2 << 20]);
        });
        let pending = RefCell::new(Vec::new());
        let queue: RefCell<Queue> = RefCell::new(VecDeque::new());
        // The loop calls the callback again when the stream is readable, so the test calls it until it gives up.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut result = PostAction::Continue;
        while matches!(result, PostAction::Continue) && std::time::Instant::now() < deadline {
            result = read_events(&reader, &pending, &queue);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(result, PostAction::Remove), "the stream is removed");
        assert!(matches!(queue.borrow().back(), Some((None, Action::NiriLost))), "the loss is queued");
        assert!(pending.borrow().len() <= 2 << 20, "the buffer does not grow without a line break");
    }
}
