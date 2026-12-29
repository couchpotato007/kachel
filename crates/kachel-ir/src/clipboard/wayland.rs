//! The real clipboard of `kachel/clipboard` (ADR 0115, #292 part B): one thread, `kachel-clipboard`, with its own connection to
//! `WAYLAND_DISPLAY`. It binds the data-control manager (`ext-data-control-v1`, else `wlr-data-control-unstable-v1`) and the
//! first `wl_seat`, and it watches the selection. Its loop is a calloop loop: the connection, the commands of the run and the
//! pipes of the transfers are its sources, and it waits with a timeout only while a transfer is open, so that nothing wakes
//! it at rest.
//!
//! What it records is decided from the types of an offer (see `choice`): a secret is never read, the primary selection is
//! never read, and a copy of this process is not read. A text is read in its first text type; a read that comes to more
//! than the entry limit is closed at once, and one without a byte for 2 s is closed. A new selection ends the open read.
//! `put` offers the shell's own copy with a marker type, so that the copy is not recorded a second time.
//!
//! The thread keeps no history: it sends each finished copy, and the failure of its setup, to the loop as a `Report`. Nothing
//! of the content goes into a message, a log or a panic.

use std::collections::HashMap;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use calloop::channel::{self, Sender};
use calloop::generic::Generic;
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_dev, ext_data_control_manager_v1 as ext_mgr,
    ext_data_control_offer_v1 as ext_off, ext_data_control_source_v1 as ext_src,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_dev, zwlr_data_control_manager_v1 as wlr_mgr,
    zwlr_data_control_offer_v1 as wlr_off, zwlr_data_control_source_v1 as wlr_src,
};

use super::choice::{choose, decode_text, Choice, MARKER_PREFIX, TEXT_TYPES};
use super::history::Content;
use super::pipe::{self, Read as Outcome, Sender as Writer, Write as Written};

/// The thread's name.
const THREAD_NAME: &str = "kachel-clipboard";

/// What the thread tells the loop: a copy that was read, or the reason why nothing is recorded.
#[derive(Debug, Clone)]
pub enum Report {
    Copy(Content),
    Failed(String),
}

/// What the loop asks of the thread.
pub enum Command {
    /// Where the reports go from now on (a new run of the shell).
    Target(Sender<Report>),
    /// The entry limit: a read that comes to more is closed.
    Limit(usize),
    /// Puts a copy on the clipboard, as the whole entry.
    Put(Content),
    /// Ends the thread.
    Stop,
}

/// The real clipboard of a run: the thread, started at the first run that uses the package, and stopped when no run uses it.
pub struct Real {
    thread: Option<Running>,
}

impl std::fmt::Debug for Real {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.thread.is_some() { "Real(running)" } else { "Real(stopped)" })
    }
}

struct Running {
    commands: Sender<Command>,
    join: JoinHandle<()>,
}

impl Default for Real {
    fn default() -> Real {
        Real::new()
    }
}

impl Real {
    /// No thread yet.
    pub fn new() -> Real {
        Real { thread: None }
    }

    /// Starts the thread if it is not running (a thread whose setup failed has ended and is started again), and tells it where
    /// the reports go and the entry limit.
    pub fn start(&mut self, reports: Sender<Report>, limit: usize) {
        if self.thread.as_ref().is_some_and(|running| running.join.is_finished()) {
            self.stop();
        }
        if self.thread.is_none() {
            let (commands, received) = channel::channel::<Command>();
            let spawned = reports.clone();
            let failed = reports.clone();
            match std::thread::Builder::new().name(THREAD_NAME.to_string()).spawn(move || run(received, spawned, limit))
            {
                Ok(join) => self.thread = Some(Running { commands, join }),
                Err(error) => {
                    let _ = failed.send(Report::Failed(format!("the thread cannot start: {error}")));
                    return;
                }
            }
        }
        self.send(Command::Target(reports));
        self.send(Command::Limit(limit));
    }

    /// Changes the entry limit of the thread.
    pub fn limit(&self, limit: usize) {
        self.send(Command::Limit(limit));
    }

    /// Puts a copy on the clipboard.
    pub fn put(&self, content: Content) {
        self.send(Command::Put(content));
    }

    /// Ends the thread and waits for it.
    pub fn stop(&mut self) {
        if let Some(running) = self.thread.take() {
            let _ = running.commands.send(Command::Stop);
            let _ = running.join.join();
        }
    }

    fn send(&self, command: Command) {
        if let Some(running) = &self.thread {
            let _ = running.commands.send(command);
        }
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The loop's state of the thread. The event queue is not in here: its source of the connection owns it.
struct State {
    pid: u32,
    handle: LoopHandle<'static, State>,
    conn: Connection,
    qh: QueueHandle<State>,
    mgr: Mgr,
    dev: Option<Dev>,
    reports: Sender<Report>,
    limit: usize,
    stop: bool,
    offers: HashMap<ObjectId, Offered>,
    reads: Vec<Reading>,
    writes: Vec<Writing>,
    sources: HashMap<ObjectId, Source>,
    markers: u64,
    /// The reason the loop ends by a failure, reported once when the loop ends (see `record_failure`).
    failed: Option<String>,
}

/// An offer that the compositor announced, with the types it has so far.
struct Offered {
    off: Off,
    types: Vec<String>,
}

/// A read of the selection, which ends with the pipe, a new selection, or the limit.
struct Reading {
    reader: pipe::Reader,
    want: Want,
    offer: Off,
    token: RegistrationToken,
}

/// What a read is for.
enum Want {
    Text,
    Picture(&'static str),
}

/// A write of a copy into a pipe that a paste gave.
struct Writing {
    writer: Writer,
    token: RegistrationToken,
}

/// A copy that the shell put on the clipboard: its source and the bytes of each type it offers.
struct Source {
    src: Src,
    data: Vec<(&'static str, Arc<[u8]>)>,
}

/// The data-control manager of either protocol.
enum Mgr {
    Ext(ext_mgr::ExtDataControlManagerV1),
    Wlr(wlr_mgr::ZwlrDataControlManagerV1),
}

/// A data device of either protocol.
enum Dev {
    Ext(ext_dev::ExtDataControlDeviceV1),
    Wlr(wlr_dev::ZwlrDataControlDeviceV1),
}

/// An offer of either protocol.
#[derive(Clone)]
enum Off {
    Ext(ext_off::ExtDataControlOfferV1),
    Wlr(wlr_off::ZwlrDataControlOfferV1),
}

/// A source of either protocol.
enum Src {
    Ext(ext_src::ExtDataControlSourceV1),
    Wlr(wlr_src::ZwlrDataControlSourceV1),
}

impl Mgr {
    fn create_source(&self, qh: &QueueHandle<State>) -> Src {
        match self {
            Mgr::Ext(mgr) => Src::Ext(mgr.create_data_source(qh, ())),
            Mgr::Wlr(mgr) => Src::Wlr(mgr.create_data_source(qh, ())),
        }
    }

    fn get_device(&self, seat: &WlSeat, qh: &QueueHandle<State>) -> Dev {
        match self {
            Mgr::Ext(mgr) => Dev::Ext(mgr.get_data_device(seat, qh, ())),
            Mgr::Wlr(mgr) => Dev::Wlr(mgr.get_data_device(seat, qh, ())),
        }
    }
}

impl Dev {
    fn set_selection(&self, src: Option<&Src>) {
        match (self, src) {
            (Dev::Ext(dev), Some(Src::Ext(src))) => dev.set_selection(Some(src)),
            (Dev::Wlr(dev), Some(Src::Wlr(src))) => dev.set_selection(Some(src)),
            (Dev::Ext(dev), _) => dev.set_selection(None),
            (Dev::Wlr(dev), _) => dev.set_selection(None),
        }
    }
}

impl Off {
    fn id(&self) -> ObjectId {
        match self {
            Off::Ext(off) => off.id(),
            Off::Wlr(off) => off.id(),
        }
    }

    fn receive(&self, mime: &str, fd: BorrowedFd<'_>) {
        match self {
            Off::Ext(off) => off.receive(mime.to_string(), fd),
            Off::Wlr(off) => off.receive(mime.to_string(), fd),
        }
    }

    fn destroy(&self) {
        match self {
            Off::Ext(off) => off.destroy(),
            Off::Wlr(off) => off.destroy(),
        }
    }
}

impl Src {
    fn id(&self) -> ObjectId {
        match self {
            Src::Ext(src) => src.id(),
            Src::Wlr(src) => src.id(),
        }
    }

    fn offer(&self, mime: &str) {
        match self {
            Src::Ext(src) => src.offer(mime.to_string()),
            Src::Wlr(src) => src.offer(mime.to_string()),
        }
    }

    fn destroy(&self) {
        match self {
            Src::Ext(src) => src.destroy(),
            Src::Wlr(src) => src.destroy(),
        }
    }
}

impl State {
    /// The loop's answer to a command.
    fn command(&mut self, command: Command) {
        match command {
            Command::Target(reports) => self.reports = reports,
            Command::Limit(limit) => self.limit = limit,
            Command::Put(content) => self.put(content),
            Command::Stop => self.stop = true,
        }
    }

    /// A new data offer of the device: its types follow as `offer` events.
    fn data_offer(&mut self, off: Off) {
        self.offers.insert(off.id(), Offered { off, types: Vec::new() });
    }

    /// An offer's type.
    fn offered(&mut self, id: ObjectId, mime: String) {
        if let Some(offer) = self.offers.get_mut(&id) {
            offer.types.push(mime);
        }
    }

    /// The selection changed. A null selection does nothing; a new one ends the open read, and the offer is read only when its
    /// types say so.
    fn selection(&mut self, id: Option<ObjectId>) {
        let Some(id) = id else { return };
        for reading in std::mem::take(&mut self.reads) {
            self.close_read(reading, None);
        }
        let Some(offered) = self.offers.remove(&id) else { return };
        let types: Vec<&str> = offered.types.iter().map(String::as_str).collect();
        match choose(&types, self.pid) {
            Choice::Text(mime) => self.receive(offered.off, Want::Text, mime),
            Choice::Picture(mime) => self.receive(offered.off, Want::Picture(mime), mime),
            Choice::Secret | Choice::Own | Choice::Nothing => {
                offered.off.destroy();
                let _ = self.conn.flush();
            }
        }
    }

    /// The primary selection is never read: its offer is destroyed.
    fn primary(&mut self, id: Option<ObjectId>) {
        if let Some(offered) = id.and_then(|id| self.offers.remove(&id)) {
            offered.off.destroy();
            let _ = self.conn.flush();
        }
    }

    /// The seat's device is gone: nothing more is recorded, and the loop ends.
    fn finished(&mut self) {
        self.dev = None;
        self.fail("the compositor ended the clipboard device");
    }

    /// Ends the loop because of a failure, with its reason.
    fn fail(&mut self, reason: &str) {
        record_failure(&mut self.failed, reason);
        self.stop = true;
    }

    /// Asks the compositor for the offer's type into a new pipe, and reads the other end.
    fn receive(&mut self, off: Off, want: Want, mime: &'static str) {
        let Some((read, write)) = pipe2() else {
            off.destroy();
            return;
        };
        off.receive(mime, write.as_fd());
        let _ = self.conn.flush();
        drop(write);
        let Ok(watch) = read.try_clone() else {
            off.destroy();
            return;
        };
        let reader = pipe::Reader::new(read, self.limit, Instant::now());
        match self.watch(watch, Interest::READ) {
            Some(token) => self.reads.push(Reading { reader, want, offer: off, token }),
            None => off.destroy(),
        }
    }

    /// Ends a read: the offer is destroyed, and the bytes of a finished read are reported as a copy.
    fn close_read(&mut self, reading: Reading, outcome: Option<Outcome>) {
        self.handle.remove(reading.token);
        reading.offer.destroy();
        let _ = self.conn.flush();
        let Some(Outcome::Finished(bytes)) = outcome else { return };
        let content = match reading.want {
            Want::Text => {
                decode_text(&bytes).filter(|text| !text.is_empty()).map(|text| Content::Text(Arc::from(text)))
            }
            Want::Picture(mime) => Some(Content::Picture { mime: Arc::from(mime), bytes: Arc::from(bytes) }),
        };
        if let Some(content) = content {
            let _ = self.reports.send(Report::Copy(content));
        }
    }

    /// Puts a copy on the clipboard: a source with the shell's marker and the types of the copy.
    fn put(&mut self, content: Content) {
        let Some(dev) = &self.dev else { return };
        let mut data: Vec<(&'static str, Arc<[u8]>)> = Vec::new();
        match content {
            Content::Text(text) => {
                let bytes: Arc<[u8]> = Arc::from(text.as_bytes());
                for mime in TEXT_TYPES {
                    data.push((mime, Arc::clone(&bytes)));
                }
            }
            Content::Picture { mime, bytes } => {
                let mime: &'static str = match mime.as_ref() {
                    "image/png" => "image/png",
                    "image/jpeg" => "image/jpeg",
                    _ => "image/webp",
                };
                data.push((mime, bytes));
            }
        }
        self.markers += 1;
        let marker = format!("{MARKER_PREFIX}{}-{}", self.pid, self.markers);
        let src = self.mgr.create_source(&self.qh);
        src.offer(&marker);
        for (mime, _) in &data {
            src.offer(mime);
        }
        dev.set_selection(Some(&src));
        let _ = self.conn.flush();
        self.sources.insert(src.id(), Source { src, data });
    }

    /// The compositor asks for the bytes of one type of a source: a write of them into the pipe it gave.
    fn send(&mut self, id: ObjectId, mime: &str, fd: OwnedFd) {
        let Some(bytes) = self.sources.get(&id).and_then(|source| {
            source.data.iter().find(|(offered, _)| *offered == mime).map(|(_, bytes)| Arc::clone(bytes))
        }) else {
            return;
        };
        let Ok(watch) = fd.try_clone() else { return };
        let writer = Writer::new(fd, bytes, Instant::now());
        if let Some(token) = self.watch(watch, Interest::WRITE) {
            self.writes.push(Writing { writer, token });
        }
    }

    /// A source that was replaced or taken back is destroyed.
    fn cancelled(&mut self, id: ObjectId) {
        if let Some(source) = self.sources.remove(&id) {
            source.src.destroy();
            let _ = self.conn.flush();
        }
    }

    /// A source of this loop as a calloop source: it wakes the loop when the pipe is ready. The loop pumps every pipe after each
    /// wake, so the callback does nothing.
    fn watch(&self, fd: OwnedFd, interest: Interest) -> Option<RegistrationToken> {
        self.handle
            .insert_source(Generic::new(fd, interest, Mode::Level), |_, _, _| -> std::io::Result<PostAction> {
                Ok(PostAction::Continue)
            })
            .ok()
    }

    /// The time the loop may wait: until the first open transfer stalls, and none while no transfer is open.
    fn timeout(&self, now: Instant) -> Option<Duration> {
        let reads = self.reads.iter().map(|reading| reading.reader.deadline());
        let writes = self.writes.iter().map(|writing| writing.writer.deadline());
        reads.chain(writes).min().map(|deadline| deadline.saturating_duration_since(now))
    }

    /// Pumps every open transfer: the reads, which end with their bytes, and the writes, which end when they are all written.
    fn pump(&mut self, now: Instant) {
        let mut index = 0;
        while index < self.reads.len() {
            match self.reads[index].reader.pump(now) {
                Outcome::Pending => index += 1,
                done => {
                    let reading = self.reads.swap_remove(index);
                    self.close_read(reading, Some(done));
                }
            }
        }
        let mut index = 0;
        while index < self.writes.len() {
            match self.writes[index].writer.pump(now) {
                Written::Pending => index += 1,
                Written::Done | Written::Gave => {
                    let writing = self.writes.swap_remove(index);
                    self.handle.remove(writing.token);
                }
            }
        }
        let _ = self.conn.flush();
    }
}

/// A pipe as (read end, write end), both close-on-exec.
fn pipe2() -> Option<(OwnedFd, OwnedFd)> {
    use std::os::fd::FromRawFd;
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    unsafe { Some((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

/// The thread: its setup, and the loop until it is stopped. A setup that fails reports the reason once and ends.
fn run(commands: channel::Channel<Command>, reports: Sender<Report>, limit: usize) {
    let mut event_loop: EventLoop<'static, State> = match EventLoop::try_new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            let _ = reports.send(Report::Failed(format!("the loop cannot start: {error}")));
            return;
        }
    };
    let handle = event_loop.handle();
    let mut state = match setup(handle.clone(), reports.clone(), limit) {
        Ok((state, queue)) => {
            let conn_fd = match state.conn.as_fd().try_clone_to_owned() {
                Ok(fd) => fd,
                Err(error) => {
                    let _ = reports.send(Report::Failed(format!("the connection cannot be watched: {error}")));
                    return;
                }
            };
            let mut queue: EventQueue<State> = queue;
            let inserted = handle.insert_source(
                Generic::new(conn_fd, Interest::READ, Mode::Level),
                move |_, _, state: &mut State| -> std::io::Result<PostAction> {
                    if let Some(guard) = queue.prepare_read() {
                        match guard.read() {
                            Ok(_) => {}
                            Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                            Err(_) => state.fail(LOST),
                        }
                    }
                    if queue.dispatch_pending(state).is_err() {
                        state.fail(LOST);
                    }
                    let _ = state.conn.flush();
                    Ok(PostAction::Continue)
                },
            );
            if inserted.is_err() {
                let _ = reports.send(Report::Failed("the connection cannot be watched".to_string()));
                return;
            }
            state
        }
        Err(reason) => {
            let _ = reports.send(Report::Failed(reason));
            return;
        }
    };
    let inserted = handle.insert_source(commands, |event, _, state: &mut State| match event {
        channel::Event::Msg(command) => state.command(command),
        channel::Event::Closed => state.stop = true,
    });
    if inserted.is_err() {
        let _ = reports.send(Report::Failed("the commands cannot be watched".to_string()));
        return;
    }
    let _ = state.conn.flush();
    while !state.stop {
        let timeout = state.timeout(Instant::now());
        if event_loop.dispatch(timeout, &mut state).is_err() {
            state.fail(LOST);
            break;
        }
        state.pump(Instant::now());
    }
    // Only a failure is reported: a stop that the loop asked for, or closed commands, is the normal end.
    if let Some(reason) = state.failed.take() {
        let _ = state.reports.send(Report::Failed(reason));
    }
}

/// The reason of a connection that ends by itself (a read or dispatch error, or the loop's own).
const LOST: &str = "the connection to the compositor was lost";

/// Keeps the first reason of a failure, so that the loop reports one failure and not the ones after it.
fn record_failure(failed: &mut Option<String>, reason: &str) {
    if failed.is_none() {
        *failed = Some(reason.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_failure_is_the_one_reported() {
        let mut failed = None;
        record_failure(&mut failed, LOST);
        record_failure(&mut failed, "the compositor ended the clipboard device");
        assert_eq!(failed.as_deref(), Some(LOST));
    }
}

/// Connects to the display, binds the manager and the first seat, and makes the device. The protocol is chosen by the test
/// variable `KACHEL_CLIPBOARD_PROTOCOL` (tests only, as the golden cases of the nested niri need one that is known): `wlr` takes
/// the wlr protocol, `ext` the ext one, and `none` neither, which gives the reason W0028.
fn setup(
    handle: LoopHandle<'static, State>,
    reports: Sender<Report>,
    limit: usize,
) -> Result<(State, EventQueue<State>), String> {
    let forced = std::env::var("KACHEL_CLIPBOARD_PROTOCOL").unwrap_or_default();
    if forced == "none" {
        return Err("KACHEL_CLIPBOARD_PROTOCOL=none turns the protocols off".to_string());
    }
    let conn = Connection::connect_to_env().map_err(|error| format!("cannot connect to WAYLAND_DISPLAY: {error}"))?;
    let (globals, queue) =
        registry_queue_init::<State>(&conn).map_err(|error| format!("the display failed: {error}"))?;
    let qh = queue.handle();
    let ext = if forced != "wlr" {
        globals.bind::<ext_mgr::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()).ok()
    } else {
        None
    };
    let wlr = if ext.is_none() && forced != "ext" {
        globals.bind::<wlr_mgr::ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ()).ok()
    } else {
        None
    };
    let mgr = match (ext, wlr) {
        (Some(mgr), _) => Mgr::Ext(mgr),
        (None, Some(mgr)) => Mgr::Wlr(mgr),
        (None, None) => {
            return Err("the display offers neither ext-data-control-v1 nor wlr-data-control-unstable-v1".to_string())
        }
    };
    let seat: WlSeat = globals.bind(&qh, 1..=9, ()).map_err(|_| "the display has no wl_seat".to_string())?;
    let dev = mgr.get_device(&seat, &qh);
    let state = State {
        pid: std::process::id(),
        handle,
        conn,
        qh,
        mgr,
        dev: Some(dev),
        reports,
        limit,
        stop: false,
        offers: HashMap::new(),
        reads: Vec::new(),
        writes: Vec::new(),
        sources: HashMap::new(),
        markers: 0,
        failed: None,
    };
    Ok((state, queue))
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ext_mgr::ExtDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ext_mgr::ExtDataControlManagerV1,
        _: ext_mgr::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wlr_mgr::ZwlrDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &wlr_mgr::ZwlrDataControlManagerV1,
        _: wlr_mgr::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_dev::ExtDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_dev::ExtDataControlDeviceV1,
        event: ext_dev::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_dev::Event::DataOffer { id } => state.data_offer(Off::Ext(id)),
            ext_dev::Event::Selection { id } => state.selection(id.map(|offer| offer.id())),
            ext_dev::Event::PrimarySelection { id } => state.primary(id.map(|offer| offer.id())),
            ext_dev::Event::Finished => state.finished(),
            _ => {}
        }
    }

    event_created_child!(State, ext_dev::ExtDataControlDeviceV1, [
        ext_dev::EVT_DATA_OFFER_OPCODE => (ext_off::ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<wlr_dev::ZwlrDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &wlr_dev::ZwlrDataControlDeviceV1,
        event: wlr_dev::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wlr_dev::Event::DataOffer { id } => state.data_offer(Off::Wlr(id)),
            wlr_dev::Event::Selection { id } => state.selection(id.map(|offer| offer.id())),
            wlr_dev::Event::PrimarySelection { id } => state.primary(id.map(|offer| offer.id())),
            wlr_dev::Event::Finished => state.finished(),
            _ => {}
        }
    }

    event_created_child!(State, wlr_dev::ZwlrDataControlDeviceV1, [
        wlr_dev::EVT_DATA_OFFER_OPCODE => (wlr_off::ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ext_off::ExtDataControlOfferV1, ()> for State {
    fn event(
        state: &mut Self,
        offer: &ext_off::ExtDataControlOfferV1,
        event: ext_off::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_off::Event::Offer { mime_type } = event {
            state.offered(offer.id(), mime_type);
        }
    }
}

impl Dispatch<wlr_off::ZwlrDataControlOfferV1, ()> for State {
    fn event(
        state: &mut Self,
        offer: &wlr_off::ZwlrDataControlOfferV1,
        event: wlr_off::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wlr_off::Event::Offer { mime_type } = event {
            state.offered(offer.id(), mime_type);
        }
    }
}

impl Dispatch<ext_src::ExtDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        source: &ext_src::ExtDataControlSourceV1,
        event: ext_src::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_src::Event::Send { mime_type, fd } => state.send(source.id(), &mime_type, fd),
            ext_src::Event::Cancelled => state.cancelled(source.id()),
            _ => {}
        }
    }
}

impl Dispatch<wlr_src::ZwlrDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        source: &wlr_src::ZwlrDataControlSourceV1,
        event: wlr_src::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wlr_src::Event::Send { mime_type, fd } => state.send(source.id(), &mime_type, fd),
            wlr_src::Event::Cancelled => state.cancelled(source.id()),
            _ => {}
        }
    }
}
