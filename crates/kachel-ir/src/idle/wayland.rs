//! The real idle state of `kachel/idle` (ADR 0118, #311): one thread, `kachel-idle`, with its own connection to `WAYLAND_DISPLAY`.
//! It binds `ext-idle-notifier-v1` (version 1) and the first `wl_seat`, and for each watch it asks for an idle notification
//! with `get_idle_notification`, which respects the inhibitors of programs that keep the session awake. `idled` is reported as
//! idle, `resumed` as active. Its loop is a calloop loop with no timeout: at rest nothing wakes it.
//!
//! The thread keeps no state of the shell: it reports each change of a watch, and the failure of its setup or of the
//! connection, to the loop as a `Report`.

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::thread::JoinHandle;

use calloop::channel::{self, Sender};
use calloop::EventLoop;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

/// The thread's name.
const THREAD_NAME: &str = "kachel-idle";

/// The reason of a connection that ends by itself.
const LOST: &str = "the connection to the compositor was lost";

/// What the thread tells the loop: whether the user is idle for the watch of `ms`, or the reason why nothing can be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Idle { ms: u64, idle: bool },
    Failed(String),
}

/// What the loop asks of the thread.
pub enum Command {
    /// Where the reports go from now on (a new run of the shell). The state of every watch is told again, as a report that was
    /// on its way to the run before is lost with it.
    Target(Sender<Report>),
    /// Starts the notification of the watch of `ms` (in ms).
    Watch(u64),
    /// Ends the notification of the watch of `ms`.
    Unwatch(u64),
    /// Ends the thread.
    Stop,
}

/// The real idle state of a run: the thread, started at the first watch and stopped when no watch is left.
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

    /// Starts the notification of the watch of `ms`, starting the thread if it is not running. The reports go to `reports`.
    /// Returns false when the thread cannot start: the failure is then reported to `reports` at once.
    pub fn watch(&mut self, reports: &Sender<Report>, ms: u64) -> bool {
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
                    let _ = failed.send(Report::Failed(format!("the thread cannot start: {error}")));
                    return false;
                }
            }
        }
        self.send(Command::Target(reports.clone()));
        self.send(Command::Watch(ms));
        true
    }

    /// Tells the running thread where its reports go from now on (a reload keeps the thread, not the loop).
    pub fn retarget(&self, reports: &Sender<Report>) {
        self.send(Command::Target(reports.clone()));
    }

    /// Ends the notification of the watch of `ms`.
    pub fn unwatch(&self, ms: u64) {
        self.send(Command::Unwatch(ms));
    }

    /// Ends the thread and waits for it.
    pub fn stop(&mut self) {
        if let Some(running) = self.thread.take() {
            let _ = running.commands.send(Command::Stop);
            let _ = running.join.join();
        }
    }

    /// Whether the thread runs. One that failed has ended by itself.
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

/// The loop's state of the thread.
struct State {
    conn: Connection,
    reports: Sender<Report>,
    qh: QueueHandle<State>,
    notifier: ExtIdleNotifierV1,
    seat: WlSeat,
    /// The notification of each watch, and whether the user is idle for it.
    notifications: HashMap<u64, (ExtIdleNotificationV1, bool)>,
    stop: bool,
    failed: Option<String>,
}

impl State {
    fn connection_fd(&self) -> std::io::Result<OwnedFd> {
        self.conn.as_fd().try_clone_to_owned()
    }

    fn conn_flush(&self) -> Result<(), WaylandError> {
        self.conn.flush()
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Target(reports) => {
                self.reports = reports;
                for (ms, (_, idle)) in &self.notifications {
                    let _ = self.reports.send(Report::Idle { ms: *ms, idle: *idle });
                }
            }
            Command::Watch(ms) => {
                let timeout = u32::try_from(ms).unwrap_or(u32::MAX);
                let notification = self.notifier.get_idle_notification(timeout, &self.seat, &self.qh, ms);
                if let Some((old, _)) = self.notifications.insert(ms, (notification, false)) {
                    old.destroy();
                }
            }
            Command::Unwatch(ms) => {
                if let Some((notification, _)) = self.notifications.remove(&ms) {
                    notification.destroy();
                }
            }
            Command::Stop => self.stop = true,
        }
    }

    fn fail(&mut self, reason: &str) {
        if self.failed.is_none() {
            self.failed = Some(reason.to_string());
        }
        self.stop = true;
    }
}

/// Runs the thread: sets up the connection, then waits for the commands and the compositor's events.
fn run(commands: channel::Channel<Command>, reports: Sender<Report>) {
    let mut event_loop: EventLoop<'static, State> = match EventLoop::try_new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            let _ = reports.send(Report::Failed(format!("the loop cannot start: {error}")));
            return;
        }
    };
    let handle = event_loop.handle();
    let (mut state, mut queue) = match setup(reports.clone()) {
        Ok(pair) => pair,
        Err(reason) => {
            let _ = reports.send(Report::Failed(reason));
            return;
        }
    };
    let Ok(conn_fd) = state.connection_fd() else {
        let _ = reports.send(Report::Failed("the connection cannot be watched".to_string()));
        return;
    };
    let watched = calloop::generic::Generic::new(conn_fd, calloop::Interest::READ, calloop::Mode::Level);
    let inserted = handle.insert_source(watched, move |_, _, state: &mut State| {
        if let Some(guard) = queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                // Nothing to read after all: the loop waits again.
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => state.fail(LOST),
            }
        }
        if queue.dispatch_pending(state).is_err() {
            state.fail(LOST);
        }
        Ok(calloop::PostAction::Continue)
    });
    let commands_inserted = handle.insert_source(commands, |event, _, state: &mut State| match event {
        channel::Event::Msg(command) => state.command(command),
        channel::Event::Closed => state.stop = true,
    });
    if inserted.is_err() || commands_inserted.is_err() {
        let _ = reports.send(Report::Failed("the commands cannot be watched".to_string()));
        return;
    }
    let _ = state.conn_flush();
    while !state.stop {
        // No timeout: at rest nothing wakes the thread but a command or the compositor.
        if event_loop.dispatch(None, &mut state).is_err() {
            state.fail(LOST);
        }
        let _ = state.conn_flush();
    }
    // Only a failure is reported: a stop that the loop asked for is the normal end.
    if let Some(reason) = state.failed.take() {
        let _ = state.reports.send(Report::Failed(reason));
    }
}

/// Connects to the display, binds the notifier and the first seat. `KACHEL_IDLE_PROTOCOL=none` turns the protocol off (tests
/// only), which gives the reason W0031.
fn setup(reports: Sender<Report>) -> Result<(State, wayland_client::EventQueue<State>), String> {
    if std::env::var("KACHEL_IDLE_PROTOCOL").is_ok_and(|forced| forced == "none") {
        return Err("KACHEL_IDLE_PROTOCOL=none turns the protocol off".to_string());
    }
    let conn = Connection::connect_to_env().map_err(|error| format!("cannot connect to WAYLAND_DISPLAY: {error}"))?;
    let (globals, queue) =
        registry_queue_init::<State>(&conn).map_err(|error| format!("the display failed: {error}"))?;
    let qh = queue.handle();
    let notifier: ExtIdleNotifierV1 =
        globals.bind(&qh, 1..=1, ()).map_err(|_| "the display offers no ext-idle-notify-v1".to_string())?;
    let seat: WlSeat = globals.bind(&qh, 1..=9, ()).map_err(|_| "the display has no wl_seat".to_string())?;
    let state = State { reports, qh, notifier, seat, notifications: HashMap::new(), stop: false, failed: None, conn };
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

impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtIdleNotifierV1,
        _: <ExtIdleNotifierV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ExtIdleNotificationV1, u64> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        ms: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let idle = match event {
            ext_idle_notification_v1::Event::Idled => true,
            ext_idle_notification_v1::Event::Resumed => false,
            _ => return,
        };
        if let Some((_, now)) = state.notifications.get_mut(ms) {
            *now = idle;
        }
        let _ = state.reports.send(Report::Idle { ms: *ms, idle });
    }
}
