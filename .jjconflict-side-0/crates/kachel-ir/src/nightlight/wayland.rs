//! The real night light of `kachel/nightlight` (ADR 0121, #347): one thread, `kachel-nightlight`, with its own connection to
//! `WAYLAND_DISPLAY`. It binds `zwlr_gamma_control_manager_v1` (version 1) and every `wl_output`, and it holds a gamma control for
//! each output while the night light is on: a control that the compositor takes from us (`failed`) is destroyed and asked again
//! at the next set. Its loop waits without a timeout, unless a glide has a step to make: then it sleeps until that step.
//!
//! The thread keeps the shown temperature and the glide; the loop keeps what is wanted. The thread reports the problem only when
//! it changes, as a `Report`. Destroying a gamma control gives the colours of the output back.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use calloop::channel::{self, Sender};
use calloop::EventLoop;
use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_output::{self, WlOutput},
    wl_registry::{self, WlRegistry},
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};

use super::ramp::{self, Step};
use super::service::{Kind, Problem};

/// The thread's name.
const THREAD_NAME: &str = "kachel-nightlight";

/// What the thread tells the loop: the problem as it is now (None when there is none), whenever it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Problem(Option<Problem>),
}

/// What the loop asks of the thread.
pub enum Command {
    /// Where the reports go from now on (a new run of the shell); the problem is told again at once.
    Target(Sender<Report>),
    /// Glides the colours to `kelvin` over `over_ms` (0 at once) and keeps the controls held.
    Set { kelvin: i64, over_ms: u64 },
    /// Gives the colours back: every control is destroyed, at once.
    Off,
    /// Ends the thread.
    Stop,
}

/// The real night light of a run: the thread, started at the first set and kept until the run ends.
#[derive(Default)]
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

impl Real {
    /// No thread yet.
    pub fn new() -> Real {
        Real { thread: None }
    }

    /// Glides to `kelvin`, starting the thread when it is not running. The reports go to `reports`. Returns false when the thread
    /// cannot start: the failure is then reported to `reports` at once.
    pub fn set(&mut self, reports: &Sender<Report>, kelvin: i64, over_ms: u64) -> bool {
        if self.thread.as_ref().is_some_and(|running| running.join.is_finished()) {
            self.stop();
        }
        if self.thread.is_none() {
            let (commands, received) = channel::channel::<Command>();
            let spawned = reports.clone();
            let failed = reports.clone();
            match std::thread::Builder::new().name(THREAD_NAME.to_string()).spawn(move || run(received, spawned)) {
                Ok(join) => self.thread = Some(Running { commands, join }),
                Err(error) => {
                    let text = format!("the thread cannot start: {error}");
                    let _ = failed.send(Report::Problem(Some(Problem { kind: Kind::Missing, text })));
                    return false;
                }
            }
        }
        self.send(Command::Target(reports.clone()));
        self.send(Command::Set { kelvin, over_ms });
        true
    }

    /// Gives the colours back. The thread goes on, so a set after it needs no new connection.
    pub fn off(&self) {
        self.send(Command::Off);
    }

    /// Tells the running thread where its reports go from now on (a reload keeps the thread, not the loop).
    pub fn retarget(&self, reports: &Sender<Report>) {
        self.send(Command::Target(reports.clone()));
    }

    /// Ends the thread. It is waited for at most a second: a thread that has not ended by then is left to end by itself (the
    /// closed channel ends it), so a stuck display never holds up the run.
    pub fn stop(&mut self) {
        if let Some(running) = self.thread.take() {
            let _ = running.commands.send(Command::Stop);
            let deadline = Instant::now() + Duration::from_secs(1);
            while !running.join.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if running.join.is_finished() {
                let _ = running.join.join();
            }
        }
    }

    /// Whether the thread runs. One that ended (no compositor) has ended by itself.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|running| !running.join.is_finished())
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

/// One output of the display: its identity (the name of its global), its gamma control while the night light is on, and the
/// ramp the control shows.
struct Output {
    id: u32,
    wl: WlOutput,
    name: String,
    control: Option<ZwlrGammaControlV1>,
    /// The entries per channel, from the compositor's `gamma_size`; 0 until it tells.
    size: u32,
    /// Whether the compositor refused the control: another program controls the colours of the output.
    taken: bool,
    /// The table last sent, so that a step that changes nothing sends nothing.
    last: Vec<u16>,
}

/// A glide in progress: its steps, counted from `start`, and the next one to make.
struct Glide {
    start: Instant,
    steps: Vec<Step>,
    next: usize,
}

/// The loop's state of the thread.
struct State {
    conn: Connection,
    reports: Sender<Report>,
    qh: QueueHandle<State>,
    manager: Option<ZwlrGammaControlManagerV1>,
    outputs: Vec<Output>,
    /// Whether the night light is on: controls are held.
    on: bool,
    /// The temperature that the ramps show now.
    shown: i64,
    glide: Option<Glide>,
    /// The problem as it was last reported.
    problem: Option<Problem>,
    /// The reason the thread cannot work (no manager): the thread ends with it.
    missing: Option<String>,
    stop: bool,
    /// The connection to the display failed (not a stop): the thread reports it as Missing before it ends.
    lost: bool,
}

impl State {
    /// The problem as it is now: missing, or the first output that another program controls.
    fn current_problem(&self) -> Option<Problem> {
        if let Some(text) = &self.missing {
            return Some(Problem { kind: Kind::Missing, text: text.clone() });
        }
        self.outputs.iter().find(|o| o.taken).map(|o| Problem {
            kind: Kind::Taken,
            text: format!(
                "the colours of {} are taken: another program holds them, or the output cannot be set",
                o.name
            ),
        })
    }

    fn report_problem(&mut self) {
        let now = self.current_problem();
        if now != self.problem {
            self.problem = now.clone();
            let _ = self.reports.send(Report::Problem(now));
        }
    }

    /// The connection failed: the loop ends, and the end is reported as a problem (see `run`).
    fn lost(&mut self) {
        self.lost = true;
        self.stop = true;
    }

    /// Asks the compositor for a control of the output `index`, when the night light is on and none is held.
    fn hold(&mut self, index: usize) {
        if !self.on || self.outputs[index].control.is_some() {
            return;
        }
        let Some(manager) = self.manager.clone() else { return };
        let output = &mut self.outputs[index];
        output.taken = false;
        let control = manager.get_gamma_control(&output.wl, &self.qh, output.id);
        output.control = Some(control);
    }

    /// Destroys the control of the output `index`: the compositor gives its colours back.
    fn release(&mut self, index: usize) {
        let output = &mut self.outputs[index];
        if let Some(control) = output.control.take() {
            control.destroy();
        }
        output.size = 0;
        output.last.clear();
    }

    /// Sends the ramp of the shown temperature to every held control whose ramp changed.
    fn apply(&mut self) {
        if !self.on {
            return;
        }
        let shown = self.shown;
        for output in &mut self.outputs {
            let Some(control) = &output.control else { continue };
            if output.size == 0 {
                continue;
            }
            let table = ramp::ramp(shown, output.size as usize);
            if table == output.last {
                continue;
            }
            match gamma_file(&table) {
                Ok(file) => {
                    control.set_gamma(file.as_fd());
                    output.last = table;
                }
                Err(_) => {
                    // The table cannot be written (no memory file): the colours stay as they are, and the next step tries again.
                }
            }
        }
        let _ = self.conn.flush();
    }

    /// Makes the steps of the glide that are due at `now`.
    fn tick(&mut self, now: Instant) {
        let Some(glide) = self.glide.as_mut() else { return };
        let mut shown = None;
        while glide.next < glide.steps.len()
            && now >= glide.start + Duration::from_millis(glide.steps[glide.next].after_ms)
        {
            shown = Some(glide.steps[glide.next].kelvin);
            glide.next += 1;
        }
        if glide.next >= glide.steps.len() {
            self.glide = None;
        }
        if let Some(kelvin) = shown {
            self.shown = kelvin;
            self.apply();
        }
    }

    /// The time until the next step of the glide is due, if there is one.
    fn due_in(&self, now: Instant) -> Option<Duration> {
        let glide = self.glide.as_ref()?;
        let step = glide.steps.get(glide.next)?;
        Some((glide.start + Duration::from_millis(step.after_ms)).saturating_duration_since(now))
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Target(reports) => {
                self.reports = reports;
                self.problem = None;
                self.report_problem();
            }
            Command::Set { kelvin, over_ms } => {
                let target = ramp::clamp(kelvin);
                if !self.on {
                    self.on = true;
                    self.shown = ramp::NEUTRAL;
                }
                for index in 0..self.outputs.len() {
                    // A control that another program took is asked again, once per set.
                    if self.outputs[index].taken {
                        self.release(index);
                    }
                    self.hold(index);
                }
                let steps = ramp::glide(self.shown, target, over_ms);
                self.glide = Some(Glide { start: Instant::now(), steps, next: 0 });
                self.tick(Instant::now());
                self.report_problem();
            }
            Command::Off => {
                for index in 0..self.outputs.len() {
                    self.release(index);
                }
                self.on = false;
                self.shown = ramp::NEUTRAL;
                self.glide = None;
                self.report_problem();
                let _ = self.conn.flush();
            }
            Command::Stop => self.stop = true,
        }
    }
}

/// A memory file with the table in the protocol's layout: the red, the green and the blue entries, native endian.
fn gamma_file(table: &[u16]) -> std::io::Result<OwnedFd> {
    // SAFETY: memfd_create takes a NUL-terminated name and flags; the returned descriptor is owned by us from here on.
    let fd = unsafe { libc::memfd_create(c"kachel-nightlight".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut file = File::from(owned);
    let bytes: Vec<u8> = table.iter().flat_map(|entry| entry.to_ne_bytes()).collect();
    file.write_all(&bytes)?;
    // The compositor reads the table from the position the descriptor has when it is received: niri reads from there, and
    // wlroots reads at 0. The table is at the start.
    file.seek(SeekFrom::Start(0))?;
    Ok(file.into())
}

/// Runs the thread: sets up the connection and the outputs, then waits for the commands, the compositor's events and the steps.
fn run(commands: channel::Channel<Command>, reports: Sender<Report>) {
    let mut event_loop: EventLoop<'static, State> = match EventLoop::try_new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            let _ = reports.send(Report::Problem(Some(Problem {
                kind: Kind::Missing,
                text: format!("the loop cannot start: {error}"),
            })));
            return;
        }
    };
    let handle = event_loop.handle();
    let (mut state, mut queue) = match setup(reports.clone()) {
        Ok(pair) => pair,
        Err(text) => {
            let _ = reports.send(Report::Problem(Some(Problem { kind: Kind::Missing, text })));
            return;
        }
    };
    let conn_fd = match state.conn.as_fd().try_clone_to_owned() {
        Ok(fd) => fd,
        Err(_) => {
            let _ = reports.send(Report::Problem(Some(Problem {
                kind: Kind::Missing,
                text: "the connection cannot be watched".to_string(),
            })));
            return;
        }
    };
    let watched = calloop::generic::Generic::new(conn_fd, calloop::Interest::READ, calloop::Mode::Level);
    let inserted = handle.insert_source(watched, move |_, _, state: &mut State| {
        if let Some(guard) = queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => state.lost(),
            }
        }
        if queue.dispatch_pending(state).is_err() {
            state.lost();
        }
        Ok(calloop::PostAction::Continue)
    });
    let commands_inserted = handle.insert_source(commands, |event, _, state: &mut State| match event {
        channel::Event::Msg(command) => state.command(command),
        channel::Event::Closed => state.stop = true,
    });
    if inserted.is_err() || commands_inserted.is_err() {
        let _ = reports.send(Report::Problem(Some(Problem {
            kind: Kind::Missing,
            text: "the commands cannot be watched".to_string(),
        })));
        return;
    }
    state.report_problem();
    let _ = state.conn.flush();
    while !state.stop {
        if state.missing.is_some() {
            break;
        }
        let timeout = state.due_in(Instant::now());
        if event_loop.dispatch(timeout, &mut state).is_err() {
            state.lost();
        }
        state.tick(Instant::now());
        let _ = state.conn.flush();
    }
    // The controls go with the thread: the colours are given back when it ends.
    for index in 0..state.outputs.len() {
        state.release(index);
    }
    let _ = state.conn.flush();
    // An end that is not a stop (nor a closed channel) is a problem: the next set starts the thread again.
    if state.lost {
        let text = "the connection to the display ended".to_string();
        let _ = state.reports.send(Report::Problem(Some(Problem { kind: Kind::Missing, text })));
    }
}

/// Connects to the display, reads the globals, and binds the manager and the outputs. A display without the manager is a missing
/// night light: the text says so.
fn setup(reports: Sender<Report>) -> Result<(State, EventQueue<State>), String> {
    let conn = Connection::connect_to_env().map_err(|error| format!("cannot connect to WAYLAND_DISPLAY: {error}"))?;
    let mut queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut state = State {
        conn,
        reports,
        qh,
        manager: None,
        outputs: Vec::new(),
        on: false,
        shown: ramp::NEUTRAL,
        glide: None,
        problem: None,
        missing: None,
        stop: false,
        lost: false,
    };
    queue.roundtrip(&mut state).map_err(|error| format!("the display failed: {error}"))?;
    if state.manager.is_none() {
        state.missing = Some("the compositor offers no zwlr_gamma_control_manager_v1".to_string());
    }
    Ok((state, queue))
}

impl State {
    fn add_output(&mut self, id: u32, wl: WlOutput) {
        if self.outputs.iter().any(|o| o.id == id) {
            return;
        }
        self.outputs.push(Output {
            id,
            wl,
            name: format!("output {id}"),
            control: None,
            size: 0,
            taken: false,
            last: Vec::new(),
        });
        let index = self.outputs.len() - 1;
        self.hold(index);
        self.report_problem();
    }

    fn remove_output(&mut self, id: u32) {
        if let Some(index) = self.outputs.iter().position(|o| o.id == id) {
            self.release(index);
            self.outputs.remove(index);
            self.report_problem();
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } => {
                if interface == ZwlrGammaControlManagerV1::interface().name {
                    if state.manager.is_none() {
                        state.manager = Some(registry.bind::<ZwlrGammaControlManagerV1, _, _>(name, 1, qh, ()));
                    }
                } else if interface == WlOutput::interface().name {
                    let wl = registry.bind::<WlOutput, _, _>(name, version.min(4), qh, name);
                    state.add_output(name, wl);
                }
            }
            wl_registry::Event::GlobalRemove { name } => state.remove_output(name),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrGammaControlManagerV1,
        _: <ZwlrGammaControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(state: &mut Self, _: &WlOutput, event: wl_output::Event, id: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = event {
            if let Some(output) = state.outputs.iter_mut().find(|o| o.id == *id) {
                output.name = name;
            }
            state.report_problem();
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(index) = state.outputs.iter().position(|o| o.id == *id) else { return };
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                state.outputs[index].size = size;
                state.apply();
            }
            zwlr_gamma_control_v1::Event::Failed => {
                // The compositor refused the control (another program holds it, or the output has no gamma): it is destroyed, and asked again at the next set.
                state.release(index);
                state.outputs[index].taken = true;
                state.report_problem();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Read;

    use super::gamma_file;

    /// The compositor reads the table from the position the descriptor has when it is received (niri: `read_exact`, wlroots:
    /// `pread` at 0). The file must therefore hold exactly the table, with the position at its start.
    #[test]
    fn the_table_is_read_from_the_start_of_the_file() {
        let table: Vec<u16> = (0..12).map(|n| n * 1000).collect();
        let fd = gamma_file(&table).expect("memfd");
        let mut file = File::from(fd);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).expect("read");
        let expected: Vec<u8> = table.iter().flat_map(|entry| entry.to_ne_bytes()).collect();
        assert_eq!(bytes, expected);
    }
}
