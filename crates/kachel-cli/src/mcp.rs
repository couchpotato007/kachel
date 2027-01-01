//! `kachel mcp` (M5-16, #123, ADR 0074): a Model Context Protocol server over stdio. Its tools are the methods of the inspector
//! socket (ADR 0031), one to one, so an agent drives a shell the way `kachel inspect` does.
//!
//! `--attach PID` (or `--socket PATH`, or no argument) serves a running shell: the socket is looked up at every tool call, so
//! the server starts without a shell and survives a restart of it. `--headless PATH` starts `kachel run --headless` as a child
//! process and serves it; the child dies with the server.
//!
//! The protocol is written by hand on `serde_json`, one message per line, in two eras (ADR 0074): a request whose `params._meta`
//! names a protocol version is modern (`2026-07-28`), any other request is legacy (`2025-11-25`, `2025-06-18`).

use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};

use crate::cli::{McpArgs, McpBackend};
use clap::error::ErrorKind;
use std::time::{Duration, Instant};

use serde_json::{json, Value as Json};

use crate::inspect::{call, resolve_socket, Failure, RECORD_PATIENCE_MS};

/// The one protocol version of the modern era.
const MODERN: &str = "2026-07-28";
/// Every version the server speaks, newest first.
const SUPPORTED: [&str; 3] = ["2026-07-28", "2025-11-25", "2025-06-18"];
/// The legacy versions that `initialize` answers with the client's own version; any other gets `2025-11-25`.
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
const TTL_MS: u64 = 3_600_000;
/// The `timeout` a `wait` takes when it has none (ms), as the shell's default (#122).
const WAIT_DEFAULT_MS: u64 = 5_000;
/// How long the headless shell may take to open its socket (the program's first surface).
const SHELL_START: Duration = Duration::from_secs(60);

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

/// Sent in `initialize`, `server/discover` (at most six lines).
const INSTRUCTIONS: &str = "Drives a Kachel shell through its inspector: `tree` and `find` read its nodes, `click`, `pointer` and \
`key` act on them, `clock_advance` and `wait` move time, `screenshot` returns a PNG.\n\
The workflow: `find` the node, then `click` it with the `revision` that `find` returned, then `wait`, then `screenshot`.\n\
A `revision` that is out of date is refused with E0034: read the tree again.\n\
`kachel doc guide inspector` has the details.";

/// One tool: the inspector method it calls, its description and its input properties (`required` of them, if any).
struct Tool {
    method: &'static str,
    description: &'static str,
    properties: fn() -> Json,
    required: &'static [&'static str],
}

impl Tool {
    /// The tool name: the method with `.` replaced by `_` (the Claude API allows no dot in a tool name, ADR 0074).
    fn name(&self) -> String {
        self.method.replace('.', "_")
    }

    fn describe(&self) -> Json {
        let mut schema = json!({
            "type": "object",
            "properties": (self.properties)(),
            "additionalProperties": false,
        });
        if !self.required.is_empty() {
            schema["required"] = json!(self.required);
        }
        json!({"name": self.name(), "description": self.description, "inputSchema": schema})
    }
}

fn prop(kind: &str, description: &str) -> Json {
    json!({"type": kind, "description": description})
}

fn surface_prop() -> Json {
    prop("string", "The name of the open surface, such as `bar-DP-1`.")
}

fn node_prop() -> Json {
    prop("string", "The node path: `0` is the surface root, each further segment an index into the children (`0/2/1`). `#ID` is the one node with this `id`.")
}

fn revision_prop() -> Json {
    prop("integer", "The revision that `tree` or `find` returned. A different current revision is refused with E0034.")
}

fn point_props(mut properties: Json) -> Json {
    properties["x"] =
        prop("number", "The x of the point in logical pixels of the surface. Give `x` and `y`, or `node`.");
    properties["y"] =
        prop("number", "The y of the point in logical pixels of the surface. Give `x` and `y`, or `node`.");
    properties["node"] = node_prop();
    properties["revision"] = revision_prop();
    properties
}

fn tree_props() -> Json {
    json!({"surface": prop("string", "Only this surface, when given; all open surfaces otherwise.")})
}

fn find_props() -> Json {
    json!({
        "surface": prop("string", "Only this surface, when given; all open surfaces otherwise."),
        "type": prop("string", "The node type as the scene writes it, such as `Text`."),
        "text": prop("string", "A part of the node's `text` prop (case sensitive)."),
        "id": prop("string", "The node's `id`."),
    })
}

fn state_get_props() -> Json {
    json!({"path": prop("string", "The component path of the component whose state is read (ADR 0024).")})
}

fn state_set_props() -> Json {
    json!({
        "path": prop("string", "The component path of the component whose state is written (ADR 0024)."),
        "name": prop("string", "The name of the state variable."),
        "value": {"description": "The new value, as JSON."},
    })
}

fn screenshot_props() -> Json {
    json!({
        "surface": surface_prop(),
        "node": prop("string", "Only the part of the surface that this node covers; the whole surface when absent."),
    })
}

/// The parameters of `record`: the action it does (`do`) with the parameters of that action, `frames`, `for` and `png`.
fn record_props() -> Json {
    json!({
        "do": {"type": "string", "enum": ["click", "key", "pointer", "scroll", "state.set", "type", "window"], "description": "The action to record. Without it the motion that already runs is recorded."},
        "frames": prop("integer", "The frames of the film strip, from 2 to 48. 12 when absent."),
        "for": {"type": ["string", "integer"], "description": "Records this long instead of until rest: `150ms`, `2s` (at most 60 s), or whole ms. Needed for a shader that reads the time, which never rests."},
        "png": prop("boolean", "false leaves out the film strip image, so the answer is the course only. True when absent."),
        "surface": surface_prop(),
        "node": node_prop(),
        "x": prop("number", "The x of a click or pointer action, in logical pixels of the surface, when `node` is absent."),
        "y": prop("number", "The y of a click or pointer action, in logical pixels of the surface, when `node` is absent."),
        "action": {"type": "string", "enum": ["move", "down", "up", "leave", "close", "resize"], "description": "The action of `do=pointer` (move, down, up, leave) or `do=window` (close, resize)."},
        "dx": prop("number", "The horizontal way of a `do=scroll` in logical pixels, positive towards the end."),
        "dy": prop("number", "The vertical way of a `do=scroll` in logical pixels, positive towards the end."),
        "width": prop("integer", "The new width of `do=window action=resize`."),
        "height": prop("integer", "The new height of `do=window action=resize`."),
        "key": prop("string", "The xkb keysym name of `do=key`, such as `Escape` or `a`."),
        "text": prop("string", "The text the key of `do=key` produces, or the text that `do=type` types into the focused field."),
        "mods": prop("string", "A comma list of the modifiers `ctrl`, `alt`, `shift` and `super` for `do=key`."),
        "path": prop("string", "The path of the instance of `do=state.set`."),
        "name": prop("string", "The name of the `state` of `do=state.set`."),
        "value": {"description": "The JSON value that `do=state.set` gives the state."},
        "revision": revision_prop(),
    })
}

fn button_prop() -> Json {
    json!({"type": "string", "enum": ["left", "right", "middle"], "description": "The mouse button; `left` without it."})
}

fn click_props() -> Json {
    point_props(json!({"surface": surface_prop(), "button": button_prop()}))
}

fn pointer_props() -> Json {
    point_props(json!({
        "surface": surface_prop(),
        "action": {"type": "string", "enum": ["move", "down", "up", "leave"], "description": "The pointer action. `up` over the pressed node runs its handler, as `click` does."},
        "button": button_prop(),
    }))
}

fn scroll_props() -> Json {
    let mut properties = point_props(json!({"surface": surface_prop()}));
    properties["dx"] =
        prop("number", "The horizontal way in logical pixels, positive towards the end. Give `dx` or `dy`.");
    properties["dy"] =
        prop("number", "The vertical way in logical pixels, positive towards the end. Give `dx` or `dy`.");
    properties
}

fn key_props() -> Json {
    json!({
        "surface": surface_prop(),
        "key": prop("string", "The xkb keysym name, such as `Escape`, `Down` or `a`."),
        "text": prop("string", "The text the key produces (empty when absent)."),
        "mods": prop("string", "A comma list of the modifiers `ctrl`, `alt`, `shift` and `super`."),
        "repeat": prop("boolean", "A key the keyboard repeats while held: it moves the focus and reaches `on_key`, but does not click or dismiss."),
        "revision": revision_prop(),
    })
}

fn type_props() -> Json {
    json!({
        "surface": surface_prop(),
        "text": prop("string", "The text to type, at least one character, with no control character. Each grapheme cluster is one key press."),
        "revision": revision_prop(),
    })
}

fn window_props() -> Json {
    json!({
        "surface": prop("string", "The name of the open window, such as `window-1`."),
        "action": {"type": "string", "enum": ["close", "resize"], "description": "`close` asks the window to close, so its `on_close` runs. `resize` gives it `width` and `height`."},
        "width": prop("integer", "The new width in logical pixels, for `resize`."),
        "height": prop("integer", "The new height in logical pixels, for `resize`."),
        "revision": revision_prop(),
    })
}

fn clock_props() -> Json {
    json!({
        "by": prop("integer", "The milliseconds to advance the fake clock by (not negative). Give `by` or `settle`, one of them."),
        "settle": {"type": "boolean", "const": true, "description": "Steps frames until no transition runs. Give `by` or `settle`, one of them."},
    })
}

fn wait_props() -> Json {
    json!({"timeout": prop("integer", "The milliseconds to wait for the shell to become idle (default 5000).")})
}

fn logs_props() -> Json {
    json!({"since": prop("integer", "Only the entries whose `seq` is greater (the `next` of the last answer; 0 or absent for all).")})
}

fn no_props() -> Json {
    json!({})
}

fn clipboard_props() -> Json {
    json!({"text": prop("string", "The text the clipboard of the run is set to; it may be empty.")})
}

fn fake_log_props() -> Json {
    json!({
        "service": prop("string", "The service of the fake: `niri`, `fs`, `dbus`, `audio`, `brightness`, `clipboard` or `lock`."),
        "match": prop("string", "Only the entries whose JSON line contains this text (case-sensitive); all when absent."),
    })
}

/// The tools, in the order `tools/list` gives them.
const TOOLS: &[Tool] = &[
    Tool {
        method: "tree",
        description: "The scene of each open surface (node types, bounds, text, ids), with the `revision` that the actions name.",
        properties: tree_props,
        required: &[],
    },
    Tool {
        method: "find",
        description: "The nodes that match `type`, `text` or `id` (at least one), with their surface, node path and the `revision`.",
        properties: find_props,
        required: &[],
    },
    Tool {
        method: "state.get",
        description: "The `state` and `derived` values of the component or package at `path` (`main`: the root).",
        properties: state_get_props,
        required: &["path"],
    },
    Tool {
        method: "state.set",
        description: "Writes one state variable of the component or package at `path`, as `--state` does.",
        properties: state_set_props,
        required: &["path", "name", "value"],
    },
    Tool {
        method: "screenshot",
        description: "A PNG of the last frame of `surface`, or of the part that `node` covers. The image is returned as image content.",
        properties: screenshot_props,
        required: &["surface"],
    },
    Tool {
        method: "record",
        description: "Records a motion over time on a fake clock: does `do` (a click, key, pointer, scroll, state.set, type or window with its own parameters) or \
            records the motion that already runs, until it rests or for `for`. Answers the course, the list of the elements that change \
            (their position, size, opacity and gliding shader or effect arguments at each frame), and a film strip image of the frames. \
            Use it instead of `screenshot` to check an animation: `screenshot` shows one moment. Needs a shell run with `--fake time=FILE`.",
        properties: record_props,
        required: &[],
    },
    Tool {
        method: "click",
        description: "Runs the `on_click` of the topmost node at `x`, `y`, or of `node`; with `button`, its `on_right_click` or `on_middle_click`. Answers the clicked node path, or null.",
        properties: click_props,
        required: &["surface"],
    },
    Tool {
        method: "pointer",
        description: "Drives hover and press with `action` (move, down, up, leave). Answers the hovered paths, the pressed path and the clicked path.",
        properties: pointer_props,
        required: &["surface", "action"],
    },
    Tool {
        method: "scroll",
        description: "Scrolls with the wheel at the point, by `dx` and `dy` in logical pixels, positive towards the end. On the way up from the point, the first `Scroll` that can still move or element with an `on_wheel` takes all of it. Answers the path and new offset of the `Scroll` that moved, or null, and the hovered paths. Needs `dx` or `dy`.",
        properties: scroll_props,
        required: &["surface"],
    },
    Tool {
        method: "key",
        description: "Delivers a key press to the surface, as the keyboard would. Answers the node that handled it and the focused node. Enter and Space click the focused node; Tab moves the focus.",
        properties: key_props,
        required: &["surface", "key"],
    },
    Tool {
        method: "type",
        description: "Types `text` into the focused `TextField` of the surface, one key press per grapheme cluster, each answered by the program before the next. Answers the field's text and its cursor in clusters. Refused when no field has the focus (click the field or send Tab first), and for a control character: send Return or Tab with `key`.",
        properties: type_props,
        required: &["surface", "text"],
    },
    Tool {
        method: "clipboard.get",
        description: "The text of the clipboard of the run: `text` is null when it holds none. Refused with E0043 on a \
                      display, where the clipboard belongs to the user.",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "clipboard.set",
        description: "Sets the clipboard of the run to `text`, so that a `Ctrl+V` in a `TextField` pastes it. \
                      Refused with E0043 on a display, where the clipboard belongs to the user.",
        properties: clipboard_props,
        required: &["text"],
    },
    Tool {
        method: "clipboard.history",
        description: "The history of `kachel/clipboard` in the run: `recording` is false when the program does not use the package or no `--fake clipboard=FILE` answers; `total` is the bytes in all; `entries` are newest first, with `id`, `kind` (`text` or `picture`), `size` in bytes, `text`, and `width` and `height` in pixels.",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "lock.status",
        description: "The state of the lock of `kachel lock`: `locked` is true, `checking` whether a check runs, `refusals` the \
                      refusals so far and `last` the text of the last one (null before the first). E0518 in a program that \
                      does not run as a lock.",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "window",
        description: "Does to a `Window` what the compositor does: asks it to close, or resizes it. `asked` is false for a window that is closing already. `resize` works headless only (E0042).",
        properties: window_props,
        required: &["surface", "action"],
    },
    Tool {
        method: "clock.advance",
        description: "Moves the fake clock forward by `by` ms, or until the transitions settle with `settle`. E0014 on a real clock.",
        properties: clock_props,
        required: &[],
    },
    Tool {
        method: "wait",
        description: "Waits until the shell is idle: no animation runs and no timer is due. E0035 after `timeout` ms.",
        properties: wait_props,
        required: &[],
    },
    Tool {
        method: "logs",
        description: "The log entries after `since` (`seq`, `time`, `stream` out or err, `text`) and `next`, the `since` for the next call.",
        properties: logs_props,
        required: &[],
    },
    Tool {
        method: "reload",
        description: "Runs a hot reload now, even when no file changed. Answers the reload status, with the timing only in a later `reload_status`; `ok` is false with the diagnostics when the project does not check.",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "reload.status",
        description: "The reload status: the generation, whether changes wait, whether the last reload was ok, its diagnostics and its timing (`ms`, from the start of the reload to the first frame of the new program). `change` is the state of the change to compiled code, as `backend` gives it, and `compiled` the instances that change compiled (null while it runs, and before the first reload).",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "backend",
        description: "The engine the code runs on (`running`: `interpreter` or `jit`) and the state of the change to compiled code (`change`: `none`, `compiling`, `done`, `refused` or `failed`). `instances` is the number the change compiled, and `reason` the diagnostic of a refused or failed change, or null.",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "backend.change",
        description: "Asks for the change to compiled code now, when the shell starts on the interpreter and waits for the ask (`KACHEL_CHANGE_AT=ask`). Answers the state as it is at once, as `backend` does; without `ask` nothing happens.",
        properties: no_props,
        required: &[],
    },
    Tool {
        method: "fake.log",
        description: "The actions that the fake of `service` (`niri`, `fs`, `dbus`, `audio`, `brightness`, `keyboard`, `clipboard` or `lock`) recorded so far, or with `match` those containing its text. E0010 when the run has no fake of that service.",
        properties: fake_log_props,
        required: &["service"],
    },
];

/// A protocol error: the JSON-RPC code, its message and optional `data`.
struct Rpc {
    code: i64,
    message: String,
    data: Option<Json>,
}

impl Rpc {
    fn invalid_params(message: impl Into<String>) -> Rpc {
        Rpc { code: INVALID_PARAMS, message: message.into(), data: None }
    }
}

/// The shell of `--headless`: a child `kachel run --headless` with its inspector socket. It is killed and reaped, and its
/// socket file removed, when the server ends (ADR 0074).
struct HeadlessShell {
    child: Child,
    socket: PathBuf,
}

impl Drop for HeadlessShell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.socket);
    }
}

/// Where the tool calls go: a running shell, found at each call, or the headless child.
enum Link {
    Attach { socket: Option<PathBuf>, pid: Option<u32> },
    Headless(HeadlessShell),
}

/// The options of `--headless`, as the child `run` takes them.
struct Headless {
    program: String,
    backend: Option<String>,
    fakes: Vec<String>,
    fake_log: Option<String>,
    no_reload: bool,
}

/// `kachel mcp [--attach PID | --socket PATH]` or `kachel mcp --headless PATH [...]` (ADR 0074). Runs until stdin ends.
pub fn mcp_command(args: McpArgs) -> ExitCode {
    let attach = args.attach;
    let socket = args.socket;
    let headless_path = args.headless;
    let backend = args.backend.map(|backend| match backend {
        McpBackend::Interp => "interp".to_string(),
        McpBackend::Jit => "jit".to_string(),
    });
    let mut options = Headless {
        program: String::new(),
        backend,
        fakes: args.fake,
        fake_log: args.fake_log,
        no_reload: args.no_reload,
    };
    let headless_only =
        options.backend.is_some() || !options.fakes.is_empty() || options.fake_log.is_some() || options.no_reload;
    let attach_given = attach.is_some() || socket.is_some();
    // The two modes do not mix: `--headless` starts its own shell, `--attach` or `--socket` names one shell at most.
    if headless_path.is_some() && attach_given {
        let message = "`--headless` starts a shell of its own: `--attach` and `--socket` cannot be given with it";
        return crate::cli::usage("mcp", ErrorKind::ArgumentConflict, message);
    }
    if headless_path.is_none() && headless_only {
        let message = "`--backend`, `--fake`, `--fake-log` and `--no-reload` need `--headless PATH`";
        return crate::cli::usage("mcp", ErrorKind::MissingRequiredArgument, message);
    }
    let link = match headless_path {
        Some(path) => {
            options.program = path;
            match start_headless(&options) {
                Ok(shell) => Link::Headless(shell),
                Err(code) => return code,
            }
        }
        None => Link::Attach { socket, pid: attach },
    };
    serve(&link)
}

/// Starts the headless child and waits until its socket is there (E0011 when the program opens no surface, ADR 0074). A child
/// that exits first gives its exit code; its diagnostics are already on stderr.
fn start_headless(options: &Headless) -> Result<HeadlessShell, ExitCode> {
    let socket = match kachel_ui::default_socket(std::process::id()) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("error[E0015]: cannot create the inspector directory: {e}");
            return Err(ExitCode::from(1));
        }
    };
    let _ = fs::remove_file(&socket);
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("error[E0011]: cannot find the kachel program: {e}");
            return Err(ExitCode::from(1));
        }
    };
    let mut command = Command::new(exe);
    command.arg("run").arg("--headless").arg("--inspect-socket").arg(&socket);
    if let Some(backend) = &options.backend {
        command.arg(format!("--backend={backend}"));
    }
    for fake in &options.fakes {
        command.arg("--fake").arg(fake);
    }
    if let Some(file) = &options.fake_log {
        command.arg("--fake-log").arg(file);
    }
    if options.no_reload {
        command.arg("--no-reload");
    }
    command.arg(&options.program);
    // The child's stdout is this process's stderr: the protocol owns stdout, and a check error of the program is printed on
    // stdout by `run` (ADR 0074, a deviation from the work order that keeps its diagnostics visible).
    command.stdin(Stdio::null()).stdout(Stdio::from(io::stderr())).stderr(Stdio::inherit());
    // SAFETY: between fork and exec only prctl runs, which is async-signal-safe; it sets the signal that the kernel sends this
    // child when the server dies, so that no shell outlives a killed server.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("error[E0011]: cannot start the shell: {e}");
            return Err(ExitCode::from(1));
        }
    };
    let mut shell = HeadlessShell { child, socket: socket.clone() };
    let deadline = Instant::now() + SHELL_START;
    loop {
        // The file is there a moment before the shell listens on it, so a connection is what counts.
        if UnixStream::connect(&socket).is_ok() {
            return Ok(shell);
        }
        match shell.child.try_wait() {
            Ok(Some(status)) if status.success() => {
                eprintln!("error[E0011]: the program opened no surface");
                return Err(ExitCode::from(1));
            }
            Ok(Some(status)) => return Err(ExitCode::from(status.code().unwrap_or(1) as u8)),
            Ok(None) => {}
            Err(e) => {
                eprintln!("error[E0011]: cannot wait for the shell: {e}");
                return Err(ExitCode::from(1));
            }
        }
        if Instant::now() >= deadline {
            eprintln!("error[E0011]: the program opened no surface within {} s", SHELL_START.as_secs());
            return Err(ExitCode::from(1));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The request loop: one line in, at most one line out, flushed (ADR 0074). Ends at EOF on stdin.
fn serve(link: &Link) -> ExitCode {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => return ExitCode::SUCCESS,
            Ok(_) => {}
            Err(e) => {
                eprintln!("error[E0024]: cannot read the requests: {e}");
                return ExitCode::from(1);
            }
        }
        if let Some(reply) = answer(link, &line) {
            if writeln!(output, "{reply}").and_then(|()| output.flush()).is_err() {
                return ExitCode::from(1);
            }
        }
    }
}

/// The answer to one line, or None for a notification and a blank line.
fn answer(link: &Link, line: &[u8]) -> Option<Json> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let message: Json = match serde_json::from_str(text) {
        Ok(message) => message,
        Err(e) => {
            return Some(failure(
                Json::Null,
                Rpc { code: PARSE_ERROR, message: format!("parse error: {e}"), data: None },
            ))
        }
    };
    let id = message.get("id").cloned();
    let Some(method) = message.get("method").and_then(Json::as_str) else {
        let rpc = Rpc { code: INVALID_REQUEST, message: "the message has no string `method`".into(), data: None };
        return Some(failure(id.unwrap_or(Json::Null), rpc));
    };
    // A message without `id` is a notification: it is never answered (JSON-RPC 2.0).
    let id = id?;
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let outcome = match params.get("_meta").and_then(|meta| meta.get(META_VERSION)) {
        Some(version) => modern(link, method, &params, version),
        None => legacy(link, method, &params),
    };
    Some(match outcome {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(rpc) => failure(id, rpc),
    })
}

fn failure(id: Json, rpc: Rpc) -> Json {
    let mut error = json!({"code": rpc.code, "message": rpc.message});
    if let Some(data) = rpc.data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

/// The modern era (`2026-07-28`): the version and the client capabilities are checked, and every result is complete.
fn modern(link: &Link, method: &str, params: &Json, version: &Json) -> Result<Json, Rpc> {
    if version.as_str() != Some(MODERN) {
        let data = json!({"supported": SUPPORTED, "requested": version});
        return Err(Rpc {
            code: UNSUPPORTED_VERSION,
            message: "Unsupported protocol version".into(),
            data: Some(data),
        });
    }
    if params["_meta"].get(META_CAPABILITIES).is_none() {
        return Err(Rpc::invalid_params(format!("the request has no `{META_CAPABILITIES}`")));
    }
    let mut result = match method {
        "server/discover" => json!({
            "supportedVersions": SUPPORTED,
            "capabilities": {"tools": {}},
            "instructions": INSTRUCTIONS,
            "ttlMs": TTL_MS,
            "cacheScope": "public",
        }),
        "tools/list" => json!({"tools": tool_list(), "ttlMs": TTL_MS, "cacheScope": "public"}),
        "tools/call" => call_tool(link, params)?,
        _ => return Err(no_method(method)),
    };
    result["resultType"] = json!("complete");
    result["_meta"] = json!({META_SERVER_INFO: server_info()});
    Ok(result)
}

/// The legacy era (`2025-11-25`, `2025-06-18`): no `resultType`, `_meta`, `ttlMs` or `cacheScope`. `initialize` is not required
/// before the other requests.
fn legacy(link: &Link, method: &str, params: &Json) -> Result<Json, Rpc> {
    match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Json::as_str);
            let version = requested.filter(|v| LEGACY.contains(v)).unwrap_or(LEGACY[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_list()})),
        "tools/call" => call_tool(link, params),
        "server/discover" => Err(Rpc::invalid_params("`server/discover` needs `params._meta`")),
        _ => Err(no_method(method)),
    }
}

fn no_method(method: &str) -> Rpc {
    Rpc { code: METHOD_NOT_FOUND, message: format!("no method `{method}`"), data: None }
}

fn server_info() -> Json {
    json!({"name": "kachel", "version": env!("CARGO_PKG_VERSION")})
}

fn tool_list() -> Json {
    Json::Array(TOOLS.iter().map(Tool::describe).collect())
}

/// `tools/call`: an unknown name is a protocol error; a tool that fails is an answer with `isError` (ADR 0074).
fn call_tool(link: &Link, params: &Json) -> Result<Json, Rpc> {
    let name =
        params.get("name").and_then(Json::as_str).ok_or_else(|| Rpc::invalid_params("the tool `name` is missing"))?;
    let tool = TOOLS
        .iter()
        .find(|tool| tool.name() == name)
        .ok_or_else(|| Rpc::invalid_params(format!("Unknown tool: {name}")))?;
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err(Rpc::invalid_params("the tool `arguments` must be an object"));
    }
    Ok(run_tool(link, tool.method, &arguments))
}

/// Calls the inspector method for one tool call (one connection, ADR 0031) and turns its answer into tool content.
fn run_tool(link: &Link, method: &str, arguments: &Json) -> Json {
    // A `wait` answers after its timeout, so the read waits that long too (as `kachel inspect` does, #122).
    let patience = match method {
        "wait" => arguments.get("timeout").and_then(Json::as_u64).unwrap_or(WAIT_DEFAULT_MS),
        // A `record` takes its frames on a software renderer (ADR 0085): the same patience as `kachel inspect` (#187).
        "record" => RECORD_PATIENCE_MS,
        _ => 0,
    };
    let response = match send(link, method, arguments, patience) {
        Ok(response) => response,
        Err(failure) => return tool_error(json!({"code": failure.code, "message": failure.message})),
    };
    if let Some(error) = response.get("error") {
        // The diagnostic's `data` (its `code`, `message` and extras such as `revision`), else the JSON-RPC error as E0025.
        let data = error.get("data").filter(|data| data.is_object()).cloned();
        let data = data.unwrap_or_else(|| json!({"code": "E0025", "message": error["message"]}));
        return tool_error(data);
    }
    let mut result = response.get("result").cloned().unwrap_or(Json::Null);
    // A `record` answers its film strip as an image, then its JSON (the course and the rest) without the picture
    // (#187).
    if method == "record" {
        let png = result.as_object_mut().and_then(|map| map.remove("png"));
        let mut content = Vec::new();
        if let Some(png) = png {
            content.push(json!({"type": "image", "data": png, "mimeType": "image/png"}));
        }
        content.push(json!({"type": "text", "text": compact(&result)}));
        return json!({"content": content, "isError": false});
    }
    if method == "screenshot" {
        let size = json!({"w": result["w"], "h": result["h"]});
        return json!({
            "content": [
                {"type": "image", "data": result["png"], "mimeType": "image/png"},
                {"type": "text", "text": compact(&size)},
            ],
            "isError": false,
        });
    }
    json!({"content": [{"type": "text", "text": compact(&result)}], "isError": false})
}

/// The request of one tool call on the socket of the shell: found now for an attached shell (E0011, E0012), fixed for the
/// headless child.
fn send(link: &Link, method: &str, arguments: &Json, patience: u64) -> Result<Json, Failure> {
    let path = match link {
        Link::Attach { socket, pid } => resolve_socket(socket.clone(), *pid)?,
        Link::Headless(shell) => shell.socket.clone(),
    };
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": arguments});
    call(&path, &request, patience)
}

fn tool_error(data: Json) -> Json {
    json!({"content": [{"type": "text", "text": compact(&data)}], "isError": true})
}

fn compact(value: &Json) -> String {
    serde_json::to_string(value).expect("a JSON value is text")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tool names are the method names with `_` for the dots, and every name is unique.
    #[test]
    fn tool_names_have_no_dots_and_are_unique() {
        let names: Vec<String> = TOOLS.iter().map(Tool::name).collect();
        assert!(names.iter().all(|name| !name.contains('.')));
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len());
        assert!(names.contains(&"clock_advance".to_string()));
    }

    /// A required property is one of the declared properties.
    #[test]
    fn every_required_property_is_declared() {
        for tool in TOOLS {
            let properties = (tool.properties)();
            for name in tool.required {
                assert!(properties.get(*name).is_some(), "{} requires an undeclared `{name}`", tool.method);
            }
        }
    }
}
