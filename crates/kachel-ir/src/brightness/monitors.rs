//! External monitors over DDC/CI (ADR 0114, amended for M17, #350). `candidates` finds the connected connectors that are not
//! internal and their I2C buses (`buses_of`). `open_port` opens the devices `/dev/i2c-N`: a monitor that is connected and has no device is `NoBus`, one the device refuses is `NoAccess`.
//!
//! Each monitor has one link to its bus, and the same code joins its writes (ADR 0114 as amended, #350). A real bus has a
//! worker thread of its own (`Link::Thread`): a slow monitor blocks only that thread. A fake monitor has no thread and no wall
//! clock (`Link::Timed`): each job is done `delay_ms` later on the timers of the event loop, one job after the other. A job is
//! run by `run_job`, whichever link it takes. A write is joined to the latest value: the one in flight ends, then only the newest
//! value is sent, and every caller that waited for it is answered with that write's result.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::thread;

use kachel_diag::Span;
use kachel_rt::Owned;

use super::ddc::{self, Bus, Buses, Dev, Vcp, BRIGHTNESS};
use super::sysfs::{connector_of, Display};

/// What the program may do with the external monitors (`external()` in `kachel/brightness`). `Unknown` until the run has
/// looked at them (a headless run without `--real brightness` does not look).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum External {
    #[default]
    Unknown,
    Ready,
    NoBus,
    NoAccess,
}

impl External {
    /// The number of the state in the native listing: 0 Unknown, 1 Ready, 2 NoBus, 3 NoAccess.
    pub fn code(self) -> i64 {
        match self {
            External::Unknown => 0,
            External::Ready => 1,
            External::NoBus => 2,
            External::NoAccess => 3,
        }
    }

    /// The state of a number of `code`; any other number is Unknown.
    pub fn from_code(code: i64) -> External {
        match code {
            1 => External::Ready,
            2 => External::NoBus,
            3 => External::NoAccess,
            _ => External::Unknown,
        }
    }
}

/// The kind number of a monitor that does not answer (`Kind` `TimedOut` in the package), and its text.
pub const NO_ANSWER_CODE: i64 = 6;
pub const NO_ANSWER: &str = "the monitor does not answer";

/// Sends a reply of a real worker to the loop. The loop's channel is fed from the worker's thread.
pub type Notify = Arc<dyn Fn(Reply) + Send + Sync>;

/// The way replies reach the loop: a cloneable sink that the workers call (the loop's channel, or a test's list).
#[derive(Clone)]
pub struct Sink(pub Notify);

impl fmt::Debug for Sink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sink")
    }
}

/// A job of a monitor: read the level and the maximum, or write a level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Get,
    Set(u16),
}

/// What a job answers: for the monitor `id` a read (`Got`), or the end of a write (`Set`, the level written or the text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Got(Result<Vcp, String>),
    Set(Result<u16, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub id: u64,
    pub answer: Answer,
}

/// A connected connector that is not internal, and its I2C buses (`i2c-N`) in the order they are tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub connector: String,
    pub i2c: Vec<String>,
}

/// The connected external connectors of `drm`, sorted by name.
pub fn candidates(drm: &Path) -> Vec<Candidate> {
    let Ok(entries) = fs::read_dir(drm) else {
        return Vec::new();
    };
    let mut found: Vec<Candidate> = entries
        .flatten()
        .filter_map(|entry| {
            let connector = connector_of(entry.file_name().to_str()?)?;
            let internal = ["eDP-", "LVDS-", "DSI-"].iter().any(|prefix| connector.starts_with(prefix));
            let status = fs::read_to_string(entry.path().join("status")).ok()?;
            if internal || status.trim() != "connected" {
                return None;
            }
            let i2c = buses_of(&entry.path());
            Some(Candidate { connector, i2c })
        })
        .collect();
    found.sort_by(|a, b| a.connector.cmp(&b.connector));
    found
}

/// The I2C buses of a connector directory: the directories `i2c-N` below it, then the target of its `ddc` link (`.../i2c-N`).
/// A DisplayPort connector may have both. The directory is the bus over the AUX channel, which a DisplayPort monitor answers on;
/// the link is then the plain bus (amdgpu sets it so), which only an HDMI or DVI monitor on a passive adapter answers on.
fn buses_of(dir: &Path) -> Vec<String> {
    let is_bus = |name: &str| name.starts_with("i2c-");
    let mut buses: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_bus(name))
        .collect();
    buses.sort();
    let linked = fs::read_link(dir.join("ddc")).ok().and_then(|t| Some(t.file_name()?.to_str()?.to_string()));
    buses.extend(linked.filter(|name| is_bus(name) && !buses.contains(name)));
    buses
}

/// Opens the buses of a candidate: each `dev/i2c-N` that opens. When none does, a device that the kernel refuses is `NoAccess`,
/// and no bus or no device is `NoBus`.
pub fn open_port(dev: &Path, i2c: &[String]) -> Result<Buses<Dev>, External> {
    let mut opened = Vec::new();
    let mut why = External::NoBus;
    for name in i2c {
        match Dev::open(&dev.join(name)) {
            Ok(port) => opened.push(port),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => why = External::NoAccess,
            Err(_) => {}
        }
    }
    if opened.is_empty() {
        return Err(why);
    }
    Ok(Buses::new(opened))
}

/// One connected external connector as the scan found it: a real bus (a thread), a fake bus (timers, `delay_ms` per job),
/// or why it has none.
pub enum Found {
    Port { connector: String, bus: Box<dyn Bus + Send> },
    Timed { connector: String, bus: Box<dyn Bus + Send>, delay_ms: u64 },
    Missing { connector: String, why: External },
}

/// A caller of `set` that waits for the answer of a monitor: its callback, and the span of its call.
#[derive(Clone)]
pub struct Caller {
    pub callback: Owned,
    pub span: Span,
}

/// A caller answered with the kind number and the text (`0` and `""` when the write is done).
#[derive(Clone)]
pub struct Answered {
    pub caller: Caller,
    pub tag: i64,
    pub code: i64,
    pub text: String,
}

/// The timed link of a fake monitor: its bus, the time of each job, and the jobs that wait. `running` is true while a job
/// has its timer.
pub struct Timed {
    bus: Box<dyn Bus + Send>,
    delay_ms: u64,
    queue: VecDeque<Job>,
    running: bool,
}

/// The way a monitor's jobs reach its bus.
pub enum Link {
    Thread(mpsc::Sender<Job>),
    Timed(Timed),
}

/// The reads of a monitor that misses (no answer): it is read again this long after a miss, then after the next one, then
/// after the last one (2 s, 10 s and 60 s after the first miss). After that it is not read again until a new DRM event
/// (`sync`) brings it back.
const RETRY_DELAYS_MS: [i64; 3] = [2_000, 8_000, 50_000];

/// One monitor on the loop's side: its link, the value it shows, and the sets that wait for it.
pub struct Monitor {
    pub id: u64,
    pub connector: String,
    link: Link,
    shown: Option<Vcp>,
    asked: Option<u16>,
    waiting: Vec<Caller>,
    carried: Vec<Caller>,
    in_flight: bool,
    latest: Option<u16>,
    /// The time of the next timer of a timed link, when a job has just been queued and has none yet.
    start: Option<i64>,
    /// The delays of the reads that a miss still gets (see `RETRY_DELAYS_MS`).
    retries: VecDeque<i64>,
    /// A retry timer is out: its tick reads the monitor again.
    retry_pending: bool,
    /// The worker is gone (its thread could not start): the first read cannot be sent, so it is a miss.
    dead: bool,
}

impl fmt::Debug for Monitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Monitor").field("id", &self.id).field("connector", &self.connector).finish()
    }
}

/// The answer of a caller whose monitor did not answer.
fn no_answer(caller: Caller) -> Answered {
    Answered { caller, tag: 0, code: NO_ANSWER_CODE, text: NO_ANSWER.to_string() }
}

/// Runs one job on `bus`. A get is one answer. A set is its answer, and a failed write is followed by a read, which tells
/// whether the monitor is still there.
pub fn run_job(bus: &mut dyn Bus, job: Job) -> Vec<Answer> {
    match job {
        Job::Get => vec![Answer::Got(ddc::get(bus, BRIGHTNESS).map_err(|e| e.to_string()))],
        Job::Set(level) => match ddc::set(bus, BRIGHTNESS, level) {
            Ok(()) => vec![Answer::Set(Ok(level))],
            Err(error) => vec![
                Answer::Set(Err(error.to_string())),
                Answer::Got(ddc::get(bus, BRIGHTNESS).map_err(|e| e.to_string())),
            ],
        },
    }
}

impl Monitor {
    fn with_link(id: u64, connector: String, link: Link) -> Monitor {
        Monitor {
            id,
            connector,
            link,
            shown: None,
            asked: None,
            waiting: Vec::new(),
            carried: Vec::new(),
            in_flight: false,
            latest: None,
            start: None,
            retries: RETRY_DELAYS_MS.into_iter().collect(),
            retry_pending: false,
            dead: false,
        }
    }

    /// Starts the worker thread of a real monitor, and asks it for its level at once.
    pub fn spawn(id: u64, connector: String, bus: Box<dyn Bus + Send>, notify: Notify) -> Monitor {
        let (jobs, received) = mpsc::channel();
        let worker_name = format!("kachel-ddc-{connector}");
        // A worker that cannot start drops its receiver with the closure: the first read then fails to send.
        let _ = thread::Builder::new().name(worker_name).spawn(move || work(bus, id, received, notify));
        let mut monitor = Monitor::with_link(id, connector, Link::Thread(jobs));
        monitor.dead = !monitor.send(Job::Get);
        monitor
    }

    /// A fake monitor on the timers of the loop: each job takes `delay_ms`, and the first read is queued at once.
    pub fn spawn_timed(id: u64, connector: String, bus: Box<dyn Bus + Send>, delay_ms: u64) -> Monitor {
        let timed = Timed { bus, delay_ms, queue: VecDeque::new(), running: false };
        let mut monitor = Monitor::with_link(id, connector, Link::Timed(timed));
        monitor.send(Job::Get);
        monitor
    }

    /// Sends a job to the bus. On a timed link a job that nothing runs yet gets its timer (`start`).
    fn send(&mut self, job: Job) -> bool {
        match &mut self.link {
            Link::Thread(jobs) => jobs.send(job).is_ok(),
            Link::Timed(timed) => {
                timed.queue.push_back(job);
                if !timed.running {
                    timed.running = true;
                    self.start = Some(timed.delay_ms as i64);
                }
                true
            }
        }
    }

    /// The job of a timed link whose timer is due: it is run, and the answers come back. The next job gets its timer.
    fn run_timed(&mut self) -> Option<Vec<Answer>> {
        let Link::Timed(timed) = &mut self.link else {
            return None;
        };
        if !timed.running {
            return None;
        }
        let Some(job) = timed.queue.pop_front() else {
            timed.running = false;
            return None;
        };
        let answers = run_job(&mut *timed.bus, job);
        if timed.queue.is_empty() {
            timed.running = false;
        } else {
            self.start = Some(timed.delay_ms as i64);
        }
        Some(answers)
    }

    /// Asks the bus for a read now (a DRM event, or a retry). False when the worker is gone.
    fn read_now(&mut self) -> bool {
        self.retries = RETRY_DELAYS_MS.into_iter().collect();
        self.send(Job::Get)
    }

    /// The display of the monitor, once it has answered: its value is the level asked for while a set is open.
    pub fn display(&self) -> Option<Display> {
        let vcp = self.shown?;
        let level = self.asked.unwrap_or(vcp.current);
        Some(Display {
            name: format!("ddc:{}", self.connector),
            kind: "ddc".to_string(),
            brightness: i64::from(level),
            max: i64::from(vcp.max),
            output: Some(self.connector.clone()),
        })
    }

    /// A set of `level` with its caller: the caller waits for the write that carries this value or a newer one.
    pub fn ask(&mut self, level: u16, caller: Caller) -> Vec<Answered> {
        // The level stays within the monitor's range: 0 to its maximum.
        let level = self.shown.map_or(level, |vcp| level.min(vcp.max));
        self.asked = Some(level);
        self.latest = Some(level);
        self.waiting.push(caller);
        self.dispatch()
    }

    /// Sends the newest value when no write is in flight. The callers that waited are carried by that write.
    fn dispatch(&mut self) -> Vec<Answered> {
        if self.in_flight {
            return Vec::new();
        }
        let Some(level) = self.latest.take() else {
            return Vec::new();
        };
        self.carried = std::mem::take(&mut self.waiting);
        if !self.send(Job::Set(level)) {
            // The worker is gone: nothing will answer the write, so its callers are answered now.
            self.in_flight = false;
            return std::mem::take(&mut self.carried).into_iter().map(no_answer).collect();
        }
        self.in_flight = true;
        Vec::new()
    }

    /// The end of a write: its callers get its result, the value shown is the one written, and the newest waiting value is
    /// sent next.
    fn set_done(&mut self, result: Result<u16, String>) -> Vec<Answered> {
        self.in_flight = false;
        let carried = std::mem::take(&mut self.carried);
        let mut answered = Vec::new();
        match result {
            Ok(level) => {
                if let Some(vcp) = self.shown.as_mut() {
                    vcp.current = level;
                }
                answered.extend(carried.into_iter().map(|caller| Answered {
                    caller,
                    tag: 1,
                    code: 0,
                    text: String::new(),
                }));
            }
            Err(_) => answered.extend(carried.into_iter().map(no_answer)),
        }
        answered.extend(self.dispatch());
        if self.latest.is_none() && self.waiting.is_empty() && !self.in_flight {
            self.asked = None;
        }
        answered
    }

    /// Every caller still waiting, answered as a monitor that does not answer.
    fn give_up(&mut self) -> Vec<Answered> {
        let mut callers = std::mem::take(&mut self.carried);
        callers.append(&mut self.waiting);
        callers.into_iter().map(no_answer).collect()
    }
}

/// The body of a real worker: one job after the other until the monitor is dropped.
fn work(mut bus: Box<dyn Bus + Send>, id: u64, jobs: mpsc::Receiver<Job>, notify: Notify) {
    while let Ok(job) = jobs.recv() {
        for answer in run_job(&mut *bus, job) {
            notify(Reply { id, answer });
        }
    }
}

/// The monitors of a run, with what the program may do with them. Every method returns the callers that it answers; the
/// writes that were done are kept for the fake's log (`take_written`), and the timers that a fake monitor needs are kept for
/// the loop (`take_ticks`).
#[derive(Debug, Default)]
pub struct Monitors {
    map: BTreeMap<String, Monitor>,
    next: u64,
    pub external: External,
    ticks: Vec<(i64, u64)>,
    written: Vec<(String, u16)>,
}

impl Monitors {
    /// Brings the monitors to the connectors that were found: a new one starts its bus, one that is still there is read
    /// again, and one that is gone (or has no rights now) leaves the list and gives its callers no answer.
    pub fn sync(&mut self, found: Vec<Found>, notify: &Notify) -> Vec<Answered> {
        let mut external = External::Ready;
        let mut keep = Vec::new();
        let mut answered = Vec::new();
        for item in found {
            match item {
                Found::Port { connector, bus } => {
                    answered.extend(
                        self.admit(connector.clone(), |id| {
                            Monitor::spawn(id, connector.clone(), bus, Arc::clone(notify))
                        }),
                    );
                    keep.push(connector);
                }
                Found::Timed { connector, bus, delay_ms } => {
                    answered.extend(
                        self.admit(connector.clone(), |id| Monitor::spawn_timed(id, connector.clone(), bus, delay_ms)),
                    );
                    keep.push(connector);
                }
                Found::Missing { why, .. } => external = worse(external, why),
            }
        }
        self.external = external;
        let gone: Vec<String> = self.map.keys().filter(|c| !keep.contains(c)).cloned().collect();
        for connector in gone {
            if let Some(mut monitor) = self.map.remove(&connector) {
                answered.extend(monitor.give_up());
            }
        }
        answered.extend(self.settle());
        answered
    }

    /// A monitor that is there is read again (a new read starts its retries again); a new one is started with `start`. A
    /// read that cannot be sent is a miss.
    fn admit(&mut self, connector: String, start: impl FnOnce(u64) -> Monitor) -> Vec<Answered> {
        if let Some(monitor) = self.map.get_mut(&connector) {
            return if monitor.read_now() { Vec::new() } else { self.missed(&connector) };
        }
        self.next += 1;
        let monitor = start(self.next);
        let dead = monitor.dead;
        self.map.insert(connector.clone(), monitor);
        if dead {
            self.missed(&connector)
        } else {
            Vec::new()
        }
    }

    /// A read of the monitor `connector` got no answer: it is not shown, its callers get no answer, and it is read again after
    /// the next delay of its retries (see `RETRY_DELAYS_MS`). Without one left it waits for the next DRM event.
    fn missed(&mut self, connector: &str) -> Vec<Answered> {
        let Some(monitor) = self.map.get_mut(connector) else {
            return Vec::new();
        };
        monitor.shown = None;
        let answered = monitor.give_up();
        if let Some(delay) = monitor.retries.pop_front() {
            monitor.retry_pending = true;
            self.ticks.push((delay, monitor.id));
        }
        answered
    }

    /// The timer of a timed monitor is due: its job runs, and the answers are applied. A retry timer reads the monitor again.
    pub fn tick(&mut self, id: u64) -> Vec<Answered> {
        let retry = self.map.values_mut().find(|m| m.id == id).is_some_and(|m| std::mem::take(&mut m.retry_pending));
        if retry {
            let connector = self.map.values().find(|m| m.id == id).map(|m| m.connector.clone()).unwrap_or_default();
            let sent = self.map.get_mut(&connector).is_some_and(|m| m.send(Job::Get));
            let mut answered = if sent { Vec::new() } else { self.missed(&connector) };
            answered.extend(self.settle());
            return answered;
        }
        let mut answered = self.run_tick(id);
        answered.extend(self.settle());
        answered
    }

    /// The reply of a real worker: a read shows the monitor (a failed read removes it), a write ends its callers' sets.
    pub fn reply(&mut self, reply: Reply) -> Vec<Answered> {
        let Some(connector) = self.map.values().find(|m| m.id == reply.id).map(|m| m.connector.clone()) else {
            return Vec::new();
        };
        let mut answered = self.apply(&connector, reply.answer);
        answered.extend(self.settle());
        answered
    }

    /// Runs the job that is due for the monitor `id`, and applies its answers.
    fn run_tick(&mut self, id: u64) -> Vec<Answered> {
        let Some((connector, answers)) = self
            .map
            .values_mut()
            .find(|m| m.id == id)
            .and_then(|m| m.run_timed().map(|answers| (m.connector.clone(), answers)))
        else {
            return Vec::new();
        };
        let mut answered = Vec::new();
        for answer in answers {
            answered.extend(self.apply(&connector, answer));
        }
        answered
    }

    /// One answer of the monitor `connector`: a read shows it (a failed read removes it), a write is kept for the log and ends
    /// its callers' sets.
    fn apply(&mut self, connector: &str, answer: Answer) -> Vec<Answered> {
        match answer {
            Answer::Got(Ok(vcp)) => {
                if let Some(monitor) = self.map.get_mut(connector) {
                    monitor.shown = Some(vcp);
                    monitor.retries = RETRY_DELAYS_MS.into_iter().collect();
                }
                Vec::new()
            }
            Answer::Got(Err(_)) => self.missed(connector),
            Answer::Set(result) => {
                if let (Ok(level), true) = (&result, self.map.contains_key(connector)) {
                    self.written.push((format!("ddc:{connector}"), *level));
                }
                match self.map.get_mut(connector) {
                    Some(monitor) => monitor.set_done(result),
                    None => Vec::new(),
                }
            }
        }
    }

    /// Runs the timers that are due now (a job with no delay runs at once, so that the first read is there at the first
    /// reader), and starts the timers of the jobs that were queued. A timer with a delay stays for the loop.
    fn settle(&mut self) -> Vec<Answered> {
        let mut answered = Vec::new();
        loop {
            self.collect_starts();
            let Some(index) = self.ticks.iter().position(|(delay, _)| *delay <= 0) else {
                break;
            };
            let (_, id) = self.ticks.remove(index);
            answered.extend(self.run_tick(id));
        }
        answered
    }

    /// Moves the timers that monitors asked for into the list of the loop's timers.
    fn collect_starts(&mut self) {
        for monitor in self.map.values_mut() {
            if let Some(delay) = monitor.start.take() {
                self.ticks.push((delay, monitor.id));
            }
        }
    }

    /// The timers that the loop must schedule: the delay in milliseconds and the monitor's id. They are taken once.
    pub fn take_ticks(&mut self) -> Vec<(i64, u64)> {
        self.collect_starts();
        std::mem::take(&mut self.ticks)
    }

    /// The writes that were done since the last call: the monitor's name and the level written.
    pub fn take_written(&mut self) -> Vec<(String, u16)> {
        std::mem::take(&mut self.written)
    }

    /// The monitors that show a level, with the level they show (for a reload, which keeps the fake's levels).
    pub fn levels(&self) -> Vec<(String, u16)> {
        self.map.values().filter_map(|m| m.shown.map(|vcp| (m.connector.clone(), vcp.current))).collect()
    }

    /// A set of the monitor `name` (`ddc:CONNECTOR`) to `level`, with its caller. Err with the caller when no such monitor shows.
    pub fn ask(&mut self, name: &str, level: u16, caller: Caller) -> Result<Vec<Answered>, Caller> {
        let connector = name.strip_prefix("ddc:").unwrap_or("");
        let asked = match self.map.get_mut(connector) {
            Some(monitor) if monitor.shown.is_some() => Ok(monitor.ask(level, caller)),
            _ => Err(caller),
        };
        match asked {
            Ok(mut answered) => {
                answered.extend(self.settle());
                Ok(answered)
            }
            Err(caller) => Err(caller),
        }
    }

    /// The display of the monitor `name`, when it shows.
    pub fn find(&self, name: &str) -> Option<Display> {
        let connector = name.strip_prefix("ddc:")?;
        self.map.get(connector)?.display()
    }

    /// The displays of the monitors that answer, sorted by their connector.
    pub fn displays(&self) -> Vec<Display> {
        self.map.values().filter_map(Monitor::display).collect()
    }
}

/// The more serious of two states: NoAccess above NoBus, NoBus above Ready.
fn worse(a: External, b: External) -> External {
    let rank = |e: External| match e {
        External::NoAccess => 3,
        External::NoBus => 2,
        External::Ready | External::Unknown => 1,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-monitors-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    fn connector(drm: &Path, name: &str, status: &str) -> PathBuf {
        let dir = drm.join(name);
        fs::create_dir_all(&dir).expect("the connector");
        fs::write(dir.join("status"), format!("{status}\n")).expect("status");
        dir
    }

    #[test]
    fn a_connected_external_connector_with_a_link_names_its_bus() {
        let drm = temp("link");
        let dp = connector(&drm, "card1-DP-1", "connected");
        fs::create_dir_all(drm.join("i2c-7")).expect("an adapter");
        std::os::unix::fs::symlink("../../../i2c-7", dp.join("ddc")).expect("the link");
        connector(&drm, "card1-eDP-1", "connected");
        connector(&drm, "card1-HDMI-A-1", "disconnected");
        connector(&drm, "renderD128", "connected");
        let found = candidates(&drm);
        assert_eq!(found, vec![Candidate { connector: "DP-1".into(), i2c: vec!["i2c-7".into()] }]);
    }

    #[test]
    fn a_displayport_connector_with_an_i2c_directory_names_its_bus() {
        let drm = temp("dir");
        let dp = connector(&drm, "card0-DP-2", "connected");
        fs::create_dir_all(dp.join("i2c-9")).expect("the directory of the bus");
        assert_eq!(candidates(&drm), vec![Candidate { connector: "DP-2".into(), i2c: vec!["i2c-9".into()] }]);
    }

    #[test]
    fn a_displayport_connector_with_both_tries_the_directory_before_the_link() {
        let drm = temp("both");
        let dp = connector(&drm, "card0-DP-1", "connected");
        fs::create_dir_all(dp.join("i2c-9")).expect("the bus over the AUX channel");
        fs::create_dir_all(drm.join("i2c-4")).expect("the plain bus");
        std::os::unix::fs::symlink("../i2c-4", dp.join("ddc")).expect("the link");
        assert_eq!(candidates(&drm)[0].i2c, ["i2c-9", "i2c-4"]);
    }

    #[test]
    fn two_monitors_of_one_model_are_told_apart_by_connector() {
        let drm = temp("two");
        connector(&drm, "card0-DP-1", "connected");
        connector(&drm, "card0-DP-2", "connected");
        let names: Vec<String> = candidates(&drm).into_iter().map(|c| c.connector).collect();
        assert_eq!(names, vec!["DP-1", "DP-2"]);
    }

    #[test]
    fn a_monitor_without_a_device_is_no_bus_and_a_refused_one_is_no_access() {
        let dev = temp("dev");
        assert_eq!(open_port(&dev, &[]).err(), Some(External::NoBus), "no bus at all");
        assert_eq!(open_port(&dev, &["i2c-3".to_string()]).err(), Some(External::NoBus), "no device file");
        fs::write(dev.join("i2c-3"), "").expect("a plain file stands for the device");
        assert!(open_port(&dev, &["i2c-3".to_string()]).is_err(), "a plain file is not a bus");
    }

    #[test]
    fn the_rights_are_the_worst_of_the_monitors() {
        assert_eq!(worse(External::Ready, External::NoBus), External::NoBus);
        assert_eq!(worse(External::NoBus, External::NoAccess), External::NoAccess);
        assert_eq!(worse(External::NoAccess, External::Ready), External::NoAccess);
        assert_eq!(External::from_code(External::NoBus.code()), External::NoBus);
        assert_eq!(External::from_code(9), External::Unknown);
    }
}

#[cfg(test)]
mod join_tests {
    use super::*;
    use crate::brightness::fake::{FakeBus, FakeMonitor};

    /// A sink that is never read: the timed links do not send replies.
    fn quiet() -> Notify {
        Arc::new(|_reply: Reply| {})
    }

    fn caller() -> Caller {
        Caller {
            callback: crate::words::owned_unit(),
            span: Span { start: kachel_diag::Pos { line: 1, col: 1 }, end: kachel_diag::Pos { line: 1, col: 1 } },
        }
    }

    fn timed(connector: &str, level: u16, delay_ms: u64, silent: u32) -> Found {
        let bus = FakeBus::new(FakeMonitor { level, max: 100, silent });
        Found::Timed { connector: connector.to_string(), bus: Box::new(bus), delay_ms }
    }

    /// The id of the monitor of `connector`, for the timers of the test.
    fn id_of(monitors: &Monitors, connector: &str) -> u64 {
        monitors.map.get(connector).expect("the monitor").id
    }

    #[test]
    fn a_monitor_with_no_delay_shows_its_level_at_the_first_read() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-1", 30, 0, 0)], &quiet());
        let shown = monitors.find("ddc:DP-1").expect("listed at once");
        assert_eq!((shown.brightness, shown.max, shown.output.as_deref()), (30, 100, Some("DP-1")));
        assert!(monitors.take_ticks().is_empty(), "no timer is left for a monitor with no delay");
        assert_eq!(monitors.external, External::Ready);
    }

    #[test]
    fn a_slow_monitor_is_listed_when_its_first_read_is_due() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-2", 50, 200, 0)], &quiet());
        assert!(monitors.displays().is_empty(), "nothing is listed before the first read is due");
        let ticks = monitors.take_ticks();
        assert_eq!(ticks, vec![(200, id_of(&monitors, "DP-2"))]);
        monitors.tick(ticks[0].1);
        assert_eq!(monitors.find("ddc:DP-2").map(|d| d.brightness), Some(50));
    }

    /// A read that misses is tried again after 2 s; the answer of that read lists the monitor.
    #[test]
    fn a_missed_read_is_tried_again_and_a_later_answer_lists_the_monitor() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-5", 40, 0, 1)], &quiet());
        assert!(monitors.displays().is_empty(), "a miss is not listed");
        let id = id_of(&monitors, "DP-5");
        assert_eq!(monitors.take_ticks(), vec![(2_000, id)]);
        monitors.tick(id);
        assert_eq!(monitors.find("ddc:DP-5").map(|d| d.brightness), Some(40));
    }

    /// A monitor that never answers is read at 2 s, 10 s and 60 s after its miss, then not again until a new DRM event (`sync`).
    #[test]
    fn a_silent_monitor_is_read_three_more_times_and_then_waits_for_a_new_event() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-6", 10, 0, u32::MAX)], &quiet());
        let id = id_of(&monitors, "DP-6");
        let mut delays = Vec::new();
        for _ in 0..3 {
            let ticks = monitors.take_ticks();
            assert_eq!(ticks.len(), 1, "one timer per miss: {ticks:?}");
            delays.push(ticks[0].0);
            monitors.tick(id);
        }
        assert_eq!(delays, vec![2_000, 8_000, 50_000]);
        assert!(monitors.take_ticks().is_empty(), "no read is left after the three retries");
        assert!(monitors.displays().is_empty());
        monitors.sync(vec![timed("DP-6", 10, 0, u32::MAX)], &quiet());
        assert_eq!(monitors.take_ticks().len(), 1, "a new DRM event starts the reads again");
    }

    /// A level above the maximum of the monitor is set at the maximum.
    #[test]
    fn a_level_above_the_maximum_is_written_as_the_maximum() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-7", 10, 0, 0)], &quiet());
        assert!(monitors.ask("ddc:DP-7", 250, caller()).is_ok());
        assert_eq!(monitors.take_written(), vec![("ddc:DP-7".to_string(), 100)]);
    }

    #[test]
    fn a_silent_monitor_is_not_listed() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-3", 10, 0, u32::MAX)], &quiet());
        assert!(monitors.displays().is_empty(), "a monitor that does not answer is not in the list");
    }

    #[test]
    fn writes_are_joined_to_the_latest_value_and_each_caller_gets_the_answer_of_the_write_that_carries_it() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-2", 50, 150, 0)], &quiet());
        let id = id_of(&monitors, "DP-2");
        monitors.tick(id);
        monitors.take_ticks();
        // Three sets in a row: the first is sent at once, the two others wait for it.
        let first = monitors.ask("ddc:DP-2", 30, caller()).ok().expect("the monitor shows");
        assert!(first.is_empty(), "the first write is sent, its caller waits");
        assert_eq!(monitors.take_ticks(), vec![(150, id)], "one timer for the write of 30");
        assert!(monitors.ask("ddc:DP-2", 50, caller()).ok().expect("shows").is_empty());
        assert!(monitors.ask("ddc:DP-2", 70, caller()).ok().expect("shows").is_empty());
        assert!(monitors.take_ticks().is_empty(), "no timer while the write is in flight");
        assert_eq!(monitors.find("ddc:DP-2").map(|d| d.brightness), Some(70), "the listing shows the value asked for");
        // The write of 30 ends: its caller is answered, and only the newest value (70) is sent next.
        let answered = monitors.tick(id);
        assert_eq!(answered.len(), 1, "the first caller gets the answer of its own write");
        assert_eq!(answered[0].tag, 1);
        assert_eq!(monitors.take_ticks(), vec![(150, id)], "the write of 70 has its timer");
        // The write of 70 ends: the two callers that waited for it are answered with that result; 50 was never sent.
        let answered = monitors.tick(id);
        assert_eq!(answered.len(), 2, "the overtaken caller and the newest one get the answer of the write of 70");
        assert!(answered.iter().all(|a| a.tag == 1));
        assert_eq!(monitors.take_written(), vec![("ddc:DP-2".to_string(), 30), ("ddc:DP-2".to_string(), 70)]);
        assert!(monitors.take_ticks().is_empty(), "no write of 50 follows");
        assert_eq!(monitors.find("ddc:DP-2").map(|d| d.brightness), Some(70), "the value written is shown");
    }

    #[test]
    fn a_quick_monitor_is_set_while_a_slow_one_is_still_writing() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-1", 30, 0, 0), timed("DP-2", 50, 150, 0)], &quiet());
        let slow = id_of(&monitors, "DP-2");
        monitors.tick(slow);
        monitors.take_ticks();
        assert!(monitors.ask("ddc:DP-2", 60, caller()).ok().expect("shows").is_empty());
        assert_eq!(monitors.take_ticks(), vec![(150, slow)], "the slow monitor is busy");
        let answered = monitors.ask("ddc:DP-1", 40, caller()).ok().expect("shows");
        assert_eq!(answered.len(), 1, "the quick monitor is answered at once");
        assert_eq!(monitors.find("ddc:DP-1").map(|d| d.brightness), Some(40));
    }

    #[test]
    fn a_monitor_that_leaves_answers_its_callers_with_no_answer() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-1", 30, 100, 0)], &quiet());
        let id = id_of(&monitors, "DP-1");
        monitors.tick(id);
        monitors.take_ticks();
        assert!(monitors.ask("ddc:DP-1", 40, caller()).ok().expect("shows").is_empty());
        let answered = monitors.sync(vec![], &quiet());
        assert_eq!(answered.len(), 1, "the waiting caller is answered once");
        assert_eq!((answered[0].tag, answered[0].code), (0, NO_ANSWER_CODE));
        assert_eq!(answered[0].text, NO_ANSWER);
        assert!(monitors.find("ddc:DP-1").is_none());
        assert!(monitors.tick(id).is_empty(), "a timer of a monitor that left does nothing");
    }

    #[test]
    fn a_reply_of_a_real_worker_is_applied_to_its_monitor() {
        let mut monitors = Monitors::default();
        monitors.sync(vec![timed("DP-4", 20, 0, 0)], &quiet());
        let id = id_of(&monitors, "DP-4");
        let answered = monitors.reply(Reply { id, answer: Answer::Got(Ok(Vcp { current: 25, max: 100 })) });
        assert!(answered.is_empty());
        assert_eq!(monitors.find("ddc:DP-4").map(|d| d.brightness), Some(25));
    }
}
