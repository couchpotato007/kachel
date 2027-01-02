//! The event loop (SPEC 7, 10.4, ADR 0025): one loop on the program thread, built on calloop. A timer is a calloop timer
//! source. An iteration handles the events that are ready, in order (the handlers, and the sources they update), then
//! runs `flush`, so that the bindings are up to date; the shell's layout and render come after that (SPEC 10.4).
//!
//! The clock is real (`Clock::Real`) or fake (`--fake time=FILE`, `Clock::Fake`). A fake clock does not wait: when nothing
//! is ready, it jumps to the earliest due timer. Those timers wait in a heap ordered by their due time and enter the
//! queue one at a time, so their order is the order of their due times and the same run gives the same output.

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self as writes, Sender as WriteSender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use calloop::channel::{self, Sender};
use calloop::ping::make_ping;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle, RegistrationToken};
use chrono_tz::Tz;
use kachel_diag::Span;

use kachel_std::NiriOp;

use crate::covers::{self, Covers};
use crate::dbus::FakeDbus;
use crate::follow::{Follow, What};
use crate::fs::{FakeFs, Files};
use crate::interp::{shorten_overflow, Evaluator, Machine, Panic, Session, SessionState, ROOT_OWNER};
use crate::niri::{Answer, Backend, FakeNiri, Happening, Niri, Scripted};
use crate::niri_change::Changes;
use crate::picture::{Outcome as PictureOutcome, Pictures, Waiting};
use crate::polkit::talk;
use crate::proc::{self as process, Credits, Event as ProcEvent, Running, Spec};
use crate::services;
use crate::shell::{SurfaceEvent, Surfaces, TokenAsk, Tokens};
use crate::signal::NodeId;
use crate::watch::{FileEvent, FileWatch};
use crate::zone::ZoneWatch;
use crate::{EnumDef, FnId, Program};
use kachel_rt::{array_new, str_new, time, type_info, Owned};
use kachel_sema::Ty;

/// The first delay before a `lines` source starts its process again, and the largest one (SPEC 9.3, ADR 0026).
const BACKOFF_MIN: i64 = 1_000;
const BACKOFF_MAX: i64 = 30_000;
/// A process that ran at least this long (ms) restarts after the first delay again.
const BACKOFF_RESET_AFTER: i64 = 10_000;

/// The clock of a program: the real time, or a fake one given by `--fake time=FILE` (ADR 0025).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clock {
    Real,
    Fake(Fake),
}

/// A fake clock: the time it starts at, the time `kachel run` stops at (no timer after it runs), and the zone of
/// `time.format`. All times are milliseconds since the epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fake {
    pub start: i64,
    pub until: i64,
    pub zone: Option<Tz>,
    /// The wall clock minus the virtual time, as a jump that an earlier run left (a reload carries it). Zero for a new run.
    pub offset: i64,
    /// The scripted changes of the clock, in the order of their times (`events` of the file, ADR 0025 amended for M17).
    pub events: Vec<ClockEvent>,
}

/// A scripted change of a fake clock at the virtual time `at`: the wall clock is set to `to` (the virtual time goes on, and
/// the timers run on it as the monotonic clock does), and/or the zone becomes `zone`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockEvent {
    pub at: i64,
    pub to: Option<i64>,
    pub zone: Option<Tz>,
}

impl Fake {
    /// A fake clock without jumps or events: its virtual time starts at `start` and ends at `until`, in `zone` (UTC if none).
    pub fn new(start: i64, until: i64, zone: Option<Tz>) -> Fake {
        Fake { start, until, zone, offset: 0, events: Vec::new() }
    }

    /// The offset of the wall clock at the virtual time `at`: the last jump at or before it, else the carried offset.
    pub(crate) fn offset_at(&self, at: i64) -> i64 {
        self.events
            .iter()
            .filter(|e| e.at <= at)
            .filter_map(|e| e.to.map(|to| to - e.at))
            .next_back()
            .unwrap_or(self.offset)
    }

    /// The wall clock at the virtual time `at`, in milliseconds: the virtual time plus the offset of that time.
    pub(crate) fn now_wall(&self, at: i64) -> i64 {
        at.saturating_add(self.offset_at(at))
    }

    /// The zone at the virtual time `at`: the last zone event at or before it, else the zone of the clock.
    pub(crate) fn zone_at(&self, at: i64) -> Option<Tz> {
        self.events.iter().filter(|e| e.at <= at).filter_map(|e| e.zone).next_back().or(self.zone)
    }

    /// The clock a reload starts at the virtual time `now`: the same end, the wall clock and the zone it has then, and the
    /// changes that have not happened yet.
    pub(crate) fn carried(&self, now: i64) -> Fake {
        Fake {
            start: now,
            until: self.until,
            zone: self.zone_at(now),
            offset: self.offset_at(now),
            events: self.events.iter().filter(|e| e.at > now).cloned().collect(),
        }
    }
}

/// Reads the `--fake time=FILE` contents: `{"start": RFC 3339, "tz": IANA name (default UTC), "until": RFC 3339 (default
/// start + 60s)}`. The error is the message of E0009.
pub fn parse_fake_time(text: &str) -> Result<Clock, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        start: String,
        tz: Option<String>,
        until: Option<String>,
        events: Option<Vec<Event>>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Event {
        after_ms: i64,
        to: Option<String>,
        tz: Option<String>,
    }
    let file: File = serde_json::from_str(text).map_err(|e| format!("the fake time file is not valid JSON: {e}"))?;
    let start = time::parse_rfc3339(&file.start)
        .ok_or_else(|| format!("`start` is not an RFC 3339 time: \"{}\"", file.start))?;
    let until = match &file.until {
        Some(text) => {
            time::parse_rfc3339(text).ok_or_else(|| format!("`until` is not an RFC 3339 time: \"{text}\""))?
        }
        None => start.saturating_add(60_000),
    };
    let zone = match &file.tz {
        Some(name) => Some(time::parse_zone(name).ok_or_else(|| format!("`tz` is not an IANA time zone: \"{name}\""))?),
        None => None,
    };
    let mut events = Vec::new();
    for (index, event) in file.events.unwrap_or_default().iter().enumerate() {
        if event.after_ms < 0 {
            return Err(format!("`events[{index}].after_ms` is negative: {}", event.after_ms));
        }
        if event.to.is_none() && event.tz.is_none() {
            return Err(format!("`events[{index}]` has neither `to` nor `tz`"));
        }
        let to = match &event.to {
            Some(text) => Some(
                time::parse_rfc3339(text)
                    .ok_or_else(|| format!("`events[{index}].to` is not an RFC 3339 time: \"{text}\""))?,
            ),
            None => None,
        };
        let zone = match &event.tz {
            Some(name) => Some(
                time::parse_zone(name)
                    .ok_or_else(|| format!("`events[{index}].tz` is not an IANA time zone: \"{name}\""))?,
            ),
            None => None,
        };
        events.push(ClockEvent { at: start.saturating_add(event.after_ms), to, zone });
    }
    events.sort_by_key(|e| e.at);
    Ok(Clock::Fake(Fake { start, until, zone, offset: 0, events }))
}

/// The handler of a method that the shell serves (#265), as the loop keeps it: the closure of the program, where it was
/// served, and the declaration of `dbus.Value` that its values are built and read with.
#[derive(Clone)]
pub(crate) struct DbusHandler {
    pub(crate) callback: Owned,
    pub(crate) span: Span,
    pub(crate) def: EnumDef,
    /// A method that answers later (`serve_later_raw`, #297): its callback gets the number of the open call, the sender
    /// and the arguments, and the call is answered by `answer_raw`.
    pub(crate) later: bool,
}

/// A call that a method answering later has not answered yet (#297): where its reply goes (its bus and token), what the
/// reply is logged with, and the declaration its answer is read with. It is kept until the answer, a panic, or the
/// reload of the program.
#[derive(Clone)]
pub(crate) struct DbusOpen {
    pub(crate) bus: u64,
    pub(crate) token: u64,
    pub(crate) sender: String,
    pub(crate) path: String,
    pub(crate) interface: String,
    pub(crate) member: String,
    pub(crate) gives: Vec<String>,
    pub(crate) def: EnumDef,
}

/// An offer of `kachel/calls` (ADR 0111, #283): the function's adapter, which the inspector calls with the text of the
/// arguments, and the target and name it is offered under, with the types of its parameters and result as the checker
/// prints them. It lives with the scheduler, as the served methods do, so it belongs to the generation.
#[derive(Clone)]
pub(crate) struct Offer {
    pub(crate) target: String,
    pub(crate) name: String,
    pub(crate) params: Vec<String>,
    /// The name of each parameter, if the function is a named function of the program; empty otherwise.
    pub(crate) names: Vec<String>,
    pub(crate) result: String,
    pub(crate) adapter: Owned,
    pub(crate) span: Span,
}

/// An offer as the runtime reports it: its target and name, the types of its parameters and of its result, and the
/// names of its parameters (empty if the function has none of its own).
#[derive(Debug, Clone, PartialEq)]
pub struct OfferInfo {
    pub target: String,
    pub name: String,
    pub params: Vec<String>,
    pub names: Vec<String>,
    pub result: String,
}

/// The object that `serve` is putting in place (#265): the path, the interface built so far, and the first error of the
/// values it has (a property whose value does not read). `serve_end_raw` checks it and serves it, or refuses it.
pub(crate) struct DbusDraft {
    /// The bus the object is served on: 0 the session bus, 1 the system bus (#297).
    pub(crate) bus: u64,
    pub(crate) path: String,
    pub(crate) interface: crate::dbus::serve::Interface<DbusHandler>,
    pub(crate) error: Option<String>,
}

/// What a timer does when it is due.
#[derive(Clone)]
pub(crate) enum Action {
    /// The source whose cell is `cell` takes the start of the current interval of `interval` ms, then waits for the next one.
    Tick { cell: NodeId, interval: i64 },
    /// The callback of `time.after`: a closure of the program, as runtime words, called at `span` (the call of
    /// `time.after`).
    Once { callback: Owned, span: Span },
    /// The callback of a finished action of `std/fs` (ADR 0093), called at `span` with `value`.
    Answer { callback: Owned, value: Owned, span: Span },
    /// The callback of a finished call of `kachel/dbus` (ADR 0102), called at `span` with its arguments.
    /// The `lent` descriptors of the answer are held by the callback or closed when it has ended (ADR 0116).
    Reply { callback: Owned, args: Vec<Owned>, span: Span, lent: Option<crate::dbus::Lent> },
    /// The limit of the open call `id` of `kachel/dbus` has passed: it is answered `NoReply`, unless it was answered already.
    DbusLimit { id: u64 },
    /// The answer of the open call `id` of `kachel/dbus` comes now: a fake's `after_ms` (ADR 0102, point 4). A late
    /// one, after the limit, calls nothing.
    DbusAnswer { id: u64, reply: crate::dbus::Reply },
    /// The answer of the request `id` of `std/http` comes now: from a fake's `after_ms`, or from a thread of the pool (ADR 0125).
    HttpAnswer { id: u64, reply: crate::http::Reply },
    /// A scripted event of the fake D-Bus happens (`events` of its file, #263): the updates it causes are queued.
    DbusFake { event: crate::dbus::FakeEvent },
    /// A scripted event of the fake audio happens (`events` of its file, #287): the listing it leaves is sent to the cells.
    AudioFake { event: crate::audio::FakeEvent },
    /// A frame of the spectrum of `kachel/audio` (ADR 0113, #355): the cells that show its reader get the values.
    Spectrum(crate::audio::SpectrumFrame),
    /// An update of the watch `id` of `kachel/dbus` (#263): a source's cell is written, or the handler of `on_signal` is
    /// called. It is not a timer.
    DbusUpdate { id: u64, update: crate::dbus::Update },
    /// The real bus `bus` cannot be reached, for the watch that asked (W0021, #263): the warning, once per bus of the run.
    DbusUnreachable { bus: u64, message: String },
    /// A method call arrives at a served object (ADR 0102, #265): it is routed, its handler runs as a handler, and its
    /// answer goes back to the backend as the reply of the call `token`. It is not a timer.
    DbusCalled { bus: u64, token: u64, call: crate::dbus::serve::Call },
    /// The files that the sources of `std/fs` follow may have changed (ADR 0093). It is not a timer.
    Files,
    /// A `lines` source whose process exited waits for its backoff, then starts the process again (SPEC 9.3).
    Restart { proc: u64 },
    /// The color of the picture `id` of `kachel/material`, posted by its thread (ADR 0092). It is not a timer.
    Picture { id: u64, outcome: PictureOutcome },
    /// An event of process `proc`, posted by its worker thread (SPEC 9.3). It is not a timer.
    Proc { proc: u64, event: ProcEvent },
    /// The answer of the cover thread for one address (#274), or of a late picture of the fake file.
    Cover(covers::Answer),
    /// A new list of the programs of `kachel/apps` (ADR 0112): the cells of the list are written.
    Apps(crate::apps::thread::Listing),
    /// A new listing of `kachel/audio` (ADR 0113): the cells that show it are written with the listing as it is now. It
    /// carries no value (#288): the handler reads `audio.latest()`, so an older listing that waits in the channel cannot
    /// bring an old value back.
    Audio,
    /// A scripted event of the fake system happens (`events` of its file, ADR 0121): its values change; the ticks see them.
    SystemFake { event: crate::system::FakeEvent },
    /// The timer of a fake measurement of `key` is due: it takes the fake's sample and schedules the next (ADR 0121).
    SystemTick { key: crate::system::Key },
    /// A value of the thread of `kachel/system` (ADR 0121, #344): the cells that show the measurement get it when it is new.
    System { key: crate::system::Key, value: crate::system::Value },
    /// A scripted event of the fake brightness happens (`events` of its file, ADR 0114): the listing it leaves is written.
    BrightnessFake { event: crate::brightness::FakeEvent },
    /// The kernel's socket of `kachel/brightness` has something to read (a backlight event, ADR 0114). It is not a timer.
    Brightness,
    /// A worker of an external monitor of `kachel/brightness` answered (ADR 0114 as amended for M17, #350).
    Monitor(crate::brightness::monitors::Reply),
    /// The timer of a fake monitor of `kachel/brightness` is due: its job is done (#350, on the timers of the loop, no thread).
    MonitorTick { id: u64 },
    /// The scan of the external monitors is due: the DRM events of one second are joined into it.
    MonitorScan,
    /// Callers of `set` of external monitors are answered (a set that could not wait for its monitor).
    MonitorAnswers(Vec<crate::brightness::monitors::Answered>),
    /// The timer of the idle watch of `ms` (ADR 0118): the user is idle for it when it is due. It is not a source's timer.
    IdleTimer { ms: u64 },
    /// A scripted input of the fake idle happens (`input_ms` of its file, #311): every watch is active again.
    IdleInput,
    /// A report of the idle thread of a display (ADR 0118): a watch changed, or nothing can be told. It is not a timer.
    IdleReport { report: crate::idle::Report },
    /// The Caps Lock light is `value` now: a report of the keyboard thread, or a step of the fake's script (#354).
    KeyboardReport { value: Option<bool> },
    /// The answer of a `switch_keyboard_layout` call (#354): its callback runs with `error`, which is empty when there is none.
    LayoutAnswer { id: u64, error: String },
    /// A scripted event of the fake nightlight happens (`events` of its file, ADR 0121): the values it changes are written.
    NightlightFake { event: crate::nightlight::FakeEvent },
    /// A report of the gamma thread of `kachel/nightlight` (ADR 0121): the problem changed. It is not a timer.
    NightlightReport { report: crate::nightlight::Report },
    /// A scripted event of the fake clipboard happens (`events` of its file, ADR 0115): the copy is recorded.
    ClipboardFake { event: crate::clipboard::FakeEvent },
    /// The answer of a check of `kachel lock` comes (ADR 0117): it is applied, and `callback` runs as a handler with it.
    LockAnswer { callback: Owned, span: Span },
    /// The leaving motion of a granted check is over: the run ends (`lock.linger`, ADR 0117).
    LockLeave,
    /// The checker of `kachel lock` woke the loop: a waiting check may have its answer now (ADR 0117). It is not a timer.
    LockWake,
    /// The preview of a picture of `kachel/clipboard` is made by its thread (ADR 0115). It is not a timer.
    ClipboardPreview { id: u64, preview: crate::clipboard::Preview },
    /// A report of the real clipboard's thread: a copy read from the display, or the reason why nothing is recorded.
    ClipboardReport { report: crate::clipboard::Report },
    /// An event of the niri service: a scripted one of the fake, or one that an action makes niri report (ADR 0027), or
    /// one read from the niri socket (ADR 0029).
    Niri(niri_ipc::Event),
    /// A scripted monitor of the fake niri is plugged in or out (ADR 0094).
    NiriPlug(Happening),
    /// A change set the monitors of the fake niri: the sources that read them are written again (ADR 0094).
    NiriMonitors,
    /// The outputs of niri may have changed a moment ago: asks for them (ADR 0094).
    NiriAsk,
    /// The socket backend of niri retries its connection after its backoff (ADR 0029).
    NiriRetry,
    /// The event stream of the socket backend ended (ADR 0029).
    NiriLost,
    /// The answer of a request to niri, posted by its worker thread (ADR 0029).
    NiriAnswer(Answer),
    /// The file that names the zone of the system may have changed (ADR 0025, amended for M17). It is not a timer.
    Zone,
    /// A callback of the shell itself, such as the reload that waits for the edits to settle (ADR 0034). The name
    /// identifies the timer for `debounce`.
    Host { name: &'static str, callback: Rc<dyn Fn()> },
}

/// An open process (SPEC 9.3): a one-shot `run` source, an action with a callback, a `lines` source, or a conversation with
/// polkit's helper (ADR 0121). `child` is the pid of the running child; it is None while the process waits for its restart.
pub(crate) struct ProcEntry {
    kind: ProcKind,
    spec: Spec,
    child: Option<Running>,
    /// When the current child started (ms, on the loop's clock).
    started: i64,
    /// The delay of the next restart of a `lines` source (ms).
    backoff: i64,
}

impl Drop for ProcEntry {
    /// A process that is dropped is closed: its waiting worker is freed, a conversation's socket is shut, and its child is
    /// terminated (the worker reaps it). A reload or the end of the run drops every entry this way.
    fn drop(&mut self) {
        if let ProcKind::Lines { credits, .. } | ProcKind::Talk { credits, .. } = &self.kind {
            credits.close();
        }
        if let ProcKind::Talk { socket: Some(socket), .. } = &self.kind {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        if let Some(running) = &self.child {
            running.terminate();
        }
    }
}

pub(crate) enum ProcKind {
    /// `proc.run`: the cell holds `Pending`, then `Done(result)`.
    Run { cell: NodeId },
    /// `proc.spawn`: the callback, as runtime words, is called with the result, at `span` (the call of `proc.spawn`).
    Spawn { callback: Owned, span: Span },
    /// `proc.lines`: the cell holds the last `keep` lines, which are kept in `lines`. `credits` limits the lines waiting in the loop.
    Lines { cell: NodeId, keep: usize, lines: VecDeque<Arc<str>>, credits: Credits },
    /// A conversation with polkit's helper (`kachel/polkit`, ADR 0121): each line of the helper calls `callback` with its tag
    /// and text, then `END` with the status. `writes` takes the answers; `socket` is kept to shut a socket helper.
    Talk { callback: Owned, span: Span, credits: Credits, writes: WriteSender<Vec<u8>>, socket: Option<UnixStream> },
}

impl ProcKind {
    /// The cell of a source, if the process is one.
    fn cell(&self) -> Option<NodeId> {
        match self {
            ProcKind::Run { cell } | ProcKind::Lines { cell, .. } => Some(*cell),
            ProcKind::Spawn { .. } | ProcKind::Talk { .. } => None,
        }
    }
}

/// The events that are due, in order (see `Sched::queue`).
pub(crate) type Queue = VecDeque<(Option<u64>, Action)>;

/// Queues a look at the files of `std/fs`, if none is queued.
fn queue_files(queue: &RefCell<Queue>) {
    let mut queue = queue.borrow_mut();
    if !queue.iter().any(|(_, action)| matches!(action, Action::Files)) {
        queue.push_back((None, Action::Files));
    }
}

/// Queues a look at the zone of the system, if none is queued.
fn queue_zone(queue: &RefCell<Queue>) {
    let mut queue = queue.borrow_mut();
    if !queue.iter().any(|(_, action)| matches!(action, Action::Zone)) {
        queue.push_back((None, Action::Zone));
    }
}

/// A timer that is scheduled and not yet handled: its action, and its calloop token (real time only).
struct Pending {
    action: Action,
    token: Option<RegistrationToken>,
    /// The time the timer is due, in the clock of `Sched::now_ms` (#122).
    due: i64,
}

/// The name of the timer that wakes the loop while an inspector `wait` is parked (#122). It is not a timer of the program, so
/// `Runtime::next_timer_due` leaves it out.
pub(crate) const WAIT_WAKE: &str = "inspector.wait";

/// The state of the loop that the signals of the program need: the clock, the timers, and the queue of timers that are due.
pub(crate) struct Sched {
    fake: Option<Fake>,
    /// The covers of `kachel/media` (#274): the thread that loads them, and the cells that wait for each address.
    pub(crate) covers: Covers,
    /// The programs of `kachel/apps` (ADR 0112): the thread that reads them, and the cells that show the list.
    pub(crate) apps: crate::apps::thread::Apps,
    /// The service of `kachel/audio` (ADR 0113, #287): its backend, and the cells that show the listing.
    pub(crate) audio: crate::audio::Service,
    /// The service of `kachel/brightness` (ADR 0114, #291): its backend, the open sets, and the cells that show the listing.
    pub(crate) brightness: crate::brightness::Service,
    /// The service of `kachel/system` (ADR 0121, #344): its backend, the measurements, and the cells that show them.
    pub(crate) system: crate::system::Service,
    /// The service of `kachel/clipboard` (ADR 0115, #292): its backend, the history, and the cells that show it.
    pub(crate) clipboard: crate::clipboard::Service,
    /// The service of `kachel/idle` (ADR 0118, #311): its backend and the watches with their cells.
    pub(crate) idle: crate::idle::Service,
    /// The service of `kachel/keyboard` (ADR 0121, #354): its backend, the light, and the cells that show it.
    pub(crate) keyboard: crate::keyboard::Service,
    /// Whether the carried watches are to be swept after the first iteration of the run (see `idle_sweep`).
    pub(crate) idle_sweep_pending: bool,
    /// The service of `kachel/nightlight` (ADR 0121, #347): its backend, the wanted temperature and the cells that show them.
    pub(crate) nightlight: crate::nightlight::Service,
    /// The service of `kachel lock` (ADR 0117, #307): its checker, the check in progress, and the answers.
    pub(crate) lock: crate::lock::Service,
    /// The service of `std/http` (ADR 0125, #342): its fake, if the run has one.
    pub(crate) http: crate::http::Service,
    /// The virtual time of a fake clock, in ms; it is the start until the clock moves.
    now: i64,
    /// When the scheduler was made: the origin of `frame_time_ms` on a real clock (ADR 0032).
    started: Instant,
    pub(crate) handle: LoopHandle<'static, ()>,
    /// The events that are due, in order: the id of a timer (None for a process event), and the action. Filled by the
    /// calloop callbacks (real time), by the fake clock, and by the channel of the processes.
    pub(crate) queue: Rc<RefCell<Queue>>,
    pending: HashMap<u64, Pending>,
    /// The fake timers by (due, id), earliest first. Stale entries (cancelled timers) are skipped when they reach the top.
    heap: BinaryHeap<Reverse<(i64, u64)>>,
    next_id: u64,
    /// The open processes by id (SPEC 9.3).
    procs: HashMap<u64, ProcEntry>,
    next_proc: u64,
    /// The channel the worker threads post their events to.
    tx: Sender<(u64, ProcEvent)>,
    /// The pictures whose colors `kachel/material` waits for (ADR 0092).
    pub(crate) pictures: Pictures,
    /// The files that `std/fs` reads and writes: the real ones or a fake (ADR 0093).
    pub(crate) files: Files,
    /// The open sources of `std/fs`, and the token of the source that waits for their inotify.
    follow: Follow,
    follow_token: Option<RegistrationToken>,
    /// Whether a timer runs that looks at the files again (`Follow::changes`).
    follow_again: Rc<Cell<bool>>,
    /// The watch of the zone of the system, for a real clock whose program shows times (ADR 0025, amended for M17), and the
    /// zone that is installed now.
    zone_watch: Option<ZoneWatch>,
    zone_now: Option<Tz>,
    /// The niri service of the run: its state (ADR 0027).
    pub(crate) niri: Niri,
    /// The backend of the niri service, set by the runtime. It is taken out while it runs (see `with_backend`).
    niri_backend: Option<Box<dyn Backend>>,
    /// Whether the service has been started, which its backend does before the first read or action.
    niri_started: bool,
    /// The requests to niri whose answer has not come yet (ADR 0029). The loop waits for them.
    pub(crate) niri_inflight: usize,
    /// The callbacks of the calls of `change_monitor` that wait for their answer, and where each was called.
    niri_callbacks: BTreeMap<u64, (Owned, Span)>,
    /// The switches of layouts that wait for niri's keyboard layouts, which the connection has not reported yet: the id of
    /// the call and the index. They are answered when the layouts come, or all with an error when the connection ends (#354).
    layout_waiting: Vec<(u64, i64)>,
    next_niri_callback: u64,
    /// The open calls of `kachel/dbus` (ADR 0102): each is answered once, by its answer or by its limit.
    pub(crate) dbus: crate::dbus::Calls,
    /// Whether the calls go to the real bus (ADR 0102, point 6): `--real dbus`, or a run that connects by default.
    real_dbus: bool,
    /// The channel the threads of the real bus post their news to: the replies of calls and the updates of watches.
    dbus_answers: Sender<crate::dbus::real::News>,
    /// The objects that this run serves, with their handlers: one `Served` for each bus (0 session, 1 system, #297).
    pub(crate) served: [crate::dbus::serve::Served<DbusHandler>; 2],
    /// The calls that a method answering later has not answered yet, by their number (#297). Each is answered once.
    pub(crate) dbus_open: BTreeMap<u64, DbusOpen>,
    /// The descriptors that answers of calls brought, by their number, while their callbacks may hold them (ADR 0116).
    /// A descriptor that is not held is closed when its callback has ended.
    pub(crate) descriptors: BTreeMap<u64, Held>,
    /// The well-known names that the program asked this run to own (`own`, #265).
    pub(crate) dbus_names: BTreeSet<String>,
    /// The object that `serve` is building, between its natives (#265).
    pub(crate) dbus_draft: Option<DbusDraft>,
    /// The functions this run offers to other programs (ADR 0111, #283), in the order of the offers.
    pub(crate) offers: Vec<Offer>,
    /// Whether main has returned (`start_main`): the calls of other programs go to their handlers only from then on.
    pub(crate) dbus_ready: bool,
    /// The calls of other programs that came before main returned, in order: they go on when it has (#265).
    pub(crate) dbus_held: VecDeque<Action>,
    /// The watches of `kachel/dbus` that are open: the sources' cells and the handlers of `on_signal` (#263).
    pub(crate) dbus_watches: crate::dbus::watch::Watches,
    /// The channel the worker threads of niri post their answers to.
    pub(crate) reply: Sender<Answer>,
    /// Whether a connected niri and followed files keep the loop waiting, as a running child does (`kachel run`, not `render
    /// --advance`).
    keep_sources: bool,
    /// An inspector socket is open (ADR 0031): the run is kept alive while it is open.
    pub(crate) inspector: bool,
    /// A backend is connected to the display (ADR 0032): the run is kept alive while it is connected.
    pub(crate) connected: bool,
    /// The fake clock is held (ADR 0031): it moves only with `advance`, not when the loop is idle.
    pub(crate) hold_clock: bool,
    /// The jobs of background threads (M7-12, `Runtime::background`): while one is in flight the loop is busy.
    background: Option<Arc<AtomicUsize>>,
    /// The watch of the project, once it runs (`watch_files`): the directories of the shown pictures are set in it.
    watch: Option<Rc<RefCell<FileWatch>>>,
    /// The surfaces of a shell and the `each_output` watchers (ADR 0030).
    pub(crate) surfaces: Surfaces,
    /// The activation tokens: whether an input handler runs, and the requests that wait for their answer (ADR 0103).
    pub(crate) tokens: Tokens,
    /// The panics of the callbacks of `time.after`, `proc.spawn` and `shell.each_output`: each aborts its callback only
    /// (ADR 0009), and is reported by the caller.
    pub(crate) panics: Vec<Panic>,
    /// The scripted events of the fake niri, by the id of their timer, with their due time (ms, on the loop's clock). A
    /// handled one leaves `pending`, so the events still waiting are those whose id is in `pending` (`Runtime::take_fakes`).
    scripted_due: BTreeMap<u64, i64>,
}

impl Sched {
    fn new(clock: Clock, handle: LoopHandle<'static, ()>) -> Self {
        let (fake, now) = match clock {
            Clock::Real => (None, 0),
            Clock::Fake(fake) => {
                let now = fake.start;
                (Some(fake), now)
            }
        };
        let queue: Rc<RefCell<Queue>> = Rc::new(RefCell::new(VecDeque::new()));
        let (tx, rx) = channel::channel::<(u64, ProcEvent)>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(rx, move |event, _, _| {
                if let channel::Event::Msg((proc, event)) = event {
                    posted.borrow_mut().push_back((None, Action::Proc { proc, event }));
                }
            })
            .expect("the event loop accepts the channel of the processes");
        let (clipboard_previews, made_previews) = channel::channel::<(u64, crate::clipboard::Preview)>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(made_previews, move |event, _, _| {
                if let channel::Event::Msg((id, preview)) = event {
                    posted.borrow_mut().push_back((None, Action::ClipboardPreview { id, preview }));
                }
            })
            .expect("the event loop accepts the channel of the clipboard previews");
        let (http_answers, made_http) = channel::channel::<(u64, crate::http::Reply)>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(made_http, move |event, _, _| {
                if let channel::Event::Msg((id, reply)) = event {
                    posted.borrow_mut().push_back((None, Action::HttpAnswer { id, reply }));
                }
            })
            .expect("the event loop accepts the channel of the HTTP answers");
        let (clipboard_reports, made_reports) = channel::channel::<crate::clipboard::Report>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(made_reports, move |event, _, _| {
                if let channel::Event::Msg(report) = event {
                    posted.borrow_mut().push_back((None, Action::ClipboardReport { report }));
                }
            })
            .expect("the event loop accepts the channel of the clipboard reports");
        let (idle_reports, made_idle) = channel::channel::<crate::idle::Report>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(made_idle, move |event, _, _| {
                if let channel::Event::Msg(report) = event {
                    posted.borrow_mut().push_back((None, Action::IdleReport { report }));
                }
            })
            .expect("the event loop accepts the channel of the idle reports");
        let (keyboard_reports, made_keyboard) = channel::channel::<crate::keyboard::Report>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(made_keyboard, move |event, _, _| {
                if let channel::Event::Msg(value) = event {
                    posted.borrow_mut().push_back((None, Action::KeyboardReport { value }));
                }
            })
            .expect("the event loop accepts the channel of the keyboard reports");
        let (nightlight_reports, made_nightlight) = channel::channel::<crate::nightlight::Report>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(made_nightlight, move |event, _, _| {
                if let channel::Event::Msg(report) = event {
                    posted.borrow_mut().push_back((None, Action::NightlightReport { report }));
                }
            })
            .expect("the event loop accepts the channel of the nightlight reports");
        let (colors, chosen) = channel::channel::<(u64, PictureOutcome)>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(chosen, move |event, _, _| {
                if let channel::Event::Msg((id, outcome)) = event {
                    posted.borrow_mut().push_back((None, Action::Picture { id, outcome }));
                }
            })
            .expect("the event loop accepts the channel of the pictures");
        let (reply, answers) = channel::channel::<Answer>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answers, move |event, _, _| {
                if let channel::Event::Msg(answer) = event {
                    posted.borrow_mut().push_back((None, Action::NiriAnswer(answer)));
                }
            })
            .expect("the event loop accepts the channel of niri");
        let (app_listings, answered_apps) = channel::channel::<crate::apps::thread::Listing>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered_apps, move |event, _, _| {
                if let channel::Event::Msg(listing) = event {
                    posted.borrow_mut().push_back((None, Action::Apps(listing)));
                }
            })
            .expect("the event loop accepts the channel of the programs");
        let (system_answers, answered_system) = channel::channel::<(crate::system::Key, crate::system::Value)>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered_system, move |event, _, _| {
                if let channel::Event::Msg((key, value)) = event {
                    posted.borrow_mut().push_back((None, Action::System { key, value }));
                }
            })
            .expect("the event loop accepts the channel of the system");
        let (audio_listings, answered_audio) = channel::channel::<crate::audio::Listing>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered_audio, move |event, _, _| {
                if let channel::Event::Msg(_) = event {
                    posted.borrow_mut().push_back((None, Action::Audio));
                }
            })
            .expect("the event loop accepts the channel of the audio");
        let (monitor_replies, answered_monitors) = channel::channel::<crate::brightness::monitors::Reply>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered_monitors, move |event, _, _| {
                if let channel::Event::Msg(reply) = event {
                    posted.borrow_mut().push_back((None, Action::Monitor(reply)));
                }
            })
            .expect("the event loop accepts the channel of the external monitors");
        // The workers of the external monitors send through this sink (a mutex makes it shareable between threads).
        let monitor_replies = std::sync::Mutex::new(monitor_replies);
        let monitor_sink = crate::brightness::monitors::Sink(Arc::new(move |reply| {
            if let Ok(tx) = monitor_replies.lock() {
                let _ = tx.send(reply);
            }
        }));
        let (spectrum_frames, answered_spectrum) = channel::channel::<crate::audio::SpectrumFrame>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered_spectrum, move |event, _, _| {
                if let channel::Event::Msg(frame) = event {
                    posted.borrow_mut().push_back((None, Action::Spectrum(frame)));
                }
            })
            .expect("the event loop accepts the channel of the spectrum");
        let (cover_answers, answered_covers) = channel::channel::<covers::Answer>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered_covers, move |event, _, _| {
                if let channel::Event::Msg(answer) = event {
                    posted.borrow_mut().push_back((None, Action::Cover(answer)));
                }
            })
            .expect("the event loop accepts the channel of the covers");
        let (dbus_answers, answered) = channel::channel::<crate::dbus::real::News>();
        let posted = Rc::clone(&queue);
        handle
            .insert_source(answered, move |event, _, _| {
                if let channel::Event::Msg(news) = event {
                    let action = match news {
                        crate::dbus::real::News::Reply(id, reply) => Action::DbusAnswer { id, reply },
                        crate::dbus::real::News::Update(id, update) => Action::DbusUpdate { id, update },
                        crate::dbus::real::News::Unreachable { bus, message } => {
                            Action::DbusUnreachable { bus, message }
                        }
                        crate::dbus::real::News::Called { bus, token, call } => Action::DbusCalled { bus, token, call },
                        crate::dbus::real::News::Warn { code, message } => {
                            // Each code is written in full, so that every message of stderr is found by its code.
                            if code == "W0022" {
                                crate::logged_eprintln!("warning[W0022]: dbus: {message}");
                            } else {
                                crate::logged_eprintln!("warning[W0021]: dbus: {message}");
                            }
                            return;
                        }
                    };
                    posted.borrow_mut().push_back((None, action));
                }
            })
            .expect("the event loop accepts the channel of D-Bus");
        Sched {
            fake,
            now,
            handle,
            queue,
            pending: HashMap::new(),
            heap: BinaryHeap::new(),
            next_id: 0,
            procs: HashMap::new(),
            next_proc: 0,
            tx,
            pictures: Pictures::new(colors),
            files: Files::default(),
            follow: Follow::default(),
            follow_token: None,
            follow_again: Rc::default(),
            zone_watch: None,
            zone_now: None,
            niri: Niri::empty(),
            niri_backend: None,
            niri_started: false,
            niri_inflight: 0,
            niri_callbacks: BTreeMap::new(),
            layout_waiting: Vec::new(),
            next_niri_callback: 0,
            dbus: crate::dbus::Calls::new(Box::new(crate::dbus::NoBus)),
            real_dbus: false,
            dbus_answers,
            dbus_watches: Default::default(),
            served: [
                crate::dbus::serve::Served::new(&machine_id(false)),
                crate::dbus::serve::Served::new(&machine_id(false)),
            ],
            dbus_open: BTreeMap::new(),
            descriptors: BTreeMap::new(),
            dbus_names: BTreeSet::new(),
            dbus_draft: None,
            offers: Vec::new(),
            covers: Covers::new(cover_answers),
            apps: {
                let config = crate::apps::Config::from_vars(
                    |name| std::env::var(name).ok(),
                    std::env::var_os("HOME").map(std::path::PathBuf::from),
                    crate::icons::headless(),
                );
                crate::apps::thread::Apps::new(
                    app_listings,
                    config,
                    crate::apps::thread::real_reader(),
                    crate::icons::headless(),
                )
            },
            audio: {
                let mut audio = crate::audio::Service::new(audio_listings, crate::icons::headless());
                audio.set_spectrum_sender(spectrum_frames);
                audio
            },
            brightness: {
                let mut service = crate::brightness::Service::new();
                service.set_sink(monitor_sink);
                service
            },
            system: crate::system::Service::new(system_answers),
            clipboard: crate::clipboard::Service::new(clipboard_previews, clipboard_reports),
            idle: crate::idle::Service::with_reports(idle_reports),
            keyboard: crate::keyboard::Service::with_reports(keyboard_reports),
            idle_sweep_pending: false,
            nightlight: crate::nightlight::Service::with_reports(nightlight_reports),
            lock: crate::lock::Service::default(),
            http: crate::http::Service::new(http_answers, crate::http::real_runner()),
            dbus_ready: false,
            dbus_held: VecDeque::new(),
            reply,
            keep_sources: false,
            inspector: false,
            connected: false,
            hold_clock: false,
            surfaces: Surfaces::default(),
            tokens: Tokens::default(),
            background: None,
            watch: None,
            panics: Vec::new(),
            scripted_due: BTreeMap::new(),
            started: Instant::now(),
        }
    }

    /// Schedules a scripted event of the fake D-Bus, and remembers its due time (see `scripted_due`).
    pub(crate) fn schedule_dbus(&mut self, event: crate::dbus::FakeEvent) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let delay = event.after_ms;
        let id = self.schedule(delay, Action::DbusFake { event });
        self.scripted_due.insert(id, due);
    }

    /// Schedules an event of the fake audio's script, and remembers its due time (see `scripted_due`).
    pub(crate) fn schedule_audio(&mut self, event: crate::audio::FakeEvent) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let delay = event.after_ms;
        let id = self.schedule(delay, Action::AudioFake { event });
        self.scripted_due.insert(id, due);
    }

    /// Schedules a step of the fake keyboard's script: the light is `value` after `after_ms` (#354).
    pub(crate) fn schedule_keyboard(&mut self, after_ms: i64, value: Option<bool>) {
        let due = self.now_ms().saturating_add(after_ms.max(0));
        let id = self.schedule(after_ms, Action::KeyboardReport { value });
        self.scripted_due.insert(id, due);
    }

    /// Schedules an event of the fake system's script, and remembers its due time (see `scripted_due`).
    pub(crate) fn schedule_system(&mut self, event: crate::system::FakeEvent) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let delay = event.after_ms;
        let id = self.schedule(delay, Action::SystemFake { event });
        self.scripted_due.insert(id, due);
    }

    /// Schedules an event of the fake brightness's script, and remembers its due time (see `scripted_due`).
    pub(crate) fn schedule_brightness(&mut self, event: crate::brightness::FakeEvent) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let delay = event.after_ms;
        let id = self.schedule(delay, Action::BrightnessFake { event });
        self.scripted_due.insert(id, due);
    }

    /// Schedules an event of the fake nightlight's script, and remembers its due time (see `scripted_due`).
    pub(crate) fn schedule_nightlight(&mut self, event: crate::nightlight::FakeEvent) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let delay = event.after_ms;
        let id = self.schedule(delay, Action::NightlightFake { event });
        self.scripted_due.insert(id, due);
    }

    /// Schedules an event of the fake clipboard's script, and remembers its due time (see `scripted_due`).
    pub(crate) fn schedule_clipboard(&mut self, event: crate::clipboard::FakeEvent) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let delay = event.after_ms;
        let id = self.schedule(delay, Action::ClipboardFake { event });
        self.scripted_due.insert(id, due);
    }

    /// Schedules an input of the fake idle at the fake clock's time `due` (see `scripted_due`).
    pub(crate) fn schedule_idle_input(&mut self, due: i64) {
        let delay = due - self.timer_now();
        let id = self.schedule(delay, Action::IdleInput);
        self.scripted_due.insert(id, due);
    }

    /// Opens the watch of `ms` for `cell` (ADR 0118). A new watch starts its timer on the fake clock.
    pub(crate) fn idle_open(&mut self, ms: u64, cell: NodeId) {
        let now = self.timer_now();
        if !self.idle.open(ms, cell, now) {
            return;
        }
        if matches!(self.idle.backend(), crate::idle::Backend::Fake(_)) {
            self.schedule(ms as i64, Action::IdleTimer { ms });
        } else {
            self.idle.real_watch(ms);
        }
    }

    /// A report of the idle thread: the cells that change, with their values.
    pub(crate) fn idle_report(&mut self, report: crate::idle::Report) -> Vec<(NodeId, bool)> {
        self.idle.report(report)
    }

    /// After the start of a run: the carried watches that nothing read are ended (see `Service::sweep`).
    pub(crate) fn idle_sweep(&mut self) {
        let ended = self.idle.sweep();
        self.cancel_where(|action| matches!(action, Action::IdleTimer { ms } if ended.contains(ms)));
    }

    /// The timer of the watch of `ms` is due: returns the cells that become idle.
    pub(crate) fn idle_timer(&mut self, ms: u64) -> Vec<NodeId> {
        let now = self.timer_now();
        self.idle.timer(ms, now)
    }

    /// The fake's input happens: every watch is active again, and its timer starts over. Returns the cells that were idle.
    pub(crate) fn idle_input(&mut self) -> Vec<NodeId> {
        let now = self.timer_now();
        let (cleared, timers) = self.idle.input(now);
        self.cancel_where(|action| matches!(action, Action::IdleTimer { .. }));
        for (ms, due) in timers {
            self.schedule((due - now).max(0), Action::IdleTimer { ms });
        }
        cleared
    }

    /// Starts `kachel/brightness` at its first use (ADR 0114): the displays are read, and the kernel's socket is watched by the
    /// loop. Its readable events queue `Action::Brightness`, which reads the socket. Nothing is started again.
    pub(crate) fn brightness_start(&mut self) {
        let fd = self.brightness.ensure_started();
        self.schedule_monitor_ticks();
        let Some(fd) = fd else {
            return;
        };
        let queue = Rc::clone(&self.queue);
        let source = calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level);
        let _ = self.handle.insert_source(source, move |_, _, _| {
            queue.borrow_mut().push_back((None, Action::Brightness));
            Ok(calloop::PostAction::Continue)
        });
    }

    /// Schedules the timers that the fake monitors of `kachel/brightness` need: a job is done when its timer is due (ADR 0114 as
    /// amended for M17). A timer of a monitor that has left does nothing.
    pub(crate) fn schedule_monitor_ticks(&mut self) {
        for (delay, id) in self.brightness.take_ticks() {
            self.schedule(delay.max(0), Action::MonitorTick { id });
        }
    }

    /// Schedules a scripted event of the fake niri, and remembers its due time (see `scripted_due`).
    fn schedule_scripted(&mut self, event: Scripted) {
        let due = self.timer_now().saturating_add(event.after_ms.max(0));
        let action = match event.what {
            Happening::Event(event) => Action::Niri(event),
            plug => Action::NiriPlug(plug),
        };
        let id = self.schedule(event.after_ms, action);
        self.scripted_due.insert(id, due);
    }

    /// Runs `f` with the backend of niri and the loop's state. The backend is taken out meanwhile, so it cannot be reached
    /// from `f` through the service.
    pub(crate) fn with_backend<R>(&mut self, f: impl FnOnce(&mut dyn Backend, &mut Sched) -> R) -> R {
        let mut backend = self.niri_backend.take().expect("the niri backend is not in use");
        let result = f(backend.as_mut(), self);
        self.niri_backend = Some(backend);
        result
    }

    /// Starts the niri backend, once, before its first read or action (ADR 0029).
    pub(crate) fn niri_start(&mut self) {
        if !self.niri_started {
            self.niri_started = true;
            self.with_backend(|backend, sched| backend.start(sched));
        }
    }

    /// The words of a niri source now (ADR 0027, ADR 0036 "Services (M3-06)").
    pub(crate) fn niri_value(&mut self, program: &Program, op: NiriOp) -> Owned {
        let started = self.niri_started;
        self.niri_start();
        if op == NiriOp::Monitors && !self.niri.monitors_read {
            self.niri.monitors_read = true;
            // Nobody asked for the monitors since the service started, so they may be old.
            if started && self.surfaces.external_outputs {
                self.ask_outputs();
            }
        }
        self.niri.value(program, op)
    }

    /// The outputs may have changed: asks niri for them (ADR 0094), if the service runs and something needs the answer. Where
    /// another backend knows the outputs (ADR 0032), only `niri.monitors` does.
    fn ask_outputs(&mut self) {
        if self.niri_started && (!self.surfaces.external_outputs || self.niri.monitors_read) {
            self.with_backend(|backend, sched| backend.outputs_changed(sched));
        }
    }

    /// Whether an action can reach niri (see `Backend::takes_actions`).
    pub(crate) fn niri_takes_actions(&self) -> bool {
        self.niri_backend.as_ref().is_some_and(|backend| backend.takes_actions())
    }

    /// Makes a niri action. The events that the fake reports for it come back; the socket reports none (ADR 0029).
    pub(crate) fn niri_act(&mut self, action: niri_ipc::Action) -> Vec<niri_ipc::Event> {
        self.niri_start();
        self.with_backend(|backend, sched| backend.act(sched, action))
    }

    /// Changes the monitor `name` (ADR 0094). `callback` gets the error, or an empty string, as a handler.
    pub(crate) fn change_monitor(&mut self, name: &str, changes: Changes, callback: Owned, span: Span) {
        self.niri_start();
        let id = self.next_niri_callback;
        self.next_niri_callback += 1;
        self.niri_callbacks.insert(id, (callback, span));
        self.with_backend(|backend, sched| backend.change_monitor(sched, id, name.to_string(), changes));
    }

    /// Switches to the keyboard layout `index` (#354). An index that niri does not list is an error of the call: nothing is
    /// sent, and the callback gets the error. A connection that has not reported its layouts yet makes the call wait for them,
    /// so the first switch of a program is not lost to the connection (ADR 0029); a connection that ends first, or none, is an
    /// error of the call. The callback runs exactly once.
    pub(crate) fn switch_keyboard_layout(&mut self, index: i64, callback: Owned, span: Span) {
        self.niri_start();
        let id = self.next_niri_callback;
        self.next_niri_callback += 1;
        self.niri_callbacks.insert(id, (callback, span));
        if self.niri.keyboard_layouts().is_none() && self.niri_backend.as_ref().is_some_and(|b| b.layouts_to_come()) {
            self.layout_waiting.push((id, index));
        } else {
            self.answer_layout_switch(id, index);
        }
    }

    /// Answers a switch of a layout once niri's layouts are known: the index is checked, and the switch is sent or refused.
    fn answer_layout_switch(&mut self, id: u64, index: i64) {
        let known = match self.niri.keyboard_layouts() {
            None => Err("niri has no keyboard layouts".to_string()),
            Some(_) => u8::try_from(index)
                .ok()
                .filter(|idx| self.niri.has_layout(*idx))
                .ok_or_else(|| format!("there is no keyboard layout {index}")),
        };
        match known {
            Ok(idx) => {
                let events =
                    self.niri_act(niri_ipc::Action::SwitchLayout { layout: niri_ipc::LayoutSwitchTarget::Index(idx) });
                for event in events {
                    self.schedule(0, Action::Niri(event));
                }
                self.schedule(0, Action::LayoutAnswer { id, error: String::new() });
            }
            Err(error) => {
                self.schedule(0, Action::LayoutAnswer { id, error });
            }
        }
    }

    /// Answers the waiting switches of layouts, once niri has reported its layouts (#354).
    pub(crate) fn resolve_layout_switches(&mut self) {
        if self.niri.keyboard_layouts().is_none() || self.layout_waiting.is_empty() {
            return;
        }
        for (id, index) in std::mem::take(&mut self.layout_waiting) {
            self.answer_layout_switch(id, index);
        }
    }

    /// The connection ended before niri reported its layouts: the waiting switches get an error (#354).
    pub(crate) fn fail_layout_switches(&mut self) {
        for (id, _) in std::mem::take(&mut self.layout_waiting) {
            self.schedule(
                0,
                Action::LayoutAnswer {
                    id,
                    error: "the connection to niri ended before it reported its keyboard layouts".to_string(),
                },
            );
        }
    }

    /// Whether the niri backend has an open connection.
    fn niri_connected(&self) -> bool {
        self.niri_backend.as_ref().is_some_and(|backend| backend.connected())
    }

    /// Schedules the zone changes of the fake clock's events: each one runs the look at the zone, as a change of the system's zone
    /// does (`Action::Zone`).
    fn schedule_clock_zones(&mut self) {
        let Some(fake) = self.fake.as_ref() else { return };
        let delays: Vec<i64> = fake.events.iter().filter(|e| e.zone.is_some()).map(|e| e.at - self.now).collect();
        for delay in delays {
            self.schedule(delay, Action::Zone);
        }
    }

    /// The time that timers are due from, in ms: the virtual time of a fake clock, which a jump of the wall clock does not move
    /// (the timers run on it as the monotonic clock does, ADR 0025), else the wall clock.
    fn timer_now(&self) -> i64 {
        match self.fake {
            Some(_) => self.now,
            None => self.now_ms(),
        }
    }

    /// The current time in ms: the virtual time of a fake clock, else the real time.
    pub(crate) fn now_ms(&self) -> i64 {
        match &self.fake {
            Some(fake) => fake.now_wall(self.now),
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
        }
    }

    /// The frame time in ms (ADR 0032): the virtual time of a fake clock, else the milliseconds of a monotonic clock since
    /// the scheduler was made. Unlike `now_ms` it never jumps with the wall clock.
    fn frame_time_ms(&self) -> i64 {
        match self.fake {
            Some(_) => self.now,
            None => i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX),
        }
    }

    /// The zone of `time.format`: the one of the fake clock (UTC if it names none), else the one of `TZ` when it is set, else
    /// the zone of the system (ADR 0025, amended for M17). UTC if none of them names a zone.
    pub(crate) fn zone(&self) -> Option<Tz> {
        match &self.fake {
            Some(fake) => fake.zone_at(self.now),
            None => time::zone_of_clock(&time::localtime_path()),
        }
    }

    /// Follows the zone of the system for a real clock, when the program uses `time.format` and no `TZ` is set (ADR 0025,
    /// amended for M17). The watch wakes the loop when the file that names the zone changes, and nothing at rest. A fake
    /// clock follows nothing.
    pub(crate) fn follow_zone(&mut self, uses_time_format: bool) {
        if !uses_time_format || self.fake.is_some() || std::env::var_os("TZ").is_some() {
            return;
        }
        match ZoneWatch::new(time::localtime_path()) {
            Ok(watch) => {
                let queue = Rc::clone(&self.queue);
                let source =
                    calloop::generic::Generic::new(watch.descriptor(), calloop::Interest::READ, calloop::Mode::Level);
                let _ = self.handle.insert_source(source, move |_, _, _| {
                    queue_zone(&queue);
                    Ok(calloop::PostAction::Continue)
                });
                self.zone_now = self.zone();
                self.zone_watch = Some(watch);
            }
            Err(e) => crate::logged_eprintln!("warning[W0010]: kachel/time cannot watch the zone of the system: {e}"),
        }
    }

    /// The zone of the system, read again after its file changed: the new zone when it is another than the installed one
    /// (ADR 0025, amended for M17), else None. The caller installs it.
    pub(crate) fn zone_changes(&mut self) -> Option<Option<Tz>> {
        // A fake clock has no watch: its zone changes are the scripted events, and each one asks here.
        let changed = match self.zone_watch.as_mut() {
            Some(watch) => watch.changed(),
            None => self.fake.is_some(),
        };
        if !changed {
            return None;
        }
        let zone = self.zone();
        if zone == self.zone_now {
            return None;
        }
        self.zone_now = zone;
        Some(zone)
    }

    /// `shell.activation_token` (ADR 0103, point 5): asks for a token. In an input handler, when a UI takes the
    /// requests, the request waits for the UI, which answers it with `token_answered`. Otherwise the answer is none,
    /// now.
    pub(crate) fn ask_token(&mut self, callback: Owned, span: Span) {
        if self.tokens.input && self.tokens.taken {
            let number = self.tokens.next;
            self.tokens.next += 1;
            self.tokens.unsent.push(number);
            self.tokens.open.push(TokenAsk { number, callback, span });
        } else {
            self.answer_token(callback, span, None);
        }
    }

    /// The UI's answer to the request `number`: a token, or None. The answer of a request that does not wait (one of an
    /// earlier generation, say) calls nothing.
    pub(crate) fn token_answered(&mut self, number: u64, token: Option<String>) {
        if let Some(at) = self.tokens.open.iter().position(|ask| ask.number == number) {
            let ask = self.tokens.open.remove(at);
            self.answer_token(ask.callback, ask.span, token);
        }
    }

    /// Records a line beside the calls of the fakes: in the niri fake's log when niri is faked, else in the D-Bus
    /// fake's (ADR 0027, ADR 0102), so that the log of `--fake-log` keeps the lines in order.
    fn record_fake_line(&self, line: &str) {
        match &self.niri_backend {
            Some(backend) if backend.is_fake() => backend.record_line(line),
            _ => self.dbus.record_line(line),
        }
    }

    /// Schedules the callback of a request with the token, or "" for none, and logs the answer as a line of the fakes'
    /// log, next to their calls (ADR 0027).
    fn answer_token(&mut self, callback: Owned, span: Span, token: Option<String>) {
        let token = token.filter(|token| !token.is_empty());
        let line = serde_json::json!({"ActivationToken": {"token": token}}).to_string();
        self.record_fake_line(&line);
        let value = Owned::new(vec![str_new(token.as_deref().unwrap_or(""))], type_info(&Ty::Str));
        self.schedule(0, Action::Answer { callback, value, span });
    }

    /// Takes the bindings of `shell.on_change` out of `changed` and queues their callbacks with the values that `value` gives, in
    /// the order of the calls. A panic of a binding is reported instead.
    pub(crate) fn queue_changes(&mut self, changed: &mut Vec<NodeId>, value: impl Fn(NodeId) -> Result<Owned, Panic>) {
        for change in &self.surfaces.changes {
            let Some(at) = changed.iter().position(|id| *id == change.id) else {
                continue;
            };
            changed.remove(at);
            let (callback, span) = (change.callback.clone(), change.span);
            match value(change.id) {
                Ok(value) => self.queue.borrow_mut().push_back((None, Action::Answer { callback, value, span })),
                Err(panic) => self.panics.push(panic),
            }
        }
    }

    /// Schedules `action` to be due after `delay` ms (none if it is negative). Returns the id of the timer.
    pub(crate) fn schedule(&mut self, delay: i64, action: Action) -> u64 {
        let delay = delay.max(0);
        let due = self.timer_now().saturating_add(delay);
        let id = self.next_id;
        self.next_id += 1;
        let token = if self.fake.is_none() {
            let queue = Rc::clone(&self.queue);
            let due_action = action.clone();
            let timer = Timer::from_duration(Duration::from_millis(delay as u64));
            let token = self
                .handle
                .insert_source(timer, move |_, _, _| {
                    queue.borrow_mut().push_back((Some(id), due_action.clone()));
                    TimeoutAction::Drop
                })
                .expect("the event loop accepts a timer");
            Some(token)
        } else {
            self.heap.push(Reverse((due, id)));
            None
        };
        self.pending.insert(id, Pending { action, token, due });
        id
    }

    /// Calls `callback` `delay` ms after the last call with `name` (a debounce, ADR 0034): an earlier call that is still
    /// waiting is cancelled.
    pub(crate) fn debounce(&mut self, name: &'static str, delay: i64, callback: Rc<dyn Fn()>) {
        self.cancel_where(|action| matches!(action, Action::Host { name: n, .. } if *n == name));
        self.schedule(delay, Action::Host { name, callback });
    }

    /// Answers the open call `id` of `kachel/dbus` with `reply`: its callback is scheduled now, and its limit ends with
    /// it, so that a run whose calls are answered does not wait for the limits (ADR 0102, point 3). A call that is not
    /// open (answered, or past its limit) is not answered again.
    /// Puts the descriptors of an answer in the table, so that its callback may hold them (ADR 0116).
    pub(crate) fn lend(&mut self, lent: crate::dbus::Lent) {
        for (number, descriptor) in lent.descriptors {
            let entry = Held { call: lent.call, request: lent.request.clone(), descriptor, held: false };
            self.descriptors.insert(number, entry);
        }
    }

    /// Closes the descriptors of the call `call` that its callback did not hold (ADR 0116).
    pub(crate) fn unlend(&mut self, call: u64) {
        self.descriptors.retain(|_, entry| entry.call != call || entry.held);
    }

    /// Holds the descriptor `number` (`hold`): true when it is held now. A number that is not in the table, such as 0 or
    /// one of a call that has ended, is not a descriptor here, and the answer is false.
    pub(crate) fn hold_descriptor(&mut self, number: u64) -> bool {
        let Some(entry) = self.descriptors.get_mut(&number) else {
            return false;
        };
        if !entry.held {
            entry.held = true;
            let line = crate::dbus::fake::descriptor_line("DbusHoldFd", &entry.request);
            self.dbus.record_line(&line);
        }
        true
    }

    /// Releases the descriptor `number` (`release`): a held one is closed. Any other number does nothing.
    pub(crate) fn release_descriptor(&mut self, number: u64) {
        if self.descriptors.get(&number).is_some_and(|entry| entry.held) {
            if let Some(entry) = self.descriptors.remove(&number) {
                let line = crate::dbus::fake::descriptor_line("DbusReleaseFd", &entry.request);
                self.dbus.record_line(&line);
                drop(entry.descriptor);
            }
        }
    }

    pub(crate) fn dbus_answer(&mut self, id: u64, reply: crate::dbus::Reply) {
        if let Some(answer) = self.dbus.answer(id, reply) {
            self.cancel_where(|action| matches!(action, Action::DbusLimit { id: limit } if *limit == id));
            self.schedule(0, answer);
        }
    }

    /// Cancels the timers whose action `matches`. A cancelled timer is never handled.
    pub(crate) fn cancel_where(&mut self, matches: impl Fn(&Action) -> bool) {
        let ids: Vec<u64> = self.pending.iter().filter(|(_, p)| matches(&p.action)).map(|(id, _)| *id).collect();
        for id in ids {
            if let Some(p) = self.pending.remove(&id) {
                if let Some(token) = p.token {
                    self.handle.remove(token);
                }
            }
        }
    }

    /// The number of timers scheduled and not yet handled.
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Whether nothing is pending: no timer, no event waiting to be handled, no child or request running, and no open
    /// surface (ADR 0030).
    fn idle(&self) -> bool {
        self.pending.is_empty()
            && self.queue.borrow().is_empty()
            && !self.busy()
            && !self.surfaces.has_open()
            && !(self.keep_sources && self.follow.waits())
            && !(self.keep_sources && !self.dbus_watches.is_empty())
            && !(self.keep_sources && self.keeps_dbus_objects())
            && !self.inspector
            && !self.connected
    }

    /// Whether the run owns a name or serves an object on the bus: it stays alive as long as it does (#265).
    fn keeps_dbus_objects(&self) -> bool {
        !self.dbus_names.is_empty() || !self.served.iter().all(|served| served.is_empty())
    }

    /// Whether a child is running, the color of a picture or the answer of a web request is still to come, or a request to
    /// niri is unanswered: their
    /// events are still to come, so the loop waits for them. A connected niri counts too while the run is kept alive
    /// (ADR 0029).
    fn busy(&self) -> bool {
        // A conversation with polkit's helper waits for the user, not the other way round: a fake clock that waited for its
        // next line would also stop the inspector that gives the answer.
        self.procs.values().any(|p| p.child.is_some() && !matches!(p.kind, ProcKind::Talk { .. }))
            || self.pictures.busy()
            || self.clipboard.busy()
            || self.http.busy()
            || self.niri_inflight > 0
            || (self.keep_sources && self.niri_connected())
            || self.background.as_ref().is_some_and(|jobs| jobs.load(Ordering::SeqCst) > 0)
            || self.lock.waits_for_answer()
    }

    /// Opens a source of `std/fs` that follows `path`; `make` makes its cell from its first value.
    pub(crate) fn follow_path(&mut self, what: What, path: &str, make: impl FnOnce(Owned) -> NodeId) -> NodeId {
        let (cell, made) = self.follow.open(what, path, &self.files, make);
        if let Some(fd) = made.then(|| self.follow.fd()).flatten() {
            let queue = Rc::clone(&self.queue);
            let source = calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level);
            let token = self.handle.insert_source(source, move |_, _, _| {
                queue_files(&queue);
                Ok(calloop::PostAction::Continue)
            });
            self.follow_token = token.ok();
        }
        cell
    }

    /// The program wrote a file. A real one is seen by inotify, one of the fake is told here.
    pub(crate) fn wrote_file(&mut self) {
        if self.files.fake().is_some() && self.follow.count() > 0 {
            self.follow.touch();
            queue_files(&self.queue);
        }
    }

    /// The new values of the sources of `std/fs` whose files changed. Sources that were read a moment ago are looked at
    /// again soon, in real time.
    fn changed_files(&mut self) -> Vec<(NodeId, Owned)> {
        let changes = self.follow.changes(&self.files);
        if let Some(delay) = changes.again_in.filter(|_| !self.follow_again.replace(true)) {
            let (queue, again) = (Rc::clone(&self.queue), Rc::clone(&self.follow_again));
            let timer = self.handle.insert_source(Timer::from_duration(delay), move |_, _, _| {
                again.set(false);
                queue_files(&queue);
                TimeoutAction::Drop
            });
            timer.expect("the event loop accepts a timer");
        }
        changes.values
    }

    /// Opens a process of `kind` for `spec` and starts it now. Returns its id.
    pub(crate) fn open_proc(&mut self, kind: ProcKind, spec: Spec) -> u64 {
        let id = self.next_proc;
        self.next_proc += 1;
        let started = self.now_ms();
        self.procs.insert(id, ProcEntry { kind, spec, child: None, started, backoff: BACKOFF_MIN });
        self.launch(id);
        id
    }

    /// Opens a conversation with polkit's helper (ADR 0121): `initial` is written first (the lines of the socket, or the
    /// cookie for a program), and the helper's lines call `callback` on the loop. Returns its id.
    pub(crate) fn open_talk(&mut self, callback: Owned, span: Span, pipe: talk::Pipe, initial: Vec<Vec<u8>>) -> u64 {
        let id = self.next_proc;
        self.next_proc += 1;
        let (tx_writes, rx_writes) = writes::channel::<Vec<u8>>();
        for line in initial {
            let _ = tx_writes.send(line);
        }
        let credits = Credits::new(process::LINE_CAPACITY);
        let reaped = Arc::new(AtomicBool::new(false));
        let (child, socket) = match &pipe {
            talk::Pipe::Process(child) => (Some(Running { pid: child.id(), reaped: Arc::clone(&reaped) }), None),
            talk::Pipe::Socket(reader, _) => (None, reader.try_clone().ok()),
        };
        let spec = Spec { argv: Vec::new(), stdin: String::new(), env: Vec::new(), cwd: None };
        let kind = ProcKind::Talk { callback, span, credits: credits.clone(), writes: tx_writes, socket };
        let started = self.now_ms();
        self.procs.insert(id, ProcEntry { kind, spec, child, started, backoff: BACKOFF_MIN });
        talk::supervise(pipe, rx_writes, credits, reaped, id, self.tx.clone());
        id
    }

    /// Writes `bytes` to the helper of conversation `id`. False when there is no such conversation (or its helper has gone).
    pub(crate) fn send_talk(&self, id: u64, mut bytes: Vec<u8>) -> bool {
        match self.procs.get(&id).map(|entry| &entry.kind) {
            Some(ProcKind::Talk { writes, .. }) => match writes.send(bytes) {
                Ok(()) => true,
                Err(mut refused) => {
                    talk::wipe(&mut refused.0);
                    false
                }
            },
            _ => {
                talk::wipe(&mut bytes);
                false
            }
        }
    }

    /// Ends conversation `id`: its helper is terminated and reaped by its worker. Ending one that is gone changes nothing.
    pub(crate) fn stop_talk(&mut self, id: u64) {
        if let Some(entry) = self.procs.get(&id) {
            if matches!(entry.kind, ProcKind::Talk { .. }) {
                self.procs.remove(&id);
            }
        }
    }

    /// Starts the child of process `id`. A start that fails is queued as `Done(Err)`, like an exit.
    fn launch(&mut self, id: u64) {
        let now = self.now_ms();
        let tx = self.tx.clone();
        let queue = Rc::clone(&self.queue);
        let Some(entry) = self.procs.get_mut(&id) else {
            return;
        };
        let lines = match &entry.kind {
            ProcKind::Lines { credits, .. } => Some(credits.clone()),
            _ => None,
        };
        let reaped = Arc::new(AtomicBool::new(false));
        match process::start(&entry.spec, lines.is_some()) {
            Ok(child) => {
                entry.child = Some(Running { pid: child.id(), reaped: Arc::clone(&reaped) });
                entry.started = now;
                process::supervise(child, &entry.spec, lines, reaped, id, tx);
            }
            Err(message) => {
                queue.borrow_mut().push_back((None, Action::Proc { proc: id, event: ProcEvent::Done(Err(message)) }));
            }
        }
    }

    /// Destroys the sources of `cells` (SPEC 9.1): their timers are cancelled, and their processes killed (SPEC 9.3).
    pub(crate) fn release_cells(&mut self, cells: &[NodeId]) {
        self.covers.release(cells);
        self.apps.release(cells);
        self.audio.release(cells);
        self.brightness.release(cells);
        self.keyboard.release(cells);
        let ended = self.system.release(cells);
        self.cancel_where(|action| matches!(action, Action::SystemTick { key } if ended.contains(key)));
        self.nightlight.release(cells);
        self.clipboard.release(cells);
        let ended = self.idle.release(cells);
        self.cancel_where(|action| matches!(action, Action::IdleTimer { ms } if ended.contains(ms)));
        for id in self.dbus_watches.release_cells(cells) {
            self.dbus.unwatch(id);
        }
        self.pictures.release(cells);
        if self.follow.release(cells, &self.files) {
            if let Some(token) = self.follow_token.take() {
                self.handle.remove(token);
            }
        }
        let gone: Vec<u64> = self
            .procs
            .iter()
            .filter(|(_, p)| p.kind.cell().is_some_and(|c| cells.contains(&c)))
            .map(|(id, _)| *id)
            .collect();
        for id in &gone {
            if let Some(entry) = self.procs.remove(id) {
                if let ProcKind::Lines { credits, .. } = &entry.kind {
                    credits.close();
                }
                if let Some(running) = &entry.child {
                    running.terminate();
                }
            }
        }
        self.cancel_where(|action| match action {
            Action::Tick { cell, .. } => cells.contains(cell),
            Action::Restart { proc } => gone.contains(proc),
            _ => false,
        });
    }

    /// The number of open processes (see `Session::open_procs`).
    pub(crate) fn open_proc_count(&self) -> usize {
        self.procs.len()
    }

    /// Kills every running child (the end of the run, SPEC 9.3).
    fn kill_all(&self) {
        for entry in self.procs.values() {
            if let Some(running) = &entry.child {
                running.terminate();
            }
        }
    }

    /// Fake time: moves the clock to the earliest due timer and queues it. False if there is none, or if it is after
    /// `until`, the time the run stops at.
    fn advance_fake(&mut self) -> bool {
        let Some(fake) = self.fake.as_ref() else {
            return false;
        };
        let until = fake.until;
        self.pop_due(until)
    }

    /// Fake time: moves the clock to the earliest due timer if it is not after `limit`, and queues it. False otherwise.
    fn pop_due(&mut self, limit: i64) -> bool {
        while let Some(Reverse((due, id))) = self.heap.peek().copied() {
            if !self.pending.contains_key(&id) {
                self.heap.pop();
                continue;
            }
            if due > limit {
                return false;
            }
            self.heap.pop();
            self.now = due;
            let action = self.pending[&id].action.clone();
            self.queue.borrow_mut().push_back((Some(id), action));
            return true;
        }
        false
    }
}

/// The state of a session for compiled code that runs without one (`Compiled::run`, `kachel test` on the JIT): the signals,
/// the scope and the clock of an empty session, whose event loop never runs. A dynamic function that such code calls runs
/// on the interpreter with this state (ADR 0050, Amendment, point 3). The event loop lives as long as the state.
pub struct DetachedSession {
    _events: EventLoop<'static, ()>,
    state: SessionState,
}

impl Default for DetachedSession {
    fn default() -> Self {
        Self::new()
    }
}

impl DetachedSession {
    /// An empty session with the real clock.
    pub fn new() -> DetachedSession {
        let events = EventLoop::try_new().expect("the event loop starts");
        let mut sched = Sched::new(Clock::Real, events.handle());
        let (niri, scripted, backend) = Niri::new(None);
        sched.niri = niri;
        sched.niri_backend = Some(backend);
        for event in scripted {
            sched.schedule_scripted(event);
        }
        DetachedSession { _events: events, state: SessionState::new(Rc::new(RefCell::new(sched))) }
    }

    /// The state of the session.
    pub fn state(&mut self) -> &mut SessionState {
        &mut self.state
    }
}

/// The fakes of the services of a run (`--fake SERVICE=...`). A service without one is the real one.
#[derive(Default)]
pub struct ServiceFakes {
    pub niri: Option<FakeNiri>,
    pub fs: Option<FakeFs>,
    pub dbus: Option<FakeDbus>,
    /// `--real dbus`: the calls go to the real bus (ADR 0102, point 6).
    pub real_dbus: bool,
    /// The covers that the run before a hot reload loaded (#274b): the next generation keeps them.
    pub covers: crate::covers::Carry,
    /// The list of the programs that the run before a hot reload had (ADR 0112): the next generation keeps it until its own.
    pub apps: crate::apps::thread::Carry,
    /// The backend of `kachel/audio` (ADR 0113, #287): the fake of `--fake audio=FILE`, or the thread that a hot reload keeps.
    pub audio: crate::audio::Backend,
    /// `--real audio`, or a run that connects to the real services: the thread starts at the first use of the package.
    pub real_audio: bool,
    /// The backend of `kachel/brightness` (ADR 0114, #291): the fake of `--fake brightness=FILE`, or none.
    pub brightness: crate::brightness::Backend,
    /// `--real brightness`, or a run that connects to the real services: the displays are read at the first use of the package.
    pub real_brightness: bool,
    /// The backend of `kachel/clipboard` (ADR 0115, #292): the fake of `--fake clipboard=FILE`, or none.
    pub clipboard: crate::clipboard::Backend,
    /// The real clipboard of the display (ADR 0115, #292 part B): its thread runs while a program uses the package.
    pub real_clipboard: bool,
    /// The history that the run before a hot reload had (ADR 0115): the next generation takes it over.
    pub clipboard_history: crate::clipboard::History,
    /// The backend of `kachel/idle` (ADR 0118, #311): the fake of `--fake idle=FILE`, or none.
    pub idle: crate::idle::Backend,
    /// The watches that the run before a hot reload had: the next run takes them over with their state (ADR 0118).
    pub idle_watches: Vec<crate::idle::Watch>,
    /// `--real` idle of a display: the compositor's idle notifications, when no `--fake idle=FILE` answers.
    pub real_idle: bool,
    /// The backend of `kachel/keyboard` (ADR 0121, #354): the fake of `--fake keyboard=FILE`, or none.
    pub keyboard: crate::keyboard::Backend,
    /// A run that connects to the real services (there is no `--real keyboard`): the LEDs of the kernel are polled while a program follows them.
    pub real_keyboard: bool,
    /// The backend and the wanted temperature of `kachel/nightlight` (ADR 0121): `--fake nightlight=FILE`, or the thread of a reload.
    pub nightlight: crate::nightlight::Carried,
    /// `--real nightlight`: the gamma controls of the displays, from the first set on.
    pub real_nightlight: bool,
    /// The checker of `kachel lock` (ADR 0117, #307): `--fake lock=FILE`. None outside the lock.
    pub lock: Option<crate::lock::Fake>,
    /// The answers of `std/http` (ADR 0125, #342): `--fake http=FILE`.
    pub http: Option<crate::http::FakeHttp>,
    /// `std/http` may reach the internet: a run that is not headless and has no fake (ADR 0125).
    pub real_http: bool,
    /// The backend of `kachel/system` (ADR 0121, #344): the fake of `--fake system=FILE`, or none.
    pub system: crate::system::Backend,
    /// A run that connects to the real services: the thread reads `/proc` at the first use of the package.
    pub real_system: bool,
}

impl From<Option<FakeNiri>> for ServiceFakes {
    fn from(niri: Option<FakeNiri>) -> ServiceFakes {
        ServiceFakes { niri, ..ServiceFakes::default() }
    }
}

/// A change of the session that the loop applies when it is ready (ADR 0110, #277). The loop does not know what the change
/// does: `ready` says whether it can be applied now, and `apply` changes the session. The loop calls `apply` once, at the
/// start of an iteration, before the events that are ready in it, and no handler is on the stack then.
pub struct PendingChange<'a> {
    pub ready: Box<dyn Fn() -> bool + 'a>,
    pub apply: Box<dyn FnOnce(&mut Session<'a>) + 'a>,
}

/// The runtime of a program: its session of the interpreter and its event loop. `kachel run` and `kachel render` both use
/// one (SPEC 7, ADR 0025).
pub struct Runtime<'a> {
    program: &'a Program,
    session: Session<'a>,
    sched: Rc<RefCell<Sched>>,
    events: EventLoop<'static, ()>,
    /// The signals that changed at a flush and have not been taken yet by the UI (see `take_changed`). They are kept only
    /// once a UI asks for them (`keep_changes`), so that a run without a UI does not collect them.
    changed: Vec<NodeId>,
    keep_changed: bool,
    /// The change that waits for its `ready` (see `set_change`).
    change: Option<PendingChange<'a>>,
    /// The pulse of a lock program on a display, read by its watchdog (ADR 0117, #309). None elsewhere.
    pulse: Option<Arc<crate::pulse::Pulse>>,
}

impl<'a> Runtime<'a> {
    /// A runtime of `program` with `clock`, and no service backend. The top-level lets of the program are set (their panics
    /// are returned).
    pub fn new(program: &'a Program, out: &'a mut dyn Write, clock: Clock) -> Result<Self, Panic> {
        Self::with_niri(program, out, clock, None)
    }

    /// A runtime with the fakes of its services (`--fake niri=FILE`, `--fake fs=DIR`); a service without one is the real one. The
    /// scripted events of the fake are scheduled on the loop's clock.
    pub fn with_niri(
        program: &'a Program,
        out: &'a mut dyn Write,
        clock: Clock,
        fakes: impl Into<ServiceFakes>,
    ) -> Result<Self, Panic> {
        Self::build(program, clock, fakes.into(), |state| Machine::boxed(program, out, state))
    }

    /// A runtime of `program` whose code runs in the evaluator that `make` builds from the state of the session (ADR 0049),
    /// for example the JIT, with the fakes that `with_niri` takes. The top-level lets are set by that evaluator.
    pub fn with_evaluator(
        program: &'a Program,
        clock: Clock,
        fakes: impl Into<ServiceFakes>,
        make: impl FnOnce(SessionState) -> Box<dyn Evaluator<'a> + 'a>,
    ) -> Result<Self, Panic> {
        Self::build(program, clock, fakes.into(), make)
    }

    fn build(
        program: &'a Program,
        clock: Clock,
        fakes: ServiceFakes,
        make: impl FnOnce(SessionState) -> Box<dyn Evaluator<'a> + 'a>,
    ) -> Result<Self, Panic> {
        let events = EventLoop::try_new().expect("the event loop starts");
        let mut sched = Sched::new(clock, events.handle());
        sched.schedule_clock_zones();
        sched.files = Files::new(fakes.fs);
        let (niri, scripted, backend) = Niri::new(fakes.niri);
        sched.niri = niri;
        let mut dbus_fake = fakes.dbus;
        let dbus_fake_covers = dbus_fake
            .as_ref()
            .map(|fake| {
                fake.file
                    .covers
                    .iter()
                    .map(|(url, cover)| match cover {
                        crate::FakeCover::File(path) => (url.clone(), Ok(path.clone())),
                        crate::FakeCover::Fail { fail } => (url.clone(), Err(fail.clone())),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let machine = machine_id(dbus_fake.is_none() && fakes.real_dbus);
        sched.served = [crate::dbus::serve::Served::new(&machine), crate::dbus::serve::Served::new(&machine)];
        let dbus_events = dbus_fake.as_mut().map(|fake| std::mem::take(&mut fake.file.events)).unwrap_or_default();
        let dbus: Box<dyn crate::dbus::Backend> = match (dbus_fake, fakes.real_dbus) {
            (Some(fake), _) => Box::new(crate::dbus::FakeBus::new(fake)),
            (None, true) => Box::new(crate::dbus::RealBus::new(sched.dbus_answers.clone())),
            (None, false) => Box::new(crate::dbus::NoBus),
        };
        sched.covers.fake = dbus_fake_covers;
        sched.covers.carry_in(fakes.covers);
        sched.apps.carry_in(fakes.apps);
        let mut audio = fakes.audio;
        if matches!(audio, crate::audio::Backend::None) && fakes.real_audio {
            match crate::audio::Audio::new() {
                Ok(service) => audio = crate::audio::Backend::Real(std::sync::Arc::new(service)),
                Err(error) => crate::logged_eprintln!("warning[W0026]: kachel/audio cannot start its thread: {error}"),
            }
        }
        let audio_events = match &mut audio {
            crate::audio::Backend::Fake(fake) => std::mem::take(&mut fake.events),
            _ => Vec::new(),
        };
        sched.audio.set_backend(audio);
        let mut brightness = fakes.brightness;
        if matches!(brightness, crate::brightness::Backend::None) && fakes.real_brightness {
            brightness = crate::brightness::Backend::Real(crate::brightness::Real::new());
        }
        let brightness_events = match &mut brightness {
            crate::brightness::Backend::Fake(fake) => std::mem::take(&mut fake.events),
            _ => Vec::new(),
        };
        sched.brightness.set_backend(brightness);
        // `kachel/keyboard` (ADR 0121, #354): the fake's light and its script start with the run; a real run reads the LEDs.
        let mut keyboard = fakes.keyboard;
        if matches!(keyboard, crate::keyboard::Backend::None) && fakes.real_keyboard {
            keyboard = crate::keyboard::Backend::Real(crate::keyboard::leds_dir());
        }
        let keyboard_events = match &mut keyboard {
            crate::keyboard::Backend::Fake(fake) => std::mem::take(&mut fake.events),
            _ => Vec::new(),
        };
        sched.keyboard.set_backend(keyboard);
        for event in keyboard_events {
            sched.schedule_keyboard(event.after_ms.max(0), event.caps_lock);
        }
        let mut system = fakes.system;
        if matches!(system, crate::system::Backend::None) && fakes.real_system {
            system = crate::system::Backend::Real(crate::system::Real::new());
        }
        let system_events = match &mut system {
            crate::system::Backend::Fake(fake) => std::mem::take(&mut fake.events),
            _ => Vec::new(),
        };
        sched.system.set_backend(system);
        // `kachel/nightlight` (ADR 0121, #347): the thread, or the fake, is kept from a reload. A carried night light is given
        // back at once unless the loaded program uses the package (static, as `uses_clipboard`).
        let mut nightlight = fakes.nightlight;
        if matches!(nightlight.backend, crate::nightlight::Backend::None) && fakes.real_nightlight {
            nightlight.backend = crate::nightlight::Backend::Real(crate::nightlight::Real::new());
        }
        let nightlight_events = match &mut nightlight.backend {
            crate::nightlight::Backend::Fake(fake) => std::mem::take(&mut fake.events),
            _ => Vec::new(),
        };
        let nightlight_used = program.uses_nightlight();
        sched.nightlight.start(nightlight);
        if !nightlight_used {
            sched.nightlight.off();
        }
        // The history of `kachel/clipboard` starts with the program's use of the package (ADR 0115): a fake's entries are
        // recorded in their order when the run starts, and its events are scheduled.
        let uses_clipboard = program.uses_clipboard();
        let mut clipboard = fakes.clipboard;
        if matches!(clipboard, crate::clipboard::Backend::None) && fakes.real_clipboard {
            clipboard = crate::clipboard::Backend::Real(crate::clipboard::Real::new());
        }
        let (clipboard_entries, clipboard_events) = match &mut clipboard {
            crate::clipboard::Backend::Fake(fake) => {
                (std::mem::take(&mut fake.entries), std::mem::take(&mut fake.events))
            }
            crate::clipboard::Backend::None | crate::clipboard::Backend::Real(_) => (Vec::new(), Vec::new()),
        };
        sched.clipboard.set_backend(clipboard);
        sched.clipboard.start(uses_clipboard, fakes.clipboard_history);
        sched.follow_zone(program.uses_time_format());
        sched.lock.set_fake(fakes.lock);
        sched.http.set_fake(fakes.http);
        sched.http.set_real(fakes.real_http);
        // `kachel/idle` (ADR 0118, #311): the fake's inputs are timers from the start of the run, and the watches of a reload go on.
        let mut idle = fakes.idle;
        if matches!(idle, crate::idle::Backend::None) && fakes.real_idle {
            idle = crate::idle::Backend::Real(crate::idle::Real::new());
        }
        let idle_inputs = match &idle {
            crate::idle::Backend::Fake(fake) => fake.inputs.clone(),
            crate::idle::Backend::None | crate::idle::Backend::Real(_) => Vec::new(),
        };
        sched.idle.set_backend(idle);
        let start = sched.timer_now();
        sched.idle_sweep_pending = !fakes.idle_watches.is_empty();
        sched.idle.start(fakes.idle_watches, start);
        for ms in idle_inputs {
            sched.schedule_idle_input(start + ms);
        }
        for (ms, due) in sched.idle.timers() {
            if matches!(sched.idle.backend(), crate::idle::Backend::Fake(_)) {
                sched.schedule((due - start).max(0), Action::IdleTimer { ms });
            }
        }
        for copy in clipboard_entries {
            sched.clipboard.copy(copy);
        }
        sched.dbus = crate::dbus::Calls::new(dbus);
        sched.real_dbus = fakes.real_dbus;
        sched.niri_backend = Some(backend);
        for event in scripted {
            sched.schedule_scripted(event);
        }
        for event in dbus_events {
            sched.schedule_dbus(event);
        }
        for event in audio_events {
            sched.schedule_audio(event);
        }
        for event in brightness_events {
            sched.schedule_brightness(event);
        }
        for event in system_events {
            sched.schedule_system(event);
        }
        for event in nightlight_events {
            sched.schedule_nightlight(event);
        }
        for event in clipboard_events {
            sched.schedule_clipboard(event);
        }
        crate::log::set_time(sched.now_ms());
        let sched = Rc::new(RefCell::new(sched));
        crate::words::install(program);
        let state = SessionState::new(Rc::clone(&sched));
        state.install_zone();
        let session = Session::with_evaluator(program, make(state))?;
        Ok(Runtime {
            program,
            session,
            sched,
            events,
            changed: Vec::new(),
            keep_changed: false,
            change: None,
            pulse: None,
        })
    }

    /// From now on the signals that a flush of the loop changes are kept for `take_changed`. A UI calls it once.
    pub fn keep_changes(&mut self) {
        self.keep_changed = true;
    }

    /// The signals that changed since the last call, in the order of the flushes (SPEC 10.4). The UI settles its tree from
    /// them; `Tree::settle` takes them before it flushes.
    pub fn take_changed(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.changed)
    }

    /// Runs the loop until nothing is pending, as `run_main` does after `main` (the UI calls it to show scripted events).
    pub fn run_pending(&mut self) {
        self.run_loop();
    }

    /// The panics of the callbacks run since the last call.
    pub fn take_panics(&mut self) -> Vec<Panic> {
        std::mem::take(&mut self.sched.borrow_mut().panics)
    }

    /// The session of the interpreter, which the UI and the runtime use to make and read signals.
    pub fn session(&mut self) -> &mut Session<'a> {
        &mut self.session
    }

    /// The session, for the reads that need no `&mut`.
    pub fn session_ref(&self) -> &Session<'a> {
        &self.session
    }

    /// Calls `main`, then runs the loop until nothing is pending (SPEC 7). A panic of `main` is returned and ends the run.
    /// The panics of the callbacks are returned in order, and the other callbacks still run.
    pub fn run_main(&mut self, main: FnId) -> Result<Vec<Panic>, Panic> {
        self.start_main(main)?;
        self.run_loop();
        Ok(self.take_panics())
    }

    /// The offers of this run, in the order of the offers (ADR 0111, #283): what the inspector lists.
    pub fn offers(&self) -> Vec<OfferInfo> {
        self.sched
            .borrow()
            .offers
            .iter()
            .map(|o| OfferInfo {
                target: o.target.clone(),
                name: o.name.clone(),
                params: o.params.clone(),
                names: o.names.clone(),
                result: o.result.clone(),
            })
            .collect()
    }

    /// Runs the adapter of the offer `index` on the text `arguments` (ADR 0111, #283): the text of its answer, or the
    /// panic that its function made. `None` if no offer has that index.
    pub fn run_offer(&mut self, index: usize, arguments: &str) -> Option<Result<String, Panic>> {
        let (adapter, span) = {
            let sched = self.sched.borrow();
            let offer = sched.offers.get(index)?;
            (offer.adapter.clone(), offer.span)
        };
        let answer = self.session.call_closure(ROOT_OWNER, &adapter, vec![crate::words::owned_str(arguments)], span);
        Some(answer.map(|answer| crate::words::text_of(&answer).unwrap_or_default().to_string()))
    }

    /// Calls `main` without running the loop (the first half of `run_main`). A connected niri keeps the run alive, as a
    /// shell is kept alive by its sources (ADR 0029). The UI runs the loop with `step`, so that it can build the surfaces.
    pub fn start_main(&mut self, main: FnId) -> Result<(), Panic> {
        self.session.call(ROOT_OWNER, main, Vec::new()).map_err(shorten_overflow)?;
        let mut sched = self.sched.borrow_mut();
        sched.keep_sources = true;
        let updates = sched.dbus.ready();
        sched.dbus_ready = true;
        let held: Vec<Action> = sched.dbus_held.drain(..).collect();
        for (id, update) in updates {
            sched.queue.borrow_mut().push_back((None, Action::DbusUpdate { id, update }));
        }
        for action in held {
            sched.queue.borrow_mut().push_back((None, action));
        }
        Ok(())
    }

    /// One iteration of the loop (SPEC 10.4): wait for the next event, handle what is ready, then flush the signals. False
    /// when nothing is left to wait for, so the run is over.
    pub fn step(&mut self) -> bool {
        if !self.wait() {
            return false;
        }
        self.iterate();
        let sweep = std::mem::take(&mut self.sched.borrow_mut().idle_sweep_pending);
        if sweep {
            self.sched.borrow_mut().idle_sweep();
        }
        true
    }

    /// Makes `change` the pending change of the loop, in place of an unapplied one. It is applied by the first iteration at
    /// which its `ready` is true. A pending change alone does not keep the run alive.
    pub fn set_change(&mut self, change: PendingChange<'a>) {
        self.change = Some(change);
    }

    /// Drops the pending change: it is never applied.
    pub fn cancel_change(&mut self) {
        self.change = None;
    }

    /// A function that wakes the loop from any thread, so that a sleeping loop runs an iteration and applies a change that
    /// became ready (`ready` must be true before the wake is called).
    pub fn change_waker(&self) -> std::io::Result<impl Fn() + Send + 'static> {
        let (ping, source) = make_ping()?;
        self.loop_handle()
            .insert_source(source, |(), (), ()| {})
            .map_err(|e| std::io::Error::other(e.error.to_string()))?;
        Ok(move || ping.ping())
    }

    /// Applies the pending change if it is ready, and keeps it otherwise.
    fn apply_change(&mut self) {
        let Some(change) = self.change.take() else { return };
        if (change.ready)() {
            (change.apply)(&mut self.session);
        } else {
            self.change = Some(change);
        }
    }

    /// The zone of the system changed (ADR 0025, amended for M17): the zone is installed on this thread, and every memo and
    /// binding runs again at the next flush, where an unchanged value goes no further.
    fn zone_changed(&mut self) {
        let changed = self.sched.borrow_mut().zone_changes();
        if let Some(zone) = changed {
            time::install_zone(zone);
            self.session.mark_all_stale();
        }
    }

    /// The part of an iteration after the wait: the change is applied if it is ready, the ready events are handled, then the
    /// signals are flushed.
    fn iterate(&mut self) {
        crate::log::set_time(self.sched.borrow().now_ms());
        self.apply_change();
        self.handle_ready();
        let changed = self.session.flush();
        if self.keep_changed {
            self.changed.extend(changed);
        }
    }

    /// Keeps the run alive for an inspector socket (ADR 0031): `on_ready` runs when a connection is waiting on the listener,
    /// between two iterations of the loop's dispatch. With `hold_clock`, a fake clock then moves only with `advance`.
    pub fn watch_listener(
        &mut self,
        listener: std::os::unix::net::UnixListener,
        hold_clock: bool,
        on_ready: impl Fn(&std::os::unix::net::UnixListener) + 'static,
    ) -> std::io::Result<()> {
        let source = calloop::generic::Generic::new(listener, calloop::Interest::READ, calloop::Mode::Level);
        let handle = self.sched.borrow().handle.clone();
        handle
            .insert_source(source, move |_, listener, _| {
                on_ready(listener);
                Ok(calloop::PostAction::Continue)
            })
            .map_err(|e| std::io::Error::other(e.error.to_string()))?;
        let mut sched = self.sched.borrow_mut();
        sched.inspector = true;
        sched.hold_clock = hold_clock;
        Ok(())
    }

    /// The current time in ms: the virtual time of a fake clock, else the real time (ADR 0067).
    pub fn now_ms(&self) -> i64 {
        self.sched.borrow().now_ms()
    }

    /// The time that the timers of the fake clock run on, in ms: the virtual time, which a jump of the wall clock does not move.
    /// The same as `now_ms` on a real clock. `advance` moves this time.
    pub fn clock_ms(&self) -> i64 {
        let sched = self.sched.borrow();
        match sched.fake {
            Some(_) => sched.now,
            None => sched.now_ms(),
        }
    }

    /// The frame time in ms, the clock of motion (ADR 0032): the fake time, or a monotonic time from the runtime's start.
    pub fn frame_time_ms(&self) -> i64 {
        self.sched.borrow().frame_time_ms()
    }

    /// Calls `callback` once, `after_ms` from now, for the next frame of an animation (ADR 0067). A request that is still
    /// waiting is replaced, so a surface gets one frame per request however many ask for it.
    pub fn request_frame(&mut self, after_ms: i64, callback: Rc<dyn Fn()>) {
        self.sched.borrow_mut().debounce("frame", after_ms, callback);
    }

    /// The due time of the earliest timer of the program that is pending, on either clock (#122). The timer that wakes a parked
    /// inspector `wait` does not count. None without a timer.
    pub fn next_timer_due(&self) -> Option<i64> {
        let sched = self.sched.borrow();
        sched
            .pending
            .values()
            .filter(|p| !matches!(&p.action, Action::Host { name, .. } if *name == WAIT_WAKE))
            .map(|p| p.due)
            .min()
    }

    /// Like `next_timer_due`, without the frame request of the render side (`request_frame`): it wakes a surface that
    /// shows a shader reading the time, which is no motion (M7-07, ADR 0079).
    pub fn next_timer_due_but_frames(&self) -> Option<i64> {
        let sched = self.sched.borrow();
        sched
            .pending
            .values()
            .filter(|p| !matches!(&p.action, Action::Host { name, .. } if *name == WAIT_WAKE || *name == "frame"))
            .map(|p| p.due)
            .min()
    }

    /// Wakes the loop after `delay` ms, so that a parked inspector `wait` is checked again (#122). A wake still waiting is
    /// replaced, so one wake is pending at a time.
    pub fn wake_for_wait(&mut self, delay: i64) {
        self.sched.borrow_mut().debounce(WAIT_WAKE, delay, Rc::new(|| {}));
    }

    /// Whether the clock is fake (ADR 0031): it moves only with `advance`.
    pub fn is_fake(&self) -> bool {
        self.sched.borrow().fake.is_some()
    }

    /// The due time of the earliest pending timer of a fake clock (ADR 0067). None on a real clock, or without a timer.
    pub fn next_due(&self) -> Option<i64> {
        let sched = self.sched.borrow();
        sched.fake.as_ref()?;
        sched.heap.iter().filter(|Reverse((_, id))| sched.pending.contains_key(id)).map(|Reverse((due, _))| *due).min()
    }

    /// Fake time (`clock.advance`, ADR 0031): moves the virtual clock forward by `ms`. The events that are ready are
    /// handled, and the timers due on the way run in order, as the loop runs them. Only a fake clock can be advanced.
    pub fn advance(&mut self, ms: i64) -> Result<(), String> {
        let target = {
            let sched = self.sched.borrow();
            if sched.fake.is_none() {
                return Err("the clock is not fake: run with `--fake time=FILE`".into());
            }
            sched.now.saturating_add(ms)
        };
        loop {
            let ready = !self.sched.borrow().queue.borrow().is_empty();
            let busy = self.sched.borrow().busy();
            if ready {
                self.iterate();
            } else if busy {
                self.dispatch_blocking();
            } else if !self.sched.borrow_mut().pop_due(target) {
                break;
            }
        }
        self.sched.borrow_mut().now = target;
        self.iterate();
        Ok(())
    }

    /// Whether a color of a picture is still to come (`kachel/material`, ADR 0092).
    pub fn colors_loading(&self) -> bool {
        self.sched.borrow().pictures.busy()
    }

    /// Waits until the colors of all pictures are there, and hands them to the program. Time does not move.
    pub fn wait_colors(&mut self) {
        while self.colors_loading() {
            if self.sched.borrow().queue.borrow().is_empty() {
                self.dispatch_blocking();
            }
            self.iterate();
        }
    }

    /// The fakes of the run as the runtime leaves them, for the next generation of a reloaded run (ADR 0053, point 1): the
    /// fake clock starts at the virtual time reached (a real clock stays real); the fake niri has its state now, the scripted
    /// events still waiting (due at the same time, relative to now), and its log; the fake files have the writes so far.
    pub fn take_fakes(&mut self) -> (Clock, ServiceFakes) {
        let mut sched = self.sched.borrow_mut();
        // The calls that a method answering later has not answered belong to the program that is replaced: each is
        // answered now, before the next generation attaches, so that it is not held again (#297).
        for (_, open) in std::mem::take(&mut sched.dbus_open) {
            let reply = crate::dbus::Reply::error(HANDLER_FAILED, "the shell was reloaded before it answered");
            sched.dbus.record_line(&reply_line_for(&open, &reply));
            sched.dbus.reply(open.bus, open.token, reply);
        }
        // The descriptors that the program holds are closed with the generation that held them: each is a release in the
        // log (ADR 0116). A change to compiled code keeps them, and does not come here.
        for (_, held) in std::mem::take(&mut sched.descriptors) {
            let line = crate::dbus::fake::descriptor_line("DbusReleaseFd", &held.request);
            sched.dbus.record_line(&line);
            drop(held.descriptor);
        }
        let now = sched.timer_now();
        let clock = match &sched.fake {
            Some(fake) => Clock::Fake(fake.carried(now)),
            None => Clock::Real,
        };
        let niri = sched.niri_backend.as_ref().and_then(|backend| backend.fake_log_parts()).map(|(log, recorded)| {
            let mut waiting: Vec<(i64, Scripted)> = sched
                .scripted_due
                .iter()
                .filter(|(id, _)| sched.pending.contains_key(id))
                .filter_map(|(id, due)| match &sched.pending[id].action {
                    Action::Niri(event) => Some((*due, Happening::Event(event.clone()))),
                    Action::NiriPlug(plug) => Some((*due, plug.clone())),
                    _ => None,
                })
                .map(|(due, what)| (due, Scripted { after_ms: (due - now).max(0), what }))
                .collect();
            waiting.sort_by_key(|(due, _)| *due);
            let events = waiting.into_iter().map(|(_, scripted)| scripted).collect();
            FakeNiri { file: sched.niri.as_file(events), log, recorded }
        });
        let mut waiting: Vec<(i64, crate::dbus::FakeEvent)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::DbusFake { event } => Some((*due, event.clone())),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(due, _)| *due);
        let events = waiting
            .into_iter()
            .map(|(due, mut event)| {
                event.after_ms = (due - now).max(0);
                event
            })
            .collect();
        let mut dbus = sched.dbus.fake_parts();
        if let Some(fake) = dbus.as_mut() {
            fake.file.events = events;
        }
        let covers = sched.covers.carry();
        let apps = sched.apps.carry();
        let mut waiting: Vec<(i64, crate::audio::FakeEvent)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::AudioFake { event } => Some((*due, event.clone())),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(due, _)| *due);
        let events = waiting
            .into_iter()
            .map(|(due, mut event)| {
                event.after_ms = (due - now).max(0);
                event
            })
            .collect();
        let audio = sched.audio.carry(events);
        let mut waiting: Vec<(i64, crate::brightness::FakeEvent)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::BrightnessFake { event } => Some((*due, event.clone())),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(due, _)| *due);
        let brightness_events = waiting
            .into_iter()
            .map(|(due, mut event)| {
                event.after_ms = (due - now).max(0);
                event
            })
            .collect();
        let brightness = sched.brightness.carry(brightness_events);
        let mut waiting: Vec<(i64, crate::system::FakeEvent)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::SystemFake { event } => Some((*due, event.clone())),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(due, _)| *due);
        let system_events = waiting
            .into_iter()
            .map(|(due, mut event)| {
                event.after_ms = (due - now).max(0);
                event
            })
            .collect();
        let system = sched.system.carry(system_events);
        let mut waiting: Vec<(i64, crate::nightlight::FakeEvent)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::NightlightFake { event } => Some((*due, event.clone())),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(due, _)| *due);
        let nightlight_waiting: Vec<crate::nightlight::FakeEvent> = waiting
            .into_iter()
            .map(|(due, mut event)| {
                event.after_ms = (due - now).max(0);
                event
            })
            .collect();
        let mut nightlight = sched.nightlight.carry();
        if let crate::nightlight::Backend::Fake(fake) = &mut nightlight.backend {
            fake.events = nightlight_waiting;
        }
        let mut waiting: Vec<(i64, crate::clipboard::FakeEvent)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::ClipboardFake { event } => Some((*due, event.clone())),
                _ => None,
            })
            .collect();
        waiting.sort_by_key(|(due, _)| *due);
        let clipboard_events = waiting
            .into_iter()
            .map(|(due, mut event)| {
                event.after_ms = (due - now).max(0);
                event
            })
            .collect();
        let clipboard = sched.clipboard.carry(clipboard_events);
        // The fake's inputs that wait go on from the carry, as the clipboard's events do (ADR 0118).
        let mut idle_waiting: Vec<i64> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter(|(id, _)| matches!(sched.pending[id].action, Action::IdleInput))
            .map(|(_, due)| *due)
            .collect();
        idle_waiting.sort();
        let idle_backend = match sched.idle.take_backend() {
            crate::idle::Backend::Fake(_) => crate::idle::Backend::Fake(crate::idle::FakeIdle {
                inputs: idle_waiting.into_iter().map(|due| (due - now).max(0)).collect(),
            }),
            other => other,
        };
        // The requests of the program that is replaced end with it, whatever their owner: no callback of them runs (ADR 0125).
        sched.http.release_where(|_| true);
        let idle_watches = sched.idle.carry(now);
        // The fake's light goes on from the carry, and so do its steps that wait (as brightness's do, ADR 0114).
        let keyboard_light = sched.keyboard.value();
        let mut keyboard_waiting: Vec<(i64, Option<bool>)> = sched
            .scripted_due
            .iter()
            .filter(|(id, _)| sched.pending.contains_key(id))
            .filter_map(|(id, due)| match &sched.pending[id].action {
                Action::KeyboardReport { value } => Some((*due, *value)),
                _ => None,
            })
            .collect();
        keyboard_waiting.sort_by_key(|(due, _)| *due);
        let keyboard = match sched.keyboard.take_backend() {
            crate::keyboard::Backend::Fake(_) => crate::keyboard::Backend::Fake(crate::keyboard::FakeKeyboard {
                caps_lock: keyboard_light,
                events: keyboard_waiting
                    .into_iter()
                    .map(|(due, caps_lock)| crate::keyboard::FakeEvent { after_ms: (due - now).max(0), caps_lock })
                    .collect(),
            }),
            other => other,
        };
        let clipboard_history = sched.clipboard.carried_history();
        (
            clock,
            ServiceFakes {
                niri,
                fs: sched.files.fake().cloned(),
                dbus,
                real_dbus: sched.real_dbus,
                covers,
                apps,
                audio,
                real_audio: false,
                brightness,
                real_brightness: false,
                system,
                real_system: false,
                nightlight,
                real_nightlight: false,
                clipboard,
                real_clipboard: false,
                clipboard_history,
                idle: idle_backend,
                idle_watches,
                real_idle: false,
                keyboard,
                real_keyboard: false,
                lock: sched.lock.take_fake(),
                http: sched.http.take_fake(),
                real_http: sched.http.is_real(),
            },
        )
    }

    /// The actions that the fake of `service` recorded so far, as JSON lines (`fake.log`, ADR 0031). None for a service
    /// that has no fake in this run.
    pub fn fake_log(&self, service: &str) -> Option<Vec<String>> {
        let sched = self.sched.borrow();
        match service {
            "niri" => sched.niri_backend.as_ref()?.recorded(),
            "fs" => Some(sched.files.fake()?.recorded.clone()),
            "dbus" => sched.dbus.fake_log(),
            "audio" => sched.audio.fake_log(),
            "brightness" => sched.brightness.fake_log(),
            "system" => sched.system.fake_log(),
            "nightlight" => match sched.nightlight.backend() {
                crate::nightlight::Backend::Fake(_) => Some(sched.nightlight.fake_log().to_vec()),
                _ => None,
            },
            "clipboard" => sched.clipboard.fake_log(),
            "lock" => sched.lock.fake_log(),
            _ => None,
        }
    }

    /// Whether a check of `kachel lock` was granted: the headless run ends with exit code 0 (ADR 0117).
    pub fn lock_granted(&self) -> bool {
        self.sched.borrow().lock.is_granted()
    }

    /// The proof of a granted check, given once: the caller unlocks with it (ADR 0117). `lock_granted` stays true.
    pub fn take_lock_granted(&mut self) -> Option<kachel_lock::Granted> {
        self.sched.borrow_mut().lock.take_proof()
    }

    /// Makes the pulse of this run: the watchdog of a lock program reads it, and the runtime marks its busy and idle times in it
    /// (ADR 0117, #309).
    pub fn set_pulse(&mut self, pulse: Arc<crate::pulse::Pulse>) {
        self.pulse = Some(pulse);
    }

    /// The pulse of this run, when it is a lock program on a display (ADR 0117, #309).
    pub fn pulse(&self) -> Option<&Arc<crate::pulse::Pulse>> {
        self.pulse.as_ref()
    }

    /// Blocks until an event comes. The program is idle meanwhile: the watchdog does not count the wait (ADR 0117, #309).
    fn dispatch_blocking(&mut self) {
        if let Some(pulse) = &self.pulse {
            pulse.idle();
        }
        self.events.dispatch(None, &mut ()).expect("the event loop dispatches");
        if let Some(pulse) = &self.pulse {
            pulse.busy();
        }
    }

    /// Makes the checker of `kachel lock` on a display: `make` gets the wake that the checker calls from its thread, and
    /// the loop then takes the answer of a waiting check (`Action::LockWake`). It does not use `background`, which the
    /// shell has.
    pub fn lock_with(&mut self, make: impl FnOnce(Arc<dyn Fn() + Send + Sync>) -> kachel_lock::Checker) {
        let queue = Rc::clone(&self.sched.borrow().queue);
        let (ping, source) = make_ping().expect("the wake-up of the lock checker is created");
        self.loop_handle()
            .insert_source(source, move |(), (), ()| {
                queue.borrow_mut().push_back((None, Action::LockWake));
            })
            .expect("the event loop accepts the wake-up of the lock checker");
        let checker = make(Arc::new(move || ping.ping()));
        self.sched.borrow_mut().lock.set_waiting_checker(checker);
    }

    /// Names the reason the built-in fallback replaced the lock program (ADR 0117, #309), for `lock.status`.
    pub fn set_lock_fallback(&mut self, reason: Option<String>) {
        self.sched.borrow_mut().lock.set_fallback(reason);
    }

    /// The answer of `http.requests` (ADR 0125, #342): the requests of `std/http` that wait, run or ended, with no secret.
    pub fn http_requests(&self) -> serde_json::Value {
        self.sched.borrow().http.inspect()
    }

    /// The answer of `lock.status` (ADR 0117, #307): None when the run is no lock, which the inspector refuses.
    pub fn lock_status(&self) -> Option<serde_json::Value> {
        self.sched.borrow().lock.status()
    }

    /// The answer of `clipboard.history` (ADR 0115, #292): whether the run records, and its entries as the program sees them.
    pub fn clipboard_history(&self) -> serde_json::Value {
        self.sched.borrow().clipboard.inspect()
    }

    /// What the inspector hides of the real clipboard (ADR 0115, point 8): see `Service::guard`.
    pub fn clipboard_guard(&self) -> Option<(crate::clipboard::hide::Hide, Vec<String>)> {
        self.sched.borrow().clipboard.guard()
    }

    /// The loop until nothing is pending (see `step`).
    fn run_loop(&mut self) {
        while self.step() {}
    }

    /// Watches the `.kl` and `.wgsl` files under `root` (ADR 0034). `on_change` runs for each batch of changes seen;
    /// `on_quiet` runs `quiet_ms` after the last one, so that a save made of several writes is checked once. `on_files`
    /// gets the files of each batch that were written, moved or deleted, whatever their name (M7-12).
    pub fn watch_files(
        &mut self,
        root: &Path,
        quiet_ms: i64,
        on_change: Rc<dyn Fn()>,
        on_quiet: Rc<dyn Fn()>,
        on_files: Rc<dyn Fn(Vec<FileEvent>)>,
    ) -> std::io::Result<()> {
        let watch = FileWatch::new(root)?;
        let ready = watch.fd();
        let watch = Rc::new(RefCell::new(watch));
        self.sched.borrow_mut().watch = Some(Rc::clone(&watch));
        // The watch is set up after the compile: a file saved in between is not seen by it, so what differs now is
        // reported as a change of its own, through the same callbacks and the same debounce (#265).
        let stale = crate::watch::changed_since(&self.program.compiled_files);
        if !stale.is_empty() {
            on_change();
            self.sched.borrow_mut().debounce("watch.quiet", quiet_ms, Rc::clone(&on_quiet));
            on_files(stale);
        }
        // Weak: the loop holds this callback, so a strong reference would keep the scheduler, and with it the sources
        // of the loop, alive after the runtime is dropped (a reload drops it, ADR 0034).
        let sched = Rc::downgrade(&self.sched);
        let handle = self.sched.borrow().handle.clone();
        handle
            .insert_source(
                calloop::generic::Generic::new(ready, calloop::Interest::READ, calloop::Mode::Level),
                move |_, _, _| {
                    if watch.borrow_mut().read_changes() {
                        on_change();
                        if let Some(sched) = sched.upgrade() {
                            sched.borrow_mut().debounce("watch.quiet", quiet_ms, Rc::clone(&on_quiet));
                        }
                    }
                    let files = watch.borrow_mut().take_files();
                    if !files.is_empty() {
                        on_files(files);
                    }
                    Ok(calloop::PostAction::Continue)
                },
            )
            .map_err(|e| std::io::Error::other(e.error.to_string()))?;
        Ok(())
    }

    /// A UI takes the surfaces of the shell: `shell.bar` opens one (ADR 0030). Without it a bar gives W0008.
    pub fn enable_surfaces(&mut self) {
        self.sched.borrow_mut().surfaces.enabled = true;
    }

    /// A UI takes the activation requests of the shell (ADR 0103, point 5 and its Details). Without it a request is
    /// answered with none, now.
    pub fn enable_token_requests(&mut self) {
        self.sched.borrow_mut().tokens.taken = true;
    }

    /// Whether an input handler runs now (ADR 0103, point 5 and its Details). The UI sets it around the handlers of an
    /// input event.
    pub fn set_input(&mut self, input: bool) {
        self.sched.borrow_mut().tokens.input = input;
    }

    /// Whether an input handler runs now.
    pub fn input_handler_runs(&self) -> bool {
        self.sched.borrow().tokens.input
    }

    /// The requests for a token that the UI is not told about yet, in order (ADR 0103, point 5 and its Details).
    pub fn take_unsent_tokens(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.sched.borrow_mut().tokens.unsent)
    }

    /// The UI's answer to the request `number` (ADR 0103, point 5 and its Details): a token, or None.
    pub fn token_answered(&mut self, number: u64, token: Option<String>) {
        self.sched.borrow_mut().token_answered(number, token);
    }

    /// The surface events since the last call, in order: the UI opens and closes its surfaces with them.
    pub fn take_surface_events(&mut self) -> Vec<SurfaceEvent> {
        std::mem::take(&mut self.sched.borrow_mut().surfaces.events)
    }

    /// Where the paths of the pictures of the program are: the disk, or the fake one of `--fake fs=DIR`.
    pub fn picture_places(&self) -> kachel_image::Places {
        self.sched.borrow().files.places(&self.program.root_dir)
    }

    /// Background jobs of the program (M7-12): the counter of the jobs in flight, which keeps the loop busy while it is
    /// not zero, and a wake-up that a thread calls after it posted a job's result. The loop wakes and handles nothing
    /// else for it: the program takes the results itself when it settles its trees.
    pub fn background(&mut self) -> (Arc<AtomicUsize>, Arc<dyn Fn() + Send + Sync>) {
        let jobs = Arc::new(AtomicUsize::new(0));
        let (ping, source) = make_ping().expect("the wake-up of the event loop is created");
        self.loop_handle()
            .insert_source(source, |(), (), ()| {})
            .expect("the event loop accepts the wake-up of the background jobs");
        self.sched.borrow_mut().background = Some(Arc::clone(&jobs));
        (jobs, Arc::new(move || ping.ping()))
    }

    /// The handle of the event loop. A backend that waits on a file descriptor (the Wayland connection, ADR 0032)
    /// inserts its source here; the source runs between two iterations, as the inspector's listener does (ADR 0031).
    pub fn loop_handle(&self) -> LoopHandle<'static, ()> {
        self.sched.borrow().handle.clone()
    }

    /// Watches the directories `dirs` that are outside the project, and stops watching the others of that kind (M7-12).
    /// Nothing happens before the project is watched (`watch_files`): the next call then sets them.
    pub fn watch_extra(&mut self, dirs: &std::collections::BTreeSet<std::path::PathBuf>) {
        let watch = self.sched.borrow().watch.clone();
        if let Some(watch) = watch {
            watch.borrow_mut().set_extra(dirs);
        }
    }

    /// Calls `callback` `delay` ms after the last call with `name` (see `debounce`), for a change the shell found
    /// itself.
    pub fn debounce(&mut self, name: &'static str, delay: i64, callback: Rc<dyn Fn()>) {
        self.sched.borrow_mut().debounce(name, delay, callback);
    }

    /// Keeps the run alive while a backend is connected (ADR 0032): the loop waits for its events, as it does for open
    /// surfaces and an inspector socket.
    pub fn keep_alive(&mut self) {
        self.sched.borrow_mut().connected = true;
    }

    /// The logical sizes of all listed outputs, by name, if they are not those of `known` (ADR 0078).
    pub fn output_sizes_unlike(&self, known: &BTreeMap<String, (f32, f32)>) -> Option<BTreeMap<String, (f32, f32)>> {
        let sched = self.sched.borrow();
        let sizes = || sched.niri.output_sizes();
        let same = sizes().eq(known.iter().map(|(name, size)| (name.as_str(), *size)));
        (!same).then(|| sizes().map(|(name, size)| (name.to_string(), size)).collect())
    }

    /// Sets the outputs from a backend that knows them itself (the Wayland display, ADR 0032). The answers of niri for the
    /// outputs are ignored from now on. The `each_output` callbacks run for the outputs that are new, and the surfaces of
    /// the outputs that are gone are closed.
    pub fn set_outputs(&mut self, outputs: BTreeMap<String, niri_ipc::Output>) {
        {
            let mut sched = self.sched.borrow_mut();
            sched.niri.set_outputs(outputs);
            sched.surfaces.external_outputs = true;
            sched.ask_outputs();
        }
        self.session.refresh_niri();
        self.session.check_outputs();
    }

    /// The UI could not open the surface `request` (ADR 0032): it is not open, so it does not keep the loop running.
    pub fn refuse_surface(&mut self, request: u64) {
        self.sched.borrow_mut().surfaces.open.retain(|surface| surface.id != request);
    }

    /// Waits until an event is ready. False when the loop has nothing left to wait for.
    ///
    /// A fake clock does not move while a child runs: the loop waits for the child's events first, so that the output of
    /// a run does not depend on the speed of the process (ADR 0026).
    ///
    /// What the program printed is handed on before the loop waits: a run that waits for its sources may end by a signal,
    /// and a reader of its output sees each line when it is printed.
    fn wait(&mut self) -> bool {
        // A granted lock ends the run once its leaving motion is over (ADR 0117): nothing keeps it alive, not even its
        // screens. It is checked before the queue, so a program that always has an event cannot keep the lock.
        if self.sched.borrow().lock.left {
            return false;
        }
        if !self.sched.borrow().queue.borrow().is_empty() {
            return true;
        }
        let (fake, busy, hold) = {
            let sched = self.sched.borrow();
            (sched.fake.is_some(), sched.busy(), sched.hold_clock)
        };
        if fake {
            if busy || hold {
                self.session.flush_output();
                self.dispatch_blocking();
                return true;
            }
            return self.sched.borrow_mut().advance_fake();
        }
        if self.sched.borrow().idle() {
            return false;
        }
        self.session.flush_output();
        self.dispatch_blocking();
        true
    }

    /// Answers a method call of another program on the bus `bus` (#265, #297): routed to the answer the shell gives itself,
    /// or to its handler. The handler runs with no borrow of the scheduler held, and the call gets exactly one reply, also
    /// after a panic. A method that answers later (#297) gets the call's number and leaves the call open: it is answered
    /// by `answer_raw`, or by the panic, or by the reload of the program.
    fn dbus_called(&mut self, bus: u64, token: u64, call: crate::dbus::serve::Call) {
        let (sender, path, interface, member) =
            (call.sender.clone(), call.path.clone(), call.interface.clone(), call.member.clone());
        let route = self.sched.borrow().served[bus as usize].route(call);
        let reply = match route {
            crate::dbus::serve::Route::Answer(reply) => reply,
            crate::dbus::serve::Route::Handle { handler, call, gives } if handler.later => {
                let id = crate::dbus::Calls::next_id();
                let open = DbusOpen {
                    bus,
                    token,
                    sender: sender.clone(),
                    path: path.clone(),
                    interface: interface.clone(),
                    member: member.clone(),
                    gives,
                    def: handler.def.clone(),
                };
                self.sched.borrow_mut().dbus_open.insert(id, open);
                let args = vec![
                    Owned::new(vec![id], type_info(&Ty::Int)),
                    Owned::new(vec![str_new(&call.sender)], type_info(&Ty::Str)),
                    crate::dbus::value::array(&call.args, &handler.def),
                ];
                match self.session.call_closure(ROOT_OWNER, &handler.callback, args, handler.span) {
                    Ok(_) => {
                        let sched = self.sched.borrow_mut();
                        if sched.dbus_open.contains_key(&id) {
                            let line = crate::dbus::fake::open_line_on(bus, &sender, &path, &interface, &member);
                            sched.dbus.record_line(&line);
                        }
                    }
                    Err(panic) => {
                        self.sched.borrow_mut().panics.push(panic);
                        let mut sched = self.sched.borrow_mut();
                        if let Some(open) = sched.dbus_open.remove(&id) {
                            let reply = crate::dbus::Reply::error(HANDLER_FAILED, "the handler panicked");
                            sched.dbus.record_line(&reply_line_for(&open, &reply));
                            sched.dbus.reply(open.bus, open.token, reply);
                        }
                    }
                }
                return;
            }
            crate::dbus::serve::Route::Handle { handler, call, gives } => {
                let args = vec![
                    Owned::new(vec![str_new(&call.sender)], type_info(&Ty::Str)),
                    crate::dbus::value::array(&call.args, &handler.def),
                ];
                match self.session.call_closure(ROOT_OWNER, &handler.callback, args, handler.span) {
                    Ok(result) => handler_reply(&result, &gives, &handler.def, &call),
                    Err(panic) => {
                        self.sched.borrow_mut().panics.push(panic);
                        crate::dbus::Reply::error(HANDLER_FAILED, "the handler panicked")
                    }
                }
            }
        };
        let mut sched = self.sched.borrow_mut();
        sched.dbus.record_line(&crate::dbus::fake::reply_line_on(
            bus,
            "DbusReply",
            &sender,
            &path,
            &interface,
            &member,
            &reply,
        ));
        sched.dbus.reply(bus, token, reply);
    }

    /// A scripted event of the fake D-Bus happens (#263, #265). A call of another program is answered `ServiceUnknown`
    /// when the shell does not own its name; else it goes to its handler, held until main has returned. Another event
    /// causes the updates of the watches it changes.
    fn dbus_fake(&mut self, event: crate::dbus::FakeEvent) {
        if let crate::dbus::fake::FakeWhat::Cover { url, file } = &event.what {
            let outcome = Ok(file.to_string_lossy().into_owned());
            let answer = covers::Answer { url: url.clone(), outcome };
            self.sched.borrow().queue.borrow_mut().push_back((None, Action::Cover(answer)));
            return;
        }
        if let crate::dbus::fake::FakeWhat::Call { bus, service, path, interface, method, args, sender } = event.what {
            let mut sched = self.sched.borrow_mut();
            // The session bus answers the names the shell owns; the system bus (#297) takes the calls that name no service.
            let number = u64::from(bus == crate::dbus::fake::Bus::System);
            let reached = if number == 0 { sched.dbus.owns_name(&service) } else { service.is_empty() };
            if !reached {
                let reply = crate::dbus::Reply::error(
                    crate::dbus::SERVICE_UNKNOWN,
                    &format!("the name `{service}` has no owner"),
                );
                let line =
                    crate::dbus::fake::reply_line_on(number, "DbusReply", &sender, &path, &interface, &method, &reply);
                sched.dbus.record_line(&line);
                return;
            }
            let call = crate::dbus::serve::Call { sender, path, interface, member: method, args };
            let action = Action::DbusCalled { bus: number, token: crate::dbus::Calls::next_id(), call };
            if sched.dbus_ready {
                sched.queue.borrow_mut().push_back((None, action));
            } else {
                sched.dbus_held.push_back(action);
            }
            return;
        }
        let mut sched = self.sched.borrow_mut();
        let updates = sched.dbus.happen(&event);
        for (id, update) in updates {
            sched.queue.borrow_mut().push_back((None, Action::DbusUpdate { id, update }));
        }
    }

    /// Delivers an update of the watch `id`: the cell of a source is written, or the handler of `on_signal` is
    /// scheduled (#263). An update of a watch that is not open is dropped.
    fn dbus_update(&mut self, id: u64, update: crate::dbus::Update) {
        let delivery = self.sched.borrow_mut().dbus_watches.deliver(id, update);
        match delivery {
            crate::dbus::watch::Delivery::Write { cell, value } => self.session.write(cell, value),
            crate::dbus::watch::Delivery::Call { callback, args, span } => {
                self.sched.borrow_mut().schedule(0, Action::Reply { callback, args, span, lent: None });
            }
            crate::dbus::watch::Delivery::Nothing => {}
        }
    }

    /// Handles the due events in order. A handler may schedule more timers; they are handled in the next iteration.
    fn handle_ready(&mut self) {
        loop {
            let next = {
                let sched = self.sched.borrow();
                let next = sched.queue.borrow_mut().pop_front();
                next
            };
            let Some((id, action)) = next else {
                break;
            };
            if let Some(id) = id {
                // A timer cancelled after it was queued (ADR 0025) does not run.
                if self.sched.borrow_mut().pending.remove(&id).is_none() {
                    continue;
                }
            }
            match action {
                Action::Tick { cell, interval } => self.tick(cell, interval),
                Action::Once { callback, span } => {
                    if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, Vec::new(), span) {
                        self.sched.borrow_mut().panics.push(panic);
                    }
                }
                Action::Answer { callback, value, span } => {
                    if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, vec![value], span) {
                        self.sched.borrow_mut().panics.push(panic);
                    }
                }
                Action::Reply { callback, args, span, lent } => {
                    let call = lent.as_ref().map(|lent| lent.call);
                    if let Some(lent) = lent {
                        self.sched.borrow_mut().lend(lent);
                    }
                    let result = self.session.call_closure(ROOT_OWNER, &callback, args, span);
                    if let Some(call) = call {
                        self.sched.borrow_mut().unlend(call);
                    }
                    if let Err(panic) = result {
                        self.sched.borrow_mut().panics.push(panic);
                    }
                }
                Action::DbusAnswer { id, reply } => self.sched.borrow_mut().dbus_answer(id, reply),
                Action::HttpAnswer { id, reply } => {
                    // The request ends with its callback: a request whose owner has ended has none, and calls nothing.
                    let taken = self.sched.borrow_mut().http.take_callback(id, &reply);
                    if let Some((callback, span)) = taken {
                        if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, reply.args(), span) {
                            self.sched.borrow_mut().panics.push(panic);
                        }
                    }
                }
                Action::DbusFake { event } => self.dbus_fake(event),
                Action::AudioFake { event } => {
                    let listing = self.sched.borrow_mut().audio.fake_event(&event);
                    if let Some(listing) = listing {
                        self.audio_answer(listing);
                    }
                    self.spectrum_fake_answer();
                }
                Action::Spectrum(frame) => self.spectrum_answer(frame),
                Action::DbusUpdate { id, update } => self.dbus_update(id, update),
                Action::DbusCalled { bus, token, call } => self.dbus_called(bus, token, call),
                Action::DbusUnreachable { bus, message } => {
                    self.sched.borrow_mut().dbus.warn_unreachable(bus, &message);
                }
                Action::DbusLimit { id } => {
                    let reply =
                        crate::dbus::Reply::error(crate::dbus::NO_REPLY, "the call did not answer within its limit");
                    let answer = self.sched.borrow_mut().dbus.answer(id, reply);
                    if let Some(answer) = answer {
                        self.sched.borrow_mut().schedule(0, answer);
                    }
                }
                Action::Zone => self.zone_changed(),
                Action::Files => {
                    let changed = self.sched.borrow_mut().changed_files();
                    for (cell, value) in changed {
                        self.session.write(cell, value);
                    }
                }
                Action::Restart { proc } => self.sched.borrow_mut().launch(proc),
                Action::Proc { proc, event } => self.proc_event(proc, event),
                Action::Cover(answer) => self.cover_answer(answer),
                Action::Apps(listing) => self.apps_answer(listing),
                // The listing is read as it is now, not taken from the channel: an older one that waits there cannot bring an
                // old value back (#288).
                Action::Audio => {
                    let latest = self.sched.borrow().audio.latest();
                    self.audio_answer(latest);
                }
                Action::SystemFake { event } => {
                    self.sched.borrow_mut().system.fake_event(&event);
                }
                Action::SystemTick { key } => {
                    let tick = self.sched.borrow_mut().system.fake_tick(key);
                    if let Some(tick) = tick {
                        if let Some((cells, value)) = tick.changed {
                            let owned = crate::services::system_value(&value);
                            for cell in cells {
                                self.session.write(cell, owned.clone());
                            }
                        }
                        self.sched.borrow_mut().schedule(tick.delay, Action::SystemTick { key });
                    }
                }
                Action::System { key, value } => {
                    let cells = self.sched.borrow_mut().system.answer(key, value.clone());
                    let owned = crate::services::system_value(&value);
                    for cell in cells {
                        self.session.write(cell, owned.clone());
                    }
                }
                Action::BrightnessFake { event } => {
                    let (changed, answered) = self.sched.borrow_mut().brightness.fake_event(&event);
                    if let Some(listing) = changed {
                        self.brightness_answer(listing);
                    }
                    self.monitor_answers(answered);
                    self.sched.borrow_mut().schedule_monitor_ticks();
                }
                Action::NightlightFake { event } => {
                    let changes = {
                        let mut sched = self.sched.borrow_mut();
                        sched.nightlight.fake_event(&event);
                        sched.nightlight.changes()
                    };
                    self.nightlight_answer(changes);
                }
                Action::NightlightReport { report } => {
                    let changes = {
                        let mut sched = self.sched.borrow_mut();
                        sched.nightlight.report(report);
                        sched.nightlight.changes()
                    };
                    self.nightlight_answer(changes);
                }
                Action::Brightness => {
                    let (changed, scan) = self.sched.borrow_mut().brightness.on_wake();
                    if let Some(listing) = changed {
                        self.brightness_answer(listing);
                    }
                    if scan {
                        self.brightness_scan_soon();
                    }
                }
                // A worker of an external monitor answered: its callers are answered, and the listing is written.
                Action::Monitor(reply) => {
                    let (answered, changed) = {
                        let mut sched = self.sched.borrow_mut();
                        let answered = sched.brightness.reply(reply);
                        (answered, sched.brightness.refresh())
                    };
                    if let Some(listing) = changed {
                        self.brightness_answer(listing);
                    }
                    self.monitor_answers(answered);
                    self.sched.borrow_mut().schedule_monitor_ticks();
                }
                Action::MonitorTick { id } => {
                    let (answered, changed) = {
                        let mut sched = self.sched.borrow_mut();
                        let answered = sched.brightness.tick(id);
                        (answered, sched.brightness.refresh())
                    };
                    if let Some(listing) = changed {
                        self.brightness_answer(listing);
                    }
                    self.monitor_answers(answered);
                    self.sched.borrow_mut().schedule_monitor_ticks();
                }
                // The join of the DRM events (one second, ADR 0114 as amended for M17): the monitors are read again.
                Action::MonitorScan => {
                    let (answered, changed) = {
                        let mut sched = self.sched.borrow_mut();
                        let answered = sched.brightness.scan_due();
                        (answered, sched.brightness.refresh())
                    };
                    if let Some(listing) = changed {
                        self.brightness_answer(listing);
                    }
                    self.monitor_answers(answered);
                    self.sched.borrow_mut().schedule_monitor_ticks();
                }
                Action::MonitorAnswers(answered) => self.monitor_answers(answered),
                Action::LockWake => {
                    let polled = self.sched.borrow_mut().lock.poll();
                    if let Some((callback, span)) = polled {
                        self.sched.borrow_mut().schedule(0, Action::LockAnswer { callback, span });
                    }
                }
                Action::LockAnswer { callback, span } => {
                    let (granted, text) = self.sched.borrow_mut().lock.answer();
                    let args = vec![crate::words::owned_bool(granted), crate::words::owned_str(&text)];
                    if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, args, span) {
                        self.sched.borrow_mut().panics.push(panic);
                    }
                    // A grant leaves after the linger, also when the callback panicked (`lock.linger`, ADR 0117).
                    if granted {
                        let mut sched = self.sched.borrow_mut();
                        let linger = sched.lock.linger_ms();
                        sched.schedule(linger, Action::LockLeave);
                    }
                }
                Action::LockLeave => {
                    self.sched.borrow_mut().lock.left = true;
                }
                Action::IdleTimer { ms } => {
                    let cells = self.sched.borrow_mut().idle_timer(ms);
                    for cell in cells {
                        self.session.write(cell, crate::words::owned_bool(true));
                    }
                }
                Action::IdleInput => {
                    let cells = self.sched.borrow_mut().idle_input();
                    for cell in cells {
                        self.session.write(cell, crate::words::owned_bool(false));
                    }
                }
                Action::IdleReport { report } => {
                    let written = self.sched.borrow_mut().idle_report(report);
                    for (cell, idle) in written {
                        self.session.write(cell, crate::words::owned_bool(idle));
                    }
                }
                Action::ClipboardFake { event } => {
                    let changed = self.sched.borrow_mut().clipboard.copy(event.copy);
                    if changed {
                        self.clipboard_answer();
                    }
                }
                Action::ClipboardPreview { id, preview } => {
                    let changed = self.sched.borrow_mut().clipboard.preview(id, preview);
                    if changed {
                        self.clipboard_answer();
                    }
                }
                Action::ClipboardReport { report } => {
                    let changed = self.sched.borrow_mut().clipboard.report(report);
                    if changed {
                        self.clipboard_answer();
                    }
                }
                Action::Picture { id, outcome } => self.picture_event(id, outcome),
                Action::Niri(event) => {
                    self.niri_event(event);
                    self.sched.borrow_mut().resolve_layout_switches();
                }
                Action::KeyboardReport { value } => self.keyboard_report(value),
                Action::LayoutAnswer { id, error } => self.niri_callback(id, error),
                Action::NiriPlug(plug) => self.niri_plug(plug),
                Action::NiriMonitors => {
                    let monitors = self.sched.borrow().niri.monitors().clone();
                    self.niri_monitors(monitors);
                }
                Action::NiriAsk => self.sched.borrow_mut().ask_outputs(),
                Action::NiriRetry => {
                    self.sched.borrow_mut().with_backend(|backend, sched| backend.retry(sched));
                    self.sched.borrow_mut().resolve_layout_switches();
                    self.session.refresh_niri();
                }
                Action::NiriLost => {
                    self.sched.borrow_mut().with_backend(|backend, sched| backend.lost(sched));
                }
                Action::NiriAnswer(answer) => self.niri_answer(answer),
                Action::Host { callback, .. } => callback(),
            }
        }
    }

    /// An event of the niri service (ADR 0027): applied to its state, and the sources that read it are written again. The
    /// workspaces changing, or a configuration that niri loaded, means the outputs may have changed too, so the socket asks
    /// for them (ADR 0029, ADR 0094).
    fn niri_event(&mut self, event: niri_ipc::Event) {
        let mut sched = self.sched.borrow_mut();
        if !sched.niri.apply(event.clone()) {
            sched.with_backend(|backend, _| backend.warn_ignored(&event));
            return;
        }
        match event {
            niri_ipc::Event::WorkspacesChanged { .. } => sched.ask_outputs(),
            // niri sends this before its own list of the outputs is new.
            niri_ipc::Event::ConfigLoaded { failed: false } => {
                sched.schedule(100, Action::NiriAsk);
            }
            _ => {}
        }
        drop(sched);
        self.session.refresh_niri();
    }

    /// A monitor of the fake niri is plugged in or out: the outputs follow, as they do on niri.
    fn niri_plug(&mut self, plug: Happening) {
        let mut monitors = self.sched.borrow().niri.monitors().clone();
        if let Happening::Plug(output) = &plug {
            self.sched.borrow_mut().with_backend(|backend, _| backend.plugged(&output.name));
        }
        match plug {
            Happening::Plug(output) => {
                monitors.insert(output.name.clone(), *output);
            }
            Happening::Unplug(name) => {
                if monitors.remove(&name).is_none() {
                    crate::logged_eprintln!(
                        "warning[W0003]: the fake niri cannot unplug `{name}`: it is not connected"
                    );
                }
            }
            Happening::Event(_) => unreachable!("an event is not a plug"),
        }
        self.niri_monitors(monitors);
    }

    /// niri's outputs are now `monitors`. Those of a backend that knows them (ADR 0032) are not replaced by niri's.
    fn niri_monitors(&mut self, monitors: BTreeMap<String, niri_ipc::Output>) {
        let external = {
            let mut sched = self.sched.borrow_mut();
            sched.niri.set_monitors(monitors.clone());
            if !sched.surfaces.external_outputs {
                sched.niri.set_outputs(monitors);
            }
            sched.surfaces.external_outputs
        };
        self.session.refresh_niri();
        if !external {
            self.session.check_outputs();
        }
    }

    /// The callback of a call of `change_monitor` or `switch_keyboard_layout` runs once, with the error (empty when there is none).
    fn niri_callback(&mut self, id: u64, error: String) {
        let called = self.sched.borrow_mut().niri_callbacks.remove(&id);
        let (callback, span) = called.expect("a call with a callback is answered once");
        let error = kachel_rt::str_new(&error);
        let error = Owned::new(vec![error], kachel_rt::type_info(&kachel_sema::Ty::Str));
        if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, vec![error], span) {
            self.sched.borrow_mut().panics.push(panic);
        }
    }

    /// The Caps Lock light changed: every cell that shows it gets the new value (#354).
    fn keyboard_report(&mut self, value: Option<bool>) {
        let cells = self.sched.borrow_mut().keyboard.report(value);
        for cell in cells {
            self.session.write(cell, crate::services::caps_lock_value(value));
        }
    }

    /// The answer of a request to niri (ADR 0029): the outputs are kept, and a failed action is reported (W0004, W0005).
    fn niri_answer(&mut self, answer: Answer) {
        {
            let mut sched = self.sched.borrow_mut();
            sched.niri_inflight = sched.niri_inflight.saturating_sub(1);
            match &answer {
                Answer::Outputs(_) => sched.with_backend(|backend, sched| backend.outputs_answered(sched)),
                Answer::Changed { .. } => sched.with_backend(|backend, sched| backend.change_answered(sched)),
                Answer::Action(_) => {}
            }
        }
        match answer {
            Answer::Outputs(Ok(outputs)) => self.niri_monitors(outputs),
            Answer::Outputs(Err(message)) => crate::logged_eprintln!("warning[W0004]: niri: {message}"),
            Answer::Changed { id, result } => self.niri_callback(id, result.err().unwrap_or_default()),
            Answer::Action(Ok(())) => {}
            Answer::Action(Err(message)) => crate::logged_eprintln!("warning[W0005]: niri: {message}"),
        }
    }

    /// The color of a picture is known (ADR 0092): its source gets it, or its callback is called as a handler.
    fn picture_event(&mut self, id: u64, outcome: PictureOutcome) {
        let waiting = self.sched.borrow_mut().pictures.answered(id);
        match waiting {
            None => {}
            Some(Waiting::Source(cell)) => self.session.write(cell, services::picture_state(Some(outcome))),
            Some(Waiting::Action { callback, span }) => {
                let args = services::picture_answer(outcome);
                if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, args, span) {
                    self.sched.borrow_mut().panics.push(panic);
                }
            }
        }
    }

    /// A new listing of `kachel/audio`: every cell that shows the listing gets it.
    fn audio_answer(&mut self, listing: crate::audio::Listing) {
        let (cells, card_cells, cards_changed) = {
            let mut sched = self.sched.borrow_mut();
            let changed = sched.audio.cards_changed(&listing);
            (sched.audio.cells().to_vec(), sched.audio.card_cells().to_vec(), changed)
        };
        for cell in cells {
            self.session.write(cell, crate::services::audio_value(&listing));
        }
        // The cards are written only when they change, so a dragged volume does not run the bindings of `cards()` (#330).
        if cards_changed {
            for cell in card_cells {
                self.session.write(cell, crate::services::cards_value(&listing));
            }
        }
    }

    /// The values of `kachel/nightlight` changed: the cells that show them get the new values (ADR 0121).
    fn nightlight_answer(&mut self, changes: Vec<(NodeId, crate::nightlight::Change)>) {
        for (cell, change) in changes {
            self.session.write(cell, crate::services::nightlight_change_value(&change));
        }
    }

    /// Runs the callbacks of the answered sets of external monitors: `(tag, code, text)`, as `finish` of the package reads them.
    fn monitor_answers(&mut self, answered: Vec<crate::brightness::monitors::Answered>) {
        for answer in answered {
            let args = vec![
                crate::words::owned_int(answer.tag),
                crate::words::owned_int(answer.code),
                crate::words::owned_str(&answer.text),
            ];
            let span = answer.caller.span;
            if let Err(panic) = self.session.call_closure(ROOT_OWNER, &answer.caller.callback, args, span) {
                self.sched.borrow_mut().panics.push(panic);
            }
        }
    }

    /// A DRM event: the scan runs one second later, unless one is already due (the events of one second are joined).
    fn brightness_scan_soon(&mut self) {
        let due = self.sched.borrow_mut().brightness.want_scan();
        if due {
            self.sched.borrow_mut().schedule(1000, Action::MonitorScan);
        }
    }

    /// A frame of the spectrum: every cell that shows its reader gets the values (#355).
    fn spectrum_answer(&mut self, frame: crate::audio::SpectrumFrame) {
        let cells = self.sched.borrow().audio.spectrum_cells_of(frame.key);
        for cell in cells {
            self.session.write(cell, crate::services::spectrum_value(&frame.values));
        }
    }

    /// After a scripted event of the fake: the cells that show its spectrum get the values of its tones now (#355).
    fn spectrum_fake_answer(&mut self) {
        let cells = self.sched.borrow().audio.fake_spectrum();
        for (cell, values) in cells {
            self.session.write(cell, crate::services::spectrum_value(&values));
        }
    }

    /// A new listing of `kachel/brightness`: every cell that shows the displays gets it (ADR 0114).
    fn brightness_answer(&mut self, displays: Vec<crate::brightness::Display>) {
        let cells = self.sched.borrow().brightness.cells().to_vec();
        for cell in cells {
            self.session.write(cell, crate::services::brightness_value(&displays));
        }
    }

    /// The history of `kachel/clipboard` changed: every cell that shows it gets it as it is now (ADR 0115).
    fn clipboard_answer(&mut self) {
        let cells = self.sched.borrow().clipboard.cells().to_vec();
        for cell in cells {
            let value = {
                let sched = self.sched.borrow();
                crate::services::clipboard_value(&sched.clipboard.entries())
            };
            self.session.write(cell, value);
        }
    }

    /// A new list of the programs: every cell that shows the list gets it.
    fn apps_answer(&mut self, listing: crate::apps::thread::Listing) {
        let cells = self.sched.borrow().apps.cells().to_vec();
        for cell in cells {
            self.session.write(cell, crate::services::apps_value(&listing));
        }
    }

    /// The answer of the covers: the cells of its address get the file, or "" when it failed (a warning says why).
    fn cover_answer(&mut self, answer: covers::Answer) {
        let cells = self.sched.borrow_mut().covers.answered(answer, std::time::Instant::now());
        for (cell, value) in cells {
            self.session.write(cell, crate::words::owned_str(&value));
        }
    }

    /// An event of a process (SPEC 9.3). A process that is gone (its source was released) has no entry, and its events are
    /// dropped. A `lines` source that exited schedules its restart with backoff: 1s, doubling, at most 30s, and back to 1s
    /// after a run of at least 10s.
    fn proc_event(&mut self, id: u64, event: ProcEvent) {
        let now = self.sched.borrow().now_ms();
        let mut sched = self.sched.borrow_mut();
        let Some(entry) = sched.procs.get_mut(&id) else {
            return;
        };
        match event {
            ProcEvent::Line(line) => {
                if let ProcKind::Talk { callback, span, credits, .. } = &entry.kind {
                    let (callback, span) = (callback.clone(), *span);
                    credits.give();
                    drop(sched);
                    let (tag, text) = talk::parse(&line);
                    self.call_talk(&callback, span, tag, &text);
                    return;
                }
                let ProcKind::Lines { cell, keep, lines, credits } = &mut entry.kind else {
                    return;
                };
                lines.push_back(line.into());
                while lines.len() > *keep {
                    lines.pop_front();
                }
                credits.give();
                let items: Vec<u64> = lines.iter().map(|l| str_new(l)).collect();
                let array = Ty::Array(Box::new(Ty::Str));
                let owned = Owned::new(vec![array_new(Ty::Str, vec![true], items.len(), items)], type_info(&array));
                let cell = *cell;
                drop(sched);
                self.session.write(cell, owned);
            }
            ProcEvent::Done(outcome) => {
                entry.child = None;
                match &entry.kind {
                    ProcKind::Talk { callback, span, .. } => {
                        let (callback, span) = (callback.clone(), *span);
                        sched.procs.remove(&id);
                        drop(sched);
                        let status = outcome.map_or(-1, |out| out.status);
                        self.call_talk(&callback, span, "END", &status.to_string());
                    }
                    ProcKind::Run { cell } => {
                        let cell = *cell;
                        sched.procs.remove(&id);
                        drop(sched);
                        let done = process::done(self.program, outcome);
                        self.session.write(cell, done);
                    }
                    ProcKind::Spawn { callback, span } => {
                        let (callback, span) = (callback.clone(), *span);
                        sched.procs.remove(&id);
                        drop(sched);
                        let arg = process::result_of(self.program, outcome);
                        if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, vec![arg], span) {
                            self.sched.borrow_mut().panics.push(panic);
                        }
                    }
                    ProcKind::Lines { .. } => {
                        if now - entry.started >= BACKOFF_RESET_AFTER {
                            entry.backoff = BACKOFF_MIN;
                        }
                        let delay = entry.backoff;
                        entry.backoff = (entry.backoff * 2).min(BACKOFF_MAX);
                        sched.schedule(delay, Action::Restart { proc: id });
                    }
                }
            }
        }
    }

    /// Calls the callback of a conversation with polkit's helper with a tag and a text (ADR 0121). A panic of the callback
    /// is kept like the one of a `proc.spawn` callback.
    fn call_talk(&mut self, callback: &Owned, span: Span, tag: &str, text: &str) {
        let args = vec![crate::words::owned_str(tag), crate::words::owned_str(text)];
        if let Err(panic) = self.session.call_closure(ROOT_OWNER, callback, args, span) {
            self.sched.borrow_mut().panics.push(panic);
        }
    }

    /// A source takes the start of its current interval and waits for the next one. A source that is released is not
    /// updated (its timer is cancelled, and a timer that was already due is skipped here).
    fn tick(&mut self, cell: NodeId, interval: i64) {
        if !self.session.is_live(cell) {
            return;
        }
        let now = self.sched.borrow().now_ms();
        let start = now - now.rem_euclid(interval);
        self.session.write(cell, Owned::new(vec![start as u64], type_info(&Ty::Time)));
        let delay = start.saturating_add(interval).saturating_sub(now);
        self.sched.borrow_mut().schedule(delay, Action::Tick { cell, interval });
    }
}

impl Drop for Runtime<'_> {
    /// The children still running at the end of the run are killed (SPEC 9.3).
    fn drop(&mut self) {
        self.sched.borrow().kill_all();
    }
}

/// The standard error of a handler that panics, or whose error name is not an interface-like name (#265).
const HANDLER_FAILED: &str = "org.freedesktop.DBus.Error.Failed";

/// The machine id that `GetMachineId` answers: `/etc/machine-id`, read once per process and only when the run has the
/// real bus. Every other run answers 32 zeros, so a program without D-Bus does not read the file.
fn machine_id(real: bool) -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let zeros = "0".repeat(32);
    if !real {
        return zeros;
    }
    ID.get_or_init(|| std::fs::read_to_string("/etc/machine-id").map(|id| id.trim().to_string()).unwrap_or(zeros))
        .clone()
}

#[cfg(test)]
mod machine_id_tests {
    use super::machine_id;

    #[test]
    fn a_run_without_the_real_bus_answers_zeros_and_reads_no_file() {
        assert_eq!(machine_id(false), "0".repeat(32));
    }
}

/// The reply that a handler's answer `result` gives: a D-Bus error (a name that is not interface-like becomes `Failed`
/// with the same message), or its values, which must fit `gives`. An answer that does not fit is an error of the call
/// (`InconsistentMessage`) and a warning (W0023), which names the member.
fn handler_reply(
    result: &Owned,
    gives: &[String],
    def: &EnumDef,
    call: &crate::dbus::serve::Call,
) -> crate::dbus::Reply {
    let name = crate::words::text_of(&result.item(0)).unwrap_or_default().to_string();
    let message = crate::words::text_of(&result.item(1)).unwrap_or_default().to_string();
    let values = result.item(2);
    reply_of(name, message, &values, gives, def, (&call.path, &call.interface, &call.member))
}

/// The reply of a method, from its answer (#265, #297): the error name (empty for none), its message, and the values, which
/// must have the types of `gives`. `at` names the call for the warning: its path, interface and member. The answer that
/// does not fit is not sent (W0023), and its caller gets `InconsistentMessage`.
fn reply_of(
    name: String,
    message: String,
    values: &Owned,
    gives: &[String],
    def: &EnumDef,
    at: (&str, &str, &str),
) -> crate::dbus::Reply {
    if !name.is_empty() {
        let name = if crate::dbus::value::check_interface_name(&name).is_ok() { name } else { HANDLER_FAILED.into() };
        return crate::dbus::Reply { name, message, values: Vec::new(), descriptors: Vec::new() };
    }
    let checked = crate::dbus::value::read_array(values, def).and_then(|values| {
        crate::dbus::serve::answer_fits(&values, gives)?;
        crate::dbus::value::answer_check(&values)?;
        Ok(values)
    });
    match checked {
        Ok(values) => {
            crate::dbus::Reply { name: String::new(), message: String::new(), values, descriptors: Vec::new() }
        }
        Err(why) => {
            crate::logged_eprintln!(
                "warning[W0023]: dbus: the answer of `{}` at `{}` (`{}`) is not sent: {why}",
                at.2,
                at.0,
                at.1
            );
            crate::dbus::Reply::error(crate::dbus::INCONSISTENT_MESSAGE, &format!("the answer does not fit: {why}"))
        }
    }
}

/// The line of `--fake-log` for the reply of an open call (#297), on its bus.
fn reply_line_for(open: &DbusOpen, reply: &crate::dbus::Reply) -> String {
    crate::dbus::fake::reply_line_on(
        open.bus,
        "DbusReply",
        &open.sender,
        &open.path,
        &open.interface,
        &open.member,
        reply,
    )
}

/// Answers the open call `id` of a method that answers later (`answer_raw`, #297): once. A call that is not open (it was
/// answered already, or the program was reloaded) is not answered again: a warning, and nothing is sent. The values are
/// read with the declaration of the method, and checked as a handler's answer is (`reply_of`).
/// A descriptor that the answer of a call brought, while its callback may hold it (ADR 0116): the call that brought
/// it (with its request, for the log), and whether the program holds it.
pub(crate) struct Held {
    pub(crate) call: u64,
    pub(crate) request: crate::dbus::Request,
    pub(crate) descriptor: crate::dbus::Descriptor,
    pub(crate) held: bool,
}

pub(crate) fn answer_open(sched: &mut Sched, id: u64, name: &str, message: &str, values: &Owned) {
    let Some(open) = sched.dbus_open.remove(&id) else {
        crate::logged_eprintln!("warning[W0023]: dbus: a second answer of a call is ignored");
        return;
    };
    let at = (open.path.as_str(), open.interface.as_str(), open.member.as_str());
    let reply = reply_of(name.to_string(), message.to_string(), values, &open.gives, &open.def, at);
    sched.dbus.record_line(&reply_line_for(&open, &reply));
    sched.dbus.reply(open.bus, open.token, reply);
}

/// Runs `main` of `program` on a runtime with `clock`, and writes the program's output to `out` (`kachel run`). Returns the
/// panics of the callbacks; a panic of `main` is the error.
pub fn run_program(
    program: &Program,
    main: FnId,
    out: &mut dyn Write,
    clock: Clock,
    fakes: impl Into<ServiceFakes>,
) -> Result<Vec<Panic>, Panic> {
    let mut runtime = Runtime::with_niri(program, out, clock, fakes)?;
    runtime.run_main(main)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn time(ms: i64) -> Owned {
        Owned::new(vec![ms as u64], type_info(&Ty::Time))
    }

    fn unit() -> Owned {
        Owned::new(Vec::new(), type_info(&Ty::Unit))
    }

    /// A program with no functions: the loop is tested without any code of the program.
    fn empty_program() -> Program {
        Program {
            functions: Vec::new(),
            shader_functions: Vec::new(),
            global_count: 0,
            inits: Vec::new(),
            fonts: None,
            system_fonts: std::sync::Arc::default(),
            unknown_fonts: Vec::new(),
            main: None,
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
            compiled_files: Vec::new(),
            shaders: Default::default(),
            images: Default::default(),
            root_dir: Default::default(),
        }
    }

    fn fake(start: i64, until: i64) -> Clock {
        Clock::Fake(Fake::new(start, until, None))
    }

    /// Sets up the project watch of a runtime of `program` (compiled from `compiled`) on `dir`, and returns how many
    /// times it asked for a reload and the files it reported.
    fn watch_started_over(
        program: &mut Program,
        dir: &Path,
        compiled: Vec<(PathBuf, String)>,
    ) -> (u32, Vec<FileEvent>) {
        program.compiled_files = compiled;
        let mut out = Vec::new();
        let mut runtime = Runtime::new(program, &mut out, fake(0, 60_000)).expect("a runtime");
        let asked = Rc::new(Cell::new(0));
        let counter = Rc::clone(&asked);
        let reported = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&reported);
        runtime
            .watch_files(
                dir,
                100,
                Rc::new(move || counter.set(counter.get() + 1)),
                Rc::new(|| {}),
                Rc::new(move |events| sink.borrow_mut().extend(events)),
            )
            .expect("the project is watched");
        let files = reported.borrow().clone();
        (asked.get(), files)
    }

    /// A project directory with `main.kl` holding `text`, for a test of the watch that starts after the compile (#265).
    fn project_with(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-start-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a project directory");
        fs::write(dir.join("main.kl"), text).expect("the program file");
        dir
    }

    #[test]
    fn a_file_saved_after_the_compile_asks_for_a_reload_when_the_watch_starts() {
        let dir = project_with("changed", "new text");
        let path = dir.join("main.kl");
        let mut program = empty_program();
        let (asked, files) = watch_started_over(&mut program, &dir, vec![(path.clone(), "old text".to_string())]);
        assert_eq!(asked, 1, "the text on disk is not the one the program was compiled from");
        assert_eq!(files.len(), 1, "the file is reported like a normal event: {files:?}");
        assert_eq!(files[0].path, path);
        assert!(files[0].written());
        fs::remove_dir_all(&dir).expect("the test directory is removed");
    }

    #[test]
    fn a_file_unchanged_after_the_compile_asks_for_no_reload_when_the_watch_starts() {
        let dir = project_with("same", "same text");
        let mut program = empty_program();
        let compiled = vec![(dir.join("main.kl"), "same text".to_string())];
        let (asked, files) = watch_started_over(&mut program, &dir, compiled);
        assert_eq!(asked, 0, "the text on disk is the one the program was compiled from");
        assert!(files.is_empty());
        fs::remove_dir_all(&dir).expect("the test directory is removed");
    }

    #[test]
    fn a_file_gone_after_the_compile_asks_for_a_reload_when_the_watch_starts() {
        let dir = project_with("gone", "text");
        let path = dir.join("extra.kl");
        let mut program = empty_program();
        let (asked, files) = watch_started_over(&mut program, &dir, vec![(path.clone(), "text".to_string())]);
        assert_eq!(asked, 1, "a file the program was compiled from is gone");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, path);
        assert!(!files[0].written(), "a deleted file is not written");
        fs::remove_dir_all(&dir).expect("the test directory is removed");
    }

    /// A program that only waits for an answer of the network stays alive until it has come, and an ended request holds
    /// nothing (ADR 0125). The runner stands for the network: it answers when the test lets it.
    #[test]
    fn a_request_to_the_network_keeps_the_run_alive_until_its_answer_or_its_end() {
        let program = empty_program();
        let mut out = Vec::new();
        let runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let mut sched = runtime.sched.borrow_mut();
        sched.http.set_real(true);
        sched.http.set_runner(std::sync::Arc::new(move |_, _| {
            let _ = wait.lock().expect("one runner at a time").recv();
            crate::http::Reply::failed(crate::http::Kind::TimedOut)
        }));
        let span = Span { start: kachel_diag::pos_at("", 0), end: kachel_diag::pos_at("", 0) };
        let request = || crate::http::Request {
            method: kachel_http::Method::Get,
            method_known: true,
            url: "https://h.test/".to_string(),
            headers: Vec::new(),
            body: None,
            time_ms: 1000,
            size: 1000,
        };
        assert!(sched.idle(), "nothing is open at first");
        sched.http_send(request(), unit(), span, 1);
        assert!(!sched.idle(), "the loop waits for the answer");
        go.send(()).expect("the runner waits");
        drop(sched);
        let mut runtime = runtime;
        while runtime.sched.borrow().queue.borrow().is_empty() {
            runtime.dispatch_blocking();
        }
        let mut sched = runtime.sched.borrow_mut();
        let answer = sched.queue.borrow_mut().pop_front();
        let Some((_, Action::HttpAnswer { id, reply })) = answer else { panic!("the answer is queued") };
        assert!(!sched.idle(), "the callback has not run yet");
        assert!(sched.http.take_callback(id, &reply).is_some());
        assert!(sched.idle(), "the answered request holds nothing");
        sched.http_send(request(), unit(), span, 1);
        assert!(!sched.idle());
        sched.http.release_where(|owner| owner == 1);
        assert!(sched.idle(), "a request whose owner ended holds nothing");
    }

    #[test]
    fn the_loop_exits_when_nothing_is_pending() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 60_000)).expect("a runtime");
        runtime.run_loop();
        assert_eq!(runtime.sched.borrow().pending.len(), 0);
    }

    #[test]
    fn the_frame_time_of_a_real_clock_is_monotonic_and_starts_near_zero() {
        let program = empty_program();
        let mut out = Vec::new();
        let runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        let first = runtime.frame_time_ms();
        let second = runtime.frame_time_ms();
        assert!((0..1_000).contains(&first), "the first frame time is near 0, got {first}");
        assert!(second >= first, "the frame time never goes back: {first} then {second}");
    }

    #[test]
    fn a_tick_updates_its_cell_until_the_end_of_the_fake_clock() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 2_500)).expect("a runtime");
        let cell = runtime.session().new_cell(time(-1));
        runtime.sched.borrow_mut().schedule(1_000, Action::Tick { cell, interval: 1_000 });
        runtime.run_loop();
        // The ticks at 1000 and 2000 ran; the next one, at 3000, is after `until`, so the loop stopped.
        assert_eq!(runtime.session().peek(cell).expect("a value"), time(2_000));
        assert_eq!(runtime.sched.borrow().now, 2_000);
        assert_eq!(runtime.sched.borrow().pending.len(), 1);
    }

    /// A background job that is held up (a decode on a FIFO that nothing writes) keeps the loop running on a real
    /// clock, and the loop goes on meanwhile: a timer runs, and a frame or handler is not kept back by the job (M7-12).
    /// The job ends by its own count going down and its wake-up, after which the loop is idle again.
    #[test]
    fn a_held_up_background_job_does_not_stop_the_timers() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        let (jobs, wake) = runtime.background();
        let (release, held) = mpsc::channel::<()>();
        jobs.fetch_add(1, Ordering::SeqCst);
        let finisher = {
            let jobs = Arc::clone(&jobs);
            std::thread::spawn(move || {
                // The job is held until the test has seen the timer run.
                held.recv().ok();
                jobs.fetch_sub(1, Ordering::SeqCst);
                wake();
            })
        };
        let fired = Rc::new(std::cell::Cell::new(0));
        let counter = Rc::clone(&fired);
        let callback: Rc<dyn Fn()> = Rc::new(move || counter.set(counter.get() + 1));
        runtime.sched.borrow_mut().debounce("frame", 20, callback);
        let started = Instant::now();
        while fired.get() == 0 && started.elapsed() < Duration::from_secs(5) {
            runtime.step();
        }
        assert_eq!(fired.get(), 1, "the timer ran while the job was still held up");
        assert_eq!(jobs.load(Ordering::SeqCst), 1, "the job is still in flight");
        release.send(()).expect("the job is still waiting");
        finisher.join().expect("the finisher ends");
        while runtime.step() {}
        assert_eq!(jobs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_debounced_timer_restarts_on_each_call_and_fires_once() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 10_000)).expect("a runtime");
        let fired = Rc::new(std::cell::Cell::new(0));
        let counter = Rc::clone(&fired);
        let callback: Rc<dyn Fn()> = Rc::new(move || counter.set(counter.get() + 1));
        runtime.sched.borrow_mut().debounce("reload", 100, Rc::clone(&callback));
        runtime.advance(50).expect("a fake clock");
        // The second call at 50 ms moves the due time to 150 ms: the first one never runs.
        runtime.sched.borrow_mut().debounce("reload", 100, Rc::clone(&callback));
        runtime.advance(99).expect("a fake clock");
        assert_eq!(fired.get(), 0, "not yet at 149 ms");
        runtime.advance(1).expect("a fake clock");
        assert_eq!(fired.get(), 1, "due at 150 ms");
        runtime.advance(1_000).expect("a fake clock");
        assert_eq!(fired.get(), 1, "a debounced timer fires once");
    }

    #[test]
    fn a_debounce_re_armed_after_its_timer_was_queued_runs_once() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 10_000)).expect("a runtime");
        let fired = Rc::new(std::cell::Cell::new(0));
        let counter = Rc::clone(&fired);
        let callback: Rc<dyn Fn()> = Rc::new(move || counter.set(counter.get() + 1));
        runtime.sched.borrow_mut().debounce("reload", 100, Rc::clone(&callback));
        // The timer is due and waits in the queue of the batch; another handler of the batch re-arms the debounce.
        assert!(runtime.sched.borrow_mut().pop_due(100));
        runtime.sched.borrow_mut().debounce("reload", 100, Rc::clone(&callback));
        runtime.handle_ready();
        assert_eq!(fired.get(), 0, "the cancelled timer does not run");
        runtime.advance(100).expect("a fake clock");
        assert_eq!(fired.get(), 1, "the re-armed timer runs once, at 200 ms");
    }

    /// Polls `check` for up to five seconds; whether it became true.
    fn wait_for(check: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !check() {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Whether a process of `/proc` has `command` in its command line (a zombie has none).
    fn running(command: &str) -> bool {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return false;
        };
        entries.flatten().any(|entry| {
            std::fs::read(entry.path().join("cmdline"))
                .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " ").contains(command))
                .unwrap_or(false)
        })
    }

    #[test]
    fn releasing_a_lines_source_kills_its_grandchildren() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 10_000)).expect("a runtime");
        let cell = runtime.session().new_cell(unit());
        // The marker is unique to this test process, so a process left over from another run is not taken for this one.
        let marker = format!("sleep 1000.{}", std::process::id());
        let spec = Spec {
            argv: vec!["sh".into(), "-c".into(), format!("{marker} & echo hi")],
            stdin: String::new(),
            env: Vec::new(),
            cwd: None,
        };
        let kind = ProcKind::Lines {
            cell,
            keep: 1,
            lines: VecDeque::new(),
            credits: process::Credits::new(process::LINE_CAPACITY),
        };
        runtime.sched.borrow_mut().open_proc(kind, spec);
        assert!(wait_for(|| running(&marker)), "the grandchild starts");
        runtime.sched.borrow_mut().release_cells(&[cell]);
        assert!(wait_for(|| !running(&marker)), "releasing the source kills the grandchild");
    }

    #[test]
    fn a_cancelled_timer_never_runs() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 60_000)).expect("a runtime");
        let cell = runtime.session().new_cell(time(-1));
        runtime.sched.borrow_mut().schedule(1_000, Action::Tick { cell, interval: 1_000 });
        runtime.sched.borrow_mut().cancel_where(|a| matches!(a, Action::Tick { .. }));
        runtime.run_loop();
        assert_eq!(runtime.session().peek(cell).expect("a value"), time(-1));
    }

    #[test]
    fn a_fake_file_gives_the_clock_and_its_defaults() {
        let Clock::Fake(fake) =
            parse_fake_time(r#"{"start": "2026-12-19T12:34:00Z", "tz": "Europe/Berlin"}"#).expect("a clock")
        else {
            panic!("a fake clock")
        };
        assert_eq!(Some(fake.start), time::parse_rfc3339("2026-12-19T12:34:00Z"));
        assert_eq!(fake.until, fake.start + 60_000);
        assert!(fake.zone.is_some());
        assert!(parse_fake_time(r#"{"start": "nope"}"#).is_err());
        assert!(parse_fake_time(r#"{"start": "2026-12-19T12:34:00Z", "tz": "Mars/Base"}"#).is_err());
        assert!(parse_fake_time(r#"{"start": "2026-12-19T12:34:00Z", "speed": 2}"#).is_err());
    }

    /// A program for the served methods: each `make_*` returns a handler, a closure of the program that the loop calls.
    /// The answers are `("", "", [])` (a success), an error with a valid name, one with a name that is not valid, and
    /// a panic (the empty argument list has no first element).
    const SERVED_SRC: &str = r#"
pub fn main()
end

pub fn make_ok(): fn(string, [int]) -> (string, string, [int])
  fn(sender, args) ("", "", []) end
end

pub fn make_err(): fn(string, [int]) -> (string, string, [int])
  fn(sender, args) ("org.example.Err", "boom", []) end
end

pub fn make_bad_name(): fn(string, [int]) -> (string, string, [int])
  fn(sender, args) ("not a name", "boom", []) end
end

pub fn make_panic(): fn(string, [int]) -> (string, string, [int])
  fn(sender, args) ("", "", [args[0]]) end
end

pub fn make_later_panic(): fn(int, string, [int]) -> ()
  fn(id, sender, args)
    let xs: [int] = []
    print(xs[0])
  end
end

pub fn make_later_idle(): fn(int, string, [int]) -> ()
  fn(id, sender, args) print("left open") end
end
"#;

    /// A backend that records the replies it is sent, by token, and counts the calls of `ready`.
    #[derive(Default)]
    struct Recorder {
        replies: Rc<RefCell<Vec<(u64, crate::dbus::Reply)>>>,
        /// The bus of each reply, in the order of `replies` (#297).
        buses: Rc<RefCell<Vec<u64>>>,
        ready: Rc<Cell<u32>>,
    }

    impl crate::dbus::Backend for Recorder {
        fn call(&mut self, _id: u64, _request: &crate::dbus::Request) -> crate::dbus::Outcome {
            crate::dbus::Outcome::Later
        }

        fn reply(&mut self, bus: u64, token: u64, reply: crate::dbus::Reply) {
            self.replies.borrow_mut().push((token, reply));
            self.buses.borrow_mut().push(bus);
        }

        fn ready(&mut self) -> Vec<(u64, crate::dbus::Update)> {
            self.ready.set(self.ready.get() + 1);
            Vec::new()
        }
    }

    /// The declaration of `dbus.Value` with no variants: the served values here are empty, so it is never read.
    fn value_def() -> EnumDef {
        EnumDef {
            name: "Value".to_string(),
            id: 7072,
            prelude: false,
            package: "kachel/dbus".to_string(),
            params: Vec::new(),
            variants: Vec::new(),
        }
    }

    fn compile_served(tag: &str, src: &str) -> Program {
        let dir = std::env::temp_dir().join(format!("kachel-event-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        std::fs::write(&file, src).expect("the program is written");
        let analysis = kachel_sema::analyze(&[kachel_sema::Arg { display: "main.kl".into(), path: file }])
            .expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        crate::lower(&analysis)
    }

    /// The handler `name` of the program, as a closure made by running its function.
    fn handler(runtime: &mut Runtime, program: &Program, name: &str) -> Owned {
        let func = program.functions.iter().position(|f| f.name == name).expect("the program has the function");
        runtime.session().call(ROOT_OWNER, func, Vec::new()).expect("the handler is made")
    }

    fn served_method(name: &str, gives: &[&str], handler: DbusHandler) -> crate::dbus::serve::Method<DbusHandler> {
        crate::dbus::serve::Method {
            name: name.to_string(),
            takes: Vec::new(),
            gives: gives.iter().map(|sig| (String::new(), sig.to_string())).collect(),
            handler,
        }
    }

    fn dbus_handler(runtime: &mut Runtime, program: &Program, name: &str) -> DbusHandler {
        let span = kachel_diag::Span {
            start: kachel_diag::Pos { line: 1, col: 1 },
            end: kachel_diag::Pos { line: 1, col: 1 },
        };
        DbusHandler { callback: handler(runtime, program, name), span, def: value_def(), later: false }
    }

    #[test]
    fn a_fake_clock_jumps_and_changes_its_zone_at_its_events() {
        let text = r#"{"start": "2026-06-21T19:00:00Z", "until": "2026-06-23T03:00:00Z", "events": [
            {"after_ms": 32400000, "to": "2026-06-22T20:30:00Z"},
            {"after_ms": 33000000, "tz": "Asia/Tokyo"}]}"#;
        let Clock::Fake(fake) = parse_fake_time(text).expect("a clock") else { panic!("a fake clock") };
        let at = |t: &str| time::parse_rfc3339(t).expect("a time");
        // Before the jump the wall clock is the virtual time; at 04:00 UTC it is 20:30 UTC, and the zone is the one of the file.
        assert_eq!(fake.offset_at(at("2026-06-22T03:59:59Z")), 0);
        assert_eq!(fake.now_wall(at("2026-06-22T04:05:00Z")), at("2026-06-22T20:35:00Z"));
        assert!(fake.zone_at(at("2026-06-22T04:05:00Z")).is_none());
        assert_eq!(fake.zone_at(at("2026-06-22T04:10:00Z")).map(|z| z.to_string()), Some("Asia/Tokyo".into()));
        // A reload at 04:05 carries the jump and the zone of that time, and only the changes that are still to come.
        let carried = fake.carried(at("2026-06-22T04:05:00Z"));
        assert_eq!(carried.start, at("2026-06-22T04:05:00Z"));
        assert_eq!(carried.now_wall(at("2026-06-22T04:05:00Z")), at("2026-06-22T20:35:00Z"));
        assert_eq!(carried.events.len(), 1);
        assert!(carried.zone_at(at("2026-06-22T04:05:00Z")).is_none());
        assert!(carried.zone_at(at("2026-06-22T04:10:00Z")).is_some());
        // A file with an event that is not valid says where.
        let bad = |event: &str| {
            parse_fake_time(&format!(r#"{{"start": "2026-06-21T19:00:00Z", "events": [{event}]}}"#))
                .err()
                .unwrap_or_default()
        };
        assert!(bad(r#"{"after_ms": -1, "tz": "Asia/Tokyo"}"#).contains("events[0].after_ms"));
        assert!(bad(r#"{"after_ms": 5}"#).contains("events[0]"));
        assert!(bad(r#"{"after_ms": 5, "to": "soon"}"#).contains("events[0].to"));
        assert!(bad(r#"{"after_ms": 5, "tz": "Mars/Base"}"#).contains("events[0].tz"));
        assert!(bad(r#"{"after_ms": 5, "speed": 2}"#).contains("not valid JSON"));
    }

    /// Serves `/a` with the interface `org.example.Iface`: `Ok` (no values), `Err`, `Bad` (an error of a name that is
    /// not valid), `Panic`, and `Two` (gives a string, but its handler answers none).
    fn serve_test_object(runtime: &mut Runtime, program: &Program) {
        let methods = vec![
            served_method("Ok", &[], dbus_handler(runtime, program, "make_ok")),
            served_method("Err", &[], dbus_handler(runtime, program, "make_err")),
            served_method("Bad", &[], dbus_handler(runtime, program, "make_bad_name")),
            served_method("Panic", &[], dbus_handler(runtime, program, "make_panic")),
            served_method("Two", &["s"], dbus_handler(runtime, program, "make_ok")),
        ];
        let interface = crate::dbus::serve::Interface {
            name: "org.example.Iface".to_string(),
            methods,
            properties: Vec::new(),
            signals: Vec::new(),
        };
        runtime.sched.borrow_mut().served[0].serve("/a", interface).expect("the interface is served");
    }

    fn call_method(token: u64, member: &str) -> Action {
        let call = crate::dbus::serve::Call {
            sender: ":1.5".to_string(),
            path: "/a".to_string(),
            interface: "org.example.Iface".to_string(),
            member: member.to_string(),
            args: Vec::new(),
        };
        Action::DbusCalled { bus: 0, token, call }
    }

    /// Serves `/a` with the interface `org.example.Iface` and the method `Later` on the bus `bus`, which answers later: its
    /// handler is the program's function `make` (#297).
    fn serve_later_object(runtime: &mut Runtime, program: &Program, bus: usize, make: &str) {
        let mut handler = dbus_handler(runtime, program, make);
        handler.later = true;
        let interface = crate::dbus::serve::Interface {
            name: "org.example.Iface".to_string(),
            methods: vec![served_method("Later", &[], handler)],
            properties: Vec::new(),
            signals: Vec::new(),
        };
        runtime.sched.borrow_mut().served[bus].serve("/a", interface).expect("the interface is served");
    }

    /// The call `Later` of the served object `/a` on the bus `bus`, with the number `token`.
    fn call_on(bus: u64, token: u64) -> Action {
        let call = crate::dbus::serve::Call {
            sender: ":1.5".to_string(),
            path: "/a".to_string(),
            interface: "org.example.Iface".to_string(),
            member: "Later".to_string(),
            args: Vec::new(),
        };
        Action::DbusCalled { bus, token, call }
    }

    /// Queues one call `(token, member)` for each pair, as a served call of another program does.
    fn queue_calls(runtime: &mut Runtime, calls: &[(u64, &str)]) {
        let sched = runtime.sched.borrow();
        for (token, member) in calls {
            sched.queue.borrow_mut().push_back((None, call_method(*token, member)));
        }
    }

    /// The replies that the recording backend was sent, each with its token.
    type SentReplies = Rc<RefCell<Vec<(u64, crate::dbus::Reply)>>>;

    /// A runtime of `program` with the recording backend, and the bus of each reply it is sent (#297).
    fn recording_runtime_buses<'a>(
        program: &'a Program,
        out: &'a mut Vec<u8>,
    ) -> (Runtime<'a>, SentReplies, Rc<RefCell<Vec<u64>>>) {
        let runtime = Runtime::new(program, out, fake(0, 60_000)).expect("a runtime");
        let recorder = Recorder::default();
        let (replies, buses) = (recorder.replies.clone(), recorder.buses.clone());
        runtime.sched.borrow_mut().dbus = crate::dbus::Calls::new(Box::new(recorder));
        (runtime, replies, buses)
    }

    /// A runtime of `program` with the recording backend: the replies it is sent are in the returned list.
    fn recording_runtime<'a>(
        program: &'a Program,
        out: &'a mut Vec<u8>,
    ) -> (Runtime<'a>, Rc<RefCell<Vec<(u64, crate::dbus::Reply)>>>) {
        let runtime = Runtime::new(program, out, fake(0, 60_000)).expect("a runtime");
        let recorder = Recorder::default();
        let replies = recorder.replies.clone();
        runtime.sched.borrow_mut().dbus = crate::dbus::Calls::new(Box::new(recorder));
        (runtime, replies)
    }

    #[test]
    fn a_call_is_answered_once_by_its_handler_or_by_the_route() {
        let program = compile_served("once", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies) = recording_runtime(&program, &mut out);
        serve_test_object(&mut runtime, &program);
        queue_calls(&mut runtime, &[(1, "Ok"), (2, "Missing")]);
        runtime.handle_ready();
        let replies = replies.borrow();
        assert_eq!(replies.len(), 2, "each call is answered once");
        assert_eq!(
            replies[0],
            (
                1,
                crate::dbus::Reply {
                    name: String::new(),
                    message: String::new(),
                    values: Vec::new(),
                    descriptors: Vec::new()
                }
            )
        );
        assert_eq!(replies[1].0, 2);
        assert_eq!(replies[1].1.name, crate::dbus::UNKNOWN_METHOD, "the route answers a method that is not served");
    }

    #[test]
    fn an_error_keeps_its_valid_name_and_one_that_is_not_valid_becomes_failed() {
        let program = compile_served("errors", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies) = recording_runtime(&program, &mut out);
        serve_test_object(&mut runtime, &program);
        queue_calls(&mut runtime, &[(1, "Err"), (2, "Bad")]);
        runtime.handle_ready();
        let replies = replies.borrow();
        assert_eq!(replies[0].1.name, "org.example.Err");
        assert_eq!(replies[0].1.message, "boom");
        assert_eq!(replies[1].1.name, HANDLER_FAILED);
        assert_eq!(replies[1].1.message, "boom", "the message is the same");
    }

    #[test]
    fn a_panic_is_answered_and_the_next_call_is_answered_too() {
        let program = compile_served("panic", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies) = recording_runtime(&program, &mut out);
        serve_test_object(&mut runtime, &program);
        queue_calls(&mut runtime, &[(1, "Panic"), (2, "Ok")]);
        runtime.handle_ready();
        let panics = runtime.take_panics();
        let replies = replies.borrow();
        assert_eq!(panics.len(), 1, "the panic is kept for the report");
        assert_eq!((replies[0].0, replies[0].1.name.as_str()), (1, HANDLER_FAILED));
        assert_eq!((replies[1].0, replies[1].1.name.as_str()), (2, ""), "the shell goes on");
    }

    /// A callback of an answer that panics: the descriptors that it did not hold are closed all the same (ADR 0116).
    const LENT_SRC: &str = r#"
pub fn main()
end

pub fn make_boom(): fn() -> ()
  fn()
    let xs: [int] = []
    print(xs[0])
  end
end
"#;

    #[test]
    fn the_descriptors_of_a_callback_that_panics_are_closed_unless_held() {
        let program = compile_served("lent_panic", LENT_SRC);
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 60_000)).expect("a runtime");
        let callback = handler(&mut runtime, &program, "make_boom");
        let file = std::fs::File::open("/dev/null").expect("the null device opens");
        let descriptor = crate::dbus::Descriptor::Real(std::sync::Arc::new(std::os::fd::OwnedFd::from(file)));
        let weak = match &descriptor {
            crate::dbus::Descriptor::Real(fd) => std::sync::Arc::downgrade(fd),
            crate::dbus::Descriptor::Fake => panic!("a real descriptor"),
        };
        let request = crate::dbus::Request {
            bus: 0,
            service: "org.example".to_string(),
            path: "/a".to_string(),
            interface: "org.example.Iface".to_string(),
            method: "Get".to_string(),
            args: Vec::new(),
        };
        let at = kachel_diag::Pos { line: 1, col: 1 };
        let span = kachel_diag::Span { start: at, end: at };
        let lent = crate::dbus::Lent { call: 77, request, descriptors: vec![(9001, descriptor)] };
        let action = Action::Reply { callback, args: Vec::new(), span, lent: Some(lent) };
        let queued = runtime.sched.borrow().queue.clone();
        queued.borrow_mut().push_back((None, action));
        runtime.handle_ready();
        assert_eq!(runtime.take_panics().len(), 1, "the panic is kept for the report");
        assert!(runtime.sched.borrow().descriptors.is_empty(), "the table is left empty after the callback");
        assert!(weak.upgrade().is_none(), "the descriptor that was not held is closed after the panic");
    }

    #[test]
    fn an_answer_that_does_not_fit_its_declaration_is_an_inconsistent_message() {
        let program = compile_served("fit", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies) = recording_runtime(&program, &mut out);
        serve_test_object(&mut runtime, &program);
        queue_calls(&mut runtime, &[(1, "Two")]);
        runtime.handle_ready();
        let replies = replies.borrow();
        assert_eq!(replies.len(), 1, "one reply, also when the answer is refused");
        assert_eq!(replies[0].1.name, crate::dbus::INCONSISTENT_MESSAGE);
    }

    #[test]
    fn a_later_handler_that_panics_before_answering_is_answered_failed_once() {
        let program = compile_served("later_panic", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies, _) = recording_runtime_buses(&program, &mut out);
        serve_later_object(&mut runtime, &program, 0, "make_later_panic");
        queue_calls(&mut runtime, &[(1, "Later")]);
        runtime.handle_ready();
        let panics = runtime.take_panics();
        let replies = replies.borrow();
        assert_eq!(panics.len(), 1, "the panic is kept for the report");
        assert_eq!(replies.len(), 1, "the call gets one reply");
        assert_eq!((replies[0].0, replies[0].1.name.as_str()), (1, HANDLER_FAILED));
        assert!(runtime.sched.borrow().dbus_open.is_empty(), "the open call is closed by its panic");
    }

    #[test]
    fn a_later_handler_that_returns_without_answering_leaves_its_call_open() {
        let program = compile_served("later_open", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies, _) = recording_runtime_buses(&program, &mut out);
        serve_later_object(&mut runtime, &program, 0, "make_later_idle");
        queue_calls(&mut runtime, &[(1, "Later")]);
        runtime.handle_ready();
        assert!(replies.borrow().is_empty(), "nothing is sent until the call is answered");
        let open: Vec<(u64, u64)> = runtime.sched.borrow().dbus_open.values().map(|o| (o.bus, o.token)).collect();
        assert_eq!(open, vec![(0, 1)], "the call waits on its bus and token");
    }

    #[test]
    fn an_answer_goes_to_the_bus_and_token_of_its_call_and_counts_once() {
        let program = compile_served("later_bus", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, replies, buses) = recording_runtime_buses(&program, &mut out);
        serve_later_object(&mut runtime, &program, 0, "make_later_idle");
        serve_later_object(&mut runtime, &program, 1, "make_later_idle");
        // The same token on both buses: each bus numbers its calls from 0, so the token means nothing without its bus.
        runtime.sched.borrow().queue.borrow_mut().push_back((None, call_on(0, 1)));
        runtime.sched.borrow().queue.borrow_mut().push_back((None, call_on(1, 1)));
        runtime.handle_ready();
        let open: Vec<(u64, u64, u64)> =
            runtime.sched.borrow().dbus_open.iter().map(|(id, o)| (*id, o.bus, o.token)).collect();
        assert_eq!(open.iter().map(|(_, bus, token)| (*bus, *token)).collect::<Vec<_>>(), vec![(0, 1), (1, 1)]);
        let values = crate::dbus::value::array(&[], &value_def());
        let (bus1_id, bus0_id) = (open[1].0, open[0].0);
        {
            let mut sched = runtime.sched.borrow_mut();
            crate::event::answer_open(&mut sched, bus1_id, "", "", &values);
            crate::event::answer_open(&mut sched, bus1_id, "", "", &values);
            crate::event::answer_open(&mut sched, bus0_id, "", "", &values);
        }
        let replies = replies.borrow();
        assert_eq!(*buses.borrow(), vec![1, 0], "each answer goes to the bus of its call");
        assert_eq!(replies.len(), 2, "a second answer is not sent");
        assert!(replies.iter().all(|(token, _)| *token == 1), "each call has its own token");
        assert!(runtime.sched.borrow().dbus_open.is_empty());
    }

    #[test]
    fn main_having_returned_makes_the_backend_ready_and_a_panic_of_main_does_not() {
        let ready_program = compile_served("ready", SERVED_SRC);
        let ready = Rc::new(Cell::new(0));
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&ready_program, &mut out, fake(0, 60_000)).expect("a runtime");
        let recorder = Recorder { ready: ready.clone(), ..Recorder::default() };
        runtime.sched.borrow_mut().dbus = crate::dbus::Calls::new(Box::new(recorder));
        runtime.start_main(ready_program.main.expect("main")).expect("main returns");
        assert_eq!(ready.get(), 1, "ready once main has returned");
        let panicking = compile_served("main_panics", "pub fn main()\n  let xs: [int] = []\n  print(xs[0])\nend\n");
        let ready = Rc::new(Cell::new(0));
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&panicking, &mut out, fake(0, 60_000)).expect("a runtime");
        let recorder = Recorder { ready: ready.clone(), ..Recorder::default() };
        runtime.sched.borrow_mut().dbus = crate::dbus::Calls::new(Box::new(recorder));
        assert!(runtime.start_main(panicking.main.expect("main")).is_err(), "main panics");
        assert_eq!(ready.get(), 0, "a main that panics makes nothing ready");
    }

    #[test]
    fn a_run_that_owns_a_name_or_serves_an_object_stays_alive() {
        let program = compile_served("alive", SERVED_SRC);
        let mut out = Vec::new();
        let (mut runtime, _) = recording_runtime(&program, &mut out);
        runtime.sched.borrow_mut().keep_sources = true;
        assert!(runtime.sched.borrow().idle(), "nothing is owned or served");
        runtime.sched.borrow_mut().dbus_names.insert("org.example.A".to_string());
        assert!(!runtime.sched.borrow().idle(), "an owned name keeps the run alive");
        runtime.sched.borrow_mut().dbus_names.clear();
        serve_test_object(&mut runtime, &program);
        assert!(!runtime.sched.borrow().idle(), "a served object keeps the run alive");
    }

    #[test]
    fn a_dbus_script_keeps_its_state_and_its_waiting_events_over_a_reload() {
        // The set at 100 ms happens before the reload at 150 ms and its state goes on; the stop at 300 ms waits, and is due
        // 150 ms after the start of the next generation (ADR 0053, point 1).
        let text = r#"{"services": {"org.example.A": {"objects": {"/a": {"org.example.Iface": {"properties": {
                "Title": {"Str": "x"}}}}}}},
            "events": [
                {"after_ms": 100, "set": {"service": "org.example.A", "path": "/a", "interface": "org.example.Iface",
                    "name": "Title", "value": {"Str": "y"}}},
                {"after_ms": 300, "stop": "org.example.A"}
            ]}"#;
        let file = crate::dbus::fake::parse_fake_dbus(text).expect("a valid script");
        let program = empty_program();
        let mut out = Vec::new();
        let dbus = FakeDbus { file, log: None, recorded: Vec::new(), names: Default::default() };
        let fakes = ServiceFakes { dbus: Some(dbus), ..ServiceFakes::default() };
        let mut runtime = Runtime::with_niri(&program, &mut out, fake(0, 60_000), fakes).expect("a runtime");
        runtime.advance(150).expect("a fake clock");
        let (clock, services) = runtime.take_fakes();
        assert!(matches!(clock, Clock::Fake(Fake { start: 150, .. })), "the clock starts where the run got to");
        let dbus = services.dbus.expect("the fake of D-Bus comes back");
        assert_eq!(dbus.file.events.len(), 1, "the set has happened, the stop is still to come");
        assert_eq!(dbus.file.events[0].after_ms, 150, "the stop is due 150 ms after the start of the reload");
        assert!(matches!(dbus.file.events[0].what, crate::dbus::fake::FakeWhat::Stop(_)));
        let body = &dbus.file.services["org.example.A"].objects["/a"]["org.example.Iface"];
        assert_eq!(
            body.properties["Title"],
            crate::dbus::value::Value::Str("y".into()),
            "the state the set made goes on"
        );
        assert!(dbus.file.services["org.example.A"].running, "the service is still on the bus until the stop");
    }

    /// The fake of D-Bus with `org.example.B` running (waited for by the shell), `org.example.C` and `org.example.D`
    /// not running (owned by it), and `org.example.C` called once, at 200 ms.
    const RELOAD_FILE: &str = r#"{"services": {
            "org.example.B": {"objects": {"/a": {"org.example.Iface": {"methods": {"Echo": {"answer": []}}}}}},
            "org.example.C": {"running": false, "objects": {}},
            "org.example.D": {"running": false, "objects": {}}
        },
        "events": [{"after_ms": 200, "call": {"service": "org.example.C", "path": "/a",
            "interface": "org.example.Iface", "method": "Ok"}}]}"#;

    #[test]
    fn over_a_reload_the_names_are_carried_a_name_not_asked_for_is_released_and_a_call_is_answered_once() {
        let program = compile_served("reload", SERVED_SRC);
        let file = crate::dbus::fake::parse_fake_dbus(RELOAD_FILE).expect("a valid script");
        let mut out = Vec::new();
        let dbus = FakeDbus { file, log: None, recorded: Vec::new(), names: Default::default() };
        let fakes = ServiceFakes { dbus: Some(dbus), ..ServiceFakes::default() };
        let mut first = Runtime::with_niri(&program, &mut out, fake(0, 60_000), fakes).expect("a runtime");
        {
            let mut sched = first.sched.borrow_mut();
            sched.dbus.own("org.example.B");
            sched.dbus.own("org.example.C");
            sched.dbus.own("org.example.D");
        }
        first.advance(150).expect("a fake clock");
        let (clock, services) = first.take_fakes();
        let mut out = Vec::new();
        let mut second = Runtime::with_niri(&program, &mut out, clock, services).expect("the next generation");
        serve_test_object(&mut second, &program);
        {
            let mut sched = second.sched.borrow_mut();
            sched.dbus.own("org.example.B");
            sched.dbus.own("org.example.C");
        }
        second.start_main(program.main.expect("main")).expect("main returns");
        second.advance(100).expect("a fake clock");
        let log = second.sched.borrow().dbus.fake_log().expect("the fake has a log");
        let count = |line: &str| log.iter().filter(|l| l.as_str() == line).count();
        assert_eq!(count(r#"{"DbusRelease":{"name":"org.example.D"}}"#), 1, "D is not owned again: released");
        assert!(!log.iter().any(|l| l.contains("DbusRelease") && l.contains("org.example.B")), "B is asked for again");
        assert!(second.sched.borrow().dbus.owns_name("org.example.C"), "C stays owned over the reload");
        assert!(!second.sched.borrow().dbus.owns_name("org.example.B"), "B is still waited for");
        let replies: Vec<&String> = log.iter().filter(|l| l.starts_with(r#"{"DbusReply""#)).collect();
        assert_eq!(replies.len(), 1, "the call is answered once, by the next generation: {log:?}");
        assert!(replies[0].contains(r#""method":"Ok""#) && replies[0].contains(r#""values":[]"#), "{}", replies[0]);
    }

    #[test]
    fn a_reload_after_a_jump_of_the_fake_clock_starts_at_the_virtual_time_and_keeps_the_wall_clock() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut clock = Fake::new(0, 60_000, None);
        clock.events = vec![ClockEvent { at: 100, to: Some(1_000_000), zone: None }];
        let text = r#"{"services": {"org.example.A": {"objects": {}}}, "events": [{"after_ms": 300, "stop": "org.example.A"}]}"#;
        let file = crate::dbus::fake::parse_fake_dbus(text).expect("a valid script");
        let dbus = FakeDbus { file, log: None, recorded: Vec::new(), names: Default::default() };
        let fakes = ServiceFakes { dbus: Some(dbus), ..ServiceFakes::default() };
        let mut runtime = Runtime::with_niri(&program, &mut out, Clock::Fake(clock), fakes).expect("a runtime");
        runtime.advance(150).expect("a fake clock");
        assert_eq!((runtime.clock_ms(), runtime.now_ms()), (150, 1_000_050));
        let (clock, services) = runtime.take_fakes();
        assert_eq!(
            services.dbus.expect("the fake comes back").file.events[0].after_ms,
            150,
            "the stop is still to come"
        );
        let mut out = Vec::new();
        let next = Runtime::with_niri(&program, &mut out, clock, ServiceFakes::default()).expect("the next generation");
        assert_eq!((next.clock_ms(), next.now_ms()), (150, 1_000_050));
    }

    #[test]
    fn over_a_reload_a_picture_that_was_loaded_keeps_its_cell_at_once() {
        // The picture loaded before the reload is the cache's file: the next generation answers its cells at once
        // (#274b).
        let program = compile_served("covers", SERVED_SRC);
        let mut out = Vec::new();
        let mut first =
            Runtime::with_niri(&program, &mut out, fake(0, 60_000), ServiceFakes::default()).expect("a runtime");
        let pill = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/pill.png");
        let url = "https://covers.example.org/kept.png";
        let answer = covers::Answer { url: url.into(), outcome: Ok(pill.into()) };
        first.sched.borrow_mut().covers.answered(answer, std::time::Instant::now());
        let (clock, services) = first.take_fakes();
        let mut out = Vec::new();
        let second = Runtime::with_niri(&program, &mut out, clock, services).expect("the next generation");
        let at_once = second.sched.borrow().covers.at_once(url);
        assert_eq!(at_once, Some(Ok(pill.to_string())), "the picture is carried over the reload");
    }

    #[test]
    fn a_call_of_another_program_that_is_due_before_main_returns_waits_for_it() {
        let program = compile_served("held", SERVED_SRC);
        let text = r#"{"services": {}, "events": [{"after_ms": 10, "call": {"service": "org.example.A",
            "path": "/a", "interface": "org.example.Iface", "method": "Ok"}}]}"#;
        let file = crate::dbus::fake::parse_fake_dbus(text).expect("a valid script");
        let mut out = Vec::new();
        let dbus = FakeDbus { file, log: None, recorded: Vec::new(), names: Default::default() };
        let fakes = ServiceFakes { dbus: Some(dbus), ..ServiceFakes::default() };
        let mut runtime = Runtime::with_niri(&program, &mut out, fake(0, 60_000), fakes).expect("a runtime");
        runtime.sched.borrow_mut().dbus.own("org.example.A");
        serve_test_object(&mut runtime, &program);
        let replies = |runtime: &Runtime| {
            let log = runtime.sched.borrow().dbus.fake_log().expect("the fake has a log");
            log.iter().filter(|l| l.starts_with(r#"{"DbusReply""#)).count()
        };
        runtime.advance(10).expect("a fake clock");
        assert_eq!(replies(&runtime), 0, "the call is due, and nothing is answered before main has returned");
        runtime.start_main(program.main.expect("main")).expect("main returns");
        runtime.run_pending();
        assert_eq!(replies(&runtime), 1, "the held call is answered once main has returned");
    }
}
