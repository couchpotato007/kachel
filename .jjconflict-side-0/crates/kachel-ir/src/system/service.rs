//! The run's side of `kachel/system` (ADR 0121, #344): which backend answers, the measurements that readers have opened, and
//! the cells that show them. The real backend measures on a thread of its own: it sleeps on a condition variable until the
//! next sample is due, and it ends when no measurement is wanted, so a run that shows no value wakes up for nothing. The
//! fake backend has no thread: its samples are timers of the event loop (`Action::SystemTick`), so the fake clock decides.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::disks::{read_disks, read_mounts, statvfs, Busy, Stat};
use super::fake::{FakeEvent, FakeSystem};
use super::graphics::{pci_ids, read_graphics};
use super::processes::{self, Signalled};
use super::reading::{read_counters, read_memory};
use super::sensors::read_sensors;
use super::series::{Key, Kind, Sample, Series, Value};
use super::traffic::read_counters as read_traffic;
use crate::signal::NodeId;

/// The real backend: the directory of `stat`, `meminfo`, `net/dev` and `self/mountinfo` (`/proc`, or `KACHEL_PROC_DIR` in the
/// tests), and the directory of `class/drm` and `class/hwmon` (`/sys`, or `KACHEL_SYS_DIR` in the tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Real {
    proc: PathBuf,
    sys: PathBuf,
}

/// Which backend answers the package in a run.
#[derive(Debug, Default, Clone, PartialEq)]
pub enum Backend {
    #[default]
    None,
    Real(Real),
    /// Boxed: the fake state is large, and the other variants are small.
    Fake(Box<FakeSystem>),
}

/// What the threads share with the event loop: the keys that are wanted, whether each thread runs, and the number of reads.
/// The disks have a thread of their own: a `statvfs` that hangs must not hold up the other kinds.
#[derive(Debug, Default)]
struct Wanted {
    /// Each key with the number of its opening: a key that ended and came back is a new measurement for the thread too.
    keys: Vec<(Key, u64)>,
    openings: u64,
    running: bool,
    disks_running: bool,
}

#[derive(Debug, Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    wake: Condvar,
    reads: AtomicU64,
    /// The mount points whose `statvfs` still runs (see `disks`).
    busy: Busy,
}

/// One measurement of the event loop: the cells that show it, the value they show, and (fake only) its series.
#[derive(Debug)]
struct Group {
    cells: Vec<NodeId>,
    shown: Value,
    fake: Option<Series>,
}

/// The package's service of one run: its backend, the measurements, and the thread's channel and shared state.
pub struct Service {
    backend: Backend,
    groups: BTreeMap<Key, Group>,
    sender: Option<Sender<(Key, Value)>>,
    shared: Arc<Shared>,
}

/// What the event loop does after a fake tick: the cells that show the new value, and the delay of the next tick.
#[derive(Debug, PartialEq)]
pub struct FakeTick {
    pub changed: Option<(Vec<NodeId>, Value)>,
    pub delay: i64,
}

impl Real {
    /// The real backend of `/proc` and `/sys`, or of `KACHEL_PROC_DIR` and `KACHEL_SYS_DIR` when they are set.
    pub fn new() -> Real {
        let dir = |var: &str, default: &str| {
            std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(default))
        };
        Real::in_dirs(dir("KACHEL_PROC_DIR", "/proc"), dir("KACHEL_SYS_DIR", "/sys"))
    }

    /// The real backend that reads the `/proc` files of `dir` (and `/sys`).
    pub fn in_dir(dir: PathBuf) -> Real {
        Real::in_dirs(dir, PathBuf::from("/sys"))
    }

    /// The real backend that reads the `/proc` files of `proc` and the `/sys` files of `sys`.
    pub fn in_dirs(proc: PathBuf, sys: PathBuf) -> Real {
        Real { proc, sys }
    }
}

impl Default for Real {
    fn default() -> Real {
        Real::new()
    }
}

impl Service {
    /// A service with no backend; the thread's answers go to `sender`.
    pub fn new(sender: Sender<(Key, Value)>) -> Service {
        Service { backend: Backend::None, groups: BTreeMap::new(), sender: Some(sender), shared: Arc::default() }
    }

    /// Chooses the backend of the run.
    pub fn set_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    /// The backend, as the run before a hot reload had it: the fake keeps its values and the events that wait.
    pub fn carry(&self, waiting: Vec<FakeEvent>) -> Backend {
        match &self.backend {
            Backend::Fake(fake) => Backend::Fake(Box::new(FakeSystem { events: waiting, ..(**fake).clone() })),
            other => other.clone(),
        }
    }

    /// The lines of the fake's log (`fake.log service=system`), or None when no fake answers.
    pub fn fake_log(&self) -> Option<Vec<String>> {
        match &self.backend {
            Backend::Fake(fake) => Some(fake.log.clone()),
            _ => None,
        }
    }

    /// A signal to the process `pid` with the start `start` (ADR 0121, #346): SIGTERM, or SIGKILL when `force`. The own process
    /// and pid 1 are refused without a signal. A run without a backend (a headless run without a fake) refuses; a headless run
    /// never has the real backend, so it sends nothing.
    pub fn signal(&mut self, pid: i64, start: i64, force: bool) -> Signalled {
        if let Some(answer) = processes::guard(pid) {
            return answer;
        }
        match &mut self.backend {
            Backend::None => {
                Signalled::Refused("no process service answers in a headless run without a fake".to_string())
            }
            Backend::Fake(fake) => fake.signal(pid, start, force),
            Backend::Real(real) => processes::send(&real.proc, pid, start, force),
        }
    }

    /// The fake's state, for the fake clock of a reload (None for another backend).
    pub fn fake(&self) -> Option<&FakeSystem> {
        match &self.backend {
            Backend::Fake(fake) => Some(fake.as_ref()),
            _ => None,
        }
    }

    /// The number of reads that the thread made (a test counts them).
    pub fn reads(&self) -> u64 {
        self.shared.reads.load(Ordering::SeqCst)
    }

    /// The value that a cell of `key` shows when it is opened now: the last value of the measurement, or nothing yet.
    pub fn shown(&self, key: Key) -> Value {
        self.groups.get(&key).map_or_else(|| Value::none(key.kind), |g| g.shown.clone())
    }

    /// Adds a cell to the measurement `key`. Returns true when the measurement is new: the caller takes its first fake sample
    /// (see `fake_tick`); the thread is started here by itself.
    pub fn subscribe(&mut self, key: Key, cell: NodeId) -> bool {
        if let Some(group) = self.groups.get_mut(&key) {
            group.cells.push(cell);
            return false;
        }
        let fake = matches!(self.backend, Backend::Fake(_)).then(|| Series::for_fake(key));
        self.groups.insert(key, Group { cells: vec![cell], shown: Value::none(key.kind), fake });
        if let Backend::Real(real) = &self.backend {
            self.want(key, real.clone());
        }
        true
    }

    /// Removes the cells from their measurements. A measurement without cells ends: its thread key is dropped, and its fake tick
    /// must be cancelled, which is what the returned keys are for.
    pub fn release(&mut self, cells: &[NodeId]) -> Vec<Key> {
        let mut ended = Vec::new();
        for group in self.groups.values_mut() {
            group.cells.retain(|c| !cells.contains(c));
        }
        self.groups.retain(|key, group| {
            if group.cells.is_empty() {
                ended.push(*key);
                false
            } else {
                true
            }
        });
        if !ended.is_empty() && matches!(self.backend, Backend::Real(_)) {
            let mut wanted = self.shared.wanted.lock().expect("the system lock");
            wanted.keys.retain(|(k, _)| !ended.contains(k));
            self.shared.wake.notify_all();
        }
        ended
    }

    /// The cells of the measurement `key`, and the value it shows.
    pub fn cells(&self, key: Key) -> Vec<NodeId> {
        self.groups.get(&key).map_or_else(Vec::new, |g| g.cells.clone())
    }

    /// A value of the thread: the measurement shows it, and the cells get it when it is new (the thread gives only new
    /// values). Returns the cells to write.
    pub fn answer(&mut self, key: Key, value: Value) -> Vec<NodeId> {
        match self.groups.get_mut(&key) {
            Some(group) => {
                group.shown = value;
                group.cells.clone()
            }
            None => Vec::new(),
        }
    }

    /// A fake tick of `key`: the fake's value now, and the delay of the next tick. None when the measurement has ended.
    pub fn fake_tick(&mut self, key: Key) -> Option<FakeTick> {
        let Backend::Fake(fake) = &self.backend else {
            return None;
        };
        let group = self.groups.get_mut(&key)?;
        let series = group.fake.as_mut()?;
        let changed = series.take(fake.sample(key.kind)).map(|value| {
            group.shown = value.clone();
            (group.cells.clone(), value)
        });
        Some(FakeTick { changed, delay: series.delay() })
    }

    /// A scripted event of the fake: its state changes; the ticks see it at their own time.
    pub fn fake_event(&mut self, event: &FakeEvent) {
        if let Backend::Fake(fake) = &mut self.backend {
            fake.apply(event);
        }
    }

    /// Starts the thread of `key` (the disks have their own), or wakes it when it runs.
    fn want(&mut self, key: Key, real: Real) {
        let disks = key.kind == Kind::Disks;
        let mut wanted = self.shared.wanted.lock().expect("the system lock");
        wanted.openings += 1;
        let opening = wanted.openings;
        wanted.keys.push((key, opening));
        self.shared.wake.notify_all();
        let running = if disks { &mut wanted.disks_running } else { &mut wanted.running };
        if *running {
            return;
        }
        *running = true;
        drop(wanted);
        let Some(sender) = self.sender.clone() else {
            return;
        };
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || run(real, sender, shared, disks));
    }
}

impl Drop for Service {
    /// The run ends, or a hot reload replaces it: its thread ends too, whatever readers were still open.
    fn drop(&mut self) {
        if let Ok(mut wanted) = self.shared.wanted.lock() {
            wanted.keys.clear();
        }
        self.shared.wake.notify_all();
    }
}

/// Clears the running flag of a thread that panics, so that the next reader starts a thread again. A thread that ends normally
/// has cleared it itself, under the lock, and a new thread may already run: so nothing is done then.
struct Ending {
    shared: Arc<Shared>,
    disks: bool,
}

impl Drop for Ending {
    fn drop(&mut self) {
        if !thread::panicking() {
            return;
        }
        // A poisoned lock is taken anyway: the flag must go back whatever the panic did.
        let mut wanted = self.shared.wanted.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.disks {
            wanted.disks_running = false;
        } else {
            wanted.running = false;
        }
        drop(wanted);
        crate::logged_eprintln!("warning[W0034]: a system thread ended by a panic; the next reader starts it again");
    }
}

/// The thread of the real measurements: it takes the samples that are due, sends the values that changed, and sleeps until the
/// next one. It serves the disks (`disks`) or every other kind. It ends when no key of its kind is wanted.
fn run(real: Real, sender: Sender<(Key, Value)>, shared: Arc<Shared>, disks: bool) {
    let _ending = Ending { shared: Arc::clone(&shared), disks };
    let mut jobs: Vec<(u64, Series, Instant)> = Vec::new();
    // One buffer for the files of every sample of this thread (the process list reads many small files).
    let mut buf = Vec::new();
    loop {
        let mut wanted = shared.wanted.lock().expect("the system lock");
        jobs.retain(|(opening, ..)| wanted.keys.iter().any(|(_, o)| o == opening));
        for (key, opening) in &wanted.keys {
            if (key.kind == Kind::Disks) != disks || jobs.iter().any(|(o, ..)| o == opening) {
                continue;
            }
            jobs.push((*opening, Series::new(*key), Instant::now()));
        }
        if jobs.is_empty() {
            if disks {
                wanted.disks_running = false;
            } else {
                wanted.running = false;
            }
            return;
        }
        let now = Instant::now();
        let next = jobs.iter().map(|(.., due)| *due).min().expect("a job");
        if next > now {
            let _ = shared.wake.wait_timeout(wanted, next - now).expect("the system lock");
            continue;
        }
        drop(wanted);
        for (_, series, due) in jobs.iter_mut().filter(|(.., due)| *due <= now) {
            let sample = read(&real, series.key().kind, &shared.busy, &mut buf);
            shared.reads.fetch_add(1, Ordering::SeqCst);
            if let Some(value) = series.take(sample) {
                let _ = sender.send((series.key(), value));
            }
            *due = now + Duration::from_millis(series.delay().max(0) as u64);
        }
    }
}

/// The seconds since the first sample of the program: the clock of the traffic rates (monotonic, shared by the threads).
fn now_secs() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// One sample of the real files: None when the file is missing or broken (a list is then empty).
fn read(real: &Real, kind: Kind, busy: &Busy, buf: &mut Vec<u8>) -> Option<Sample> {
    match kind {
        Kind::Cpu => read_counters(&real.proc).map(Sample::Counters),
        Kind::Memory => read_memory(&real.proc).map(Sample::Memory),
        Kind::Processes => processes::read_snapshot(&real.proc, buf).map(Sample::Snapshot),
        Kind::Graphics => Some(Sample::Graphics(read_graphics(&real.sys, pci_ids()))),
        Kind::Temperatures => Some(Sample::Temperatures(read_sensors(&real.sys.join("class/hwmon")).0)),
        Kind::Fans => Some(Sample::Fans(read_sensors(&real.sys.join("class/hwmon")).1)),
        Kind::Traffic => read_traffic(&real.proc).map(|counters| Sample::Traffic { counters, at: now_secs() }),
        Kind::Disks => {
            let stat: Stat = Arc::new(statvfs);
            read_mounts(&real.proc).map(|mounts| Sample::Disks(read_disks(&mounts, busy, &stat)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration as StdDuration;

    /// A thread of the measurements that panics clears its running flag, so that the next reader starts a thread again; a
    /// thread that ends normally is not touched (its flag was cleared under the lock by itself).
    #[test]
    fn a_panicking_thread_clears_its_running_flag() {
        let shared = Arc::new(Shared {
            wanted: Mutex::new(Wanted { running: true, disks_running: true, ..Wanted::default() }),
            wake: Condvar::new(),
            reads: AtomicU64::new(0),
            busy: Busy::default(),
        });
        let inside = Arc::clone(&shared);
        let ended = std::thread::spawn(move || {
            let _ending = Ending { shared: inside, disks: false };
            panic!("a measurement fails");
        })
        .join();
        assert!(ended.is_err());
        let wanted = shared.wanted.lock().expect("the lock is not poisoned by the guard");
        assert!(!wanted.running, "the flag of the panicking thread is cleared");
        assert!(wanted.disks_running, "the flag of the other kind is kept");
    }

    const MEMINFO: &str = "MemTotal: 1000 kB\nMemAvailable: 400 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n";

    /// A stand-in directory with `stat` and `meminfo`, which the test changes.
    fn stand_in(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-system-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a stand-in directory");
        std::fs::write(dir.join("stat"), "cpu 1 0 1 8 0 0 0 0\n").expect("stat");
        std::fs::write(dir.join("meminfo"), MEMINFO).expect("meminfo");
        dir
    }

    fn service(dir: PathBuf) -> Service {
        let (sender, _receiver) = calloop::channel::channel::<(Key, Value)>();
        let mut service = Service::new(sender);
        service.set_backend(Backend::Real(Real::in_dir(dir)));
        service
    }

    /// Waits until the thread has read `n` times, or fails after five seconds.
    fn wait_for_reads(service: &Service, n: u64) {
        let until = Instant::now() + StdDuration::from_secs(5);
        while service.reads() < n {
            assert!(Instant::now() < until, "the thread read {} times, expected {n}", service.reads());
            thread::sleep(StdDuration::from_millis(10));
        }
    }

    #[test]
    fn without_a_reader_the_thread_never_reads() {
        let service = service(stand_in("no_reader"));
        thread::sleep(StdDuration::from_millis(300));
        assert_eq!(service.reads(), 0, "a run that shows no value measures nothing");
    }

    #[test]
    fn a_reader_starts_the_thread_and_ending_the_reader_ends_it() {
        let mut service = service(stand_in("reader"));
        let cell = NodeId::from_word(3);
        assert!(service.subscribe(Key::new(Kind::Memory, 100), cell), "a new measurement");
        wait_for_reads(&service, 2);
        let ended = service.release(&[cell]);
        assert_eq!(ended, vec![Key::new(Kind::Memory, 100)]);
        thread::sleep(StdDuration::from_millis(50));
        let after = service.reads();
        thread::sleep(StdDuration::from_millis(350));
        assert_eq!(service.reads(), after, "the thread ends with its last reader");
    }

    #[test]
    fn a_service_that_goes_ends_its_thread() {
        // A hot reload drops the service of the old run while its readers are still open.
        let mut service = service(stand_in("dropped"));
        service.subscribe(Key::new(Kind::Memory, 100), NodeId::from_word(3));
        wait_for_reads(&service, 1);
        let shared = Arc::clone(&service.shared);
        drop(service);
        let until = Instant::now() + StdDuration::from_secs(5);
        while shared.wanted.lock().expect("the system lock").running {
            assert!(Instant::now() < until, "the thread goes on without its service");
            thread::sleep(StdDuration::from_millis(10));
        }
    }

    #[test]
    fn a_reader_that_comes_back_at_once_gets_a_value_again() {
        // The thread sleeps through the end and the new start; the memory has not changed, and the new reader has no value yet.
        let (sender, receiver) = calloop::channel::channel::<(Key, Value)>();
        let mut service = Service::new(sender);
        service.set_backend(Backend::Real(Real::in_dir(stand_in("again"))));
        let key = Key::new(Kind::Memory, 100);
        service.subscribe(key, NodeId::from_word(3));
        wait_for_reads(&service, 2);
        service.release(&[NodeId::from_word(3)]);
        service.subscribe(key, NodeId::from_word(7));
        let reads = service.reads();
        wait_for_reads(&service, reads + 3);
        let answers = std::iter::from_fn(|| receiver.try_recv().ok()).count();
        assert_eq!(answers, 2, "one value for each of the two readers");
    }

    #[test]
    fn readers_with_one_key_share_a_measurement_and_another_interval_has_its_own() {
        let mut service = service(stand_in("keys"));
        assert!(service.subscribe(Key::new(Kind::Cpu, 1000), NodeId::from_word(3)), "a new measurement");
        assert!(
            service.subscribe(Key::new(Kind::Cpu, 5), NodeId::from_word(7)),
            "5 ms is 100 ms: a measurement of its own"
        );
        assert!(!service.subscribe(Key::new(Kind::Cpu, 100), NodeId::from_word(8)), "100 ms is the same key");
        assert!(!service.subscribe(Key::new(Kind::Cpu, 1000), NodeId::from_word(9)), "the same key is shared");
        assert!(
            service.subscribe(Key::new(Kind::Cpu, 2000), NodeId::from_word(9)),
            "another interval is another measurement"
        );
        assert!(
            service.subscribe(Key::new(Kind::Memory, 1000), NodeId::from_word(9)),
            "another kind is another measurement"
        );
    }

    #[test]
    fn a_stand_in_directory_is_read_and_its_changes_are_seen() {
        let dir = stand_in("changes");
        let before = read_counters(&dir).expect("counters");
        std::fs::write(dir.join("stat"), "cpu 5 0 5 20 0 0 0 0\n").expect("stat changed");
        let now = read_counters(&dir).expect("counters");
        let cpu = super::super::reading::load_between(&before, &now).expect("a load");
        assert!((cpu.load - 0.4).abs() < 1e-12, "busy 8 of the 20 ticks that passed");
        std::fs::remove_file(dir.join("meminfo")).expect("the file goes");
        assert_eq!(read_memory(&dir), None, "a missing file is None");
    }

    #[test]
    fn a_fake_tick_of_a_measurement_without_a_fake_is_none() {
        let mut service = service(stand_in("fake_none"));
        assert_eq!(service.fake_tick(Key::new(Kind::Cpu, 100)), None);
    }

    #[test]
    fn a_disks_reader_gets_the_mounts_of_the_stand_in_table() {
        // The mount table of the stand-in names `/`, which `statvfs` can answer for in any run.
        let proc = stand_in("disks");
        fs::create_dir_all(proc.join("self")).expect("a self directory");
        fs::write(proc.join("self/mountinfo"), "22 1 259:2 / / rw - ext4 /dev/sda1 rw\n").expect("mountinfo");
        let (sender, receiver) = calloop::channel::channel::<(Key, Value)>();
        let mut service = Service::new(sender);
        service.set_backend(Backend::Real(Real::in_dirs(proc.clone(), proc.clone())));
        service.subscribe(Key::new(Kind::Disks, 1000), NodeId::from_word(3));
        let until = Instant::now() + StdDuration::from_secs(5);
        loop {
            if let Ok((_, Value::Disks(disks))) = receiver.try_recv() {
                if !disks.is_empty() {
                    assert_eq!(
                        (disks[0].path.as_str(), disks[0].device.as_str(), disks[0].kind.as_str()),
                        ("/", "/dev/sda1", "ext4")
                    );
                    assert!(disks[0].total > 0);
                    break;
                }
            }
            assert!(Instant::now() < until, "the disks are not answered in five seconds");
            thread::sleep(StdDuration::from_millis(10));
        }
        service.release(&[NodeId::from_word(3)]);
        let _ = fs::remove_dir_all(&proc);
    }
}
