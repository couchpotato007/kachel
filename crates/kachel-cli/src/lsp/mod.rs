//! `kachel lsp` (#203, ADR 0086): the language server. It speaks LSP on stdin and stdout, written by hand on `serde_json`
//! as `mcp.rs` is. The checker is called directly; the unsaved texts of the open documents form an overlay that the
//! loader reads. A main loop owns all state; one reader thread takes stdin, and one thread per root watches its files.

mod position;
mod project;
mod uri;
mod wire;

use kachel_diag::{Diagnostic, Severity};
use kachel_ir::FileWatch;
use kachel_sema::Overlay;
use project::{Key, Project};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufReader};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// The delay from a change to its check, while no further change comes (100 ms). `KACHEL_LSP_DELAY_MS` replaces it: the
/// measurement of ADR 0086 runs the server with 0 for the comparison.
fn delay() -> Duration {
    let ms = std::env::var("KACHEL_LSP_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
    Duration::from_millis(ms)
}
/// The stack of the main thread: the checker recurses.
const STACK: usize = 64 << 20;

const PARSE_ERROR: i64 = -32700;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const SERVER_NOT_INITIALIZED: i64 = -32002;
/// `MessageType.Error` of `window/logMessage`.
const LOG_ERROR: u8 = 1;

/// What the threads send to the main loop.
enum Input {
    /// A message of the client: its JSON, or the error of a body that is not JSON.
    Message(Result<Value, String>),
    /// The end of stdin.
    Ended,
    /// Files of a project changed on disk.
    Changed(Key),
}

/// An open document: its version and its text, which is the overlay's text too.
struct Doc {
    path: PathBuf,
    version: i64,
    text: String,
}

/// The inotify watch of a root and the thread that waits on it. Dropping it ends the thread.
struct Watch {
    /// Closing it wakes the thread, which otherwise sleeps until a file changes.
    stop: Option<UnixStream>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Server {
    initialized: bool,
    shutdown: bool,
    roots: Vec<PathBuf>,
    overlay: Overlay,
    /// The open documents, by their canonical path.
    docs: BTreeMap<PathBuf, Doc>,
    projects: BTreeMap<Key, Project>,
    watches: BTreeMap<Key, Watch>,
    /// The files whose last published list has diagnostics.
    shown: BTreeSet<String>,
    sender: Sender<Input>,
}

/// `kachel lsp`: serves until `exit`, or until the input ends. The exit code is 0 after `shutdown`, else 1.
pub fn lsp_command() -> ExitCode {
    let (sender, receiver) = mpsc::channel();
    let worker = thread::Builder::new().stack_size(STACK).spawn(move || run(sender, receiver));
    match worker {
        Ok(handle) => handle.join().unwrap_or(ExitCode::from(1)),
        Err(_) => ExitCode::from(1),
    }
}

fn run(sender: Sender<Input>, receiver: Receiver<Input>) -> ExitCode {
    let reader = sender.clone();
    thread::spawn(move || read_stdin(reader));
    let mut server = Server {
        initialized: false,
        shutdown: false,
        roots: Vec::new(),
        overlay: Overlay::default(),
        docs: BTreeMap::new(),
        projects: BTreeMap::new(),
        watches: BTreeMap::new(),
        shown: BTreeSet::new(),
        sender,
    };
    loop {
        let now = Instant::now();
        let received = match server.next_due(now) {
            Some(wait) => receiver.recv_timeout(wait),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(Input::Message(message)) => {
                if server.message(message) {
                    break;
                }
            }
            Ok(Input::Ended) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Input::Changed(key)) => server.changed(&key),
            Err(RecvTimeoutError::Timeout) => {}
        }
        server.run_due_checks(Instant::now());
    }
    if server.shutdown {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Reads the messages of stdin until its end, and sends each one.
fn read_stdin(sender: Sender<Input>) {
    let mut input = BufReader::new(io::stdin().lock());
    loop {
        let sent = match wire::read_frame(&mut input) {
            Ok(Some(wire::Frame::Json(value))) => sender.send(Input::Message(Ok(value))),
            Ok(Some(wire::Frame::Invalid(reason))) => sender.send(Input::Message(Err(reason))),
            Ok(None) | Err(_) => {
                let _ = sender.send(Input::Ended);
                return;
            }
        };
        if sent.is_err() {
            return;
        }
    }
}

/// The canonical path of a document, which is its key in `Server::docs` and in the overlay.
fn doc_key(path: &Path) -> PathBuf {
    kachel_sema::canonical(path).unwrap_or_else(|| path.to_path_buf())
}

/// The `textDocument` of a notification: its path, version and text (for didChange, the last text of the changes).
fn document_of(params: &Value) -> Option<(PathBuf, i64, String)> {
    let document = &params["textDocument"];
    let path = uri::path_of_uri(document["uri"].as_str()?)?;
    let version = document["version"].as_i64().unwrap_or(0);
    Some((path, version, String::new()))
}

/// The error of a request: its code and message.
type Failure = (i64, String);

impl Server {
    /// Handles one message. Returns true when the server must exit (`exit`).
    fn message(&mut self, message: Result<Value, String>) -> bool {
        let value = match message {
            Ok(value) => value,
            Err(reason) => {
                self.error(Value::Null, PARSE_ERROR, &format!("the message is not JSON: {reason}"));
                return false;
            }
        };
        let Some(method) = value.get("method").and_then(Value::as_str).map(str::to_string) else {
            // A response of the client: the server sends no requests, so there is nothing to match.
            return false;
        };
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        match value.get("id").cloned() {
            Some(id) => self.request(id, &method, params),
            None if method == "exit" => return true,
            None => self.notification(&method, params),
        }
        false
    }

    fn request(&mut self, id: Value, method: &str, params: Value) {
        if method == "initialize" {
            match self.initialize(&params) {
                Ok(result) => self.respond(id, result),
                Err(message) => self.error(id, INVALID_PARAMS, &message),
            }
            return;
        }
        if !self.initialized {
            self.error(id, SERVER_NOT_INITIALIZED, "the server is not initialized");
            return;
        }
        if method == "shutdown" {
            self.shutdown = true;
            self.respond(id, Value::Null);
            return;
        }
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| self.dispatch(method, &params)));
        match outcome {
            Ok(Ok(result)) => self.respond(id, result),
            Ok(Err((code, message))) => self.error(id, code, &message),
            Err(payload) => {
                self.log(&format!("kachel lsp: the request {method} failed: {}", panic_text(&payload)));
                self.error(id, INTERNAL_ERROR, "the request failed inside the server");
            }
        }
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, Failure> {
        match method {
            "textDocument/codeAction" => self.code_action(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    fn notification(&mut self, method: &str, params: Value) {
        if !self.initialized {
            return;
        }
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| match method {
            "textDocument/didOpen" => self.did_open(&params),
            "textDocument/didChange" => self.did_change(&params),
            "textDocument/didClose" => self.did_close(&params),
            // Unknown notifications and `$/...` ones are ignored (LSP).
            _ => {}
        }));
        if let Err(payload) = outcome {
            self.log(&format!("kachel lsp: the notification {method} failed: {}", panic_text(&payload)));
        }
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, String> {
        self.roots = match params.pointer("/initializationOptions/roots") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(roots)) => roots
                .iter()
                .map(|root| {
                    root.as_str()
                        // The components drop a slash at the end: the root is a key, and part of the shown paths.
                        .map(|root| Path::new(root).components().collect())
                        .ok_or("initializationOptions.roots holds a path that is not a string")
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err("initializationOptions.roots must be a list of paths".into()),
        };
        self.initialized = true;
        Ok(json!({
            "capabilities": {
                "textDocumentSync": {"openClose": true, "change": 1, "save": false},
                "codeActionProvider": {"codeActionKinds": ["quickfix"]},
            },
            "serverInfo": {"name": "kachel", "version": env!("CARGO_PKG_VERSION")},
        }))
    }

    fn did_open(&mut self, params: &Value) {
        let Some((path, version, _)) = document_of(params) else { return };
        let Some(text) = params["textDocument"]["text"].as_str().map(str::to_string) else { return };
        self.docs.insert(doc_key(&path), Doc { path: path.clone(), version, text: text.clone() });
        self.overlay.insert(&path, text);
        self.sync_projects();
        self.mark_all(true);
    }

    fn did_change(&mut self, params: &Value) {
        let Some((path, version, _)) = document_of(params) else { return };
        let Some(text) = params["contentChanges"].as_array().and_then(|c| c.last()).and_then(|c| c["text"].as_str())
        else {
            return;
        };
        let Some(doc) = self.docs.get_mut(&doc_key(&path)) else { return };
        doc.version = version;
        doc.text = text.to_string();
        self.overlay.insert(&path, text.to_string());
        self.mark_all(false);
    }

    fn did_close(&mut self, params: &Value) {
        let Some((path, _, _)) = document_of(params) else { return };
        if self.docs.remove(&doc_key(&path)).is_none() {
            return;
        }
        self.overlay.remove(&path);
        self.sync_projects();
        self.mark_all(false);
    }

    /// Makes the projects those of the open documents. An opened, closed or deleted `main.kl` can move other documents to
    /// another project. The diagnostics of a project that ends are cleared, and its watch ends.
    fn sync_projects(&mut self) {
        let wanted: BTreeSet<Key> =
            self.docs.values().map(|doc| project::key_of(&doc.path, &self.roots, &self.overlay)).collect();
        let ended: Vec<Key> = self.projects.keys().filter(|key| !wanted.contains(key)).cloned().collect();
        let mut files = BTreeSet::new();
        for key in ended {
            self.watches.remove(&key);
            files.extend(self.projects.remove(&key).into_iter().flat_map(|project| project.diagnostics.into_keys()));
        }
        for key in wanted {
            self.ensure(key);
        }
        self.refresh(files);
    }

    /// Makes sure the project `key` exists, and watches its files on disk if it is a root.
    fn ensure(&mut self, key: Key) {
        if self.projects.contains_key(&key) {
            return;
        }
        if let Key::Root(root) = &key {
            if let Some(watch) = start_watch(&key, root, self.sender.clone()) {
                self.watches.insert(key.clone(), watch);
            }
        }
        self.projects.insert(key.clone(), Project::new(key));
    }

    /// Marks every project dirty: an unsaved text can be imported by any of them. `now` makes the check due at once
    /// (didOpen), else after the delay without a further change.
    fn mark_all(&mut self, immediate: bool) {
        let due = if immediate { Instant::now() } else { Instant::now() + delay() };
        for project in self.projects.values_mut() {
            project.dirty = true;
            project.due = due;
        }
    }

    fn changed(&mut self, key: &Key) {
        self.sync_projects();
        if let Some(project) = self.projects.get_mut(key) {
            project.dirty = true;
            project.due = Instant::now() + delay();
        }
    }

    fn next_due(&self, now: Instant) -> Option<Duration> {
        self.projects.values().filter(|p| p.dirty).map(|p| p.due.saturating_duration_since(now)).min()
    }

    fn run_due_checks(&mut self, now: Instant) {
        let due: Vec<Key> = self.projects.values().filter(|p| p.dirty && p.due <= now).map(|p| p.key.clone()).collect();
        for key in due {
            self.check(&key);
        }
    }

    /// Checks a project and publishes its diagnostics. A failed check keeps the last ones.
    fn check(&mut self, key: &Key) {
        let Some(project) = self.projects.get_mut(key) else { return };
        project.dirty = false;
        match project::analyse(key, &self.overlay) {
            Err(reason) => {
                self.log(&format!(
                    "kachel lsp: the check of {} failed: {reason}; the last diagnostics stay",
                    key_name(key)
                ));
            }
            Ok(diagnostics) => {
                let grouped = project::group(diagnostics);
                let mut files: BTreeSet<String> = grouped.keys().cloned().collect();
                files.extend(std::mem::replace(&mut project.diagnostics, grouped).into_keys());
                // An open document of another project waits for the check of its own: its kept list may be of an older text.
                files.retain(|file| {
                    self.docs
                        .get(&doc_key(Path::new(file)))
                        .is_none_or(|doc| project::key_of(&doc.path, &self.roots, &self.overlay) == *key)
                });
                self.refresh(files);
            }
        }
    }

    /// Publishes the lists of `files`, and an empty one for every other file that shows diagnostics it no longer has.
    fn refresh(&mut self, files: BTreeSet<String>) {
        for file in files.union(&self.shown.clone()) {
            let diagnostics = self.diagnostics_of(file);
            if !files.contains(file) && !diagnostics.is_empty() {
                continue;
            }
            self.publish(file, &diagnostics);
            if diagnostics.is_empty() {
                self.shown.remove(file);
            } else {
                self.shown.insert(file.clone());
            }
        }
    }

    /// The diagnostics to show for a file. Two projects can hold the same file (one below the other, or a package that
    /// both import), and each resolves the imports from its own root: an open document has those of its own project only, a
    /// file that is not open those of every project, without repeats.
    fn diagnostics_of(&self, file: &str) -> Vec<Diagnostic> {
        let path = Path::new(file);
        if let Some(doc) = self.docs.get(&doc_key(path)) {
            let own = self.projects.get(&project::key_of(&doc.path, &self.roots, &self.overlay));
            return own.and_then(|project| project.diagnostics.get(file)).cloned().unwrap_or_default();
        }
        let mut all: Vec<Diagnostic> = Vec::new();
        for diagnostic in self.projects.values().filter_map(|project| project.diagnostics.get(file)).flatten() {
            if !all.contains(diagnostic) {
                all.push(diagnostic.clone());
            }
        }
        all
    }

    /// The text of a file: its unsaved text if it is open, else the disk text.
    fn text_of(&self, file: &str) -> String {
        let path = Path::new(file);
        match self.docs.get(&doc_key(path)) {
            Some(doc) => doc.text.clone(),
            None => std::fs::read_to_string(path).unwrap_or_default(),
        }
    }

    fn publish(&self, file: &str, diagnostics: &[Diagnostic]) {
        let path = Path::new(file);
        let list: Vec<Value> = diagnostics.iter().map(|d| self.lsp_diagnostic(file, d)).collect();
        let mut params = json!({"uri": uri::uri_of_path(path), "diagnostics": list});
        if let Some(doc) = self.docs.get(&doc_key(path)) {
            params["version"] = json!(doc.version);
        }
        self.send(&json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params}));
    }

    /// One diagnostic as LSP has it: the range in its file, the message with its notes, and the labels as related
    /// information.
    fn lsp_diagnostic(&self, file: &str, diagnostic: &Diagnostic) -> Value {
        let mut message = diagnostic.message.clone();
        for note in &diagnostic.notes {
            message.push_str("\nnote: ");
            message.push_str(note);
        }
        let related: Vec<Value> = diagnostic
            .labels
            .iter()
            .map(|label| {
                let label_file = label.file.clone().unwrap_or_else(|| file.to_string());
                let text = self.text_of(&label_file);
                json!({
                    "location": {"uri": uri::uri_of_path(Path::new(&label_file)), "range": position::range(&text, label.span)},
                    "message": label.message,
                })
            })
            .collect();
        let severity = match diagnostic.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
        };
        json!({
            "range": position::range(&self.text_of(file), diagnostic.span),
            "severity": severity,
            "code": diagnostic.code,
            "source": "kachel",
            "message": message,
            "relatedInformation": related,
        })
    }

    /// `textDocument/codeAction`: one quick fix per fix of a diagnostic that overlaps the range. A project that changed is
    /// checked first.
    fn code_action(&mut self, params: &Value) -> Result<Value, Failure> {
        let invalid = || (INVALID_PARAMS, "textDocument.uri and range are needed".to_string());
        let uri = params["textDocument"]["uri"].as_str().ok_or_else(invalid)?;
        let path = uri::path_of_uri(uri).ok_or_else(invalid)?;
        let range = params.get("range").filter(|r| position::bounds(r).is_some()).ok_or_else(invalid)?;
        if let Some(only) = params["context"]["only"].as_array() {
            let wanted = only.iter().any(|kind| kind.as_str().is_some_and(|k| "quickfix".starts_with(k)));
            if !only.is_empty() && !wanted {
                return Ok(json!([]));
            }
        }
        let key = project::key_of(&path, &self.roots, &self.overlay);
        if self.projects.get(&key).is_some_and(|p| p.dirty) {
            self.check(&key);
        }
        let file = path.display().to_string();
        let text = self.text_of(&file);
        let Some(project) = self.projects.get(&key) else { return Ok(json!([])) };
        let wanted = position::bounds(range);
        let mut actions = Vec::new();
        for diagnostic in project.diagnostics.get(&file).into_iter().flatten() {
            let span = position::range(&text, diagnostic.span);
            if !overlaps(wanted, position::bounds(&span)) {
                continue;
            }
            for fix in &diagnostic.fixes {
                let mut changes: Map<String, Value> = Map::new();
                for edit in &fix.edits {
                    let edit_text = self.text_of(&edit.file);
                    let item = json!({"range": position::range(&edit_text, edit.span), "newText": edit.text});
                    let entry = changes
                        .entry(uri::uri_of_path(Path::new(&edit.file)))
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(items) = entry {
                        items.push(item);
                    }
                }
                actions.push(json!({
                    "title": fix.message,
                    "kind": "quickfix",
                    "diagnostics": [self.lsp_diagnostic(&file, diagnostic)],
                    "edit": {"changes": changes},
                }));
            }
        }
        Ok(Value::Array(actions))
    }

    fn respond(&self, id: Value, result: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn error(&self, id: Value, code: i64, message: &str) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    fn log(&self, message: &str) {
        self.send(&json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": LOG_ERROR, "message": message}}));
    }

    fn send(&self, value: &Value) {
        let mut out = io::stdout().lock();
        let _ = wire::write_frame(&mut out, value);
    }
}

/// Whether two LSP ranges (as `(line, character)` bounds) touch.
fn overlaps(a: Option<((u64, u64), (u64, u64))>, b: Option<((u64, u64), (u64, u64))>) -> bool {
    match (a, b) {
        (Some((a_start, a_end)), Some((b_start, b_end))) => a_start <= b_end && b_start <= a_end,
        _ => false,
    }
}

fn key_name(key: &Key) -> String {
    match key {
        Key::Root(path) | Key::Alone(path) => path.display().to_string(),
    }
}

fn panic_text(payload: &Box<dyn std::any::Any + Send>) -> String {
    match payload.downcast_ref::<&str>() {
        Some(text) => text.to_string(),
        None => payload.downcast_ref::<String>().cloned().unwrap_or_else(|| "a panic".to_string()),
    }
}

/// The watch of a root: a thread sleeps until inotify has events, and sends `Changed` for a `.kl` or `.wgsl` file, or a
/// directory that was made, moved or removed.
fn start_watch(key: &Key, root: &Path, sender: Sender<Input>) -> Option<Watch> {
    let mut watch = FileWatch::new(root).ok()?;
    let fd = watch.try_clone_fd().ok()?;
    let (stop, stopped) = UnixStream::pair().ok()?;
    let key = key.clone();
    let thread = thread::spawn(move || loop {
        let wait = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut polls = [wait(fd.as_raw_fd()), wait(stopped.as_raw_fd())];
        // SAFETY: two pollfds that live for the call; both descriptors are owned by this thread.
        let ready = unsafe { libc::poll(polls.as_mut_ptr(), 2, -1) };
        if ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if ready < 0 || polls[1].revents != 0 {
            return;
        }
        let changed = watch.read_changes();
        // The names of the files are not needed; taking them keeps the list from growing.
        watch.take_files();
        if changed && sender.send(Input::Changed(key.clone())).is_err() {
            return;
        }
    });
    Some(Watch { stop: Some(stop), thread: Some(thread) })
}
