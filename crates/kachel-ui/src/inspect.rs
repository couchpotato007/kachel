//! The inspector of a shell (SPEC 11.2, ADR 0031): a Unix socket on which a running shell answers JSON-RPC 2.0 requests, one
//! request per connection, one JSON object per line. The loop takes the connections between two iterations, and the shell
//! answers each request after it has settled and rendered, so an answer shows the frame that follows the request.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kachel_diag::report_to_json;
use kachel_ir::{owned_bool, owned_record, owned_str, Owned, Panic, Runtime, ROOT_OWNER};
use kachel_render::crop;
use serde_json::{json, Map, Value as Json};

use crate::facts::Facts;
use crate::motion::FRAME_MS;
use crate::shell::{dismiss_handler, frame_of, Open, PointerAction, SurfaceBackend, SurfaceId, SurfaceKind};
use crate::style::{self, ModifierKind};
use crate::{kind_of, named_values, node_id, node_text, scene, Bounds, Keyboard, Kind, Node, Shell, StateError};

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// The code of an error the shell reports with a diagnostic in `data` (the state errors, a panic, E0014).
const APP_ERROR: i64 = -32000;
/// The fake time after which `clock.advance {settle: true}` gives up (E0032).
const SETTLE_LIMIT_MS: i64 = 60_000;
/// The `timeout` of `wait` when it has none, in ms (#122).
const WAIT_DEFAULT_MS: i64 = 5_000;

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

/// The structure of a tree for the revision (#121): per node in pre-order its `ident`, its type, its id, whether it exits, and
/// its number of children, so that trees of another shape do not give the same sequence.
fn shape_of(node: &Node, hasher: &mut impl Hasher) {
    node.ident.hash(hasher);
    kind_of(node).0.hash(hasher);
    node_id(node).hash(hasher);
    node.exiting.hash(hasher);
    node.children.len().hash(hasher);
    for child in &node.children {
        shape_of(child, hasher);
    }
}

/// The criteria of `find` (#121): each one that is given must match.
struct Criteria<'c> {
    kind: Option<&'c str>,
    text: Option<&'c str>,
    id: Option<&'c str>,
}

impl Criteria<'_> {
    /// Adds to `found` the nodes of the tree at `node` (at `path`) that match, in tree order.
    fn search(&self, node: &Node, facts: &Facts, path: &str, surface: &str, found: &mut Vec<Json>) {
        let (kind, _) = kind_of(node);
        let id = node_id(node);
        let text = node_text(node, facts);
        let matches = self.kind.is_none_or(|wanted| wanted == kind)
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

/// What a key press did on a surface: the path of the node that handled it, the focused path, and the popup it dismissed (#118).
type KeyOutcome = (Option<String>, Option<String>, Option<String>);

/// A failed request: its JSON-RPC code, a message, and the data (a diagnostic has `code` and `message` there).
pub(crate) struct RpcError {
    code: i64,
    message: String,
    data: Option<Json>,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError { code: INVALID_PARAMS, message: message.into(), data: None }
}

/// An error that carries a diagnostic code (E0006, E0007, E0008, E0010, E0014).
fn diagnostic(code: &str, message: String) -> RpcError {
    RpcError { code: APP_ERROR, data: Some(json!({"code": code, "message": message})), message }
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

fn int_param(params: &Json, key: &str) -> Result<i64, RpcError> {
    params.get(key).and_then(Json::as_i64).ok_or_else(|| invalid(format!("`{key}` must be an integer")))
}

fn num_param(params: &Json, key: &str) -> Result<f64, RpcError> {
    params.get(key).and_then(Json::as_f64).ok_or_else(|| invalid(format!("`{key}` must be a number")))
}

/// The node at an index path from the surface root: `0` is the root, `0/2/1` the first child of the third child of the
/// root's child 0 (the indices of the scene JSON, ADR 0031).
fn node_at<'n>(root: &'n Node, path: &str) -> Result<&'n Node, RpcError> {
    let mut parts = path.split('/');
    if parts.next() != Some("0") {
        return Err(invalid(format!("the node path `{path}` starts with the root `0`")));
    }
    let mut node = root;
    for part in parts {
        let index: usize = part.parse().map_err(|_| invalid(format!("`{path}` is not an index path")))?;
        node = node.children.get(index).ok_or_else(|| invalid(format!("no node at `{path}`")))?;
    }
    Ok(node)
}

/// The handler of a node: its `on_click`, if the element has one (a closure or a named function).
fn handler(node: &Node, facts: &Facts) -> Option<Owned> {
    if !node.handlers.click {
        return None;
    }
    facts.handler(&node.ident, "on_click")
}

/// The `on_hover` handler of a node, if the element has one (#117).
fn hover_handler(node: &Node, facts: &Facts) -> Option<Owned> {
    if !node.handlers.hover {
        return None;
    }
    facts.handler(&node.ident, "on_hover")
}

/// Whether `node` at `path` is a popup or a panel inside its surface (#118, #120). It is out of its parent's flow and gets no
/// input there; the root of its own surface (path `0`) is an input node of that surface.
fn is_popup_below_root(node: &Node, path: &str) -> bool {
    path != "0" && node.kind.is_own_surface()
}

/// The name of a keyboard mode in the scene (#120): `never`, `on_demand` or `exclusive`.
fn keyboard_name(keyboard: Keyboard) -> &'static str {
    match keyboard {
        Keyboard::Never => "never",
        Keyboard::OnDemand => "on_demand",
        Keyboard::Exclusive => "exclusive",
    }
}

/// The `kind` of an open surface in `tree` (#118, #120): `bar`, or `popup` or `panel` with the name of its `parent` and its
/// `position`. A panel also has its `output`, `keyboard` and `exclusive_zone`.
fn surface_kind(map: &mut Map<String, Json>, open: &Open, all: &[Open]) {
    match &open.kind {
        SurfaceKind::Bar => {
            map.insert("kind".into(), json!("bar"));
        }
        SurfaceKind::Popup { parent, position, .. } => {
            let parent =
                all.iter().find(|other| other.id == *parent).map(|other| other.name.clone()).unwrap_or_default();
            map.insert("kind".into(), json!("popup"));
            map.insert("parent".into(), json!(parent));
            map.insert("position".into(), json!({"x": position.0, "y": position.1}));
            map.insert("grab".into(), json!(grabs(open)));
        }
        SurfaceKind::Panel { parent, position, .. } => {
            let parent =
                all.iter().find(|other| other.id == *parent).map(|other| other.name.clone()).unwrap_or_default();
            map.insert("kind".into(), json!("panel"));
            map.insert("parent".into(), json!(parent));
            map.insert("output".into(), json!(open.desc.output));
            map.insert("position".into(), json!({"x": position.0, "y": position.1}));
            if let Some(panel) = &open.desc.panel {
                map.insert("keyboard".into(), json!(keyboard_name(panel.keyboard)));
                map.insert("exclusive_zone".into(), json!(panel.exclusive_zone));
            }
        }
    }
}

/// Whether an open surface is a popup that grabs (#118): it has an `on_dismiss`, so an outside press or `Escape` dismisses it.
pub(crate) fn grabs(open: &Open) -> bool {
    matches!(open.kind, SurfaceKind::Popup { .. }) && open.desc.popup.as_ref().is_some_and(|popup| popup.grab)
}

/// Whether an open surface can be dismissed by a press outside, `Escape` or lost focus (#125, ADR 0073): a grabbing popup, or
/// a panel with an `on_dismiss`. A surface whose root is leaving is never dismissed.
pub(crate) fn can_dismiss(open: &Open) -> bool {
    let Some((node, _)) = open.last.as_ref() else {
        return false;
    };
    if node.exiting {
        return false;
    }
    match open.kind {
        SurfaceKind::Popup { .. } => grabs(open),
        SurfaceKind::Panel { .. } => node.handlers.dismiss,
        SurfaceKind::Bar => false,
    }
}

/// Adds `dismissed` to a reply when a press dismissed popups (#118): the names in call order, nothing when there are none.
fn with_dismissed(mut reply: Json, dismissed: Vec<String>) -> Json {
    if !dismissed.is_empty() {
        reply["dismissed"] = json!(dismissed);
    }
    reply
}

/// The topmost node at (x, y) that has a handler, as its index path. Paint order is the tree's pre-order, so the last match
/// is the topmost one (ADR 0031).
fn hit(node: &Node, facts: &Facts, path: &str, x: f32, y: f32, found: &mut Option<(String, Owned)>) {
    if node.exiting || is_popup_below_root(node, path) {
        return;
    }
    let b = node.painted;
    if let Some(value) = handler(node, facts) {
        if x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h {
            *found = Some((path.to_string(), value));
        }
    }
    for (i, child) in node.children.iter().enumerate() {
        hit(child, facts, &format!("{path}/{i}"), x, y, found);
    }
}

/// The pointer of a surface (SPEC 11.4, ADR 0033 point 5): its last position, the paths of the hovered nodes (the topmost
/// node under the pointer and its ancestors, from the root) and the path of the pressed node. The surface session keeps it;
/// program code cannot read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Pointer {
    pub(crate) at: Option<(f32, f32)>,
    pub(crate) hovered: Vec<String>,
    pub(crate) pressed: Option<String>,
}

fn contains(b: Bounds, x: f32, y: f32) -> bool {
    x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h
}

/// The topmost node at (x, y), of any kind, as its index path: the last one in paint order (pre-order), as `hit` walks.
fn topmost(node: &Node, path: &str, x: f32, y: f32, found: &mut Option<String>) {
    if node.exiting || is_popup_below_root(node, path) {
        return;
    }
    if contains(node.painted, x, y) {
        *found = Some(path.to_string());
    }
    for (i, child) in node.children.iter().enumerate() {
        topmost(child, &format!("{path}/{i}"), x, y, found);
    }
}

/// A node path and its ancestors, from the root: `0/1/2` gives `0`, `0/1` and `0/1/2`.
fn chain(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for (i, part) in path.split('/').enumerate() {
        if i > 0 {
            current.push('/');
        }
        current.push_str(part);
        out.push(current.clone());
    }
    out
}

/// The hovered paths at (x, y): the topmost node there and its ancestors, from the root (none outside the surface).
fn pointed_at(root: &Node, x: f32, y: f32) -> Vec<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    found.map_or_else(Vec::new, |path| chain(&path))
}

/// The node a press at (x, y) presses: the topmost node there that has a pressed modifier or a handler, searched from it
/// up through its ancestors (the first one found).
fn pressed_at(root: &Node, x: f32, y: f32) -> Option<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    chain(&found?).into_iter().rev().find(|path| {
        node_at(root, path)
            .is_ok_and(|node| style::node_has_modifier(node, Some(ModifierKind::Pressed)) || node.handlers.click)
    })
}

fn has(paths: &[String], path: &str) -> bool {
    paths.iter().any(|p| p == path)
}

/// The pointer with its paths, which are paths of `old`, as paths of `new` (#125): a sibling that comes or leaves moves the
/// index of a node, and its identity stays. A node that is not in `new` is left out.
pub(crate) fn follow(pointer: &Pointer, old: &Node, new: &Node) -> Pointer {
    let moved = |path: &String| path_of(new, &node_at(old, path).ok()?.ident, "0");
    Pointer {
        at: pointer.at,
        hovered: pointer.hovered.iter().filter_map(moved).collect(),
        pressed: pointer.pressed.as_ref().and_then(moved),
    }
}

/// The index path of the node with the identity `ident` in `node`, which is at `path`, and below.
fn path_of(node: &Node, ident: &str, path: &str) -> Option<String> {
    if &*node.ident == ident {
        return Some(path.to_string());
    }
    node.children.iter().enumerate().find_map(|(i, child)| path_of(child, ident, &format!("{path}/{i}")))
}

/// Sets the hovered, pressed and focused flags of a snapshot from the pointer and the focus of its surface, before layout
/// reads them.
pub(crate) fn mark(node: &mut Node, path: &str, pointer: &Pointer, focus: Option<&str>) {
    node.hovered = has(&pointer.hovered, path);
    node.pressed = pointer.pressed.as_deref() == Some(path);
    node.focused = focus == Some(&*node.ident);
    for (i, child) in node.children.iter_mut().enumerate() {
        mark(child, &format!("{path}/{i}"), pointer, focus);
    }
}

/// The key handler of a node: its `on_key`, if the element has one (#115).
fn key_handler(node: &Node, facts: &Facts) -> Option<Owned> {
    if !node.handlers.key {
        return None;
    }
    facts.handler(&node.ident, "on_key")
}

/// The focus a click at `path` sets (#115): the identity of the nearest ancestor-or-self of that node with `on_key`, or
/// None (the surface root).
fn focus_from(root: &Node, path: &str) -> Option<Arc<str>> {
    chain(path).into_iter().rev().find_map(|p| {
        node_at(root, &p).ok().filter(|node| !node.exiting && node.handlers.key).map(|node| node.ident.clone())
    })
}

/// The focus a click at (x, y) sets (#115): from the topmost node there. None outside the surface.
fn focus_at(root: &Node, x: f32, y: f32) -> Option<Arc<str>> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    found.and_then(|path| focus_from(root, &path))
}

/// The path of the surface's root element (#115): the root node, or below it the first node that is not a component. A
/// component is a wrapper, with no element of its own, so a key with no focus starts at the element the bar draws first.
fn root_element(root: &Node) -> String {
    let mut path = "0".to_string();
    let mut node = root;
    while let (Kind::Component { .. }, Some(first)) = (&node.kind, node.children.first()) {
        node = first;
        path.push_str("/0");
    }
    path
}

/// The index path of the node with the identity `ident`, if it is in the tree and not leaving (#115).
fn path_of_ident(node: &Node, path: &str, ident: &str) -> Option<String> {
    if node.exiting || is_popup_below_root(node, path) {
        return None;
    }
    if &*node.ident == ident {
        return Some(path.to_string());
    }
    node.children.iter().enumerate().find_map(|(i, child)| path_of_ident(child, &format!("{path}/{i}"), ident))
}

/// A key press as the `on_key` handlers get it (#115): the xkb key name, the text it produces and the modifiers. `logo`
/// is the `super` modifier.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyPress {
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) logo: bool,
}

/// The record a key handler takes (#115): its labels are sorted, as the record type of `on_key` is.
fn key_record(press: &KeyPress) -> Owned {
    owned_record(vec![
        (Rc::from("alt"), owned_bool(press.alt)),
        (Rc::from("ctrl"), owned_bool(press.ctrl)),
        (Rc::from("name"), owned_str(&press.name)),
        (Rc::from("shift"), owned_bool(press.shift)),
        (Rc::from("super"), owned_bool(press.logo)),
        (Rc::from("text"), owned_str(&press.text)),
    ])
}

/// Whether a change from `before` to `after` restyles the nodes: a node whose hovered or pressed state changes and whose
/// style has a modifier (a node without one looks the same). A change that restyles nothing schedules no frame.
fn restyles(node: &Node, path: &str, before: &Pointer, after: &Pointer) -> bool {
    let hover_changed = has(&before.hovered, path) != has(&after.hovered, path);
    let press_changed = (before.pressed.as_deref() == Some(path)) != (after.pressed.as_deref() == Some(path));
    if (hover_changed || press_changed) && style::node_has_modifier(node, None) {
        return true;
    }
    node.children.iter().enumerate().any(|(i, child)| restyles(child, &format!("{path}/{i}"), before, after))
}

/// The point of a `pointer` request: the centre of the `node` named, or the `x` and `y` given. None when neither is given,
/// which is an error for `move` only (`down` and `up` then act at the last position).
fn pointer_position(params: &Json, root: &Node, action: PointerAction) -> Result<Option<(f32, f32)>, RpcError> {
    if let Some(path) = params.get("node") {
        let path = path.as_str().ok_or_else(|| invalid("`node` must be a string"))?;
        let b = node_at(root, path)?.painted;
        return Ok(Some((b.x + b.w / 2.0, b.y + b.h / 2.0)));
    }
    if params.get("x").is_some() || params.get("y").is_some() || action == PointerAction::Move {
        return Ok(Some((num_param(params, "x")? as f32, num_param(params, "y")? as f32)));
    }
    Ok(None)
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

    /// Whether the shell is idle (#122): no surface's motion runs, and no timer of the program is due within `FRAME_MS`.
    fn is_idle(&mut self) -> bool {
        if self.open.iter().any(|open| open.motion.is_running()) {
            return false;
        }
        let runtime = self.tree.runtime();
        let now = runtime.now_ms();
        runtime.next_timer_due().is_none_or(|due| due > now + FRAME_MS)
    }

    /// Brings the revision up to date (#121). It changes when the structure of the tree changes: an element appears or
    /// leaves, a `for` is reordered, a surface opens or closes, a reload installs new code. A text, a style, a prop value
    /// or a size does not change it. Synced before each request, so a request and its answer see the same revision.
    fn sync_revision(&mut self) {
        let shape = self.shape_hash();
        if matches!(self.revision_seen, Some(seen) if seen != shape) {
            self.revision += 1;
        }
        self.revision_seen = Some(shape);
    }

    /// The hash of the structure the revision follows (#121): the reload generation and, per open surface in order, its id,
    /// its name and the shape of its last tree.
    fn shape_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.reload.generation.hash(&mut hasher);
        for open in &self.open {
            (open.id, &open.name, open.last.is_some()).hash(&mut hasher);
            if let Some((node, _)) = &open.last {
                shape_of(node, &mut hasher);
            }
        }
        hasher.finish()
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

    fn call(&mut self, method: &str, params: &Json) -> Result<Json, RpcError> {
        match method {
            "tree" => self.tree_of(params),
            "state.get" => self.state_get(params),
            "state.set" => self.state_set(params),
            "screenshot" => self.screenshot(params),
            "click" => self.click(params),
            "find" => self.find(params),
            "key" => self.key(params),
            "pointer" => self.pointer(params),
            "clock.advance" => self.clock_advance(params),
            "wait" => self.wait_fake(params),
            "fake.log" => self.fake_log(params),
            "logs" => self.logs(params),
            "reload" => self.reload_now(),
            "reload.status" => Ok(self.reload_status()),
            _ => Err(RpcError { code: METHOD_NOT_FOUND, message: format!("no method `{method}`"), data: None }),
        }
    }

    /// `tree {surface?}`: the scene of each open surface, or of the one named (ADR 0031).
    fn tree_of(&self, params: &Json) -> Result<Json, RpcError> {
        let only = params.get("surface").and_then(Json::as_str);
        let mut surfaces = Map::new();
        for open in &self.open {
            let Some((node, _)) = &open.last else {
                continue;
            };
            let name = open.name.clone();
            match only {
                Some(only) if only != name => {}
                _ => {
                    let facts = self.facts_at_scope(open.scope);
                    let mut scene =
                        scene(node, facts, open.desc.width as u32, open.desc.height as u32, open.desc.scale);
                    crate::mark_reduced_motion(&mut scene, open.motion.reduced());
                    if let Json::Object(map) = &mut scene {
                        map.insert("frames".into(), json!(open.frames));
                        map.insert("layout".into(), json!(open.pass.name()));
                        surface_kind(map, open, &self.open);
                        let warnings: Vec<Json> = crate::duplicate_ids(node)
                            .into_iter()
                            .map(|(id, paths)| json!({"code": "W0015", "id": id, "paths": paths}))
                            .collect();
                        if !warnings.is_empty() {
                            map.insert("warnings".into(), json!(warnings));
                        }
                    }
                    surfaces.insert(name, scene);
                }
            }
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
    fn find(&self, params: &Json) -> Result<Json, RpcError> {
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
        if let Some(only) = only {
            if !self.open.iter().any(|open| open.name == only && open.last.is_some()) {
                return Err(invalid(format!("no open surface `{only}`")));
            }
        }
        let criteria = Criteria { kind, text, id };
        let mut matches = Vec::new();
        for open in &self.open {
            let Some((node, _)) = &open.last else {
                continue;
            };
            if only.is_some_and(|only| only != open.name) {
                continue;
            }
            criteria.search(node, self.facts_at_scope(open.scope), "0", &open.name, &mut matches);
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
        json!({
            "generation": self.reload.generation,
            "pending": self.reload.pending.get(),
            "ok": self.reload.failed.is_none(),
            "diagnostics": diagnostics,
            "ms": self.reload.ms,
            "compiled": self.reload.compiled,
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

    /// `screenshot {surface, node?}`: the frame of the surface, or the part of it that the node covers (ADR 0031).
    fn screenshot(&mut self, params: &Json) -> Result<Json, RpcError> {
        if let Some(error) = self.render_error() {
            return Err(diagnostic(error.code(), error.message()));
        }
        let index = self.open_index(str_param(params, "surface")?)?;
        if let Err(error) = frame_of(&mut self.open[index], &mut self.fonts) {
            return Err(diagnostic(error.code(), error.message()));
        }
        let open = &self.open[index];
        let root = &open.last.as_ref().ok_or_else(|| invalid("the surface has no frame yet"))?.0;
        let frame = open.frame.as_ref().ok_or_else(|| invalid("the surface has no frame yet"))?;
        let scale = open.desc.scale;
        let image = match params.get("node") {
            None => frame.clone(),
            Some(path) => {
                let path = path.as_str().ok_or_else(|| invalid("`node` must be a string"))?;
                let b = node_at(root, path)?.painted;
                let pixel = |v: f32| (v * scale).round().max(0.0) as u32;
                crop(frame, pixel(b.x), pixel(b.y), pixel(b.w), pixel(b.h))
                    .ok_or_else(|| invalid(format!("the node `{path}` has no area on the surface")))?
            }
        };
        let png = image.encode_png().map_err(|e| invalid(format!("cannot encode the screenshot: {e}")))?;
        Ok(json!({"png": base64(&png), "w": image.width, "h": image.height}))
    }

    /// A pointer event of the backend on the open surface `id` (ADR 0032, SPEC 11.4): the same as a `pointer` request at
    /// that point, and as the shell does for each of them in order. A surface that has no frame yet, or is not open, does
    /// nothing; a panic in a handler is reported and the run goes on.
    pub(crate) fn pointer_event(&mut self, id: SurfaceId, action: PointerAction, x: f32, y: f32) {
        let Some(index) = self.open.iter().position(|open| open.id == id) else {
            return;
        };
        let at = (action != PointerAction::Leave).then_some((x, y));
        let _ = self.drive_pointer(index, action, at);
    }

    /// Feeds one pointer action into the open surface at `index` (SPEC 11.4, ADR 0033 point 5): the hover and the pressed
    /// node follow it. `at` is the point in logical pixels, or None to keep the last one (`down` and `up`). `up` over the
    /// pressed node runs its handler, so a click is a `down` and an `up`. The result is the new pointer state, the damage
    /// is marked, and the handler's error is returned. The caller settles and renders.
    fn drive_pointer(
        &mut self,
        index: usize,
        action: PointerAction,
        at: Option<(f32, f32)>,
    ) -> Result<(Pointer, Option<String>, Vec<String>), RpcError> {
        let root = self.open[index].last.as_ref().ok_or_else(|| invalid("the surface has no frame yet"))?.0.clone();
        let before = self.open[index].pointer.clone();
        if action == PointerAction::Down {
            // A press outside a grabbing popup dismisses it and is consumed, as a Wayland grab does (#118).
            let (dismissed, dismissal) = self.dismiss_outside(index);
            dismissal?;
            if !dismissed.is_empty() {
                return Ok((before, None, dismissed));
            }
        }
        let mut pointer = before.clone();
        let mut clicked = None;
        let mut handler_to_run = None;
        let mut focus_to_set = None;
        match action {
            PointerAction::Leave => pointer = Pointer::default(),
            PointerAction::Move | PointerAction::Down | PointerAction::Up => {
                if let Some((x, y)) = at {
                    pointer.at = Some((x, y));
                    pointer.hovered = pointed_at(&root, x, y);
                }
                match action {
                    PointerAction::Down => pointer.pressed = pointer.at.and_then(|(x, y)| pressed_at(&root, x, y)),
                    PointerAction::Up => {
                        if let Some(path) = pointer.pressed.take() {
                            if let (Ok(node), Some((x, y))) = (node_at(&root, &path), pointer.at) {
                                if contains(node.painted, x, y) {
                                    focus_to_set = Some(focus_at(&root, x, y));
                                    if let Some(value) = handler(node, self.facts_at(index)) {
                                        handler_to_run = Some(value);
                                        clicked = Some(path);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(focus) = focus_to_set {
            self.set_focus(index, focus);
        }
        let scope = self.open[index].scope;
        if restyles(&root, "0", &before, &pointer) {
            self.tree.damage(scope);
        }
        self.open[index].pointer = pointer.clone();
        let hover = self.run_hover(index, &root, &before.hovered, &pointer.hovered);
        let clicking = match handler_to_run {
            Some(value) => self.run_handler(&value),
            None => Ok(()),
        };
        hover?;
        clicking?;
        Ok((pointer, clicked, Vec::new()))
    }

    /// Calls the `on_hover` handlers for a change of the hovered paths (#117): the nodes the pointer left are called with
    /// `false`, deepest first, then the nodes it entered are called with `true`, from the root down. Each call is a
    /// transaction (`run_closure`); a panic does not stop the other calls, and the first error is returned. A path that is
    /// not in `root`, or a node that is exiting, is skipped.
    fn run_hover(&mut self, index: usize, root: &Node, before: &[String], after: &[String]) -> Result<(), RpcError> {
        let left = before.iter().rev().filter(|path| !has(after, path)).map(|path| (path.clone(), false));
        let entered = after.iter().filter(|path| !has(before, path)).map(|path| (path.clone(), true));
        let calls: Vec<(String, bool)> = left.chain(entered).collect();
        // The handlers are taken before any of them runs: they are read from the tree the calls are made on.
        let values: Vec<(Owned, bool)> = calls
            .into_iter()
            .filter_map(|(path, hovered)| {
                let node = node_at(root, &path).ok().filter(|node| !node.exiting)?;
                hover_handler(node, self.facts_at(index)).map(|value| (value, hovered))
            })
            .collect();
        let mut first = Ok(());
        for (value, hovered) in values {
            if let Err(error) = self.run_closure(&value, vec![owned_bool(hovered)]) {
                if first.is_ok() {
                    first = Err(error);
                }
            }
        }
        first
    }

    /// `click {surface, x, y}` or `{surface, node}`: runs the handler of the topmost node at the point, or of the node
    /// (ADR 0031). The result is the index path of the node whose handler ran, or null.
    fn click(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let index = self.open_index(str_param(params, "surface")?)?;
        let root = self.open[index].last.as_ref().ok_or_else(|| invalid("the surface has no frame yet"))?.0.clone();
        let (dismissed, dismissal) = self.dismiss_outside(index);
        dismissal?;
        if !dismissed.is_empty() {
            return Ok(with_dismissed(json!({"clicked": null}), dismissed));
        }
        let (target, focus) = match params.get("node") {
            Some(path) => {
                let path = path.as_str().ok_or_else(|| invalid("`node` must be a string"))?;
                let target =
                    handler(node_at(&root, path)?, self.facts_at(index)).map(|value| (path.to_string(), value));
                (target, focus_from(&root, path))
            }
            None => {
                let (x, y) = (num_param(params, "x")?, num_param(params, "y")?);
                let mut found = None;
                hit(&root, self.facts_at(index), "0", x as f32, y as f32, &mut found);
                (found, focus_at(&root, x as f32, y as f32))
            }
        };
        self.set_focus(index, focus);
        let Some((path, value)) = target else {
            return Ok(json!({"clicked": null}));
        };
        self.run_handler(&value)?;
        Ok(json!({"clicked": path}))
    }

    /// `key {surface, key, text?, mods?}` (#115): delivers a key press to the surface, as the keyboard would (see
    /// `deliver_key`). `key` is the xkb keysym name (`Escape`, `Down`, `a`); `text` is what the key produces (default empty);
    /// `mods` is a comma list of `ctrl`, `alt`, `shift` and `super` (E0033 for another name). The result is the path of the
    /// node that handled the key (null when none did) and the path of the focused node (null for the surface root).
    fn key(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let index = self.open_index(str_param(params, "surface")?)?;
        let name = str_param(params, "key")?;
        if name.is_empty() {
            return Err(invalid("`key` must not be empty"));
        }
        let text = match params.get("text") {
            Some(text) => text.as_str().ok_or_else(|| invalid("`text` must be a string"))?,
            None => "",
        };
        let mut press = KeyPress { name: name.to_string(), text: text.to_string(), ..KeyPress::default() };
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
        let (handled_by, focused, dismissed) = self.key_press(index, &press)?;
        let mut reply = json!({"handled_by": handled_by, "focused": focused});
        if let Some(dismissed) = dismissed {
            reply["dismissed"] = json!(dismissed);
        }
        Ok(reply)
    }

    /// A key press of the keyboard focus of the backend on the open surface `id` (#116, ADR 0071): the same as a `key`
    /// request, and as the shell applies it between two iterations of the loop. A surface that is not open does nothing; a
    /// panic in a handler is reported and the run goes on.
    pub(crate) fn key_event(&mut self, id: SurfaceId, press: &KeyPress) {
        let Some(index) = self.open.iter().position(|open| open.id == id) else {
            return;
        };
        let _ = self.key_press(index, press);
    }

    /// Delivers `press` to the open surface at `index` (#115, #118): `deliver_key`, then `Escape` that no handler took
    /// dismisses a popup with an `on_dismiss`. The result is the handling path, the focused path and the dismissed popup.
    fn key_press(&mut self, index: usize, press: &KeyPress) -> Result<KeyOutcome, RpcError> {
        let (handled_by, focused) = self.deliver_key(index, press)?;
        let dismissed = if handled_by.is_none() && press.name == "Escape" { self.dismiss_escape(index)? } else { None };
        Ok((handled_by, focused, dismissed))
    }

    /// `pointer {surface, x, y | node, action}` with `action` `move`, `down`, `up` or `leave` (SPEC 11.4, ADR 0033 point 5):
    /// drives the hover and pressed state of the surface. `down` presses the node `pointer_position` names; `up` over the
    /// pressed node runs its handler, as `click` does. The result is the hovered paths, the pressed path and the clicked path.
    fn pointer(&mut self, params: &Json) -> Result<Json, RpcError> {
        self.check_revision(params)?;
        let index = self.open_index(str_param(params, "surface")?)?;
        let action = str_param(params, "action")?;
        if !matches!(action, "move" | "down" | "up" | "leave") {
            return Err(invalid(format!("unknown pointer action `{action}`")));
        }
        let action = match action {
            "move" => PointerAction::Move,
            "down" => PointerAction::Down,
            "up" => PointerAction::Up,
            _ => PointerAction::Leave,
        };
        let at = match action {
            PointerAction::Leave => None,
            _ => {
                let root =
                    self.open[index].last.as_ref().ok_or_else(|| invalid("the surface has no frame yet"))?.0.clone();
                pointer_position(params, &root, action)?
            }
        };
        let (pointer, clicked, dismissed) = self.drive_pointer(index, action, at)?;
        let reply = json!({"hovered": pointer.hovered, "pressed": pointer.pressed, "clicked": clicked});
        Ok(with_dismissed(reply, dismissed))
    }

    /// The surfaces from `id` up to its root, `id` first (#118).
    pub(crate) fn ancestry(&self, id: SurfaceId) -> Vec<SurfaceId> {
        let mut chain = vec![id];
        loop {
            let parent = self.open.iter().find(|open| open.id == *chain.last().expect("the chain has an id"));
            match parent.map(|open| &open.kind) {
                Some(SurfaceKind::Popup { parent, .. } | SurfaceKind::Panel { parent, .. }) => chain.push(*parent),
                _ => return chain,
            }
        }
    }

    /// An outside press on the surface at `index` (#118): every open popup that grabs, and is neither that surface nor one
    /// of its ancestors, is dismissed, the deepest first (a popup's children before it). Each `on_dismiss` runs once; a panic
    /// does not stop the others. Returns the names of the dismissed popups in call order, and the first error.
    fn dismiss_outside(&mut self, index: usize) -> (Vec<String>, Result<(), RpcError>) {
        let ancestors = self.ancestry(self.open[index].id);
        let candidates: Vec<usize> = self
            .open
            .iter()
            .enumerate()
            .filter(|(_, open)| can_dismiss(open) && !ancestors.contains(&open.id))
            .map(|(at, _)| at)
            .collect();
        self.dismiss(candidates)
    }

    /// Runs the dismissal of the open popups at `candidates` (indices of `open`) (#118, #119): the deepest first, each
    /// `on_dismiss` once and as its own transaction. A panic does not stop the others. Shared by a press outside and by the
    /// compositor's `popup_done`. Returns the names of the dismissed popups in call order, and the first error.
    pub(crate) fn dismiss(&mut self, candidates: Vec<usize>) -> (Vec<String>, Result<(), RpcError>) {
        let mut candidates: Vec<(usize, usize)> =
            candidates.into_iter().map(|at| (self.ancestry(self.open[at].id).len(), at)).collect();
        candidates.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
        let mut dismissed = Vec::new();
        let mut first = Ok(());
        for (_, at) in candidates {
            let Some(value) =
                self.open[at].last.as_ref().and_then(|(node, _)| dismiss_handler(node, self.facts_at(at)))
            else {
                continue;
            };
            dismissed.push(self.open[at].name.clone());
            if let Err(error) = self.run_closure(&value, Vec::new()) {
                if first.is_ok() {
                    first = Err(error);
                }
            }
        }
        (dismissed, first)
    }

    /// `Escape` that no handler took on the surface at `index` (#118): a popup with an `on_dismiss` runs it. Returns the name
    /// of the popup dismissed, or None.
    fn dismiss_escape(&mut self, index: usize) -> Result<Option<String>, RpcError> {
        if !can_dismiss(&self.open[index]) {
            return Ok(None);
        }
        let Some(value) =
            self.open[index].last.as_ref().and_then(|(node, _)| dismiss_handler(node, self.facts_at(index)))
        else {
            return Ok(None);
        };
        let name = self.open[index].name.clone();
        self.run_closure(&value, Vec::new())?;
        Ok(Some(name))
    }

    /// The index of the open surface named `name` in `open` (`bar-OUTPUT`).
    fn open_index(&self, name: &str) -> Result<usize, RpcError> {
        self.open.iter().position(|open| open.name == name).ok_or_else(|| invalid(format!("no open surface `{name}`")))
    }

    /// Sets the focus of the open surface at `index` (#115). A change damages the surface, so its next frame shows it.
    fn set_focus(&mut self, index: usize, focus: Option<Arc<str>>) {
        if self.open[index].focus != focus {
            self.open[index].focus = focus;
            let scope = self.open[index].scope;
            self.tree.damage(scope);
        }
    }

    /// Delivers a key to the open surface at `index` (#115): it starts at the focused node, or at the root when none is
    /// focused, and bubbles to the root. Each node on the way that has `on_key` is called with the record; `true` stops
    /// the bubble. A panic stops it too (it is an error). Leaving nodes are skipped. The result is the path of the node
    /// that handled the key and the path of the focused node.
    fn deliver_key(&mut self, index: usize, press: &KeyPress) -> Result<(Option<String>, Option<String>), RpcError> {
        let root = self.open[index].last.as_ref().ok_or_else(|| invalid("the surface has no frame yet"))?.0.clone();
        let focused = self.open[index].focus.as_deref().and_then(|ident| path_of_ident(&root, "0", ident));
        let start = focused.clone().unwrap_or_else(|| root_element(&root));
        for path in chain(&start).into_iter().rev() {
            let node = node_at(&root, &path)?;
            if node.exiting {
                continue;
            }
            let Some(value) = key_handler(node, self.facts_at(index)) else {
                continue;
            };
            let handled = self.run_closure(&value, vec![key_record(press)])?;
            if handled.words()[0] != 0 {
                return Ok((Some(path), focused));
            }
        }
        Ok((None, focused))
    }

    /// Runs a handler as a transaction (ADR 0009, ADR 0031): if it panics, its writes to state are undone, the panic is
    /// reported, and the error goes back to the client. Actions it has already made are not undone.
    fn run_handler(&mut self, value: &Owned) -> Result<(), RpcError> {
        self.run_closure(value, Vec::new()).map(|_| ())
    }

    /// Runs a closure with `args` as a transaction, as `run_handler` does, and returns its result (#115).
    fn run_closure(&mut self, value: &Owned, args: Vec<Owned>) -> Result<Owned, RpcError> {
        // Where the handler is written, for the stack of a panic: found through the session's evaluator (a JIT closure is not
        // a function index of the program, ADR 0049).
        let session = self.tree.runtime().session();
        let span = session.body_span(value).expect("a handler is a closure or a function");
        session.begin_writes();
        match session.call_closure(ROOT_OWNER, value, args, span) {
            Ok(result) => {
                session.commit_writes();
                Ok(result)
            }
            Err(panic) => {
                session.rollback_writes();
                self.report(&panic);
                Err(panic_error(&panic))
            }
        }
    }

    fn report(&mut self, panic: &Panic) {
        if let Some(report) = self.reporter.as_mut() {
            report(panic);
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
            (None, Some(Json::Bool(true))) => self.settle_transitions()?,
            _ => return Err(invalid("`clock.advance` takes `by` or `settle: true`, one of them")),
        };
        Ok(json!({"advanced": advanced}))
    }

    /// `wait {timeout?}` on a fake clock (#122): steps frames of `FRAME_MS` (the timers due on the way run) until the shell is
    /// idle. The reply is the fake time that passed; E0035 once `timeout` of fake time has passed without it.
    fn wait_fake(&mut self, params: &Json) -> Result<Json, RpcError> {
        let timeout = wait_timeout(params)?;
        let start = self.tree.runtime().now_ms();
        loop {
            let elapsed = self.tree.runtime().now_ms() - start;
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
        let target = self.tree.runtime().now_ms().saturating_add(ms);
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
        let start = self.tree.runtime().now_ms();
        while self.open.iter().any(|open| open.motion.is_running()) {
            if self.tree.runtime().now_ms() - start >= SETTLE_LIMIT_MS {
                return Err(diagnostic("E0032", "the animations did not settle within 60 s".into()));
            }
            self.advance_frames(FRAME_MS)?;
        }
        Ok(self.tree.runtime().now_ms() - start)
    }

    /// Moves the fake clock to `time` (running the timers due on the way) and reports the panics of the callbacks.
    fn move_clock(&mut self, time: i64) -> Result<(), RpcError> {
        let runtime = self.tree.runtime();
        let delta = time - runtime.now_ms();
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

    /// `fake.log {service}`: the actions the fake of the service recorded so far, as an array (ADR 0031).
    fn fake_log(&mut self, params: &Json) -> Result<Json, RpcError> {
        let service = str_param(params, "service")?;
        let lines = self
            .tree
            .runtime()
            .fake_log(service)
            .ok_or_else(|| diagnostic("E0010", format!("there is no fake for the service `{service}`")))?;
        Ok(Json::Array(lines.iter().filter_map(|line| serde_json::from_str(line).ok()).collect()))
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
}
