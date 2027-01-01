//! The inspector of a shell (SPEC 11.2, ADR 0031): a Unix socket on which a running shell answers JSON-RPC 2.0 requests, one
//! request per connection, one JSON object per line. The loop takes the connections between two iterations, and the shell
//! answers each request after it has settled and rendered, so an answer shows the frame that follows the request.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use kachel_diag::report_to_json;
use kachel_ir::clipboard::hide::{Hide, CONCEALED};
use kachel_ir::{Panic, Runtime};
use kachel_render::{DrawList, Frame, RenderError};
use serde_json::{json, Map, Value as Json};
use unicode_segmentation::UnicodeSegmentation;

use crate::backend::{Button, PointerAction, SurfaceBackend, SurfaceId};
use crate::facts::Facts;
use crate::message::{Answer, AskError, FocusedField, Input, InputDone, KeyPress, Listed, Point, Question, Shown};
use crate::motion::FRAME_MS;
use crate::paint;
use crate::render_side::SurfaceKind;
use crate::shell::Delivered;
use crate::strip::{self, Cell, Rect};
use crate::{kind_of, named_values, node_id, node_text, Keyboard, Node, Shell, StateError, SETTLE_LIMIT_MS};

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// The code of an error the shell reports with a diagnostic in `data` (the state errors, a panic, E0014).
const APP_ERROR: i64 = -32000;
const INTERNAL_ERROR: i64 = -32603;
/// The `timeout` of `wait` when it has none, in ms (#122).
const WAIT_DEFAULT_MS: i64 = 5_000;
/// The frames of `record` when it has no `frames`, and the range it takes (ADR 0085).
const RECORD_FRAMES: usize = 12;
const RECORD_FRAMES_RANGE: std::ops::RangeInclusive<i64> = 2..=48;
/// The longest `for` of `record`, in ms (ADR 0085, #187).
const RECORD_FOR_MAX: i64 = 60_000;
/// The most samples kept while a motion runs; past it every second one is dropped and the step doubles (ADR 0085).
const RECORD_SAMPLES_MAX: usize = 512;
/// The space a change keeps around the changed pixels, in logical px (ADR 0085).
const RECORD_PAD: f32 = 8.0;
/// The actions `record` does (its `do`).
const RECORD_ACTIONS: [&str; 7] = ["click", "key", "pointer", "scroll", "state.set", "type", "window"];
/// The largest side of a window that `window` sets, in logical pixels.
const WINDOW_SIDE_MAX: i64 = 16_384;

/// A request that arrived: the connection to answer on, and the line that was sent.
pub(crate) struct Request {
    stream: UnixStream,
    line: String,
}

/// A `wait` on a real clock that is not idle yet (#122): its connection, its request id, the frame time it started at, and its
/// timeout. It is answered from the loop, when the shell is idle or the timeout has passed.
pub(crate) struct Parked {
    stream: UnixStream,
    id: Json,
    started: i64,
    timeout: i64,
}

/// What a request comes to: an answer at once, or a `wait` to park until the shell is idle.
enum Begun {
    Answer(Json),
    Park { id: Json, timeout: i64 },
}

/// The criteria of `find` (#121): each one that is given must match.
struct Criteria<'c> {
    kind: Option<&'c str>,
    text: Option<&'c str>,
    id: Option<&'c str>,
    /// What is hidden: a node whose text is hidden by either guard never matches (ADR 0115, point 8; ADR 0119, point 5).
    hiding: &'c Hiding,
}

impl Criteria<'_> {
    /// Adds to `found` the nodes of the tree at `node` (at `path`) that match, in tree order.
    fn search(&self, node: &Node, facts: &Facts, path: &str, surface: &str, found: &mut Vec<Json>) {
        let (kind, _) = kind_of(node);
        let id = node_id(node);
        let text = node_text(node, facts);
        let hidden = text.as_deref().is_some_and(|t| self.hiding.replacement(t).is_some());
        let matches = !hidden
            && self.kind.is_none_or(|wanted| wanted == kind)
            && self.text.is_none_or(|part| text.as_deref().is_some_and(|t| t.contains(part)))
            && self.id.is_none_or(|wanted| id.as_deref() == Some(wanted));
        if matches {
            let mut entry = json!({"surface": surface, "path": path, "type": kind});
            if node.exiting {
                entry["exiting"] = json!(true);
            }
            if let Some(id) = &id {
                entry["id"] = json!(id);
            }
            if let Some(text) = &text {
                entry["text"] = json!(text);
            }
            found.push(entry);
        }
        for (i, child) in node.children.iter().enumerate() {
            self.search(child, facts, &format!("{path}/{i}"), surface, found);
        }
    }
}

/// The inspector socket of a shell (ADR 0031). It keeps the run alive while it is open. The socket file is removed when the
/// inspector is dropped, unless it was carried on to the next generation (#122).
pub struct Inspector {
    file: SocketFile,
    requests: Rc<RefCell<Vec<Request>>>,
    /// A clone of the listener, kept for the next generation (#122): the loop's source owns the other one.
    kept: UnixListener,
    hold_clock: bool,
}

/// The file of the inspector's socket, removed when it is dropped. It moves with the inspector from one generation to the
/// next (#122), so it is removed when the run ends, also when a carried inspector is never resumed.
struct SocketFile(PathBuf);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The inspector of a generation that a reload hands on (#122): its socket, its requests not yet answered, and its parked
/// waits. The socket stays open between two generations, so a connection made in between waits in its backlog.
pub struct CarriedInspector {
    file: SocketFile,
    listener: UnixListener,
    hold_clock: bool,
    requests: Vec<Request>,
    pub(crate) waits: Vec<CarriedWait>,
}

/// A `wait` parked on a real clock, carried to the next generation (#122): its connection, its request id, its timeout, and the
/// ms it has waited so far (the frame time starts anew with each runtime).
pub struct CarriedWait {
    stream: UnixStream,
    id: Json,
    waited: i64,
    timeout: i64,
}

impl Inspector {
    /// Binds the socket at `path` (a stale file there is replaced) and watches it on the loop of `runtime`. With `hold_clock`
    /// a fake clock moves only with `clock.advance` (ADR 0031).
    pub(crate) fn open(path: PathBuf, runtime: &mut Runtime<'_>, hold_clock: bool) -> Result<Inspector, String> {
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|e| format!("cannot open the inspector socket ({e})"))?;
        Self::watch_listener(SocketFile(path), listener, runtime, hold_clock, Rc::default())
    }

    /// Takes over the inspector of the previous generation (#122): its listener is watched by `runtime` at once, and its
    /// requests are queued as they were. The socket file is not touched.
    pub(crate) fn adopt(carried: CarriedInspector, runtime: &mut Runtime<'_>) -> Result<Inspector, String> {
        let requests = Rc::new(RefCell::new(carried.requests));
        Self::watch_listener(carried.file, carried.listener, runtime, carried.hold_clock, requests)
    }

    fn watch_listener(
        file: SocketFile,
        listener: UnixListener,
        runtime: &mut Runtime<'_>,
        hold_clock: bool,
        requests: Rc<RefCell<Vec<Request>>>,
    ) -> Result<Inspector, String> {
        let kept = listener.try_clone().map_err(|e| format!("cannot open the inspector socket ({e})"))?;
        let queue = Rc::clone(&requests);
        runtime
            .watch_listener(listener, hold_clock, move |listener: &UnixListener| {
                if let Ok((stream, _)) = listener.accept() {
                    match read_request(&stream) {
                        Some(Line::Text(line)) => queue.borrow_mut().push(Request { stream, line }),
                        Some(Line::TooLong) => {
                            let error = RpcError {
                                code: PARSE_ERROR,
                                message: format!("the request is longer than {MAX_REQUEST} bytes"),
                                data: None,
                            };
                            reply(stream, &response(Json::Null, Err(error)));
                        }
                        None => {}
                    }
                }
            })
            .map_err(|e| format!("cannot watch the inspector socket ({e})"))?;
        Ok(Inspector { file, requests, kept, hold_clock })
    }

    /// The requests that arrived since the last call, in order.
    pub(crate) fn take(&self) -> Vec<Request> {
        std::mem::take(&mut self.requests.borrow_mut())
    }

    /// Puts back requests that were taken but not answered: the next generation answers them (#122).
    fn put_back(&self, unanswered: impl Iterator<Item = Request>) {
        self.requests.borrow_mut().splice(0..0, unanswered);
    }

    /// Gives the inspector to the next generation (#122), with the parked waits of the shell.
    pub(crate) fn into_carry(self, waits: Vec<CarriedWait>) -> CarriedInspector {
        let requests = std::mem::take(&mut *self.requests.borrow_mut());
        CarriedInspector { file: self.file, listener: self.kept, hold_clock: self.hold_clock, requests, waits }
    }
}

impl Parked {
    /// The parked wait as the next generation takes it (#122): the ms it has waited at `now` (the frame time of this runtime).
    pub(crate) fn carry(self, now: i64) -> CarriedWait {
        CarriedWait { stream: self.stream, id: self.id, waited: now - self.started, timeout: self.timeout }
    }
}

impl CarriedWait {
    /// The parked wait in the next generation: it has waited `waited` ms already, at the frame time `now` of its runtime.
    pub(crate) fn adopt(self, now: i64) -> Parked {
        Parked { stream: self.stream, id: self.id, started: now - self.waited, timeout: self.timeout }
    }
}

/// The longest request line the inspector reads (U6): a longer one is refused with a parse error.
const MAX_REQUEST: u64 = 1 << 20;

/// The first line of a connection. A client writes its request at once, so the read gives up after five seconds.
fn read_request(stream: &UnixStream) -> Option<Line> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut line = String::new();
    BufReader::new(Read::take(stream, MAX_REQUEST)).read_line(&mut line).ok()?;
    if !line.ends_with('\n') && line.len() as u64 >= MAX_REQUEST {
        return Some(Line::TooLong);
    }
    Some(Line::Text(line))
}

/// What a connection sent first: its request line, or a line longer than `MAX_REQUEST`.
enum Line {
    Text(String),
    TooLong,
}

/// Writes the answer and drops the client. A client that does not read gives up after five seconds (U5), so that the loop
/// is not held for longer.
fn reply(mut stream: UnixStream, answer: &Json) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = writeln!(stream, "{answer}");
}

/// The directory of the inspector sockets (ADR 0031): `$XDG_RUNTIME_DIR/kachel`, or `/tmp/kachel-UID` without it.
pub fn socket_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir).join("kachel"),
        None => PathBuf::from(format!("/tmp/kachel-{}", user_id())),
    }
}

/// The user of this process: the owner of `/proc/self`, which is the effective user.
fn user_id() -> u32 {
    fs::metadata("/proc/self").map_or(0, |m| m.uid())
}

/// The socket of the process `pid` in `socket_dir`. The directory is created with mode 0700 if it is missing.
pub fn default_socket(pid: u32) -> io::Result<PathBuf> {
    let dir = socket_dir();
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir.join(format!("{pid}.sock")))
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The standard base64 text of `bytes`, with padding (the PNG of a `screenshot`).
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes of standard base64 `text` (the padding is optional). None if `text` is not base64.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits = 0;
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = ALPHABET.iter().position(|a| *a == c)? as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A failed request: its JSON-RPC code, a message, and the data (a diagnostic has `code` and `message` there).
pub(crate) struct RpcError {
    pub(crate) code: i64,
    pub(crate) message: String,
    pub(crate) data: Option<Json>,
}

/// The keys whose string values Kachel fills from fixed words (a node's kind, a layout name, a colour): they are not
/// compared (ADR 0115, point 8). A program's own names, under `state` and `derived`, are compared, at any depth.
const FIXED_KEYS: &[&str] = &[
    "code",
    "color",
    "bar_color",
    "cursor_color",
    "placeholder_color",
    "selection_color",
    "direction",
    "font",
    "font_fallback",
    "font_weight",
    "fit",
    "items",
    "justify",
    "keyboard",
    "kind",
    "layout",
    "mode",
    "method",
    "button",
    "place",
    "state",
    "translate",
    "type",
    "jsonrpc",
];

/// What a secret text is replaced by in an answer (ADR 0119).
pub(crate) const SECRET_CONCEALED: &str = "<secret text>";

/// What an answer hides (ADR 0115, point 8; ADR 0119): the texts of the real clipboard, replaced by `CONCEALED`, and the
/// secret texts of the shown trees, replaced by `SECRET_CONCEALED`. A text that both hide is written as a secret.
#[derive(Debug, Clone, Default)]
pub(crate) struct Hiding {
    clipboard: Hide,
    secret: Hide,
}

impl Hiding {
    pub(crate) fn new(clipboard: Hide, secret: Hide) -> Hiding {
        Hiding { clipboard, secret }
    }

    /// Whether nothing is hidden, so that no answer is changed.
    pub(crate) fn is_empty(&self) -> bool {
        self.clipboard.is_empty() && self.secret.is_empty()
    }

    /// What `text` is replaced by, if anything: the secret marker when a secret hides it, else the clipboard marker.
    fn replacement(&self, text: &str) -> Option<&'static str> {
        if self.secret.hides(text) {
            Some(SECRET_CONCEALED)
        } else {
            self.clipboard.hides(text).then_some(CONCEALED)
        }
    }
}

/// The secret texts of a tree, in the order of the nodes: the `text` prop of each `TextField` with `secret`, and the text its
/// render side holds, which an edit may have changed (ADR 0119, point 6). Exiting nodes are in the tree and count too.
pub(crate) fn secret_texts_of(node: &Node, out: &mut Vec<String>) {
    if let crate::Kind::TextField { text, secret: true, .. } = &node.data.kind {
        out.push(text.clone());
        if let Some(field) = &node.field {
            out.push(field.text.to_string());
        }
    }
    for child in &node.children {
        secret_texts_of(child, out);
    }
}

/// The scene with the secret texts of its tree replaced (ADR 0119, point 6): the scene of a tree, a headless render's
/// JSON, and the scene of a surface all go through this.
pub(crate) fn conceal_secrets(scene: Json, root: &Node) -> Json {
    let mut texts = Vec::new();
    secret_texts_of(root, &mut texts);
    conceal_texts(scene, &texts)
}

/// The scene with the given secret texts replaced. A snapshot of several surfaces passes the texts of all of them, so that
/// a scene of one surface hides what another surface shows of the same state (ADR 0119, point 6).
pub(crate) fn conceal_texts(scene: Json, texts: &[String]) -> Json {
    if texts.is_empty() {
        return scene;
    }
    conceal(&Hiding::new(Hide::default(), Hide::new(texts.iter().map(String::as_str))), scene, false)
}

/// Replaces, in an answer, each text that `hiding` hides by its marker. `named` is set below the program's own names
/// (its state and derived values): there no key is fixed, and the keys are compared too, as those of a map are the program's.
/// Elsewhere the keys are Kachel's own field names and stay: a copied text with the word `children` must not break the tree.
pub(crate) fn conceal(hiding: &Hiding, value: Json, named: bool) -> Json {
    match value {
        Json::String(text) => match hiding.replacement(&text) {
            Some(marker) => Json::String(marker.to_string()),
            None => Json::String(text),
        },
        Json::Array(items) => Json::Array(items.into_iter().map(|item| conceal(hiding, item, named)).collect()),
        Json::Object(map) => Json::Object(
            map.into_iter()
                .map(|(key, item)| {
                    // A picture is no text to search (ADR 0119, point 6): its base64 holds any four letters.
                    if key == "png" && item.is_string() {
                        return (key, item);
                    }
                    let fixed = !named && FIXED_KEYS.contains(&key.as_str());
                    if fixed && item.is_string() {
                        return (key, item);
                    }
                    let shown_key = match hiding.replacement(&key) {
                        Some(marker) if named => marker.to_string(),
                        _ => key.clone(),
                    };
                    let below = named || matches!(key.as_str(), "state" | "derived");
                    (shown_key, conceal(hiding, item, below))
                })
                .collect(),
        ),
        other => other,
    }
}

/// An error with its message and its data hidden the same way (ADR 0115, point 8).
fn conceal_error(hiding: &Hiding, error: RpcError) -> RpcError {
    let message = hiding.replacement(&error.message).map_or(error.message, str::to_string);
    RpcError { code: error.code, message, data: error.data.map(|data| conceal(hiding, data, false)) }
}

/// Whether the scene of a surface shows content of the real clipboard: a text that `hide` hides, or an image whose
/// `pixels` key is the key of a preview of an entry (ADR 0115, point 8).
fn shows_entry(hide: &Hide, keys: &[String], scene: &Json) -> bool {
    conceal(&Hiding::new(hide.clone(), Hide::default()), scene.clone(), false) != *scene || has_image_key(scene, keys)
}

fn has_image_key(value: &Json, keys: &[String]) -> bool {
    match value {
        Json::Object(map) => map.iter().any(|(key, item)| {
            (key == "pixels" && item.as_str().is_some_and(|wanted| keys.iter().any(|k| k == wanted)))
                || has_image_key(item, keys)
        }),
        Json::Array(items) => items.iter().any(|item| has_image_key(item, keys)),
        _ => false,
    }
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError { code: INVALID_PARAMS, message: message.into(), data: None }
}

/// An error that carries a diagnostic code (E0006, E0007, E0008, E0010, E0014).
fn diagnostic(code: &str, message: String) -> RpcError {
    RpcError { code: APP_ERROR, data: Some(json!({"code": code, "message": message})), message }
}

/// The text of a `call` argument as its parameter type `ty` takes it (ADR 0111): a string is typed text (`int` takes an
/// optional sign and digits, `float` a fraction and an exponent, `bool` `true` or `false`), or a JSON value of the type
/// itself. None when it does not fit the type, or the int is out of range.
fn argument(arg: &Json, ty: &str) -> Option<Json> {
    match (arg, ty) {
        (Json::String(text), "string") => Some(Json::String(text.clone())),
        (Json::String(text), "int") => text.parse::<i64>().ok().filter(|_| is_int_text(text)).map(|n| json!(n)),
        (Json::String(text), "float") => {
            if is_float_text(text) {
                // Only a finite float: a text out of range (`1e999`) parses to infinity, which JSON cannot carry (E0047).
                text.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| json!(f))
            } else {
                None
            }
        }
        (Json::String(text), "bool") => match text.as_str() {
            "true" => Some(json!(true)),
            "false" => Some(json!(false)),
            _ => None,
        },
        (Json::Number(n), "int") => n.as_i64().map(|n| json!(n)),
        (Json::Number(n), "float") => n.as_f64().map(|f| json!(f)),
        (Json::Bool(b), "bool") => Some(json!(b)),
        _ => None,
    }
}

/// An optional sign and one or more digits.
fn is_int_text(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// An optional sign, digits, an optional fraction and an optional exponent: no `inf` and no `nan`.
fn is_float_text(text: &str) -> bool {
    let rest = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && fraction.is_none_or(digits) && exponent.is_none_or(is_int_text)
}

/// The signature of a function of `call`, as the checker prints it: `fn(string, int) -> int`, `()` for no result.
fn signature_of(params: &[String], result: &str) -> String {
    format!("fn({}) -> {result}", params.join(", "))
}

/// The items of a list, separated by commas, or `none` for an empty one.
fn list(items: &[&str]) -> String {
    if items.is_empty() {
        return String::from("none");
    }
    items.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ")
}

/// The items of `items` without repeats, in their order.
fn dedup<'x>(items: &[&'x str]) -> Vec<&'x str> {
    let mut out: Vec<&str> = Vec::new();
    for &item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// Whether the caller of a `call` has closed its connection (ADR 0111): the request is not run then, as nobody reads its
/// answer. The check does not block: it looks at the stream once, and the data it might find stays in the stream.
fn caller_gone(stream: &UnixStream, line: &str) -> bool {
    let is_call = serde_json::from_str::<Json>(line).ok().and_then(|request| request.get("method").cloned());
    if is_call.as_ref().and_then(Json::as_str) != Some("call") {
        return false;
    }
    peer_closed(stream)
}

/// Whether the peer of `stream` has shut its end: an end of file is seen by a peek that does not block and takes no data.
fn peer_closed(stream: &UnixStream) -> bool {
    let mut byte = [0u8; 1];
    // SAFETY: the buffer holds one byte, and the descriptor is the stream's own, open while `stream` lives. MSG_PEEK leaves
    // the data in the socket and MSG_DONTWAIT does not block.
    let seen =
        unsafe { libc::recv(stream.as_raw_fd(), byte.as_mut_ptr().cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
    seen == 0
}

/// The `timeout` of a `wait` in ms: `WAIT_DEFAULT_MS` when it is absent, never negative (#122).
fn wait_timeout(params: &Json) -> Result<i64, RpcError> {
    if params.get("timeout").is_none() {
        return Ok(WAIT_DEFAULT_MS);
    }
    let timeout = int_param(params, "timeout")?;
    if timeout < 0 {
        return Err(invalid("`timeout` must not be negative"));
    }
    Ok(timeout)
}

/// The E0035 of a `wait` that did not see the shell idle within `timeout` ms (#122).
fn not_idle(timeout: i64) -> RpcError {
    diagnostic("E0035", format!("the shell did not become idle within {timeout} ms"))
}

fn state_error(error: StateError) -> RpcError {
    diagnostic(error.code, error.message)
}

/// A panic of a handler: its diagnostic is the data (the fields of a panic, with `code` and `message`).
fn panic_error(panic: &Panic) -> RpcError {
    RpcError {
        code: APP_ERROR,
        message: format!("panic[{}]: {}", panic.code, panic.message),
        data: Some(serde_json::to_value(panic).expect("a panic is JSON")),
    }
}

fn response(id: Json, outcome: Result<Json, RpcError>) -> Json {
    match outcome {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => {
            let mut object = json!({"code": error.code, "message": error.message});
            if let Some(data) = error.data {
                object["data"] = data;
            }
            json!({"jsonrpc": "2.0", "id": id, "error": object})
        }
    }
}

fn str_param<'j>(params: &'j Json, key: &str) -> Result<&'j str, RpcError> {
    params.get(key).and_then(Json::as_str).ok_or_else(|| invalid(format!("`{key}` must be a string")))
}

/// The `button` of a request (ADR 0109): `left` when it is left out, else `left`, `right` or `middle`.
fn button_param(params: &Json) -> Result<Button, RpcError> {
    if params.get("button").is_none() {
        return Ok(Button::Left);
    }
    match str_param(params, "button")? {
        "left" => Ok(Button::Left),
        "right" => Ok(Button::Right),
        "middle" => Ok(Button::Middle),
        other => Err(invalid(format!("unknown button `{other}`, want left, right or middle"))),
    }
}

fn int_param(params: &Json, key: &str) -> Result<i64, RpcError> {
    params.get(key).and_then(Json::as_i64).ok_or_else(|| invalid(format!("`{key}` must be an integer")))
}

fn num_param(params: &Json, key: &str) -> Result<f64, RpcError> {
    params.get(key).and_then(Json::as_f64).ok_or_else(|| invalid(format!("`{key}` must be a number")))
}

/// The name of a keyboard mode in the scene (#120): `never`, `on_demand` or `exclusive`.
fn keyboard_name(keyboard: Keyboard) -> &'static str {
    match keyboard {
        Keyboard::Never => "never",
        Keyboard::OnDemand => "on_demand",
        Keyboard::Exclusive => "exclusive",
    }
}

/// The `kind` of an open surface in `tree` (#118, #120, ADR 0099): `bar`, `background`, `host` (the element of
/// `shell.window`), or `popup`, `panel` or `window` with the name of its `parent`. A popup and a panel have their `position`, a panel also its `output`, `keyboard` and
/// `exclusive_zone`, and a window its `output`, `title`, `app_id` and `min_size`.
fn surface_kind(map: &mut Map<String, Json>, surface: &Shown, all: &[Shown]) {
    let name_of = |id: SurfaceId| all.iter().find(|other| other.id == id).map(|other| other.name.clone());
    match &surface.kind {
        SurfaceKind::Bar => {
            let kind = match surface.desc.anchor {
                kachel_ir::Anchor::All => "background",
                kachel_ir::Anchor::Lock => "lock",
                _ => "bar",
            };
            map.insert("kind".into(), json!(kind));
        }
        SurfaceKind::Host => {
            // It is not shown, so it has no size and no frames of its own.
            map.insert("kind".into(), json!("host"));
            for key in ["size", "scale", "frames"] {
                map.remove(key);
            }
        }
        SurfaceKind::Popup { parent, position, .. } => {
            map.insert("kind".into(), json!("popup"));
            map.insert("parent".into(), json!(name_of(*parent).unwrap_or_default()));
            map.insert("position".into(), json!({"x": position.0, "y": position.1}));
            map.insert("grab".into(), json!(surface.kind.grabs(&surface.desc)));
            // The surface is the content with the margin on each side (ADR 0083): only with an effect, so a popup
            // without one has the same scene as before.
            if let Some(margin) = surface.desc.popup.as_ref().map(|popup| popup.margin).filter(|margin| *margin > 0.0) {
                map.insert("margin".into(), json!(margin));
            }
        }
        SurfaceKind::Panel { parent, position, .. } => {
            map.insert("kind".into(), json!("panel"));
            map.insert("parent".into(), json!(name_of(*parent).unwrap_or_default()));
            map.insert("output".into(), json!(surface.desc.output));
            map.insert("position".into(), json!({"x": position.0, "y": position.1}));
            if let Some(panel) = &surface.desc.panel {
                map.insert("keyboard".into(), json!(keyboard_name(panel.keyboard)));
                map.insert("exclusive_zone".into(), json!(panel.exclusive_zone));
                map.insert("click_through".into(), json!(panel.click_through));
            }
        }
        SurfaceKind::Window { parent, .. } => {
            map.insert("kind".into(), json!("window"));
            map.insert("parent".into(), json!(name_of(*parent).unwrap_or_default()));
            // A window of `shell.window` belongs to no output.
            map.insert("output".into(), json!(Some(&surface.desc.output).filter(|output| !output.is_empty())));
            if let Some(window) = &surface.desc.window {
                map.insert("title".into(), json!(window.title));
                map.insert("app_id".into(), json!(window.app_id));
                map.insert("min_size".into(), json!({"w": window.min.0, "h": window.min.1}));
            }
        }
    }
}

/// The names of the dismissed surfaces in a reply (#118): nothing when there are none.
fn with_dismissed(mut reply: Json, dismissed: Vec<String>) -> Json {
    if !dismissed.is_empty() {
        reply["dismissed"] = json!(dismissed);
    }
    reply
}

/// The point of a `pointer` request: the centre of the `node` named, or the `x` and `y` given. The last position when neither
/// is given, which is an error for `move` only.
fn pointer_position(params: &Json, action: PointerAction) -> Result<Point, RpcError> {
    if let Some(path) = params.get("node") {
        return Ok(Point::Node(path.as_str().ok_or_else(|| invalid("`node` must be a string"))?.to_string()));
    }
    if params.get("x").is_some() || params.get("y").is_some() || action == PointerAction::Move {
        return Ok(Point::At(num_param(params, "x")? as f32, num_param(params, "y")? as f32));
    }
    Ok(Point::Last)
}

/// The surfaces shown at one fake time of a `record` (ADR 0085).
struct Sample {
    time: i64,
    surfaces: Vec<Listed>,
    /// The popups with a margin (ADR 0083), by name: their lists are larger than their content by it on each side.
    margins: Vec<(String, f32)>,
    nodes: Vec<Placed>,
}

/// A node of a surface as a `record` samples it (ADR 0085, #187): its identity over time (`ident` with its surface),
/// its path in this frame, its painted box in logical px and the box relative to its parent, its opacity, and the
/// shader and effect arguments it shows under the names `animations` gives them.
#[derive(Clone)]
struct Placed {
    surface: String,
    ident: String,
    /// The `ident` of its parent, none for the root of a surface.
    parent: Option<String>,
    path: String,
    id: Option<String>,
    kind: String,
    component: bool,
    abs: [f64; 4],
    rel: [f64; 4],
    opacity: f64,
    args: Vec<(String, Json)>,
}

/// The samples of a `record`: the ones kept, the step between the kept ones (in steps of the motion) and the steps run. Past
/// `RECORD_SAMPLES_MAX` every second sample is dropped and the step doubles, so a long motion keeps its end.
struct Samples {
    kept: Vec<Sample>,
    every: usize,
    steps: usize,
}

impl Samples {
    fn push(&mut self, sample: Sample) {
        self.kept.push(sample);
        if self.kept.len() > RECORD_SAMPLES_MAX {
            let mut index = 0;
            self.kept.retain(|_| {
                index += 1;
                (index - 1) % 2 == 0
            });
            self.every *= 2;
        }
    }
}

/// A surface drawn for one frame of a `record`.
struct Drawn {
    name: String,
    scale: f32,
    frame: Frame,
}

/// A surface that changes in a `record`: its box in device pixels, and its scale.
struct ChangedSurface {
    name: String,
    scale: f32,
    rect: Rect,
}

/// The film strip of a `record`: the picture, and the surfaces it shows.
struct Film {
    picture: Frame,
    surfaces: Vec<ChangedSurface>,
}

/// The `frames` of a `record`: 2 to 48, 12 when there is none (ADR 0085).
fn record_frames(params: &Json) -> Result<usize, RpcError> {
    let Some(value) = params.get("frames") else {
        return Ok(RECORD_FRAMES);
    };
    match value.as_i64() {
        Some(frames) if RECORD_FRAMES_RANGE.contains(&frames) => Ok(frames as usize),
        _ => Err(invalid(format!("`frames` must be a whole number from 2 to 48, not {value}"))),
    }
}

/// The grapheme clusters of `text`: `type` sends one key press for each (ADR 0101, point 10), as `field.rs` counts them.
pub(crate) fn clusters(text: &str) -> Vec<&str> {
    text.graphemes(true).collect()
}

/// The `text` of a `type`: a text with at least one character and no control character (`char::is_control`), since
/// Return and Tab are sent with `key` (ADR 0101, point 10).
pub(crate) fn type_text_param(params: &Json) -> Result<&str, RpcError> {
    let text = match params.get("text") {
        Some(text) => text.as_str().ok_or_else(|| invalid("`text` must be a string"))?,
        None => return Err(invalid("`type` needs `text`")),
    };
    if text.is_empty() {
        return Err(invalid("`text` must not be empty"));
    }
    if text.chars().any(char::is_control) {
        return Err(invalid("`text` holds a control character; send Return or Tab with `key`"));
    }
    Ok(text)
}

/// The action of a `record`: its `do` and the parameters that stay with it, or None without a `do` (ADR 0085).
fn record_action(params: &Json) -> Result<Option<(String, Json)>, RpcError> {
    let Json::Object(map) = params else {
        return Err(invalid("the parameters of `record` are an object"));
    };
    let mut action = map.clone();
    action.remove("frames");
    action.remove("for");
    action.remove("png");
    let Some(given) = action.remove("do") else {
        return Ok(None);
    };
    match given.as_str() {
        Some(method) if RECORD_ACTIONS.contains(&method) => Ok(Some((method.to_string(), Json::Object(action)))),
        _ => Err(invalid(format!("`do` must be click, key, pointer, scroll, state.set, type or window, not {given}"))),
    }
}

/// The `for` of a `record`: a whole number of ms, or a text `150ms` or `2s`, more than 0 and at most 60 s (ADR 0085,
/// #187). None without `for`.
fn record_for(params: &Json) -> Result<Option<i64>, RpcError> {
    let Some(value) = params.get("for") else {
        return Ok(None);
    };
    let ms = match value {
        Json::Number(_) => value.as_i64(),
        Json::String(text) => parse_record_duration(text),
        _ => None,
    };
    match ms {
        Some(ms) if (1..=RECORD_FOR_MAX).contains(&ms) => Ok(Some(ms)),
        _ => Err(invalid(format!("`for` must be a time from 1 ms to 60 s, like 150ms or 2s, not {value}"))),
    }
}

/// A duration of a `record` text: `150ms` or `2s`.
fn parse_record_duration(text: &str) -> Option<i64> {
    match text.strip_suffix("ms") {
        Some(number) => number.parse::<i64>().ok(),
        None => text.strip_suffix('s')?.parse::<i64>().ok()?.checked_mul(1000),
    }
}

/// The `png` of a `record`: true (the default) draws the film strip, false leaves out the picture (ADR 0085, #187).
fn record_png(params: &Json) -> Result<bool, RpcError> {
    match params.get("png") {
        None => Ok(true),
        Some(Json::Bool(png)) => Ok(*png),
        Some(value) => Err(invalid(format!("`png` must be true or false, not {value}"))),
    }
}

/// The nodes of a surface, in tree order, with their paths from `path` (ADR 0085, #187). The painted box is the box a
/// node is drawn in; its relative box is taken from the painted box of its parent.
fn place(node: &Node, facts: &Facts, surface: &str, path: &str, parent: Option<&Node>, out: &mut Vec<Placed>) {
    let painted = node.painted;
    let (kind, component) = kind_of(node);
    let abs = [painted.x, painted.y, painted.w, painted.h].map(|v| round3(f64::from(v)));
    let origin = parent.map_or((0.0, 0.0), |parent| (parent.painted.x, parent.painted.y));
    let rel = [painted.x - origin.0, painted.y - origin.1, painted.w, painted.h].map(|v| round3(f64::from(v)));
    let mut args = Vec::new();
    // The arguments the motion shows while it runs, else the ones the props hold (as the scene shows them).
    let layers: Vec<Json> = match &node.paint_shown {
        Some(shown) => shown.iter().map(|(item, _)| paint::layer_json(item)).collect(),
        None => crate::paint_prop(node, facts).as_array().cloned().unwrap_or_default(),
    };
    for (index, layer) in layers.iter().enumerate() {
        if let Some(params) = layer.get("Shader").and_then(|shader| shader.get("params")).and_then(Json::as_object) {
            args.extend(params.iter().map(|(name, value)| (format!("paint[{index}].{name}"), rounded(value))));
        }
    }
    let effect = match &node.effect_shown {
        Some(shown) => Some(paint::effect_json(&shown.file, &shown.args, shown.margin)),
        None => {
            let state = crate::style::State::of(node);
            crate::paint::effect_item(&crate::style::effective_props(&node.data.look, state))
                .map(|item| paint::effect_json(&item.file, &item.args, item.margin))
        }
    };
    if let Some(params) = effect.as_ref().and_then(|effect| effect.get("params")).and_then(Json::as_object) {
        args.extend(params.iter().map(|(name, value)| (format!("effect.{name}"), rounded(value))));
    }
    let opacity = node.folded.as_ref().map_or(1.0, |folded| f64::from(folded.computed.opacity));
    out.push(Placed {
        surface: surface.to_string(),
        ident: node.ident.to_string(),
        parent: parent.map(|parent| parent.ident.to_string()),
        path: path.to_string(),
        id: node_id(node),
        kind,
        component,
        abs,
        rel,
        opacity: round3(opacity),
        args,
    });
    for (index, child) in node.children.iter().enumerate() {
        // A popup, a panel or a window is a surface of its own; its node here only holds its place.
        if child.data.kind.is_own_surface() {
            continue;
        }
        place(child, facts, surface, &format!("{path}/{index}"), Some(node), out);
    }
}

/// A number as `record` answers it: rounded to 3 decimals.
fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// A value of the course: a number rounded to 3 decimals, anything else as it is.
fn rounded(value: &Json) -> Json {
    match value.as_f64() {
        Some(number) => json!(round3(number)),
        None => value.clone(),
    }
}

/// Whether a column of values over the frames changes: some value differs from the one before it. With `shown_only` the
/// frames without a value do not count.
fn varies<T: PartialEq>(column: &[Option<T>], shown_only: bool) -> bool {
    let kept: Vec<&Option<T>> = column.iter().filter(|value| !shown_only || value.is_some()).collect();
    kept.windows(2).any(|pair| pair[0] != pair[1])
}

/// The course of a `record` (ADR 0085, #187): the elements that change over the chosen samples, in tree order per
/// surface. Each has its `node` (its path in the last sample that shows it), `from` and `to` (the first and last time
/// it is shown), and `values` with only what changes, one entry per chosen frame, null where it is not shown. An
/// element whose box changes only with its parent is left out, and so is one that only appears or leaves with its parent:
/// a popup that closes is one entry, not one for everything in it.
fn course(samples: &[Sample], chosen: &[usize]) -> Vec<Json> {
    let frames = chosen.len();
    let times: Vec<i64> = chosen.iter().map(|&k| samples[k].time).collect();
    let mut order: Vec<(String, String)> = Vec::new();
    let mut surfaces: Vec<String> = Vec::new();
    let mut seen: std::collections::HashMap<(String, String), Vec<Option<Placed>>> = std::collections::HashMap::new();
    for (frame, &k) in chosen.iter().enumerate() {
        for placed in &samples[k].nodes {
            if !surfaces.contains(&placed.surface) {
                surfaces.push(placed.surface.clone());
            }
            let key = (placed.surface.clone(), placed.ident.clone());
            let column = seen.entry(key.clone()).or_insert_with(|| {
                order.push(key.clone());
                vec![None; frames]
            });
            column[frame] = Some(placed.clone());
        }
    }
    let rank = |surface: &str| surfaces.iter().position(|name| name == surface).unwrap_or(0);
    order.sort_by_key(|(surface, _)| rank(surface));
    let mut entries = Vec::new();
    for key in &order {
        let column = &seen[key];
        let shown: Vec<usize> = (0..frames).filter(|&frame| column[frame].is_some()).collect();
        let Some(&last) = shown.last() else {
            continue;
        };
        let last = column[last].as_ref().expect("a shown frame has a node");
        // Shown in the same frames as its parent: it appears and leaves with it, which is no change of its own.
        let parent = last.parent.as_ref().and_then(|parent| seen.get(&(key.0.clone(), parent.clone())));
        let with_parent =
            parent.is_some_and(|parent| parent.iter().zip(column).all(|(p, c)| p.is_some() == c.is_some()));
        let rel: Vec<Option<[f64; 4]>> = column.iter().map(|placed| placed.as_ref().map(|p| p.rel)).collect();
        let box_changes = varies(&rel, with_parent);
        let mut values = Map::new();
        if box_changes {
            for (index, name) in ["x", "y", "w", "h"].into_iter().enumerate() {
                let values_of: Vec<Option<f64>> = column.iter().map(|p| p.as_ref().map(|p| p.abs[index])).collect();
                if varies(&values_of, with_parent) {
                    values.insert(name.into(), json!(values_of));
                }
            }
        }
        let opacity: Vec<Option<f64>> = column.iter().map(|p| p.as_ref().map(|p| p.opacity)).collect();
        if varies(&opacity, with_parent) {
            values.insert("opacity".into(), json!(opacity));
        }
        let mut names: Vec<String> = Vec::new();
        for placed in column.iter().flatten() {
            for (name, _) in &placed.args {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        for name in names {
            let arg_of: Vec<Option<Json>> = column
                .iter()
                .map(|p| p.as_ref().and_then(|p| p.args.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone())))
                .collect();
            if varies(&arg_of, with_parent) {
                values.insert(name, json!(arg_of));
            }
        }
        // One without a size shows nothing (a component that only holds a popup). One without values that is always shown
        // stays where it is while its parent's box changes around it.
        let sized = column.iter().flatten().any(|placed| placed.abs[2] > 0.0 && placed.abs[3] > 0.0);
        let comes_or_goes = !with_parent && shown.len() < frames;
        if !sized || (values.is_empty() && !comes_or_goes) {
            continue;
        }
        let mut entry = Map::new();
        entry.insert("surface".into(), json!(key.0));
        entry.insert("node".into(), json!(last.path));
        if let Some(id) = &last.id {
            entry.insert("id".into(), json!(id));
        }
        entry.insert("type".into(), json!(if last.component { "Component" } else { last.kind.as_str() }));
        if last.component {
            entry.insert("component".into(), json!(last.kind));
        }
        entry.insert("from".into(), json!(times[shown[0]]));
        entry.insert("to".into(), json!(times[shown[shown.len() - 1]]));
        entry.insert("values".into(), Json::Object(values));
        entries.push(Json::Object(entry));
    }
    entries
}

/// The error of a question that the render side could not answer.
fn ask_error(error: AskError) -> RpcError {
    match error {
        AskError::Invalid(message) => invalid(message),
        AskError::Render(error) => render_error(&error),
    }
}

fn render_error(error: &RenderError) -> RpcError {
    diagnostic(error.code(), error.message())
}

impl<'s, 'a, B: SurfaceBackend> Shell<'s, 'a, B> {
    /// Answers the requests that arrived since the last iteration (ADR 0031). Each request runs; then the shell settles and
    /// renders, as after an event, and only then the answer is sent. A `wait` on a real clock that is not idle is parked, and
    /// answered by `serve_parked` (#122). After a reload, nothing is answered until the new generation has drawn its surfaces,
    /// and what follows a `reload` is left for the next generation.
    pub(crate) fn serve_inspector(&mut self) {
        if self.awaits_first_frame {
            return;
        }
        let requests = match &self.inspector {
            Some(inspector) => inspector.take(),
            None => return,
        };
        let mut requests = requests.into_iter();
        for Request { stream, line } in requests.by_ref() {
            if caller_gone(&stream, &line) {
                continue;
            }
            match self.begin(&line) {
                Begun::Answer(answer) => self.answer_on(stream, &answer),
                Begun::Park { id, timeout } => {
                    let started = self.tree.runtime().frame_time_ms();
                    self.parked.push(Parked { stream, id, started, timeout });
                }
            }
            if self.reload.reloaded.is_some() {
                break;
            }
        }
        if self.reload.reloaded.is_some() {
            if let Some(inspector) = &self.inspector {
                inspector.put_back(requests);
            }
            return;
        }
        self.serve_parked();
    }

    /// Settles and renders the tree as after an event, then sends `answer` on `stream`.
    fn answer_on(&mut self, stream: UnixStream, answer: &Json) {
        self.tree.settle();
        self.frame();
        reply(stream, answer);
    }

    /// Answers the parked `wait`s (#122): one whose shell is idle gets `waited` (the real time it took), one whose timeout has
    /// passed gets E0035. The others stay parked, and the loop is woken to check them again within a frame: nothing is parked
    /// while no `wait` is waiting, so the loop is not woken then.
    fn serve_parked(&mut self) {
        if self.parked.is_empty() {
            return;
        }
        let now = self.tree.runtime().frame_time_ms();
        for parked in std::mem::take(&mut self.parked) {
            let waited = now - parked.started;
            if self.is_idle() {
                self.answer_on(parked.stream, &response(parked.id, Ok(json!({"waited": waited}))));
            } else if waited >= parked.timeout {
                self.answer_on(parked.stream, &response(parked.id, Err(not_idle(parked.timeout))));
            } else {
                self.parked.push(parked);
            }
        }
        if !self.parked.is_empty() {
            self.tree.runtime().wake_for_wait(FRAME_MS);
        }
    }

    /// Reads a request and runs it, unless it is a `wait` on a real clock that is not idle: that one is parked (#122).
    fn begin(&mut self, line: &str) -> Begun {
        self.sync_revision();
        let request: Json = match serde_json::from_str(line) {
            Ok(request) => request,
            Err(e) => {
                let error = RpcError { code: PARSE_ERROR, message: format!("parse error: {e}"), data: None };
                return Begun::Answer(response(Json::Null, Err(error)));
            }
        };
        let id = request.get("id").cloned().unwrap_or(Json::Null);
        let Some(method) = request.get("method").and_then(Json::as_str) else {
            let error = RpcError { code: INVALID_REQUEST, message: "a request needs a `method`".into(), data: None };
            return Begun::Answer(response(id, Err(error)));
        };
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        if method == "wait" && !self.tree.runtime().is_fake() {
            return match wait_timeout(&params) {
                Err(error) => Begun::Answer(response(id, Err(error))),
                Ok(_) if self.is_idle() => Begun::Answer(response(id, Ok(json!({"waited": 0})))),
                Ok(timeout) => Begun::Park { id, timeout },
            };
        }
        let outcome = self.call(method, &params);
        Begun::Answer(response(id, outcome))
    }

    /// Whether the shell is idle (#122): no surface's motion runs, no picture is read, and no timer of the program is
    /// due within `FRAME_MS`.
    fn is_idle(&mut self) -> bool {
        if self.is(Question::Moving) || self.tree.images_loading() || self.tree.runtime().colors_loading() {
            return false;
        }
        // A shader that reads the time keeps a frame timer, which is no motion: it does not keep the shell busy
        // (ADR 0079).
        let ticking = self.render.ticking();
        let runtime = self.tree.runtime();
        let now = runtime.clock_ms();
        let due = if ticking { runtime.next_timer_due_but_frames() } else { runtime.next_timer_due() };
        due.is_none_or(|due| due > now + FRAME_MS)
    }

    /// Brings the revision up to date (#121). It changes when the structure of the tree changes: an element appears or
    /// leaves, a `for` is reordered, a surface opens or closes, a reload installs new code. A text, a style, a prop value
    /// or a size does not change it. Synced before each request, so a request and its answer see the same revision.
    fn sync_revision(&mut self) {
        let Answer::Structure(structure) = self.ask(Question::Structure) else {
            unreachable!("the question asks for the structure");
        };
        let mut hasher = DefaultHasher::new();
        (self.reload.generation, structure).hash(&mut hasher);
        let shape = hasher.finish();
        if matches!(self.revision_seen, Some(seen) if seen != shape) {
            self.revision += 1;
        }
        self.revision_seen = Some(shape);
    }

    /// The `revision` an action names (#121): when it is not the current one, the action is not performed and the error
    /// carries the current revision (E0034). Without `revision` nothing is checked.
    fn check_revision(&self, params: &Json) -> Result<(), RpcError> {
        let Some(given) = params.get("revision") else {
            return Ok(());
        };
        let given = given.as_u64().ok_or_else(|| invalid("`revision` must be a whole number"))?;
        if given == self.revision {
            return Ok(());
        }
        let message = format!("the tree changed since revision {given}");
        let data = json!({"code": "E0034", "message": message, "revision": self.revision});
        Err(RpcError { code: APP_ERROR, message, data: Some(data) })
    }

    /// Every method's answer and error go through the hiding of the real clipboard (ADR 0115, point 8). The answer of `call`
    /// is not changed: the program gave it out itself. Its errors are hidden.
    pub(crate) fn call(&mut self, method: &str, params: &Json) -> Result<Json, RpcError> {
        // The secret texts before and after the call count: an edit may empty the field the call found (ADR 0119). The
        // samples of a `record` are added while it runs.
        let mark = self.secret_seen.len();
        let before = self.secret_texts();
        self.secret_seen.extend(before);
        let answer = self.answer(method, params);
        let after = self.secret_texts();
        self.secret_seen.extend(after);
        let hiding = self.hiding(mark);
        self.secret_seen.truncate(mark);
        if hiding.is_empty() {
            return answer;
        }
        match answer {
            Ok(json) if method == "call" => Ok(json),
            Ok(json) => Ok(conceal(&hiding, json, false)),
            Err(error) => Err(conceal_error(&hiding, error)),
        }
    }

    /// What is hidden in the trees as they are now: the clipboard guard's texts and the secret texts of the shown trees.
    fn current_hiding(&mut self) -> Hiding {
        let clipboard = self.tree.runtime().clipboard_guard().map(|(hide, _)| hide).unwrap_or_default();
        let secret = self.secret_texts();
        Hiding::new(clipboard, Hide::new(secret.iter().map(String::as_str)))
    }

    /// What the answers hide now: the clipboard guard's texts, and the secret texts seen since `mark` (ADR 0119).
    fn hiding(&mut self, mark: usize) -> Hiding {
        let clipboard = self.tree.runtime().clipboard_guard().map(|(hide, _)| hide).unwrap_or_default();
        Hiding::new(clipboard, Hide::new(self.secret_seen[mark..].iter().map(String::as_str)))
    }

    /// The secret texts of the shown trees (ADR 0119, point 6). It reads the trees only: nothing is settled or advanced.
    fn secret_texts(&mut self) -> Vec<String> {
        // While the trees cannot be read, the texts of the last collection that worked stay hidden: a render error must not
        // give a secret away (ADR 0119, point 6).
        let Ok(shown) = self.shown(false) else {
            return self.secret_last.clone();
        };
        let mut texts = Vec::new();
        for surface in &shown {
            secret_texts_of(&surface.root, &mut texts);
        }
        self.secret_last = texts.clone();
        texts
    }

    fn answer(&mut self, method: &str, params: &Json) -> Result<Json, RpcError> {
        match method {
            "tree" => self.tree_of(params),
            "state.get" => self.state_get(params),
            "state.set" => self.state_set(params),
            "screenshot" => self.screenshot(params),
            "click" => self.click(params),
            "find" => self.find(params),
            "key" => self.key(params),
            "type" => self.type_text(params),
            "clipboard.get" => self.clipboard_get(),
            "clipboard.set" => self.clipboard_set(params),
            "clipboard.history" => Ok(self.tree.runtime().clipboard_history()),
            "lock.status" => self.lock_status(),
            "http.requests" => Ok(self.tree.runtime().http_requests()),
            "pointer" => self.pointer(params),
            "scroll" => self.scroll(params),
            "window" => self.window(params),
            "clock.advance" => self.clock_advance(params),
            "wait" => self.wait_fake(params),
            "fake.log" => self.fake_log(params),
            "record" => self.record(params),
            "logs" => self.logs(params),
            "reload" => self.reload_now(),
            "reload.status" => Ok(self.reload_status()),
            "backend" => Ok(self.engine.backend_json()),
            "backend.change" => Ok(self.engine.request_change()),
            "call.list" => Ok(self.call_list()),
            "call" => self.call_offer(params),
            _ => Err(RpcError { code: METHOD_NOT_FOUND, message: format!("no method `{method}`"), data: None }),
        }
    }

    /// `call.list`: the functions the run offers with `calls.offer` (ADR 0111), in the order of the offers: each with its
    /// target, name, parameters (name and type; the name is null when the function has none) and result type. `shell` is the
    /// absolute path of the program given to `kachel run`.
    fn call_list(&mut self) -> Json {
        let offers = self.tree.runtime().offers();
        let functions: Vec<Json> = offers
            .iter()
            .map(|offer| {
                let params: Vec<Json> = offer
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, ty)| json!({"name": offer.names.get(i), "type": ty}))
                    .collect();
                json!({"target": offer.target, "name": offer.name, "params": params, "result": offer.result})
            })
            .collect();
        json!({"pid": std::process::id(), "shell": self.program, "functions": functions})
    }

    /// `call {target, name, args}` (ADR 0111): runs the function that `calls.offer` offered under `name` at `target`, as a
    /// handler: its state writes are applied and its events processed when the answer is sent, as after a click. Each of
    /// `args` is a string as typed in a shell (parsed as the parameter's type) or a JSON value of that type. The answer is
    /// `{"result": VALUE}`, null for `()`; `Ok(v)` answers v and `Err(text)` is an error with E0048.
    fn call_offer(&mut self, params: &Json) -> Result<Json, RpcError> {
        let target = str_param(params, "target")?;
        let name = str_param(params, "name")?;
        let offers = self.tree.runtime().offers();
        let Some(index) = offers.iter().position(|offer| offer.target == target && offer.name == name) else {
            let targets: Vec<&str> = offers.iter().map(|offer| offer.target.as_str()).collect();
            let message = if targets.contains(&target) {
                let names: Vec<&str> =
                    offers.iter().filter(|offer| offer.target == target).map(|offer| offer.name.as_str()).collect();
                format!("no function `{name}` at target `{target}`; its functions are {}", list(&names))
            } else {
                format!("no target `{target}`; the targets are {}", list(&dedup(&targets)))
            };
            return Err(diagnostic("E0046", message));
        };
        let offer = &offers[index];
        let signature = signature_of(&offer.params, &offer.result);
        let given: Vec<Json> = match params.get("args") {
            None => Vec::new(),
            Some(args) => args.as_array().cloned().ok_or_else(|| invalid("`args` must be an array"))?,
        };
        if given.len() != offer.params.len() {
            let message = format!(
                "`{target}.{name}` takes {} argument{}, {} given; its signature is {signature}",
                offer.params.len(),
                if offer.params.len() == 1 { "" } else { "s" },
                given.len()
            );
            return Err(diagnostic("E0047", message));
        }
        let mut values = Vec::with_capacity(given.len());
        for (i, (arg, ty)) in given.iter().zip(&offer.params).enumerate() {
            match argument(arg, ty) {
                Some(value) => values.push(value),
                None => {
                    let message = format!(
                        "argument {} of `{target}.{name}` is {ty}, but {arg} was given; its signature is {signature}",
                        i + 1
                    );
                    return Err(diagnostic("E0047", message));
                }
            }
        }
        // One parameter is its value alone, more are the array of them, none is not decoded (the adapter takes no text).
        let text = match values.len() {
            0 => String::from("null"),
            1 => values[0].to_string(),
            _ => Json::Array(values).to_string(),
        };
        let answer = match self.tree.runtime().run_offer(index, &text) {
            Some(Ok(answer)) => answer,
            Some(Err(panic)) => return Err(panic_error(&panic)),
            None => unreachable!("the offer was found above"),
        };
        // The adapter answers JSON; a text that is not JSON is a fault of the program, not a reason to end the shell.
        let value: Json = serde_json::from_str(&answer).map_err(|_| RpcError {
            code: INTERNAL_ERROR,
            message: format!("the adapter of `{target}.{name}` answered no JSON"),
            data: None,
        })?;
        if offer.result.starts_with("Result[") {
            if let Some(ok) = value.get("Ok") {
                return Ok(json!({"result": ok}));
            }
            let text = value.get("Err").and_then(Json::as_str).unwrap_or_default();
            return Err(diagnostic("E0048", text.to_string()));
        }
        Ok(json!({"result": value}))
    }

    /// `tree {surface?}`: the scene of each open surface, or of the one named (ADR 0031).
    fn tree_of(&mut self, params: &Json) -> Result<Json, RpcError> {
        let only = params.get("surface").and_then(Json::as_str);
        let shown = self.shown(false).map_err(|error| render_error(&error))?;
        let mut surfaces = Map::new();
        for surface in shown.iter().filter(|surface| only.is_none_or(|only| only == surface.name)) {
            let mut scene = self.scene_of(surface);
            if let Json::Object(map) = &mut scene {
                surface_kind(map, surface, &shown);
                let warnings: Vec<Json> = crate::duplicate_ids(&surface.root)
                    .into_iter()
                    .map(|(id, paths)| json!({"code": "W0015", "id": id, "paths": paths}))
                    .collect();
                if !warnings.is_empty() {
                    map.insert("warnings".into(), json!(warnings));
                }
            }
            surfaces.insert(surface.name.clone(), scene);
        }
        if let Some(only) = only {
            if !surfaces.contains_key(only) {
                return Err(invalid(format!("no open surface `{only}`")));
            }
        }
        Ok(json!({"generation": self.reload.generation, "revision": self.revision, "surfaces": surfaces}))
    }

    /// `find {surface?, type?, text?, id?}` (#121): the nodes of the open surfaces, or of `surface`, that match every
    /// criterion given. `type` is the node type as the scene writes it, `text` is a part of the node's `text` prop (case
    /// sensitive), `id` is the node's id. The matches are in the order of the surfaces, then in tree order. At least one
    /// criterion is needed.
    fn find(&mut self, params: &Json) -> Result<Json, RpcError> {
        let optional = |key: &str| -> Result<Option<&str>, RpcError> {
            match params.get(key) {
                Some(value) => value.as_str().map(Some).ok_or_else(|| invalid(format!("`{key}` must be a string"))),
                None => Ok(None),
            }
        };
        let (kind, text, id) = (optional("type")?, optional("text")?, optional("id")?);
        if kind.is_none() && text.is_none() && id.is_none() {
            return Err(invalid("`find` needs `type`, `text` or `id`"));
        }
        let only = optional("surface")?;
        let shown = self.shown(false).map_err(|error| render_error(&error))?;
        if let Some(only) = only {
            if !shown.iter().any(|surface| surface.name == only) {
                return Err(invalid(format!("no open surface `{only}`")));
            }
        }
        let hiding = self.current_hiding();
        let criteria = Criteria { kind, text, id, hiding: &hiding };
        let mut matches = Vec::new();
        for surface in shown.iter().filter(|surface| only.is_none_or(|only| only == surface.name)) {
            criteria.search(&surface.root, self.facts_of(surface.bar), "0", &surface.name, &mut matches);
        }
        Ok(json!({"matches": matches, "revision": self.revision}))
    }

    /// `reload.status`: the generation, whether changes wait for the reload, whether the last reload had no errors, the
    /// diagnostics of the last reload if it failed (ADR 0034), and the wall time of the last successful reload in ms (`ms`,
    /// null before the first one; ADR 0053).
    fn reload_status(&self) -> Json {
        let diagnostics = self.reload.failed.as_ref().map_or_else(
            || json!([]),
            |report| {
                serde_json::from_str::<Json>(&report_to_json(report))
                    .ok()
                    .and_then(|report| report.get("diagnostics").cloned())
                    .unwrap_or_else(|| json!([]))
            },
        );
        // The change and the instances of the engine, as `backend` answers them (#282, point 4): after a reload, `compiled` is the
        // number of the compile that is done, null while a compile runs. The first generation is no reload: its compile is not
        // counted here.
        let engine = self.engine.backend_json();
        let compiled = if self.reload.generation > 1 && engine["change"] == "done" {
            engine["instances"].clone()
        } else {
            json!(self.reload.compiled)
        };
        json!({
            "generation": self.reload.generation,
            "pending": self.reload.pending.get(),
            "ok": self.reload.failed.is_none(),
            "diagnostics": diagnostics,
            "ms": self.reload.ms,
            "compiled": compiled,
            "change": engine["change"],
        })
    }

    /// `state.get {path}`: the `state` and `derived` values of the component at `path`.
    fn state_get(&self, params: &Json) -> Result<Json, RpcError> {
        let path = str_param(params, "path")?;
        let (state, derived) = self.tree.state_of(path).map_err(state_error)?;
        Ok(json!({
            "state": named_values(&state),
            "derived": named_values(&derived),
        }))
    }

    /// `state.set {path, name, value}`: writes the state like `--state` does, and settles the tree.
    fn state_set(&mut self, params: &Json) -> Result<Json, RpcError> {
        let path = str_param(params, "path")?;
        let name = str_param(params, "name")?;
        let value = params.get("value").ok_or_else(|| invalid("`value` is missing"))?;
        self.tree.set_state(path, name, &value.to_string()).map_err(state_error)?;
        Ok(json!({}))
    }

    /// E0050 (ADR 0115, point 8): a picture of a surface that shows content of the real clipboard is not made.
    fn refuse_shown(&mut self, surface: &str) -> Result<(), RpcError> {
        let Some((hide, keys)) = self.tree.runtime().clipboard_guard() else {
            return Ok(());
        };
        let scene = self.tree_of(&json!({"surface": surface}))?;
        if shows_entry(&hide, &keys, &scene) {
            return Err(diagnostic("E0050", format!("`{surface}` shows content of the clipboard")));
        }
        Ok(())
    }

    /// E0050 for any surface that is shown, as a film strip has them all.
    fn refuse_any_shown(&mut self) -> Result<(), RpcError> {
        if self.tree.runtime().clipboard_guard().is_none() {
            return Ok(());
        }
        for surface in self.shown(false).map_err(|error| render_error(&error))? {
            self.refuse_shown(&surface.name)?;
        }
        Ok(())
    }

    /// `screenshot {surface, node?}`: the frame of the surface, or the part of it that the node covers (ADR 0031).
    fn screenshot(&mut self, params: &Json) -> Result<Json, RpcError> {
        if let Some(error) = self.render_error() {
            return Err(render_error(error));
        }
        let surface = str_param(params, "surface")?.to_string();
        self.refuse_shown(&surface)?;
        let node = match params.get("node") {
            Some(path) => Some(path.as_str().ok_or_else(|| invalid("`node` must be a string"))?.to_string()),
            None => None,
        };
        let Answer::Picture(picture) = self.ask(Question::Picture { surface, node }) else {
            unreachable!("the question asks for a picture");
        };
        let picture = picture.map_err(ask_error)?;
        let png = picture.encode_png().map_err(|e| invalid(format!("cannot encode the screenshot: {e}")))?;
        Ok(json!({"png": base64(&png), "w": picture.width, "h": picture.height}))
    }

    /// Gives `input` to the surface `surface` as a pointer or a keyboard does, and runs the handlers of the events it caused:
    /// a panic does not stop the others, and the first one is the error. Returns what the input did, and what the last event
    /// came to.
    fn input(&mut self, surface: &str, input: Input) -> Result<(InputDone, Delivered), RpcError> {
        let Answer::Input(done) = self.ask(Question::Input { surface: surface.to_string(), input }) else {
            unreachable!("the question is an input");
        };
        let mut done = *done.map_err(ask_error)?;
        let mut outcome = Ok(Delivered::default());
        for event in std::mem::take(&mut done.events) {
            let delivered = self.deliver(event);
            if outcome.is_ok() {
                outcome = delivered;
            }
        }
        Ok((done, outcome.map_err(|panic| panic_error(&panic))?))
    }

    /// `click {surface, x, y}` or `{surface, node}`: runs the handler of the topmost node at the point, or of the node
    /// (ADR 0031). The result is the index path of the node whose handler ran, or null.
    fn click(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let surface = str_param(params, "surface")?;
        let point = match params.get("node") {
            Some(path) => Point::Node(path.as_str().ok_or_else(|| invalid("`node` must be a string"))?.to_string()),
            None => Point::At(num_param(params, "x")? as f32, num_param(params, "y")? as f32),
        };
        let button = button_param(params)?;
        let (done, _) = self.input(surface, Input::Click(point, button))?;
        let mut reply = json!({"clicked": done.clicked});
        // Only a click of another button names it (ADR 0109).
        if done.clicked.is_some() && done.button != Button::Left {
            reply["button"] = json!(done.button.name());
        }
        Ok(with_dismissed(reply, done.dismissed))
    }

    /// `key {surface, key, text?, mods?}` (#115): delivers a key press to the surface, as the keyboard would. `key` is the xkb
    /// keysym name (`Escape`, `Down`, `a`); `text` is what the key produces (default empty); `mods` is a comma list of `ctrl`,
    /// `alt`, `shift` and `super` (E0033 for another name). `repeat` (bool, default false) marks a key the keyboard repeats while
    /// it is held (#251): it moves the focus with Tab and reaches `on_key`, but does not click or dismiss. The result is the path
    /// of the node that handled the key (null when none did), the path of the focused node (null for the surface root), and the
    /// popup or panel that an `Escape` dismissed.
    /// A Tab that a handler may take is answered by the program first, so `focused` is the focus after it. `clicked` is the
    /// path of the node whose `on_click` an Enter or a Space ran, when one did (#251).
    fn key(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let surface = str_param(params, "surface")?;
        let name = str_param(params, "key")?;
        if name.is_empty() {
            return Err(invalid("`key` must not be empty"));
        }
        let text = match params.get("text") {
            Some(text) => text.as_str().ok_or_else(|| invalid("`text` must be a string"))?,
            None => "",
        };
        let repeat = match params.get("repeat") {
            Some(repeat) => repeat.as_bool().ok_or_else(|| invalid("`repeat` must be a boolean"))?,
            None => false,
        };
        let mut press = KeyPress { name: name.to_string(), text: text.to_string(), repeat, ..KeyPress::default() };
        if let Some(mods) = params.get("mods") {
            let mods = mods.as_str().ok_or_else(|| invalid("`mods` must be a string"))?;
            for modifier in mods.split(',').map(str::trim).filter(|m| !m.is_empty()) {
                match modifier {
                    "ctrl" => press.ctrl = true,
                    "alt" => press.alt = true,
                    "shift" => press.shift = true,
                    "super" => press.logo = true,
                    other => {
                        return Err(diagnostic(
                            "E0033",
                            format!("unknown key modifier `{other}`; the modifiers are ctrl, alt, shift, super"),
                        ))
                    }
                }
            }
        }
        let (done, delivered) = self.send_key(surface, press)?;
        // A key that waits for the program (#251, #253): the program answers it now, and the focus and the scroll are
        // the ones after its answer.
        let (focused, scrolled) = if done.waits {
            let Answer::Focused(focused) = self.ask(Question::Focused { surface: surface.to_string() }) else {
                unreachable!("the question asks for the focus");
            };
            let Answer::Scrolled(scrolled) = self.ask(Question::Scrolled { surface: surface.to_string() }) else {
                unreachable!("the question asks for the scroll");
            };
            (focused, scrolled)
        } else {
            (done.focused, done.scrolled)
        };
        let scrolled = scrolled.map_or(Json::Null, |(node, offset)| json!({"node": node, "offset": offset}));
        let handled_by = delivered.taken_by.or(done.taken);
        let mut reply = json!({"handled_by": handled_by, "focused": focused, "scrolled": scrolled});
        if let Some(path) = delivered.clicked {
            reply["clicked"] = json!(path);
        }
        if let Some(name) = done.escape.filter(|_| delivered.escaped) {
            reply["dismissed"] = json!(name);
        }
        Ok(reply)
    }

    /// Sends `press` to the surface, as `key` does. A key that waits for the program (#251) is answered before this
    /// returns: the focus and the text are the ones after its answer.
    fn send_key(&mut self, surface: &str, press: KeyPress) -> Result<(InputDone, Delivered), RpcError> {
        let (done, delivered) = self.input(surface, Input::Key(press))?;
        if done.waits {
            self.settle_and_commit();
        }
        Ok((done, delivered))
    }

    /// The focused `TextField` of the surface, as the render side has it after the last answer (ADR 0101, point 10).
    fn focused_field(&mut self, surface: &str) -> Result<Option<FocusedField>, RpcError> {
        // A program that removed the field is seen once the surface is drawn again: its focus goes with the node.
        self.frame();
        let Answer::Field(field) = self.ask(Question::Field { surface: surface.to_string() }) else {
            unreachable!("the question asks for the field");
        };
        field.map_err(invalid)
    }

    /// `type {surface, text, revision?}`: types `text` into the focused `TextField` of the surface, one key press per
    /// grapheme cluster, each one answered before the next (ADR 0101, point 10). Replies with the field's text and its
    /// cursor in clusters. Refused before any key when `text` is no text to type or no field has the focus; stops with
    /// `invalid` when the focus leaves the field in the middle.
    pub(crate) fn type_text(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let surface = str_param(params, "surface")?;
        let text = type_text_param(params)?;
        let Some(FocusedField { ident, .. }) = self.focused_field(surface)? else {
            return Err(invalid("no TextField has the focus: click the field or send Tab first"));
        };
        // Another field that takes the focus in the middle does not get the rest of the text.
        let still = |field: Option<FocusedField>| field.filter(|field| field.ident == ident);
        for (typed, cluster) in clusters(text).into_iter().enumerate() {
            if typed > 0 && still(self.focused_field(surface)?).is_none() {
                return Err(invalid(format!(
                    "the focus left the field after {typed} clusters; the rest of the text is not typed"
                )));
            }
            let press = KeyPress { name: cluster.to_string(), text: cluster.to_string(), ..KeyPress::default() };
            self.send_key(surface, press)?;
        }
        match still(self.focused_field(surface)?) {
            Some(field) => Ok(json!({"text": field.text, "cursor": field.cursor})),
            None => Err(invalid("the focus left the field at the end of the text")),
        }
    }

    /// `clipboard.get`: the clipboard of the run, `{"text": string or null}` (ADR 0101, #255, point 13). Refused with
    /// E0043 on a display, where the clipboard belongs to the user.
    fn clipboard_get(&mut self) -> Result<Json, RpcError> {
        let text = self.clipboard(None)?;
        Ok(json!({"text": text}))
    }

    /// `clipboard.set {text}`: sets the clipboard of the run to `text`, a string, the empty one too (ADR 0101, #255,
    /// point 13). Refused with E0043 on a display, where the clipboard belongs to the user.
    fn clipboard_set(&mut self, params: &Json) -> Result<Json, RpcError> {
        let Some(Json::String(text)) = params.get("text") else {
            return Err(invalid("`text` must be a string"));
        };
        self.clipboard(Some(text.clone()))?;
        Ok(json!({"set": true}))
    }

    /// The clipboard of the run after `set` replaced it when given (`Question::Clipboard`). On a display, where the
    /// backend keeps none, it is refused with E0043.
    fn clipboard(&mut self, set: Option<String>) -> Result<Option<String>, RpcError> {
        let Answer::Clipboard(clipboard) = self.ask(Question::Clipboard { set }) else {
            unreachable!("the question asks for the clipboard");
        };
        clipboard.ok_or_else(|| {
            let message = "the clipboard belongs to the user on a display: `clipboard` needs `--headless`";
            diagnostic("E0043", message.into())
        })
    }

    /// `pointer {surface, x, y | node, action}` with `action` `move`, `down`, `up` or `leave` (SPEC 11.4, ADR 0033 point 5):
    /// drives the hover and pressed state of the surface. `down` presses the node `pointer_position` names; `up` over the
    /// pressed node runs its handler, as `click` does. The result is the hovered paths, the pressed path and the clicked path.
    fn pointer(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let surface = str_param(params, "surface")?;
        let action = match str_param(params, "action")? {
            "move" => PointerAction::Move,
            "down" => PointerAction::Down,
            "up" => PointerAction::Up,
            "leave" => PointerAction::Leave,
            other => return Err(invalid(format!("unknown pointer action `{other}`"))),
        };
        let button = button_param(params)?;
        let point = match action {
            PointerAction::Leave => Point::Last,
            _ => pointer_position(params, action)?,
        };
        let (done, _) = self.input(surface, Input::Pointer(action, button, point))?;
        let mut reply = json!({"hovered": done.hovered, "pressed": done.pressed, "clicked": done.clicked});
        // Only a release of another button names it (ADR 0109).
        if done.clicked.is_some() && done.button != Button::Left {
            reply["button"] = json!(done.button.name());
        }
        // Only when the action moved a drag on (ADR 0096).
        if let Some((node, phase)) = done.dragged {
            reply["dragged"] = json!({"node": node, "phase": phase.variant()});
        }
        Ok(with_dismissed(reply, done.dismissed))
    }

    /// `scroll {surface, x, y | node, dx?, dy?}` (ADR 0100, points 6 and 9): a wheel scroll at the point, by `dx` and `dy` in
    /// logical pixels, positive towards the end. The `Scroll` that moves answers with its path and new offset, or null; the
    /// answer has the hovered paths after it. At least one of `dx` and `dy` is needed.
    fn scroll(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let surface = str_param(params, "surface")?;
        let point = pointer_position(params, PointerAction::Move)?;
        if params.get("dx").is_none() && params.get("dy").is_none() {
            return Err(invalid("`scroll` needs `dx` or `dy`"));
        }
        let way = |key: &str| match params.get(key) {
            None => Ok(0.0),
            Some(_) => match num_param(params, key)? {
                n if n.is_finite() => Ok(n as f32),
                _ => Err(invalid(format!("`{key}` must be a finite number"))),
            },
        };
        let (done, _) = self.input(surface, Input::Scroll(point, (way("dx")?, way("dy")?)))?;
        let scrolled = done.scrolled.map_or(Json::Null, |(node, offset)| json!({"node": node, "offset": offset}));
        Ok(json!({"scrolled": scrolled, "hovered": done.hovered}))
    }

    /// `window {surface, action: close | resize, width?, height?}` (ADR 0099): does to a window what a compositor does. `close`
    /// asks it to close, so its `on_close` runs; the answer says whether it was asked, which a leaving window is not. `resize`
    /// gives it a size in whole logical pixels, also one below its smallest; on a display it is E0042.
    fn window(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let surface = str_param(params, "surface")?;
        match str_param(params, "action")? {
            "close" => {
                let (done, _) = self.input(surface, Input::Close)?;
                Ok(json!({"asked": done.done}))
            }
            "resize" => {
                let side = |key: &str| match int_param(params, key)? {
                    side if (1..=WINDOW_SIDE_MAX).contains(&side) => Ok(side),
                    side => Err(invalid(format!("`{key}` must be from 1 to {WINDOW_SIDE_MAX}, not {side}"))),
                };
                let (width, height) = (side("width")?, side("height")?);
                let (done, _) = self.input(surface, Input::Resize((width as f32, height as f32)))?;
                if !done.done {
                    let message = "the compositor decides the size of a window: `resize` needs `--headless`";
                    return Err(diagnostic("E0042", message.into()));
                }
                Ok(json!({"size": {"w": width, "h": height}}))
            }
            other => Err(invalid(format!("unknown window action `{other}`"))),
        }
    }

    /// `clock.advance {by}` or `clock.advance {settle: true}` (ADR 0031, ADR 0067; renamed from `time.advance` in #122). `by` moves the fake clock forward in frames:
    /// each timer due on the way runs, then the tree is settled and a frame drawn, so a state change inside the span starts
    /// its transition at its own time. `settle` steps frames of `FRAME_MS` while a transition runs, and stops with E0032
    /// after `SETTLE_LIMIT_MS`. The reply is the fake time that passed.
    fn clock_advance(&mut self, params: &Json) -> Result<Json, RpcError> {
        let by = params.get("by");
        let settle = params.get("settle");
        let advanced = match (by, settle) {
            (Some(_), None) => {
                let by = int_param(params, "by")?;
                if by < 0 {
                    return Err(invalid("`by` must not be negative"));
                }
                self.advance_frames(by)?;
                by
            }
            (None, Some(Json::Bool(true))) => {
                // Refused at its start on a real clock, where the clock would not move (E0014, #186).
                self.refuse_real_clock()?;
                self.settle_transitions()?
            }
            _ => return Err(invalid("`clock.advance` takes `by` or `settle: true`, one of them")),
        };
        Ok(json!({"advanced": advanced}))
    }

    /// `wait {timeout?}` on a fake clock (#122): steps frames of `FRAME_MS` (the timers due on the way run) until the shell is
    /// idle. The reply is the fake time that passed; E0035 once `timeout` of fake time has passed without it.
    fn wait_fake(&mut self, params: &Json) -> Result<Json, RpcError> {
        let timeout = wait_timeout(params)?;
        let start = self.tree.runtime().clock_ms();
        loop {
            let elapsed = self.tree.runtime().clock_ms() - start;
            if self.is_idle() {
                return Ok(json!({"waited": elapsed}));
            }
            if elapsed >= timeout {
                return Err(not_idle(timeout));
            }
            self.advance_frames(FRAME_MS.min(timeout - elapsed))?;
        }
    }

    /// Moves the fake clock forward by `by` ms in frames (see `clock_advance`).
    fn advance_frames(&mut self, ms: i64) -> Result<(), RpcError> {
        let target = self.tree.runtime().clock_ms().saturating_add(ms);
        while let Some(due) = self.tree.runtime().next_due().filter(|due| *due <= target) {
            self.move_clock(due)?;
            self.tree.settle();
            self.frame();
        }
        self.move_clock(target)?;
        // A frame at the target itself, so that the transitions show their state at this time (the frames of the ticks
        // come every FRAME_MS, and the target is not always one of them).
        self.frame_due.set(true);
        self.tree.settle();
        self.frame();
        Ok(())
    }

    /// Steps frames until no transition runs: the fake time that passed. E0032 after `SETTLE_LIMIT_MS`.
    fn settle_transitions(&mut self) -> Result<i64, RpcError> {
        self.settle_with(|_| Ok(()))
    }

    /// The loop of `settle_transitions`: after each step, `on_step` runs (`record` samples there, ADR 0085).
    fn settle_with(&mut self, mut on_step: impl FnMut(&mut Self) -> Result<(), RpcError>) -> Result<i64, RpcError> {
        let start = self.tree.runtime().clock_ms();
        while self.is(Question::Moving) {
            if self.tree.runtime().clock_ms() - start >= SETTLE_LIMIT_MS {
                return Err(diagnostic("E0032", "the animations did not settle within 60 s".into()));
            }
            self.advance_frames(FRAME_MS)?;
            on_step(self)?;
        }
        // `settle` does not wait for a shader that reads the time (ADR 0079). The frame it ends with shows the time
        // now.
        if self.render.ticking() {
            self.advance_frames(0)?;
            on_step(self)?;
        }
        Ok(self.tree.runtime().clock_ms() - start)
    }

    /// Refuses a clock that is real (E0014): nothing could be moved, so an action that waits for the clock cannot run.
    fn refuse_real_clock(&mut self) -> Result<(), RpcError> {
        if self.tree.runtime().is_fake() {
            return Ok(());
        }
        Err(diagnostic("E0014", "the clock is not fake: run with `--fake time=FILE`".into()))
    }

    /// `record {do?, frames?, for?, png?, ...the parameters of the action}` (ADR 0085, #186, #187): does the action,
    /// then samples every surface shown while the motion runs, and answers the course of the elements that change over
    /// the chosen frames and, with `png` (the default), a film strip of the frames (the time before the action, the
    /// frames between, and the frame at rest), cropped to what changed. Only on a fake clock (E0036). Without `do` the
    /// motion that already runs is recorded. `for` records that long instead of to rest, and `png: false` draws no
    /// picture. `frames` is 2 to 48, 12 by default. The parameters are checked before anything is done.
    fn record(&mut self, params: &Json) -> Result<Json, RpcError> {
        let frames = record_frames(params)?;
        let action = record_action(params)?;
        let for_ms = record_for(params)?;
        let png = record_png(params)?;
        if png {
            self.refuse_any_shown()?;
        }
        if !self.tree.runtime().is_fake() {
            return Err(diagnostic("E0036", "`record` needs a fake clock: run with `--fake time=FILE`".into()));
        }
        self.tree.settle();
        self.frame();
        self.await_pictures();
        let start = self.tree.runtime().clock_ms();
        let mut samples = Samples { kept: Vec::new(), every: 1, steps: 0 };
        let before = self.sample(0)?;
        samples.push(before);
        if let Some((method, action)) = action {
            self.call(&method, &action)?;
        }
        self.tree.settle();
        self.frame();
        // What the action asked for is there before the recording starts, or it would end at once: nothing moves yet (#229).
        self.await_pictures();
        let time = self.tree.runtime().clock_ms() - start;
        let after = self.sample(time)?;
        samples.push(after);
        if png {
            self.refuse_any_shown()?;
        }
        let mut on_step = |shell: &mut Self| -> Result<(), RpcError> {
            samples.steps += 1;
            if samples.steps % samples.every == 0 {
                let time = shell.tree.runtime().clock_ms() - start;
                let sample = shell.sample(time)?;
                samples.push(sample);
                if png {
                    shell.refuse_any_shown()?;
                }
            }
            Ok(())
        };
        match for_ms {
            Some(ms) => self.run_for(start + ms, &mut on_step)?,
            None => {
                self.settle_with(&mut on_step)?;
            }
        }
        // The frame at rest (or at the end of `for`) is always kept, even when the step left it out.
        let rest = self.tree.runtime().clock_ms() - start;
        if samples.kept.last().is_none_or(|last| last.time != rest) {
            let sample = self.sample(rest)?;
            samples.push(sample);
            if png {
                self.refuse_any_shown()?;
            }
        }
        let times: Vec<i64> = samples.kept.iter().map(|sample| sample.time).collect();
        let chosen = strip::choose(&times, frames);
        let frame_times: Vec<i64> = chosen.iter().map(|&k| times[k]).collect();
        let course = course(&samples.kept, &chosen);
        if !png {
            // Without a drawing the draw lists tell what the picture would: a colour that eases is no entry of the course.
            let shows = |k: usize| samples.kept[k].surfaces.iter().map(|s| (&s.name, &s.list)).collect::<Vec<_>>();
            let changed = !course.is_empty() || chosen.windows(2).any(|pair| shows(pair[0]) != shows(pair[1]));
            return Ok(json!({"changed": changed, "duration": rest, "frames": frame_times, "course": course}));
        }
        let Some(film) = self.film(&samples.kept, &chosen)? else {
            return Ok(json!({"changed": false, "duration": rest, "frames": frame_times, "course": course}));
        };
        let png = film.picture.encode_png().map_err(|e| invalid(format!("cannot encode the film strip: {e}")))?;
        let surfaces: Vec<Json> = film
            .surfaces
            .iter()
            .map(|changed| {
                // From the content's corner, as the bounds of the tree: the margin of a popup is negative (ADR 0083).
                let margins = samples.kept.iter().flat_map(|sample| &sample.margins);
                let margin =
                    margins.filter(|(name, _)| *name == changed.name).map(|(_, m)| f64::from(*m)).fold(0.0, f64::max);
                let region = json!({
                    "x": f64::from(changed.rect.x) / f64::from(changed.scale) - margin,
                    "y": f64::from(changed.rect.y) / f64::from(changed.scale) - margin,
                    "w": f64::from(changed.rect.w) / f64::from(changed.scale),
                    "h": f64::from(changed.rect.h) / f64::from(changed.scale),
                });
                json!({"surface": changed.name, "region": region})
            })
            .collect();
        Ok(json!({
            "changed": true,
            "duration": rest,
            "frames": frame_times,
            "course": course,
            "surfaces": surfaces,
            "png": base64(&png),
            "w": film.picture.width,
            "h": film.picture.height,
        }))
    }

    /// Steps frames until the fake clock is at `end`, `on_step` after each step (`record {for}`, ADR 0085, #187).
    /// Motion that runs past `end` goes on; nothing is waited for.
    fn run_for(
        &mut self,
        end: i64,
        mut on_step: impl FnMut(&mut Self) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        loop {
            let now = self.tree.runtime().clock_ms();
            if now >= end {
                return Ok(());
            }
            self.advance_frames((end - now).min(FRAME_MS))?;
            on_step(self)?;
        }
    }

    /// The surfaces shown at the fake time `time` (ms since the action), as their draw lists (ADR 0085).
    fn sample(&mut self, time: i64) -> Result<Sample, RpcError> {
        // The texts of every sample are hidden in the answer of `record` (ADR 0119, point 6).
        let texts = self.secret_texts();
        self.secret_seen.extend(texts);
        let Answer::Lists(surfaces) = self.ask(Question::Lists) else {
            unreachable!("the question asks for the lists");
        };
        let shown = self.shown(false).map_err(|error| render_error(&error))?;
        let mut nodes = Vec::new();
        for surface in &shown {
            let facts = self.facts_of(surface.bar);
            place(&surface.root, facts, &surface.name, "0", None, &mut nodes);
        }
        let margin = |surface: &Shown| surface.desc.popup.as_ref().map_or(0.0, |popup| popup.margin);
        let margins = shown.iter().map(|s| (s.name.to_string(), margin(s))).filter(|(_, m)| *m > 0.0).collect();
        Ok(Sample { time, surfaces, margins, nodes })
    }

    /// Draws a list now, as a picture of its surface (ADR 0085).
    fn draw(&mut self, list: DrawList) -> Result<Frame, RpcError> {
        let Answer::Drawn(frame) = self.ask(Question::Draw { list }) else {
            unreachable!("the question draws a list");
        };
        frame.map_err(|error| render_error(&error))
    }

    /// The film strip of the samples `chosen` (indexes into `samples`, the first is the frame before the action): the surfaces
    /// that change between them, each cropped to the box of its changes, in the cells of the picture (ADR 0085). None when
    /// nothing changed.
    fn film(&mut self, samples: &[Sample], chosen: &[usize]) -> Result<Option<Film>, RpcError> {
        let mut drawn: Vec<Vec<Drawn>> = Vec::new();
        for &k in chosen {
            let mut row = Vec::new();
            for listed in &samples[k].surfaces {
                let scale = listed.list.scale;
                let frame = self.draw(listed.list.clone())?;
                row.push(Drawn { name: listed.name.clone(), scale, frame });
            }
            drawn.push(row);
        }
        let mut names: Vec<String> = Vec::new();
        for row in &drawn {
            for entry in row {
                if !names.contains(&entry.name) {
                    names.push(entry.name.clone());
                }
            }
        }
        let mut surfaces = Vec::new();
        for name in names {
            let frames: Vec<Option<&Frame>> =
                drawn.iter().map(|row| row.iter().find(|entry| entry.name == name).map(|entry| &entry.frame)).collect();
            let scale = drawn.iter().flatten().find(|entry| entry.name == name).map_or(1.0, |entry| entry.scale);
            let width = frames.iter().flatten().map(|frame| frame.width).max().unwrap_or(0);
            let height = frames.iter().flatten().map(|frame| frame.height).max().unwrap_or(0);
            let pad = (RECORD_PAD * scale).round() as u32;
            let changed = |x: u32, y: u32| {
                let first = strip::pixel(frames[0], x, y);
                frames.iter().any(|frame| strip::pixel(*frame, x, y) != first)
            };
            if let Some(rect) = strip::change_box(width, height, changed, pad) {
                surfaces.push(ChangedSurface { name, scale, rect });
            }
        }
        if surfaces.is_empty() {
            return Ok(None);
        }
        let sizes: Vec<(u32, u32)> = surfaces.iter().map(|changed| (changed.rect.w, changed.rect.h)).collect();
        let factor = strip::factor_for(&sizes, chosen.len());
        let reduced: Vec<(u32, u32)> = sizes.iter().map(|&(w, h)| (w.div_ceil(factor), h.div_ceil(factor))).collect();
        let cells: Vec<Cell> = chosen
            .iter()
            .zip(&drawn)
            .enumerate()
            .map(|(index, (&k, row))| {
                let label = if index == 0 { "before".to_string() } else { format!("{}ms", samples[k].time) };
                let slots = surfaces
                    .iter()
                    .map(|changed| {
                        row.iter()
                            .find(|entry| entry.name == changed.name)
                            .map(|entry| strip::reduce(&strip::crop(Some(&entry.frame), changed.rect), factor))
                    })
                    .collect();
                Cell { label, slots }
            })
            .collect();
        let picture = strip::compose(&cells, &reduced);
        Ok(Some(Film { picture, surfaces }))
    }

    /// Moves the fake clock to `time` (running the timers due on the way) and reports the panics of the callbacks.
    fn move_clock(&mut self, time: i64) -> Result<(), RpcError> {
        let runtime = self.tree.runtime();
        let delta = time - runtime.clock_ms();
        if let Err(message) = runtime.advance(delta) {
            return Err(diagnostic("E0014", message));
        }
        let panics = self.tree.runtime().take_panics();
        for panic in &panics {
            self.report(panic);
        }
        Ok(())
    }

    /// `reload` (#122): runs a hot reload now, as the watcher does once the edits have settled, even when no file changed. The
    /// project is checked; with no errors the new generation is installed, and the loop stops after this answer, so that the
    /// driver runs the new program. The answer is `reload.status` after the reload. A shell that does not reload refuses it.
    fn reload_now(&mut self) -> Result<Json, RpcError> {
        if self.reload.check.is_none() {
            return Err(RpcError { code: INVALID_REQUEST, message: "this shell does not reload".into(), data: None });
        }
        self.reload.due.set(true);
        self.reload.run_due();
        if self.reload.reloaded.is_some() {
            // Measured when the new generation has started, after this answer: the values here are those of the reload before.
            self.reload.ms = None;
            self.reload.compiled = None;
        }
        Ok(self.reload_status())
    }

    /// `logs {since?}` (#122): the entries of the log whose `seq` is greater than `since` (all when it is absent), in order,
    /// and `next`, the `since` to pass next time: the last `seq` answered, or `since` itself when none came.
    fn logs(&self, params: &Json) -> Result<Json, RpcError> {
        let since = match params.get("since") {
            None => 0,
            Some(value) => value.as_u64().ok_or_else(|| invalid("`since` must be a whole number"))?,
        };
        let entries = kachel_ir::log::entries_since(since);
        let next = entries.last().map_or(since, |entry| entry.seq);
        let entries: Vec<Json> = entries
            .iter()
            .map(|entry| {
                json!({"seq": entry.seq, "time": entry.time, "stream": entry.stream.name(), "text": entry.text})
            })
            .collect();
        Ok(json!({"entries": entries, "next": next}))
    }

    /// `lock.status`: the state of the lock of `kachel lock` (ADR 0117, #307): whether a check runs, the refusals so far and
    /// the text of the last one. Refused with E0518 in a program that does not run as a lock.
    fn lock_status(&mut self) -> Result<Json, RpcError> {
        self.tree.runtime().lock_status().ok_or_else(|| {
            diagnostic("E0518", "lock.status: this program does not run as a lock (use `kachel lock`)".to_string())
        })
    }

    /// `fake.log {service, match?}`: the actions the fake of the service recorded so far, as an array (ADR 0031). With
    /// `match`, only the entries whose JSON line contains that text (case-sensitive), in their order.
    fn fake_log(&mut self, params: &Json) -> Result<Json, RpcError> {
        let service = str_param(params, "service")?;
        let filter = match params.get("match") {
            Some(text) => Some(text.as_str().ok_or_else(|| invalid("`match` must be a string"))?),
            None => None,
        };
        let lines = self
            .tree
            .runtime()
            .fake_log(service)
            .ok_or_else(|| diagnostic("E0010", format!("there is no fake for the service `{service}`")))?;
        Ok(Json::Array(
            lines
                .iter()
                .filter(|line| filter.is_none_or(|text| line.contains(text)))
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect(),
        ))
    }
}

#[cfg(test)]
mod conceal_tests {
    use super::*;

    fn hide() -> Hide {
        Hide::new(["the secret word"])
    }

    /// The guard of the clipboard alone: what the answers hide when no secret is shown.
    fn clipboard(hide: Hide) -> Hiding {
        Hiding::new(hide, Hide::default())
    }

    /// A secret of a shown tree (ADR 0119), 21 characters, which occurs in no other text of these tests.
    const SECRET: &str = "correct horse battery";

    /// The guard of the secret alone.
    fn secret() -> Hiding {
        Hiding::new(Hide::default(), Hide::new([SECRET]))
    }

    /// The whole answer as it is written, which the tests search.
    fn written(value: &Json) -> String {
        value.to_string()
    }

    /// A secret text in an answer is replaced by the secret marker, in values and in the names of the state (ADR 0119,
    /// point 6); the answer holds no part of it that is 4 characters or more.
    #[test]
    fn a_secret_text_is_replaced_by_the_secret_marker() {
        let answer = json!({"state": {"seen": SECRET}, "text": "a key: correct horse battery", "kind": "Text"});
        let shown = conceal(&secret(), answer, false);
        assert_eq!(shown, json!({"state": {"seen": SECRET_CONCEALED}, "text": SECRET_CONCEALED, "kind": "Text"}));
        assert!(!written(&shown).contains("horse"), "{shown}");
    }

    /// Where both guards hide a text, the secret marker is written (ADR 0119, point 6); a text of the clipboard alone keeps
    /// the clipboard marker.
    #[test]
    fn the_secret_marker_wins_over_the_clipboard_marker() {
        let both = Hiding::new(Hide::new([SECRET]), Hide::new([SECRET]));
        assert_eq!(conceal(&both, json!({"text": SECRET}), false), json!({"text": SECRET_CONCEALED}));
        let clip = Hiding::new(hide(), Hide::new([SECRET]));
        assert_eq!(conceal(&clip, json!({"text": "the secret word"}), false), json!({"text": CONCEALED}));
    }

    /// A picture is searched for no text: its base64 holds any four letters, and Kachel refuses a picture of content that
    /// the clipboard guard hides (E0050), so `png` is kept by both guards (ADR 0119, point 6).
    #[test]
    fn a_picture_is_replaced_by_neither_guard() {
        let png = base64(&(0..64u8).collect::<Vec<u8>>());
        let inside = &png[8..16];
        assert!(png.contains(inside));
        let secret_inside = Hiding::new(Hide::default(), Hide::new([inside]));
        assert_eq!(conceal(&secret_inside, json!({"png": png, "w": 1}), false), json!({"png": png, "w": 1}));
        let clip_inside = Hiding::new(Hide::new([inside]), Hide::default());
        assert_eq!(conceal(&clip_inside, json!({"png": png}), false), json!({"png": png}));
    }

    /// The names of an answer stay when the secret is a name of Kachel's: node types, kinds and paths are fixed words, so a
    /// secret `Text state` does not hide them (ADR 0119, point 2).
    #[test]
    fn the_names_of_an_answer_stay_when_the_secret_is_one() {
        let hiding = Hiding::new(Hide::default(), Hide::new(["Text state"]));
        let node = json!({"type": "TextField", "kind": "TextField", "path": "0/0", "props": {"text": "Text state"}});
        let shown = conceal(&hiding, json!({"root": node}), false);
        assert_eq!(shown["root"]["type"], "TextField");
        assert_eq!(shown["root"]["kind"], "TextField");
        assert_eq!(shown["root"]["path"], "0/0");
        assert_eq!(shown["root"]["props"]["text"], SECRET_CONCEALED);
    }

    /// An error with the secret in its message is hidden with the secret marker, its data too (ADR 0119, point 6).
    #[test]
    fn an_error_with_a_secret_is_hidden_with_the_secret_marker() {
        let error = RpcError {
            code: -1,
            message: format!("no state at `{SECRET}`"),
            data: Some(json!({"code": "E0001", "text": SECRET})),
        };
        let shown = conceal_error(&secret(), error);
        assert_eq!(shown.message, SECRET_CONCEALED);
        assert_eq!(shown.data, Some(json!({"code": "E0001", "text": SECRET_CONCEALED})));
    }

    /// A text that is part of the entry is replaced; a key of the program's is replaced as well (ADR 0115, point 8).
    #[test]
    fn a_hidden_text_and_a_hidden_key_of_the_program_are_replaced() {
        let shown =
            conceal(&clipboard(hide()), json!({"text": "secret word", "state": {"m": {"secret word": 1}}}), false);
        assert_eq!(shown, json!({"text": CONCEALED, "state": {"m": {CONCEALED: 1}}}));
    }

    /// A copied text that has Kachel's own field names in it (JSON, code) breaks no answer and refuses no picture.
    #[test]
    fn the_field_names_of_an_answer_stay() {
        let hide = Hide::new(["children bounds text"]);
        let scene = json!({"bounds": {"x": 1}, "children": [{"text": "other"}]});
        assert_eq!(conceal(&clipboard(hide.clone()), scene.clone(), false), scene);
        assert!(!shows_entry(&hide, &[], &scene));
    }

    /// The keys that Kachel fills from fixed words are not compared: a node's kind is not hidden by a text of the same word.
    #[test]
    fn a_fixed_key_keeps_its_string() {
        let hide = Hide::new(["window"]);
        let shown = conceal(&clipboard(hide), json!({"kind": "window", "text": "window"}), false);
        assert_eq!(shown, json!({"kind": "window", "text": CONCEALED}));
    }

    /// The program's names under `state` and `derived` are compared, at any depth, also where a fixed key would be.
    #[test]
    fn the_program_names_of_a_state_are_compared() {
        let hide = Hide::new(["window"]);
        let value = json!({"state": {"kind": "window", "x": {"kind": "window"}}});
        let shown = conceal(&clipboard(hide), value, false);
        assert_eq!(shown, json!({"state": {"kind": CONCEALED, "x": {"kind": CONCEALED}}}));
    }

    /// An error's message and its data are hidden the same way; a code stays.
    #[test]
    fn an_error_is_hidden_too() {
        let error = RpcError {
            code: -1,
            message: "the secret word".into(),
            data: Some(json!({"code": "E0001", "text": "secret word"})),
        };
        let shown = conceal_error(&clipboard(hide()), error);
        assert_eq!(shown.message, CONCEALED);
        assert_eq!(shown.data, Some(json!({"code": "E0001", "text": CONCEALED})));
    }

    /// A surface shows content when a text of its scene is hidden, or an image has the key of a preview.
    #[test]
    fn a_scene_shows_content_by_its_text_or_its_image_key() {
        let scene = json!({"props": {"text": "secret word"}});
        assert!(shows_entry(&hide(), &[], &scene));
        let picture = json!({"paint": [{"Image": {"pixels": "00000000000000ab", "state": "ready"}}]});
        assert!(shows_entry(&hide(), &["00000000000000ab".to_string()], &picture));
        assert!(!shows_entry(&hide(), &["00000000000000cd".to_string()], &picture));
        assert!(!shows_entry(&hide(), &[], &json!({"props": {"text": "other"}})));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn a_request_longer_than_a_mebibyte_is_too_long() {
        let (reader, mut writer) = UnixStream::pair().expect("a socket pair");
        // The writer may block once the reader has given up, so its error is not an error of the test.
        thread::spawn(move || {
            let mut line = vec![b'a'; (1 << 20) + 10];
            line.push(b'\n');
            let _ = writer.write_all(&line);
        });
        assert!(matches!(read_request(&reader), Some(Line::TooLong)), "the line is too long");
    }

    #[test]
    fn a_short_request_is_read_as_it_is() {
        let (reader, mut writer) = UnixStream::pair().expect("a socket pair");
        writer.write_all(b"{\"method\": \"tree\"}\n").expect("the request is written");
        match read_request(&reader) {
            Some(Line::Text(line)) => assert_eq!(line, "{\"method\": \"tree\"}\n"),
            _ => panic!("a short request is text"),
        }
    }

    #[test]
    fn a_client_that_does_not_read_is_dropped_after_five_seconds() {
        let (writer, reader) = UnixStream::pair().expect("a socket pair");
        let (done, finished) = mpsc::channel();
        // The reader never reads, so the answer does not fit in the socket buffer, and the write gives up.
        thread::spawn(move || {
            let big = json!({"result": "x".repeat(8 << 20)});
            reply(writer, &big);
            let _ = done.send(());
        });
        let started = std::time::Instant::now();
        finished.recv_timeout(Duration::from_secs(30)).expect("the reply gives up on a client that does not read");
        assert!(started.elapsed() >= Duration::from_secs(4), "the write waits for the client first");
        drop(reader);
    }

    #[test]
    fn type_sends_one_press_per_grapheme_cluster() {
        assert_eq!(clusters("Gr\u{fc}\u{df}e"), ["G", "r", "\u{fc}", "\u{df}", "e"], "umlauts, sharp s: one each");
        assert_eq!(clusters("e\u{301}x").len(), 2, "a letter with a combining mark is one cluster");
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        assert_eq!(clusters(family).len(), 1, "an emoji with joiners is one");
        assert!(clusters("").is_empty());
    }

    #[test]
    fn type_refuses_a_text_that_is_no_text_to_type() {
        let refused = |params: Json| type_text_param(&params).expect_err("refused").message;
        assert!(refused(json!({"surface": "s"})).contains("`text`"), "a missing text is refused");
        assert_eq!(refused(json!({"text": 5})), "`text` must be a string", "a number is not a text");
        assert_eq!(refused(json!({"text": ""})), "`text` must not be empty");
        let control = refused(json!({"text": "a\nb"}));
        assert!(control.contains("control character") && control.contains("`key`"), "{control}");
        assert!(refused(json!({"text": "a\tb"})).contains("control character"), "Tab is a control character too");
        assert_eq!(type_text_param(&json!({"text": "Gr\u{fc}\u{df}e"})).ok(), Some("Gr\u{fc}\u{df}e"));
    }

    #[test]
    fn record_takes_type_with_its_text() {
        let Some((method, action)) = record_action(&json!({"do": "type", "surface": "s", "text": "ab"})).ok().flatten()
        else {
            panic!("type is an action of record");
        };
        assert_eq!(method, "type");
        assert_eq!(action, json!({"surface": "s", "text": "ab"}), "the text arrives with the action");
        assert_eq!(RECORD_ACTIONS, ["click", "key", "pointer", "scroll", "state.set", "type", "window"], "sorted");
    }

    #[test]
    fn a_call_argument_is_its_type_as_typed_or_as_json() {
        assert_eq!(argument(&json!("+5"), "int"), Some(json!(5)), "an int text takes a sign");
        assert_eq!(argument(&json!("-7"), "int"), Some(json!(-7)));
        assert_eq!(argument(&json!("5.0"), "int"), None, "a fraction is not an int");
        assert_eq!(argument(&json!("9223372036854775808"), "int"), None, "an int out of range is an error");
        assert_eq!(
            argument(&json!("2.5e3"), "float"),
            Some(json!(2500.0)),
            "a float text takes a fraction and exponent"
        );
        assert_eq!(argument(&json!("5"), "float"), Some(json!(5.0)), "an int text is a float");
        assert_eq!(argument(&json!("inf"), "float"), None, "no inf");
        assert_eq!(argument(&json!("NaN"), "float"), None, "no nan");
        assert_eq!(argument(&json!("true"), "bool"), Some(json!(true)));
        assert_eq!(argument(&json!("yes"), "bool"), None);
        assert_eq!(argument(&json!("text"), "string"), Some(json!("text")));
        assert_eq!(argument(&json!(3), "int"), Some(json!(3)), "a JSON int is an int");
        assert_eq!(argument(&json!(2.5), "int"), None, "a JSON float is not an int");
        assert_eq!(argument(&json!(4), "float"), Some(json!(4.0)), "a JSON int is a float");
        assert_eq!(argument(&json!(false), "bool"), Some(json!(false)));
        assert_eq!(argument(&json!(1), "string"), None, "a JSON number is not a string");
    }

    #[test]
    fn a_closed_caller_is_seen_without_blocking() {
        let (shell_end, mut caller) = UnixStream::pair().expect("a socket pair");
        assert!(!peer_closed(&shell_end), "a caller that is connected is not closed");
        caller.write_all(b"{}\n").expect("the caller writes");
        assert!(!peer_closed(&shell_end), "data waiting is not a close");
        // The shell has read the request line (as `read_request` does): then only the end of the caller is left to see.
        let mut line = [0u8; 3];
        (&shell_end).read_exact(&mut line).expect("the request line is read");
        drop(caller);
        assert!(peer_closed(&shell_end), "a caller that has closed is seen");
        assert!(caller_gone(&shell_end, r#"{"method":"call"}"#));
        assert!(
            !caller_gone(&shell_end, r#"{"method":"state.get"}"#),
            "only a call is not run once its caller is gone"
        );
    }
}
