//! The run's side of `kachel/keyboard` (ADR 0121, #354): which backend answers (the LEDs of the kernel, the fake of
//! `--fake keyboard=FILE`, or none), the light as it was last read, and the cells that show it. The light is polled only while a
//! cell follows it: the first cell starts a thread that reads the LEDs every 150 ms and lists them again every 2 s, and the last
//! cell stops it. The thread reports a change of the light to the loop, which writes the cells; nothing is polled without a follower.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::fake::FakeKeyboard;
use super::sysfs::{caps_lock_leds, read_caps_lock, read_light};
use crate::signal::NodeId;

/// How often the thread reads the lights.
pub const POLL: Duration = Duration::from_millis(150);
/// How often the thread lists the keyboards again, for one that is plugged in or out.
pub const RELIST: Duration = Duration::from_secs(2);

/// What the thread reports: the light of the keyboards now (None when none reports one).
pub type Report = Option<bool>;

/// Which backend answers the package in a run. Without one every source is None, and nothing is read.
#[derive(Debug, Default)]
pub enum Backend {
    #[default]
    None,
    /// `--fake keyboard=FILE`: the light, and its scripted changes (which the loop schedules).
    Fake(FakeKeyboard),
    /// The LEDs of the kernel in this directory (`kachel/keyboard` on a real run).
    Real(PathBuf),
}

/// The service of one run: its backend, the light as it was last read, the cells that show it, and the thread that polls it.
#[derive(Default)]
pub struct Service {
    backend: Backend,
    value: Option<bool>,
    cells: Vec<NodeId>,
    /// Where the thread reports to (the loop of this run). None in a test.
    reports: Option<Sender<Report>>,
    /// The thread of the polling, while a cell follows the light. Its flag is set when it must end.
    poller: Option<Arc<AtomicBool>>,
}

impl Service {
    /// A service without reports: a run without the loop, or a test.
    pub fn new() -> Service {
        Service::default()
    }

    /// A service whose thread reports to `reports`.
    pub fn with_reports(reports: Sender<Report>) -> Service {
        Service { reports: Some(reports), backend: Backend::None, value: None, cells: Vec::new(), poller: None }
    }

    /// Chooses the backend of the run. A fake's light is its first value.
    pub fn set_backend(&mut self, backend: Backend) {
        self.value = match &backend {
            Backend::None => None,
            Backend::Fake(fake) => fake.caps_lock,
            Backend::Real(dir) => read_caps_lock(dir),
        };
        self.backend = backend;
    }

    /// Takes the backend for the next run (a hot reload); the thread is ended with this service.
    pub fn take_backend(&mut self) -> Backend {
        std::mem::take(&mut self.backend)
    }

    /// The light now, read from the backend when a real one is set. A source that is opened takes this value first.
    pub fn current(&self) -> Option<bool> {
        match &self.backend {
            Backend::Real(dir) => read_caps_lock(dir),
            _ => self.value,
        }
    }

    /// Whether the thread polls the LEDs now.
    pub fn polling(&self) -> bool {
        self.poller.is_some()
    }

    /// A cell follows the light. The first one starts the polling of a real backend; the light is read at once.
    pub fn open(&mut self, cell: NodeId) {
        let first = self.cells.is_empty();
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
        }
        if !first {
            return;
        }
        if let Backend::Real(dir) = &self.backend {
            self.value = read_caps_lock(dir);
            let Some(reports) = self.reports.clone() else {
                return;
            };
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let dir = dir.clone();
            let last = self.value;
            let spawned = std::thread::Builder::new()
                .name("kachel-keyboard".to_string())
                .spawn(move || poll(&dir, last, &reports, &flag));
            match spawned {
                Ok(_) => self.poller = Some(stop),
                Err(error) => crate::logged_eprintln!("warning[W0032]: kachel/keyboard cannot poll the LEDs: {error}"),
            }
        }
    }

    /// The cells are released: the thread ends when no cell is left.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.cells.retain(|cell| !cells.contains(cell));
        if self.cells.is_empty() {
            if let Some(stop) = self.poller.take() {
                stop.store(true, Ordering::Relaxed);
            }
        }
    }

    /// A new light, from the thread or the fake's script: the cells to write are returned when it changed, else none.
    pub fn report(&mut self, value: Report) -> Vec<NodeId> {
        if value == self.value {
            return Vec::new();
        }
        self.value = value;
        self.cells.clone()
    }

    /// The light as it was last read, for the cells (the value the source shows).
    pub fn value(&self) -> Option<bool> {
        self.value
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(stop) = self.poller.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// The thread of the polling: reads the lights every `POLL`, lists the keyboards again every `RELIST`, and reports a change of the
/// light from `last` on. It ends when the flag is set or the loop is gone.
fn poll(dir: &std::path::Path, mut last: Report, reports: &Sender<Report>, stop: &AtomicBool) {
    let mut leds = caps_lock_leds(dir);
    let mut listed = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(POLL);
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if listed.elapsed() >= RELIST {
            leds = caps_lock_leds(dir);
            listed = Instant::now();
        }
        let value = super::sysfs::combine(leds.iter().map(|led| read_light(led)));
        if value != last {
            last = value;
            if reports.send(value).is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyboard::fake::FakeKeyboard;
    use crate::signal::NodeId;

    fn cell(n: u64) -> NodeId {
        NodeId::from_word(n)
    }

    #[test]
    fn a_fake_has_its_light_from_the_start_and_reports_only_changes() {
        let mut service = Service::new();
        service.set_backend(Backend::Fake(FakeKeyboard { caps_lock: Some(false), events: Vec::new() }));
        assert_eq!(service.current(), Some(false));
        assert!(service.report(Some(false)).is_empty(), "the same light changes nothing");
        assert!(service.report(Some(true)).is_empty(), "no cell follows it yet");
        assert_eq!(service.value(), Some(true));
    }

    #[test]
    fn without_a_follower_nothing_is_polled() {
        let dir = std::env::temp_dir().join(format!("kachel-keyboard-idle-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("input3::capslock")).expect("a LED");
        std::fs::write(dir.join("input3::capslock/brightness"), "1").expect("a brightness");
        let (sender, _channel) = calloop::channel::channel::<Report>();
        let mut service = Service::with_reports(sender);
        service.set_backend(Backend::Real(dir.clone()));
        assert!(!service.polling(), "no cell, no thread");
        assert_eq!(service.current(), Some(true), "the light is read when it is asked for");
        assert!(!service.polling());
        service.release(&[]);
        assert!(!service.polling());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_cell_starts_the_polling_and_the_last_one_ends_it() {
        let dir = std::env::temp_dir().join(format!("kachel-keyboard-follow-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("input3::capslock")).expect("a LED");
        std::fs::write(dir.join("input3::capslock/brightness"), "0").expect("a brightness");
        let (sender, _channel) = calloop::channel::channel::<Report>();
        let mut service = Service::with_reports(sender);
        service.set_backend(Backend::Real(dir.clone()));
        service.open(cell(1));
        assert!(service.polling(), "a followed light is polled");
        service.open(cell(2));
        service.release(&[cell(1)]);
        assert!(service.polling(), "one cell is still there");
        service.release(&[cell(2)]);
        assert!(!service.polling(), "the last cell ends the polling");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
