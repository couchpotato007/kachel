//! The niri service (SPEC 9.4, ADR 0027): the state of the compositor as its IPC event stream describes it, the values of its
//! sources, and its actions. The state is niri's own `EventStreamState`, fed by `niri_ipc::Event`s, so that the real backend
//! (ticket #27) and the fake one share the code that updates it. The fake backend (`--fake niri=FILE`) starts from a file
//! and schedules its scripted events on the loop; its actions are applied the way niri applies them and recorded in a log.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

use kachel_std::NiriOp;
use niri_ipc::state::{EventStreamState, EventStreamStatePart};
use niri_ipc::{Action, Event, Output, Window, Workspace, WorkspaceReferenceArg};

use crate::json::prelude_variant;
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

/// The niri service of a run. Without a backend its sources are empty and its actions do nothing, with a warning (W0002).
pub struct Niri {
    /// The outputs by name. niri reports them on request, not in the event stream, so they do not change with events.
    outputs: BTreeMap<String, Output>,
    /// The workspaces and windows, updated by the events of the stream.
    state: EventStreamState,
    /// Whether there is a backend, and the log of its actions.
    fake: Option<Option<PathBuf>>,
    /// Whether the warning about a missing backend was printed.
    warned: bool,
}

impl Niri {
    /// The service of a run with the backend `fake` (none: the real one, which is not there yet). Returns the scripted
    /// events, which the caller schedules on the loop.
    pub fn new(fake: Option<FakeNiri>) -> (Niri, Vec<Scripted>) {
        let Some(FakeNiri { mut file, log }) = fake else {
            let niri = Niri {
                outputs: BTreeMap::new(),
                state: EventStreamState::default(),
                fake: None,
                warned: false,
            };
            return (niri, Vec::new());
        };
        let mut state = EventStreamState::default();
        state.workspaces.workspaces = file.workspaces.drain(..).map(|w| (w.id, w)).collect();
        state.windows.windows = file.windows.drain(..).map(|w| (w.id, w)).collect();
        let niri = Niri {
            outputs: file.outputs,
            state,
            fake: Some(log),
            warned: false,
        };
        (niri, std::mem::take(&mut file.events))
    }

    /// The value of a source now (SPEC 9.2): the list of records, or the focused window as an `Option`.
    pub fn value(&mut self, program: &Program, op: NiriOp) -> Value {
        self.warn_if_no_backend();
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

    /// An action of a call (ADR 0027). It is recorded in the log, and applied the way niri applies it: the events that niri
    /// reports for it are returned, and the loop delivers them. An action for an unknown id reports nothing.
    pub fn act(&mut self, action: Action) -> Vec<Event> {
        if self.fake.is_none() {
            self.warn_if_no_backend();
            return Vec::new();
        }
        self.record(&action);
        match action {
            Action::FocusWorkspace {
                reference: WorkspaceReferenceArg::Id(id),
            } if self.state.workspaces.workspaces.contains_key(&id) => vec![Event::WorkspaceActivated { id, focused: true }],
            Action::FocusWindow { id } if self.state.windows.windows.contains_key(&id) => {
                vec![Event::WindowFocusChanged { id: Some(id) }]
            }
            _ => Vec::new(),
        }
    }

    /// Applies an event of the stream to the state. Returns false, with the warning W0003, for an event the fake cannot
    /// apply: one that names a workspace or window it does not know, or one it does not model (keyboard layouts, casts).
    pub fn apply(&mut self, event: Event) -> bool {
        if !self.can_apply(&event) {
            eprintln!("warning[W0003]: the fake niri ignores an event it cannot apply: {event:?}");
            return false;
        }
        // The event is not handled by any part of the state only for the kinds the state does not keep (config, overview).
        let _ = self.state.apply(event);
        true
    }

    /// Whether `apply` can take the event: niri's state panics on some events that name what it does not hold.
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

    fn warn_if_no_backend(&mut self) {
        if self.fake.is_none() && !self.warned {
            self.warned = true;
            eprintln!("warning[W0002]: the service `niri` has no backend: its sources are empty and its actions do nothing");
        }
    }

    /// Appends the action to the log of the fake, one JSON line per action.
    fn record(&self, action: &Action) {
        let Some(Some(path)) = &self.fake else {
            return;
        };
        let line = serde_json::to_string(action).expect("an action is JSON");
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
