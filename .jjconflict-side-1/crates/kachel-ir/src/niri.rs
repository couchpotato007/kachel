//! The niri service (SPEC 9.4, ADR 0027, ADR 0029): the state of the compositor as its IPC event stream describes it, the
//! values of its sources, and its actions. The state is niri's own `EventStreamState`, fed by `niri_ipc::Event`s, so that the
//! real backend and the fake one share the code that updates it. A backend (`Backend`) is where the events come from and
//! where the actions go: the fake (`--fake niri=FILE`) starts from a file, schedules its scripted events on the loop and
//! records its actions in a log; the socket backend (`niri_socket.rs`) talks to `$NIRI_SOCKET`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use kachel_rt::{array_new, str_new, type_info, Owned};
use kachel_sema::Ty;
use kachel_std::NiriOp;
use niri_ipc::state::{EventStreamState, EventStreamStatePart};
use niri_ipc::{
    Action, Event, KeyboardLayouts, LayoutSwitchTarget, Mode, Output, Request, Transform, Window, Workspace,
    WorkspaceReferenceArg,
};

use crate::event::Sched;
use crate::json::prelude_id;
use crate::niri_change::{admit, unknown, Changes, Configured};
use crate::niri_socket::SocketBackend;
use crate::Program;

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
    /// The configured keyboard layouts and the current one (#354). Absent: niri has none, and a switch is refused.
    #[serde(default)]
    pub keyboard_layouts: Option<KeyboardLayouts>,
    #[serde(default)]
    pub events: Vec<Scripted>,
    /// The monitors whose changes niri refuses, by name, each with the reason (ADR 0094).
    #[serde(default)]
    pub refuse: BTreeMap<String, String>,
}

/// An entry of the script: it happens `after_ms` after the start of the run, on the loop's clock. In the file it has one of
/// the keys `event`, `plug` and `unplug` beside `after_ms`.
#[derive(Debug, serde::Deserialize)]
#[serde(try_from = "ScriptedEntry")]
pub struct Scripted {
    pub after_ms: i64,
    pub what: Happening,
}

/// What a script makes happen (ADR 0027, ADR 0094).
#[derive(Debug, Clone)]
pub enum Happening {
    /// `event`: an event of niri's stream.
    Event(Event),
    /// `plug`: the monitor is connected. One with the same name is replaced.
    Plug(Box<Output>),
    /// `unplug`: the monitor with this name is disconnected.
    Unplug(String),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptedEntry {
    after_ms: i64,
    event: Option<Event>,
    plug: Option<Box<Output>>,
    unplug: Option<String>,
}

impl TryFrom<ScriptedEntry> for Scripted {
    type Error = &'static str;

    fn try_from(entry: ScriptedEntry) -> Result<Scripted, Self::Error> {
        let what = match (entry.event, entry.plug, entry.unplug) {
            (Some(event), None, None) => Happening::Event(event),
            (None, Some(output), None) => Happening::Plug(output),
            (None, None, Some(name)) => Happening::Unplug(name),
            _ => return Err("an entry of `events` needs exactly one of `event`, `plug` and `unplug`"),
        };
        Ok(Scripted { after_ms: entry.after_ms, what })
    }
}

/// The `--fake niri=FILE` of a run, and the `--fake-log FILE` that records its actions, if one is given. `recorded` holds the
/// action lines that an earlier generation of the run recorded (ADR 0053, point 1), which the fake log of the inspector goes on
/// from.
pub struct FakeNiri {
    pub file: FakeFile,
    pub log: Option<PathBuf>,
    pub recorded: Vec<String>,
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
    /// The changes of the call `id` of `change_monitor` are sent, or one was refused (ADR 0094).
    Changed {
        id: u64,
        result: Result<(), String>,
    },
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
    /// Whether an action can reach niri: false only where there is no niri at all. A connection that is down for now still
    /// counts, and the error of an action over it is a warning.
    fn takes_actions(&self) -> bool {
        true
    }
    /// Whether the backend will report its keyboard layouts later on (#354): an open connection does, the fake does not.
    fn layouts_to_come(&self) -> bool {
        false
    }
    /// Makes an action. The fake applies it and returns the events niri reports for it; the socket sends it on a worker
    /// thread, and its answer comes to the loop later.
    fn act(&mut self, sched: &mut Sched, action: Action) -> Vec<Event>;
    /// The outputs may have changed (niri has no event for them, ADR 0094): asks for them again.
    fn outputs_changed(&mut self, _sched: &mut Sched) {}
    /// The answer of a request for the outputs came.
    fn outputs_answered(&mut self, _sched: &mut Sched) {}
    /// Changes the monitor `name` (ADR 0094). The answer is `Answer::Changed` with `id`, which comes to the loop later.
    fn change_monitor(&mut self, sched: &mut Sched, id: u64, name: String, changes: Changes);
    /// The answer of a call of `change_monitor` came.
    fn change_answered(&mut self, _sched: &mut Sched) {}
    /// The monitor `name` of the fake was plugged in or out.
    fn plugged(&mut self, _name: &str) {}
    /// A retry that the backend scheduled after its backoff.
    fn retry(&mut self, _sched: &mut Sched) {}
    /// The connection ended.
    fn lost(&mut self, _sched: &mut Sched) {}
    /// The actions the fake recorded so far, as JSON lines (the lines of `--fake-log`), if this is the fake (ADR 0031).
    fn recorded(&self) -> Option<Vec<String>> {
        None
    }
    /// Whether this backend is the fake (`--fake niri=FILE`).
    fn is_fake(&self) -> bool {
        false
    }
    /// Records a line that is not an action, such as an answer to a request for an activation token (ADR 0103): the
    /// fake puts it in its log beside the actions. The socket records nothing.
    fn record_line(&self, _line: &str) {}
    /// The log of the fake (its file and the lines recorded so far), for the next generation of the run (ADR 0053). None for
    /// the socket.
    fn fake_log_parts(&self) -> Option<(Option<PathBuf>, Vec<String>)> {
        None
    }
    /// An event that the service could not apply.
    fn warn_ignored(&self, event: &Event) {
        crate::logged_eprintln!("warning[W0006]: niri sent an event the service cannot apply: {event:?}");
    }
}

/// The fake backend of `--fake niri=FILE`: its actions are applied the way niri applies them, and logged.
pub(crate) struct FakeBackend {
    /// The log of the actions, one JSON line per action.
    pub log: Option<PathBuf>,
    /// The same lines, kept for the inspector (`fake.log`, ADR 0031).
    pub recorded: std::cell::RefCell<Vec<String>>,
    /// The configuration of its monitors.
    configured: Configured,
}

impl Backend for FakeBackend {
    fn recorded(&self) -> Option<Vec<String>> {
        Some(self.recorded.borrow().clone())
    }

    fn is_fake(&self) -> bool {
        true
    }

    fn record_line(&self, line: &str) {
        self.recorded.borrow_mut().push(line.to_string());
        if let Some(path) = &self.log {
            crate::fs::append_log(path, line);
        }
    }

    fn fake_log_parts(&self) -> Option<(Option<PathBuf>, Vec<String>)> {
        Some((self.log.clone(), self.recorded.borrow().clone()))
    }

    fn act(&mut self, sched: &mut Sched, action: Action) -> Vec<Event> {
        self.record(&action);
        match action {
            Action::FocusWorkspace { reference: WorkspaceReferenceArg::Id(id) } if sched.niri.has_workspace(id) => {
                vec![Event::WorkspaceActivated { id, focused: true }]
            }
            Action::FocusWindow { id } if sched.niri.has_window(id) => {
                vec![Event::WindowFocusChanged { id: Some(id) }]
            }
            Action::SwitchLayout { layout: LayoutSwitchTarget::Index(idx) } if sched.niri.has_layout(idx) => {
                vec![Event::KeyboardLayoutSwitched { idx }]
            }
            _ => Vec::new(),
        }
    }

    fn change_monitor(&mut self, sched: &mut Sched, id: u64, name: String, changes: Changes) {
        let mut monitors = sched.niri.monitors().clone();
        let mut result = if monitors.contains_key(&name) { Ok(()) } else { Err(unknown(&name)) };
        if result.is_ok() {
            for change in changes {
                let refused = sched.niri.refuse.get(&name).map(|why| crate::niri_change::refused(why));
                match admit(&monitors[&name], change).and_then(|action| refused.map_or(Ok(action), Err)) {
                    Ok(action) => {
                        self.record(&Request::Output { output: name.clone(), action: action.clone() });
                        self.configured.apply(&mut monitors, &name, &action);
                    }
                    Err(message) => {
                        result = Err(message);
                        break;
                    }
                }
            }
        }
        // A second call before the loop goes on starts from the new state; the program sees it after the answer, as on niri.
        sched.niri.set_monitors(monitors);
        sched.schedule(0, crate::event::Action::NiriAnswer(Answer::Changed { id, result }));
        sched.schedule(0, crate::event::Action::NiriMonitors);
    }

    fn plugged(&mut self, name: &str) {
        self.configured.forget(name);
    }

    fn warn_ignored(&self, event: &Event) {
        crate::logged_eprintln!("warning[W0003]: the fake niri ignores an event it cannot apply: {event:?}");
    }
}

impl FakeBackend {
    /// Appends the action, or the request that changes a monitor, to the log of the fake, one JSON line each.
    fn record(&self, action: &impl serde::Serialize) {
        let line = serde_json::to_string(action).expect("an action is JSON");
        self.record_line(&line);
    }
}

/// The state of the niri service of a run: its outputs, workspaces and windows.
pub struct Niri {
    /// The outputs by name: niri's, or those of a backend that knows them (ADR 0032). niri reports them on request, not in the
    /// event stream, so they do not change with events.
    outputs: BTreeMap<String, Output>,
    /// The monitors by name, as niri's last `Outputs` reply gives them, also those that are off (ADR 0094).
    monitors: BTreeMap<String, Output>,
    /// Whether the program has read `monitors`. Without that nobody needs them where another backend knows the outputs.
    pub(crate) monitors_read: bool,
    /// The workspaces and windows, updated by the events of the stream.
    state: EventStreamState,
    /// The refusals of the fake (`FakeFile::refuse`).
    refuse: BTreeMap<String, String>,
}

impl Niri {
    /// The service of a run. With `fake`, the state is the file's and the backend is the fake; without it the backend is
    /// the socket (ADR 0029). Returns the scripted events, which the caller schedules on the loop, and the backend.
    pub(crate) fn new(fake: Option<FakeNiri>) -> (Niri, Vec<Scripted>, Box<dyn Backend>) {
        let Some(FakeNiri { mut file, log, recorded }) = fake else {
            return (Niri::empty(), Vec::new(), Box::new(SocketBackend::from_env()));
        };
        let mut state = EventStreamState::default();
        state.workspaces.workspaces = file.workspaces.drain(..).map(|w| (w.id, w)).collect();
        state.windows.windows = file.windows.drain(..).map(|w| (w.id, w)).collect();
        state.keyboard_layouts.keyboard_layouts = file.keyboard_layouts.take();
        let niri = Niri {
            outputs: file.outputs.clone(),
            monitors: file.outputs,
            monitors_read: false,
            state,
            refuse: file.refuse,
        };
        (
            niri,
            std::mem::take(&mut file.events),
            Box::new(FakeBackend {
                log,
                recorded: std::cell::RefCell::new(recorded),
                configured: Configured::default(),
            }),
        )
    }

    /// The state of the service as a fake file with `events` as its script (ADR 0053, point 1): the outputs, workspaces and
    /// windows it has now.
    pub(crate) fn as_file(&self, events: Vec<Scripted>) -> FakeFile {
        FakeFile {
            outputs: self.monitors.clone(),
            workspaces: self.state.workspaces.workspaces.values().cloned().collect(),
            windows: self.state.windows.windows.values().cloned().collect(),
            keyboard_layouts: self.state.keyboard_layouts.keyboard_layouts.clone(),
            events,
            refuse: self.refuse.clone(),
        }
    }

    /// A service with no state: the state of a run before its backend is set.
    pub(crate) fn empty() -> Niri {
        Niri {
            outputs: BTreeMap::new(),
            monitors: BTreeMap::new(),
            monitors_read: false,
            state: EventStreamState::default(),
            refuse: BTreeMap::new(),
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

    /// The configured keyboard layouts, if niri has reported them (#354).
    pub(crate) fn keyboard_layouts(&self) -> Option<&KeyboardLayouts> {
        self.state.keyboard_layouts.keyboard_layouts.as_ref()
    }

    /// Whether niri has a keyboard layout with the index (#354).
    pub(crate) fn has_layout(&self, idx: u8) -> bool {
        self.keyboard_layouts().is_some_and(|layouts| usize::from(idx) < layouts.names.len())
    }

    /// Replaces the outputs, as niri's `Outputs` reply gives them.
    pub(crate) fn set_outputs(&mut self, outputs: BTreeMap<String, Output>) {
        self.outputs = outputs;
    }

    /// Replaces the monitors, as niri's `Outputs` reply gives them.
    pub(crate) fn set_monitors(&mut self, monitors: BTreeMap<String, Output>) {
        self.monitors = monitors;
    }

    /// The monitors by name, as niri describes them.
    pub(crate) fn monitors(&self) -> &BTreeMap<String, Output> {
        &self.monitors
    }

    /// The names of the outputs that are listed (those with a logical size), in order.
    pub(crate) fn output_names(&self) -> Vec<String> {
        self.outputs.iter().filter(|(_, o)| o.logical.is_some()).map(|(name, _)| name.clone()).collect()
    }

    /// The logical sizes of the outputs that are listed, by name, in order.
    pub(crate) fn output_sizes(&self) -> impl Iterator<Item = (&str, (f32, f32))> {
        self.outputs.iter().filter_map(|(name, output)| {
            let logical = output.logical?;
            Some((name.as_str(), (logical.width as f32, logical.height as f32)))
        })
    }

    /// The logical width and height (pixels) and the scale of the output `name`, if it is listed (ADR 0030).
    pub(crate) fn output_geometry(&self, name: &str) -> Option<(f64, f64, f64)> {
        let logical = self.outputs.get(name)?.logical?;
        Some((f64::from(logical.width), f64::from(logical.height), logical.scale))
    }

    /// The `Output` record of the output `name`, as `kachel/niri` gives it (of `output_ty`), if it is listed.
    pub(crate) fn output_record(&self, name: &str) -> Option<Owned> {
        let words = output_words(name, self.outputs.get(name)?)?;
        Some(Owned::new(words, type_info(&output_ty())))
    }

    /// The words of a source now (SPEC 9.2), of the type `source_ty`: the list of records, or the focused window as an
    /// `Option`.
    pub fn value(&mut self, program: &Program, op: NiriOp) -> Owned {
        let words = match op {
            NiriOp::Outputs => {
                list_words(&output_ty(), self.outputs.iter().filter_map(|(name, o)| output_words(name, o)).collect())
            }
            NiriOp::Monitors => {
                let words = self.monitors.iter().map(|(name, o)| monitor_words(program, name, o)).collect();
                list_words(&monitor_ty(program), words)
            }
            NiriOp::Workspaces => {
                let mut all: Vec<&Workspace> = self.state.workspaces.workspaces.values().collect();
                all.sort_by_key(|w| (w.output.clone(), w.idx, w.id));
                list_words(&workspace_ty(program), all.into_iter().map(|w| workspace_words(program, w)).collect())
            }
            NiriOp::Windows => {
                let mut all: Vec<&Window> = self.state.windows.windows.values().collect();
                all.sort_by_key(|w| w.id);
                list_words(&window_ty(program), all.into_iter().map(|w| window_words(program, w)).collect())
            }
            NiriOp::FocusedWindow => {
                let focused = self.state.windows.windows.values().find(|w| w.is_focused);
                option_words(program, &window_ty(program), focused.map(|w| window_words(program, w)))
            }
            NiriOp::KeyboardLayouts => {
                let ty = keyboard_layout_ty();
                let items = self.keyboard_layouts().map_or_else(Vec::new, |layouts| {
                    layouts
                        .names
                        .iter()
                        .enumerate()
                        .map(|(index, name)| {
                            let current = index == usize::from(layouts.current_idx);
                            let fields = vec![int_word(index), str_word(name), bool_word(current)];
                            kachel_rt::build::tuple(type_info(&ty), fields)
                        })
                        .collect()
                });
                list_words(&ty, items)
            }
            NiriOp::FocusWorkspace
            | NiriOp::FocusWindow
            | NiriOp::ChangeMonitor
            | NiriOp::Spawn
            | NiriOp::PowerOffMonitors
            | NiriOp::SwitchKeyboardLayout => {
                unreachable!("an action is not a source")
            }
        };
        Owned::new(words, type_info(&source_ty(program, op)))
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
            Event::KeyboardLayoutSwitched { idx } => self.has_layout(*idx),
            Event::CastStopped { .. } => false,
            _ => true,
        }
    }
}

// The runtime types of the niri values (ADR 0036, "Services (M3-06)"). A record's fields are in label order, as the
// checker sorts them; an `Option` is the prelude's.

/// The type of an output record of `kachel/niri` (`Output`).
pub(crate) fn output_ty() -> Ty {
    record_ty(&[
        ("height", Ty::Int),
        ("make", Ty::Str),
        ("model", Ty::Str),
        ("name", Ty::Str),
        ("scale", Ty::Float),
        ("width", Ty::Int),
        ("x", Ty::Int),
        ("y", Ty::Int),
    ])
}

/// The type of a keyboard layout as `keyboard_layouts_raw` gives it: index, XKB name and whether it is current (#354).
pub(crate) fn keyboard_layout_ty() -> Ty {
    Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Bool])
}

/// The type of a size of `kachel/niri` (`Size`).
fn size_ty() -> Ty {
    record_ty(&[("height", Ty::Int), ("width", Ty::Int)])
}

/// The type of a mode of a monitor (`Mode`).
fn mode_ty() -> Ty {
    record_ty(&[("height", Ty::Int), ("preferred", Ty::Bool), ("refresh", Ty::Float), ("width", Ty::Int)])
}

/// The type of the area of a monitor (`Area`).
fn area_ty(program: &Program) -> Ty {
    record_ty(&[
        ("height", Ty::Int),
        ("scale", Ty::Float),
        ("transform", transform_ty(program)),
        ("width", Ty::Int),
        ("x", Ty::Int),
        ("y", Ty::Int),
    ])
}

/// The enum `Transform` of `kachel/niri`. A program that reads the monitors has the package, so it is declared.
fn transform_ty(program: &Program) -> Ty {
    let def = program.enums.iter().find(|def| def.package == "kachel/niri" && def.name == "Transform");
    let id = def.expect("kachel/niri declares Transform").id;
    Ty::Enum { id, name: "Transform".to_string(), args: Vec::new() }
}

/// The type of a monitor record of `kachel/niri` (`Monitor`).
fn monitor_ty(program: &Program) -> Ty {
    record_ty(&[
        ("current_mode", option_ty(program, &mode_ty())),
        ("make", Ty::Str),
        ("model", Ty::Str),
        ("modes", Ty::Array(Box::new(mode_ty()))),
        ("name", Ty::Str),
        ("output", option_ty(program, &area_ty(program))),
        ("physical_size", option_ty(program, &size_ty())),
        ("serial", option_ty(program, &Ty::Str)),
        ("vrr_enabled", Ty::Bool),
        ("vrr_supported", Ty::Bool),
    ])
}

/// The type of a workspace record of `kachel/niri` (`Workspace`).
pub(crate) fn workspace_ty(program: &Program) -> Ty {
    record_ty(&[
        ("active_window_id", option_ty(program, &Ty::Int)),
        ("id", Ty::Int),
        ("idx", Ty::Int),
        ("is_active", Ty::Bool),
        ("is_focused", Ty::Bool),
        ("is_urgent", Ty::Bool),
        ("name", option_ty(program, &Ty::Str)),
        ("output", option_ty(program, &Ty::Str)),
    ])
}

/// The type of a window record of `kachel/niri` (`Window`).
pub(crate) fn window_ty(program: &Program) -> Ty {
    record_ty(&[
        ("app_id", option_ty(program, &Ty::Str)),
        ("id", Ty::Int),
        ("is_floating", Ty::Bool),
        ("is_focused", Ty::Bool),
        ("is_urgent", Ty::Bool),
        ("pid", option_ty(program, &Ty::Int)),
        ("title", option_ty(program, &Ty::Str)),
        ("workspace_id", option_ty(program, &Ty::Int)),
    ])
}

/// The type of a source of `kachel/niri` (`outputs`, `workspaces`, `windows`, `focused_window`).
pub(crate) fn source_ty(program: &Program, op: NiriOp) -> Ty {
    match op {
        NiriOp::Outputs => Ty::Array(Box::new(output_ty())),
        NiriOp::Monitors => Ty::Array(Box::new(monitor_ty(program))),
        NiriOp::Workspaces => Ty::Array(Box::new(workspace_ty(program))),
        NiriOp::Windows => Ty::Array(Box::new(window_ty(program))),
        NiriOp::FocusedWindow => option_ty(program, &window_ty(program)),
        NiriOp::KeyboardLayouts => Ty::Array(Box::new(keyboard_layout_ty())),
        NiriOp::FocusWorkspace
        | NiriOp::FocusWindow
        | NiriOp::ChangeMonitor
        | NiriOp::Spawn
        | NiriOp::PowerOffMonitors
        | NiriOp::SwitchKeyboardLayout => {
            unreachable!("an action is not a source")
        }
    }
}

fn record_ty(fields: &[(&str, Ty)]) -> Ty {
    Ty::Record(fields.iter().map(|(label, ty)| (label.to_string(), ty.clone())).collect(), None)
}

fn option_ty(program: &Program, item: &Ty) -> Ty {
    Ty::Enum { id: prelude_id(program, "Option"), name: "Option".to_string(), args: vec![item.clone()] }
}

/// The words of a record of `ty` from its fields, by label.
fn record_of(ty: &Ty, fields: Vec<(&str, Vec<u64>)>) -> Vec<u64> {
    kachel_rt::build::record(type_info(ty), fields)
}

/// The words of `Some(value)` or `None` of `Option[item]`.
fn option_words(program: &Program, item: &Ty, value: Option<Vec<u64>>) -> Vec<u64> {
    let info = type_info(&option_ty(program, item));
    match value {
        Some(words) => {
            let part = (item.clone(), type_info(item).layout().ptrs().to_vec());
            kachel_rt::build::variant(info, kachel_rt::build::tag_of(info, "Some"), vec![part], &words)
        }
        None => kachel_rt::build::variant(info, kachel_rt::build::tag_of(info, "None"), Vec::new(), &[]),
    }
}

/// The words of a list of `item`: one array object.
fn list_words(item: &Ty, items: Vec<Vec<u64>>) -> Vec<u64> {
    let len = items.len();
    let words: Vec<u64> = items.into_iter().flatten().collect();
    vec![array_new(item.clone(), type_info(item).layout().ptrs().to_vec(), len, words)]
}

fn str_word(s: &str) -> Vec<u64> {
    vec![str_new(s)]
}

fn int_word(n: impl TryInto<i64>) -> Vec<u64> {
    vec![n.try_into().unwrap_or(i64::MAX) as u64]
}

fn bool_word(b: bool) -> Vec<u64> {
    vec![u64::from(b)]
}

/// An output of the logical layout (`Output` of `kachel/niri`). An output without a logical size is not listed.
fn output_words(name: &str, output: &Output) -> Option<Vec<u64>> {
    let logical = output.logical?;
    Some(record_of(
        &output_ty(),
        vec![
            ("name", str_word(name)),
            ("make", str_word(&output.make)),
            ("model", str_word(&output.model)),
            ("x", int_word(logical.x)),
            ("y", int_word(logical.y)),
            ("width", int_word(logical.width)),
            ("height", int_word(logical.height)),
            ("scale", vec![logical.scale.to_bits()]),
        ],
    ))
}

/// A connected monitor (`Monitor` of `kachel/niri`, ADR 0094).
fn monitor_words(program: &Program, name: &str, output: &Output) -> Vec<u64> {
    let size =
        output.physical_size.map(|(w, h)| record_of(&size_ty(), vec![("width", int_word(w)), ("height", int_word(h))]));
    let area = output.logical.map(|logical| {
        record_of(
            &area_ty(program),
            vec![
                ("x", int_word(logical.x)),
                ("y", int_word(logical.y)),
                ("width", int_word(logical.width)),
                ("height", int_word(logical.height)),
                ("scale", vec![logical.scale.to_bits()]),
                ("transform", transform_words(program, logical.transform)),
            ],
        )
    });
    let current = output.current_mode.and_then(|index| output.modes.get(index)).map(mode_words);
    record_of(
        &monitor_ty(program),
        vec![
            ("name", str_word(name)),
            ("make", str_word(&output.make)),
            ("model", str_word(&output.model)),
            ("serial", option_words(program, &Ty::Str, output.serial.as_deref().map(str_word))),
            ("physical_size", option_words(program, &size_ty(), size)),
            ("modes", list_words(&mode_ty(), output.modes.iter().map(mode_words).collect())),
            ("current_mode", option_words(program, &mode_ty(), current)),
            ("vrr_supported", bool_word(output.vrr_supported)),
            ("vrr_enabled", bool_word(output.vrr_enabled)),
            ("output", option_words(program, &area_ty(program), area)),
        ],
    )
}

fn mode_words(mode: &Mode) -> Vec<u64> {
    record_of(
        &mode_ty(),
        vec![
            ("width", int_word(mode.width)),
            ("height", int_word(mode.height)),
            ("refresh", vec![(f64::from(mode.refresh_rate) / 1000.0).to_bits()]),
            ("preferred", bool_word(mode.is_preferred)),
        ],
    )
}

fn transform_words(program: &Program, transform: Transform) -> Vec<u64> {
    let name = match transform {
        Transform::Normal => "Normal",
        Transform::_90 => "Rotated90",
        Transform::_180 => "Rotated180",
        Transform::_270 => "Rotated270",
        Transform::Flipped => "Flipped",
        Transform::Flipped90 => "Flipped90",
        Transform::Flipped180 => "Flipped180",
        Transform::Flipped270 => "Flipped270",
    };
    let info = type_info(&transform_ty(program));
    kachel_rt::build::variant(info, kachel_rt::build::tag_of(info, name), Vec::new(), &[])
}

fn workspace_words(program: &Program, w: &Workspace) -> Vec<u64> {
    record_of(
        &workspace_ty(program),
        vec![
            ("id", int_word(w.id)),
            ("idx", int_word(w.idx)),
            ("name", option_words(program, &Ty::Str, w.name.as_deref().map(str_word))),
            ("output", option_words(program, &Ty::Str, w.output.as_deref().map(str_word))),
            ("is_active", bool_word(w.is_active)),
            ("is_focused", bool_word(w.is_focused)),
            ("is_urgent", bool_word(w.is_urgent)),
            ("active_window_id", option_words(program, &Ty::Int, w.active_window_id.map(int_word))),
        ],
    )
}

fn window_words(program: &Program, w: &Window) -> Vec<u64> {
    record_of(
        &window_ty(program),
        vec![
            ("id", int_word(w.id)),
            ("title", option_words(program, &Ty::Str, w.title.as_deref().map(str_word))),
            ("app_id", option_words(program, &Ty::Str, w.app_id.as_deref().map(str_word))),
            ("pid", option_words(program, &Ty::Int, w.pid.map(int_word))),
            ("workspace_id", option_words(program, &Ty::Int, w.workspace_id.map(int_word))),
            ("is_focused", bool_word(w.is_focused)),
            ("is_floating", bool_word(w.is_floating)),
            ("is_urgent", bool_word(w.is_urgent)),
        ],
    )
}
