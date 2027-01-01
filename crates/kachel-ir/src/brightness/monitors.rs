//! External monitors over DDC/CI (ADR 0114, amended for M17, #350). `candidates` finds the connected connectors that are not
//! internal and their I2C bus (from the link `ddc` of the connector, else an `i2c-N` directory below it). `open_port` opens
//! the device `/dev/i2c-N`: a monitor that is connected and has no device is `NoBus`, one the device refuses is `NotAllowed`.
//! Each monitor that opens has ONE worker thread (`work`), which runs its reads and writes one after the other; a slow
//! monitor blocks only its own worker. A write is joined to the latest value: the one in flight ends, then only the newest
//! value is sent, and every caller that waited for it is answered with that write's result.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::thread;

use kachel_diag::Span;
use kachel_rt::Owned;

use super::ddc::{self, Bus, Dev, Vcp, BRIGHTNESS};
use super::sysfs::{connector_of, Display};

/// What the program may do with the external monitors (`external()` in `kachel/brightness`). `Unknown` until the run has
/// looked at them (a headless run without `--real brightness` does not look).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum External {
    #[default]
    Unknown,
    Ready,
    NoBus,
    NotAllowed,
}

impl External {
    /// The number of the state in the native listing: 0 Unknown, 1 Ready, 2 NoBus, 3 NotAllowed.
    pub fn code(self) -> i64 {
        match self {
            External::Unknown => 0,
            External::Ready => 1,
            External::NoBus => 2,
            External::NotAllowed => 3,
        }
    }

    /// The state of a number of `code`; any other number is Unknown.
    pub fn from_code(code: i64) -> External {
        match code {
            1 => External::Ready,
            2 => External::NoBus,
            3 => External::NotAllowed,
            _ => External::Unknown,
        }
    }
}

/// The kind number of a monitor that does not answer (`Kind` `TimedOut` in the package), and its text.
pub const NO_ANSWER_CODE: i64 = 6;
pub const NO_ANSWER: &str = "the monitor does not answer";

/// Sends a reply of a worker to the loop. The loop's handler runs on its own thread, so this is a channel in the loop.
pub type Notify = Arc<dyn Fn(Reply) + Send + Sync>;

/// The way replies reach the loop: a cloneable sink that the workers call (the loop's channel, or a test's list).
#[derive(Clone)]
pub struct Sink(pub Notify);

impl fmt::Debug for Sink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sink")
    }
}

/// A job of a worker: read the level and the maximum, or write a level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Get,
    Set(u16),
}

/// What a worker answers: for the monitor `id` a read (`Got`), or the end of a write (`Set`, the level written or the text).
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

/// A connected connector that is not internal, and its I2C bus (`i2c-N`), when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub connector: String,
    pub i2c: Option<String>,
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
            let i2c = i2c_of(&entry.path());
            Some(Candidate { connector, i2c })
        })
        .collect();
    found.sort_by(|a, b| a.connector.cmp(&b.connector));
    found
}

/// The I2C bus of a connector directory: the target of its `ddc` link (`.../i2c-N`), else a directory `i2c-N` below it.
fn i2c_of(dir: &Path) -> Option<String> {
    if let Ok(target) = fs::read_link(dir.join("ddc")) {
        if let Some(name) = target.file_name().and_then(|n| n.to_str()) {
            if name.starts_with("i2c-") {
                return Some(name.to_string());
            }
        }
    }
    fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_str()?.to_string();
        (name.starts_with("i2c-") && entry.path().is_dir()).then_some(name)
    })
}

/// Opens the bus of a candidate: `dev/i2c-N`. No bus or no device is `NoBus`; a device that the kernel refuses is `NotAllowed`.
pub fn open_port(dev: &Path, i2c: Option<&str>) -> Result<Dev, External> {
    let Some(i2c) = i2c else {
        return Err(External::NoBus);
    };
    let path: PathBuf = dev.join(i2c);
    if !path.exists() {
        return Err(External::NoBus);
    }
    match Dev::open(&path) {
        Ok(port) => Ok(port),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Err(External::NotAllowed),
        Err(_) => Err(External::NoBus),
    }
}

/// One connected external connector as the scan found it: a bus that answers the program, or why it has none.
pub enum Found {
    Port { connector: String, bus: Box<dyn Bus + Send> },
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

/// One monitor on the loop's side: its worker, the value it shows, and the sets that wait for it.
pub struct Monitor {
    pub id: u64,
    pub connector: String,
    jobs: mpsc::Sender<Job>,
    shown: Option<Vcp>,
    asked: Option<u16>,
    waiting: Vec<Caller>,
    carried: Vec<Caller>,
    in_flight: bool,
    latest: Option<u16>,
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

impl Monitor {
    /// Starts the worker of a monitor and asks it for its level at once.
    pub fn spawn(id: u64, connector: String, bus: Box<dyn Bus + Send>, notify: Notify) -> Monitor {
        let (jobs, received) = mpsc::channel();
        let worker_name = format!("kachel-ddc-{connector}");
        let _ = jobs.send(Job::Get);
        let _ = thread::Builder::new().name(worker_name).spawn(move || work(bus, id, received, notify));
        Monitor {
            id,
            connector,
            jobs,
            shown: None,
            asked: None,
            waiting: Vec::new(),
            carried: Vec::new(),
            in_flight: false,
            latest: None,
        }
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
        if self.jobs.send(Job::Set(level)).is_err() {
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

    /// Asks the worker to read the monitor again (a change of the connectors, or the first reader).
    fn read_again(&self) {
        let _ = self.jobs.send(Job::Get);
    }

    /// Every caller still waiting, answered as a monitor that does not answer.
    fn give_up(&mut self) -> Vec<Answered> {
        let mut callers = std::mem::take(&mut self.carried);
        callers.append(&mut self.waiting);
        callers.into_iter().map(no_answer).collect()
    }
}

/// The body of a worker: one job after the other until the monitor is dropped. A failed write is followed by a read, which
/// tells whether the monitor is still there.
fn work(mut bus: Box<dyn Bus + Send>, id: u64, jobs: mpsc::Receiver<Job>, notify: Notify) {
    while let Ok(job) = jobs.recv() {
        match job {
            Job::Get => {
                notify(Reply { id, answer: Answer::Got(ddc::get(&mut *bus, BRIGHTNESS).map_err(|e| e.to_string())) })
            }
            Job::Set(level) => match ddc::set(&mut *bus, BRIGHTNESS, level) {
                Ok(()) => notify(Reply { id, answer: Answer::Set(Ok(level)) }),
                Err(error) => {
                    notify(Reply { id, answer: Answer::Set(Err(error.to_string())) });
                    notify(Reply {
                        id,
                        answer: Answer::Got(ddc::get(&mut *bus, BRIGHTNESS).map_err(|e| e.to_string())),
                    });
                }
            },
        }
    }
}

/// The monitors of a run, with what the program may do with them.
#[derive(Debug, Default)]
pub struct Monitors {
    map: BTreeMap<String, Monitor>,
    next: u64,
    pub external: External,
}

impl Monitors {
    /// Brings the monitors to the connectors that were found: a new one starts its worker, one that is still there is read
    /// again, and one that is gone (or has no rights now) leaves the list and gives its callers no answer.
    pub fn sync(&mut self, found: Vec<Found>, notify: &Notify) -> Vec<Answered> {
        let mut external = External::Ready;
        let mut keep = Vec::new();
        for item in found {
            match item {
                Found::Port { connector, bus } => {
                    if let Some(monitor) = self.map.get(&connector) {
                        monitor.read_again();
                    } else {
                        self.next += 1;
                        let monitor = Monitor::spawn(self.next, connector.clone(), bus, Arc::clone(notify));
                        self.map.insert(connector.clone(), monitor);
                    }
                    keep.push(connector);
                }
                Found::Missing { why, .. } => external = worse(external, why),
            }
        }
        self.external = external;
        let gone: Vec<String> = self.map.keys().filter(|c| !keep.contains(c)).cloned().collect();
        let mut answered = Vec::new();
        for connector in gone {
            if let Some(mut monitor) = self.map.remove(&connector) {
                answered.extend(monitor.give_up());
            }
        }
        answered
    }

    /// The reply of a worker: a read shows the monitor (a failed read removes it), a write ends its callers' sets. A write
    /// that was done is returned with its name and level (the fake logs it).
    pub fn reply(&mut self, reply: Reply) -> (Vec<Answered>, Option<(String, u16)>) {
        let Some(connector) = self.map.values().find(|m| m.id == reply.id).map(|m| m.connector.clone()) else {
            return (Vec::new(), None);
        };
        match reply.answer {
            Answer::Got(Ok(vcp)) => {
                if let Some(monitor) = self.map.get_mut(&connector) {
                    monitor.shown = Some(vcp);
                }
                (Vec::new(), None)
            }
            Answer::Got(Err(_)) => match self.map.remove(&connector) {
                Some(mut monitor) => (monitor.give_up(), None),
                None => (Vec::new(), None),
            },
            Answer::Set(result) => {
                let written = match &result {
                    Ok(level) => Some((format!("ddc:{connector}"), *level)),
                    Err(_) => None,
                };
                match self.map.get_mut(&connector) {
                    Some(monitor) => (monitor.set_done(result), written),
                    None => (Vec::new(), None),
                }
            }
        }
    }

    /// A set of the monitor `name` (`ddc:CONNECTOR`) to `level`, with its caller. None when no such monitor shows.
    pub fn ask(&mut self, name: &str, level: u16, caller: Caller) -> Result<Vec<Answered>, Caller> {
        let connector = name.strip_prefix("ddc:").unwrap_or("");
        match self.map.get_mut(connector) {
            Some(monitor) if monitor.shown.is_some() => Ok(monitor.ask(level, caller)),
            _ => Err(caller),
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

/// The more serious of two states: NotAllowed above NoBus, NoBus above Ready.
fn worse(a: External, b: External) -> External {
    let rank = |e: External| match e {
        External::NotAllowed => 3,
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
        assert_eq!(found, vec![Candidate { connector: "DP-1".into(), i2c: Some("i2c-7".into()) }]);
    }

    #[test]
    fn a_displayport_connector_with_an_i2c_directory_names_its_bus() {
        let drm = temp("dir");
        let dp = connector(&drm, "card0-DP-2", "connected");
        fs::create_dir_all(dp.join("i2c-9")).expect("the directory of the bus");
        assert_eq!(candidates(&drm), vec![Candidate { connector: "DP-2".into(), i2c: Some("i2c-9".into()) }]);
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
    fn a_monitor_without_a_device_is_no_bus_and_a_refused_one_is_not_allowed() {
        let dev = temp("dev");
        assert_eq!(open_port(&dev, None).err(), Some(External::NoBus), "no bus at all");
        assert_eq!(open_port(&dev, Some("i2c-3")).err(), Some(External::NoBus), "no device file");
        fs::write(dev.join("i2c-3"), "").expect("a plain file stands for the device");
        assert!(open_port(&dev, Some("i2c-3")).is_err(), "a plain file is not a bus");
    }

    #[test]
    fn the_rights_are_the_worst_of_the_monitors() {
        assert_eq!(worse(External::Ready, External::NoBus), External::NoBus);
        assert_eq!(worse(External::NoBus, External::NotAllowed), External::NotAllowed);
        assert_eq!(worse(External::NotAllowed, External::Ready), External::NotAllowed);
        assert_eq!(External::from_code(External::NoBus.code()), External::NoBus);
        assert_eq!(External::from_code(9), External::Unknown);
    }
}

#[cfg(test)]
mod join_tests {
    use super::*;
    use crate::brightness::fake::{FakeBus, FakeMonitor};
    use std::sync::mpsc::{self as std_mpsc, Receiver};
    use std::time::Duration;

    /// A sink of the workers into a channel of the test.
    fn sink() -> (Notify, Receiver<Reply>) {
        let (tx, rx) = std_mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        (
            Arc::new(move |reply| {
                if let Ok(tx) = tx.lock() {
                    let _ = tx.send(reply);
                }
            }),
            rx,
        )
    }

    fn caller() -> Caller {
        Caller {
            callback: crate::words::owned_unit(),
            span: Span { start: kachel_diag::Pos { line: 1, col: 1 }, end: kachel_diag::Pos { line: 1, col: 1 } },
        }
    }

    fn port(connector: &str, level: u16, delay_ms: u64, silent: bool) -> Found {
        let bus = FakeBus::new(FakeMonitor { level, max: 100, silent, delay_ms });
        Found::Port { connector: connector.to_string(), bus: Box::new(bus) }
    }

    /// The next reply of a worker, waited for at most two seconds.
    fn next(rx: &Receiver<Reply>) -> Reply {
        rx.recv_timeout(Duration::from_secs(2)).expect("a reply of the worker")
    }

    #[test]
    fn a_monitor_shows_its_level_once_it_answers() {
        let (notify, rx) = sink();
        let mut monitors = Monitors::default();
        monitors.sync(vec![port("DP-1", 30, 0, false)], &notify);
        assert!(monitors.displays().is_empty(), "nothing is listed before the first answer");
        let (answered, written) = monitors.reply(next(&rx));
        assert!(answered.is_empty() && written.is_none());
        let shown = monitors.find("ddc:DP-1").expect("listed");
        assert_eq!((shown.brightness, shown.max, shown.output.as_deref()), (30, 100, Some("DP-1")));
        assert_eq!(monitors.external, External::Ready);
    }

    #[test]
    fn a_silent_monitor_is_not_listed() {
        let (notify, rx) = sink();
        let mut monitors = Monitors::default();
        monitors.sync(vec![port("DP-3", 10, 0, true)], &notify);
        monitors.reply(next(&rx));
        assert!(monitors.displays().is_empty(), "a monitor that does not answer is not in the list");
    }

    #[test]
    fn writes_are_joined_to_the_latest_value_and_each_caller_gets_the_answer_of_the_write_that_carries_it() {
        // A slow monitor: every transaction takes 150 ms, so the sets pile up while the first write is in flight.
        let (notify, rx) = sink();
        let mut monitors = Monitors::default();
        monitors.sync(vec![port("DP-2", 50, 150, false)], &notify);
        monitors.reply(next(&rx));
        let first = monitors.ask("ddc:DP-2", 30, caller()).ok().expect("the monitor shows");
        assert!(first.is_empty(), "the first write is sent, its caller waits");
        assert!(monitors.ask("ddc:DP-2", 50, caller()).ok().expect("shows").is_empty());
        assert!(monitors.ask("ddc:DP-2", 70, caller()).ok().expect("shows").is_empty());
        assert_eq!(monitors.find("ddc:DP-2").map(|d| d.brightness), Some(70), "the listing shows the value asked for");
        // The write of 30 ends: its caller is answered, and only the newest value (70) is sent next.
        let (answered, written) = monitors.reply(next(&rx));
        assert_eq!(written, Some(("ddc:DP-2".to_string(), 30)));
        assert_eq!(answered.len(), 1, "the first caller gets the answer of its own write");
        assert_eq!(answered[0].tag, 1);
        // The write of 70 ends: the two callers that waited for it are answered with that result; 50 was never sent.
        let (answered, written) = monitors.reply(next(&rx));
        assert_eq!(written, Some(("ddc:DP-2".to_string(), 70)));
        assert_eq!(answered.len(), 2, "the overtaken caller and the newest one get the answer of the write of 70");
        assert!(answered.iter().all(|a| a.tag == 1));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "no write of 50 follows");
        assert_eq!(monitors.find("ddc:DP-2").map(|d| d.brightness), Some(70), "the value written is shown");
    }

    #[test]
    fn a_monitor_that_leaves_answers_its_callers_with_no_answer() {
        let (notify, rx) = sink();
        let mut monitors = Monitors::default();
        monitors.sync(vec![port("DP-1", 30, 100, false)], &notify);
        monitors.reply(next(&rx));
        assert!(monitors.ask("ddc:DP-1", 40, caller()).ok().expect("shows").is_empty());
        let answered = monitors.sync(vec![], &notify);
        assert_eq!(answered.len(), 1, "the waiting caller is answered once");
        assert_eq!((answered[0].tag, answered[0].code), (0, NO_ANSWER_CODE));
        assert_eq!(answered[0].text, NO_ANSWER);
        assert!(monitors.find("ddc:DP-1").is_none());
    }
}
