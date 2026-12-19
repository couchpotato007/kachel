//! The niri service (SPEC 9.4, ADR 0027, ADR 0029): the state of the compositor as its IPC event stream describes it, the
//! values of its sources, and its actions. The state is niri's own `EventStreamState`, fed by `niri_ipc::Event`s, so that the
//! real backend and the fake one share the code that updates it. A backend (`Backend`) is where the events come from and
//! where the actions go: the fake (`--fake niri=FILE`) starts from a file, schedules its scripted events on the loop and
//! records its actions in a log; the socket backend (`niri_socket.rs`) talks to `$NIRI_SOCKET`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

use kachel_std::NiriOp;
use niri_ipc::state::{EventStreamState, EventStreamStatePart};
use niri_ipc::{Action, Event, Output, Window, Workspace, WorkspaceReferenceArg};

use crate::event::Sched;
use crate::json::prelude_variant;
use crate::niri_socket::SocketBackend;
use crate::{Program, Value};

/// The fake file of `--fake niri=FILE` (ADR 0027): niri's own JSON shapes. `outputs` is by name, as niri's `Outputs` reply.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub outputs: BTreeMap<String, Output>,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub windows: Vec<Window>,
    #[serde(default)]
    pub events: Vec<Scripted>,
}

/// An event of the script: it arrives `after_ms` after the start of the run, on the loop's clock.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scripted {
    pub after_ms: i64,
    pub event: Event,
}

/// The `--fake niri=FILE` of a run, and the `--fake-log FILE` that records its actions, if one is given.
pub struct FakeNiri {
    pub file: FakeFile,
    pub log: Option<PathBuf>,
}

/// Reads the contents of a fake niri file. The error is the message of E0513.
pub fn parse_fake_niri(text: &str) -> Result<FakeFile, String> {
    serde_json::from_str(text).map_err(|e| format!("the fake niri file is not valid: {e}"))
}

/// The answer of a request that a worker thread made to niri, posted to the loop (ADR 0029). The messages are complete.
#[derive(Clone)]
pub(crate) enum Answer {
    Outputs(Result<BTreeMap<String, Output>, String>),
    Action(Result<(), String>),
}

/// Where the events of the service come from and where its actions go (ADR 0029). The backend is called with the loop's
/// state, and it schedules its own timers and sources on it.
pub(crate) trait Backend {
    /// Called once, before the first read or action of the service: a backend connects here.
    fn start(&mut self, _sched: &mut Sched) {}
    /// Whether a connection is open. A run that keeps the loop alive waits for the events of an open connection.
    fn connected(&self) -> bool {
        false
    }
    /// Makes an action. The fake applies it and returns the events niri reports for it; the socket sends it on a worker
    /// thread, and its answer comes to the loop later.
    fn act(&mut self, sched: &mut Sched, action: Action) -> Vec<Event>;
    /// The workspaces changed, so the outputs may have too (niri has no event for them): asks for them again.
    fn outputs_changed(&mut self, _sched: &mut Sched) {}
    /// A retry that the backend scheduled after its backoff.
    fn retry(&mut self, _sched: &mut Sched) {}
    /// The connection ended.
    fn lost(&mut self, _sched: &mut Sched) {}
    /// The actions the fake recorded so far, as JSON lines (the lines of `--fake-log`), if this is the fake (ADR 0031).
    fn recorded(&self) -> Option<Vec<String>> {
        None
    }
    /// An event that the service could not apply.
    fn warn_ignored(&self, event: &Event) {
        eprintln!("warning[W0006]: niri sent an event the service cannot apply: {event:?}");
    }
}

/// The fake backend of `--fake niri=FILE`: its actions are applied the way niri applies them, and logged.
pub(crate) struct FakeBackend {
    /// The log of the actions, one JSON line per action.
    pub log: Option<PathBuf>,
    /// The same lines, kept for the inspector (`fake.log`, ADR 0031).
    pub recorded: std::cell::RefCell<Vec<String>>,
}

impl Backend for FakeBackend {
    fn recorded(&self) -> Option<Vec<String>> {
        Some(self.recorded.borrow().clone())
    }

    fn act(&mut self, sched: &mut Sched, action: Action) -> Vec<Event> {
        self.record(&action);
        match action {
            Action::FocusWorkspace {
                reference: WorkspaceReferenceArg::Id(id),
            } if sched.niri.has_workspace(id) => vec![Event::WorkspaceActivated { id, focused: true }],
            Action::FocusWindow { id } if sched.niri.has_window(id) => {
                vec![Event::WindowFocusChanged { id: Some(id) }]
            }
            _ => Vec::new(),
        }
    }

    fn warn_ignored(&self, event: &Event) {
        eprintln!("warning[W0003]: the fake niri ignores an event it cannot apply: {event:?}");
    }
}

impl FakeBackend {
    /// Appends the action to the log of the fake, one JSON line per action.
    fn record(&self, action: &Action) {
        let line = serde_json::to_string(action).expect("an action is JSON");
        self.recorded.borrow_mut().push(line.clone());
        let Some(path) = &self.log else {
            return;
        };
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut file| writeln!(file, "{line}"));
        if let Err(e) = written {
            eprintln!("error[E0513]: cannot write the fake log {}: {e}", path.display());
        }
    }
}

/// The state of the niri service of a run: its outputs, workspaces and windows.
pub struct Niri {
    /// The outputs by name. niri reports them on request, not in the event stream, so they do not change with events.
    outputs: BTreeMap<String, Output>,
    /// The workspaces and windows, updated by the events of the stream.
    state: EventStreamState,
}

impl Niri {
    /// The service of a run. With `fake`, the state is the file's and the backend is the fake; without it the backend is
    /// the socket (ADR 0029). Returns the scripted events, which the caller schedules on the loop, and the backend.
    pub(crate) fn new(fake: Option<FakeNiri>) -> (Niri, Vec<Scripted>, Box<dyn Backend>) {
        let Some(FakeNiri { mut file, log }) = fake else {
            return (Niri::empty(), Vec::new(), Box::new(SocketBackend::from_env()));
        };
        let mut state = EventStreamState::default();
        state.workspaces.workspaces = file.workspaces.drain(..).map(|w| (w.id, w)).collect();
        state.windows.windows = file.windows.drain(..).map(|w| (w.id, w)).collect();
        let niri = Niri {
            outputs: file.outputs,
            state,
        };
        (
            niri,
            std::mem::take(&mut file.events),
            Box::new(FakeBackend {
                log,
                recorded: std::cell::RefCell::new(Vec::new()),
            }),
        )
    }

    /// A service with no state: the state of a run before its backend is set.
    pub(crate) fn empty() -> Niri {
        Niri {
            outputs: BTreeMap::new(),
            state: EventStreamState::default(),
        }
    }

    /// Whether the workspace `id` is known.
    pub(crate) fn has_workspace(&self, id: u64) -> bool {
        self.state.workspaces.workspaces.contains_key(&id)
    }

    /// Whether the window `id` is known.
    pub(crate) fn has_window(&self, id: u64) -> bool {
        self.state.windows.windows.contains_key(&id)
    }

    /// Replaces the outputs, as niri's `Outputs` reply gives them.
    pub(crate) fn set_outputs(&mut self, outputs: BTreeMap<String, Output>) {
        self.outputs = outputs;
    }

    /// The names of the outputs that are listed (those with a logical size), in order.
    pub(crate) fn output_names(&self) -> Vec<String> {
        self.outputs
            .iter()
            .filter(|(_, o)| o.logical.is_some())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The logical width and height (pixels) and the scale of the output `name`, if it is listed (ADR 0030).
    pub(crate) fn output_geometry(&self, name: &str) -> Option<(f64, f64, f64)> {
        let logical = self.outputs.get(name)?.logical?;
        Some((f64::from(logical.width), f64::from(logical.height), logical.scale))
    }

    /// The `Output` record of the output `name`, as `kachel/niri` gives it, if it is listed.
    pub(crate) fn output_record(&self, name: &str) -> Option<Value> {
        output_value(name, self.outputs.get(name)?)
    }

    /// The value of a source now (SPEC 9.2): the list of records, or the focused window as an `Option`.
    pub fn value(&mut self, program: &Program, op: NiriOp) -> Value {
        match op {
            NiriOp::Outputs => list(self.outputs.iter().filter_map(|(name, o)| output_value(name, o))),
            NiriOp::Workspaces => {
                let mut all: Vec<&Workspace> = self.state.workspaces.workspaces.values().collect();
                all.sort_by_key(|w| (w.output.clone(), w.idx, w.id));
                list(all.into_iter().map(|w| workspace_value(program, w)))
            }
            NiriOp::Windows => {
                let mut all: Vec<&Window> = self.state.windows.windows.values().collect();
                all.sort_by_key(|w| w.id);
                list(all.into_iter().map(|w| window_value(program, w)))
            }
            NiriOp::FocusedWindow => {
                let focused = self.state.windows.windows.values().find(|w| w.is_focused);
                option(program, focused.map(|w| window_value(program, w)))
            }
            NiriOp::FocusWorkspace | NiriOp::FocusWindow => unreachable!("an action is not a source"),
        }
    }

    /// Applies an event of the stream to the state. Returns false for an event the state cannot take: niri's state panics
    /// on some events that name what it does not hold (and keeps no keyboard layouts or casts here), so those are refused
    /// and the caller warns.
    pub(crate) fn apply(&mut self, event: Event) -> bool {
        if !self.can_apply(&event) {
            return false;
        }
        // The event is not handled by any part of the state only for the kinds the state does not keep (config, overview).
        let _ = self.state.apply(event);
        true
    }

    /// Whether `apply` can take the event.
    fn can_apply(&self, event: &Event) -> bool {
        let workspace = |id: &u64| self.state.workspaces.workspaces.contains_key(id);
        let window = |id: &u64| self.state.windows.windows.contains_key(id);
        match event {
            Event::WorkspaceActivated { id, .. } | Event::WorkspaceUrgencyChanged { id, .. } => workspace(id),
            Event::WorkspaceActiveWindowChanged { workspace_id, .. } => workspace(workspace_id),
            Event::WindowClosed { id } => window(id),
            Event::WindowLayoutsChanged { changes } => changes.iter().all(|(id, _)| window(id)),
            Event::KeyboardLayoutSwitched { .. } | Event::CastStopped { .. } => false,
            _ => true,
        }
    }
}

/// A list value of the records or values given.
fn list(items: impl Iterator<Item = Value>) -> Value {
    Value::Array(Rc::new(items.collect()))
}

/// A record value: its fields are sorted by label, as the interpreter keeps them.
fn record(fields: Vec<(&str, Value)>) -> Value {
    let mut fields: Vec<(Rc<str>, Value)> = fields.into_iter().map(|(k, v)| (k.into(), v)).collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Record(Rc::new(fields))
}

fn text(s: &str) -> Value {
    Value::Str(s.into())
}

fn int(n: impl TryInto<i64>) -> Value {
    Value::Int(n.try_into().unwrap_or(i64::MAX))
}

/// An `Option` of the prelude: `Some(value)` or `None`.
fn option(program: &Program, value: Option<Value>) -> Value {
    let (enum_id, tag) = match value {
        Some(_) => prelude_variant(program, "Option", "Some"),
        None => prelude_variant(program, "Option", "None"),
    };
    Value::Variant {
        enum_id,
        tag,
        payload: value.into_iter().collect::<Vec<_>>().into(),
    }
}

/// An output of the logical layout (`Output` of `kachel/niri`). An output without a logical size is not listed.
fn output_value(name: &str, output: &Output) -> Option<Value> {
    let logical = output.logical?;
    Some(record(vec![
        ("name", text(name)),
        ("make", text(&output.make)),
        ("model", text(&output.model)),
        ("x", int(logical.x)),
        ("y", int(logical.y)),
        ("width", int(logical.width)),
        ("height", int(logical.height)),
        ("scale", Value::Float(logical.scale)),
    ]))
}

fn workspace_value(program: &Program, w: &Workspace) -> Value {
    record(vec![
        ("id", int(w.id)),
        ("idx", int(w.idx)),
        ("name", option(program, w.name.as_deref().map(text))),
        ("output", option(program, w.output.as_deref().map(text))),
        ("is_active", Value::Bool(w.is_active)),
        ("is_focused", Value::Bool(w.is_focused)),
        ("is_urgent", Value::Bool(w.is_urgent)),
        ("active_window_id", option(program, w.active_window_id.map(int))),
    ])
}

fn window_value(program: &Program, w: &Window) -> Value {
    record(vec![
        ("id", int(w.id)),
        ("title", option(program, w.title.as_deref().map(text))),
        ("app_id", option(program, w.app_id.as_deref().map(text))),
        ("pid", option(program, w.pid.map(int))),
        ("workspace_id", option(program, w.workspace_id.map(int))),
        ("is_focused", Value::Bool(w.is_focused)),
        ("is_floating", Value::Bool(w.is_floating)),
        ("is_urgent", Value::Bool(w.is_urgent)),
    ])
}
