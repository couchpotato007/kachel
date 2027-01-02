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
        // A real LED is read only when a program follows it (`start_following`): a run without one reads nothing.
        self.value = match &backend {
            Backend::None | Backend::Real(_) => None,
            Backend::Fake(fake) => fake.caps_lock,
        };
        self.backend = backend;
    }

    /// Takes the backend for the next run (a hot reload); the thread is ended with this service.
    pub fn take_backend(&mut self) -> Backend {
        std::mem::take(&mut self.backend)
    }

    /// Whether the thread polls the LEDs now.
    pub fn polling(&self) -> bool {
        self.poller.is_some()
    }

    /// A new cell is about to follow the light: returns the light that the cell takes, and the first follower starts the
    /// polling of a real backend. The light is read once, here; the cell is then added with `follow`.
    pub fn start_following(&mut self) -> Option<bool> {
        if self.cells.is_empty() {
            if let Backend::Real(dir) = &self.backend {
                self.value = read_caps_lock(dir);
                if let Some(reports) = self.reports.clone() {
                    let stop = Arc::new(AtomicBool::new(false));
                    let flag = Arc::clone(&stop);
                    let dir = dir.clone();
                    let last = self.value;
                    let spawned = std::thread::Builder::new()
                        .name("kachel-keyboard".to_string())
                        .spawn(move || poll(&dir, last, |value| reports.send(value).is_ok(), &flag));
                    match spawned {
                        Ok(_) => self.poller = Some(stop),
                        Err(error) => {
                            crate::logged_eprintln!(
                                "warning[W0033]: kachel/keyboard cannot poll the Caps Lock light: {error}"
                            )
                        }
                    }
                }
            }
        }
        self.value
    }

    /// The cell follows the light from now on (see `start_following`).
    pub fn follow(&mut self, cell: NodeId) {
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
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

/// The thread of the polling: reads the lights every `POLL`, lists the keyboards again every `RELIST`, and hands a change of the
/// light from `last` on to `report`, which returns false when the loop is gone. It ends when the flag is set or `report` fails.
fn poll(dir: &std::path::Path, mut last: Report, mut report: impl FnMut(Report) -> bool, stop: &AtomicBool) {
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
            if !report(value) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;

    /// A LED directory for a test, removed when it is dropped.
    struct Dir(std::path::PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn led(dir: &std::path::Path, name: &str, brightness: &str) {
        let led = dir.join(name);
        std::fs::create_dir_all(&led).expect("a LED directory");
        std::fs::write(led.join("brightness"), brightness).expect("a brightness file");
    }

    #[test]
    fn the_thread_reports_a_change_and_a_keyboard_that_comes_later() {
        let dir = Dir(std::env::temp_dir().join(format!("kachel-keyboard-thread-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).expect("a test directory");
        led(&dir.0, "input3::capslock", "0");
        let (sender, reports) = std::sync::mpsc::channel::<Report>();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let path = dir.0.clone();
        let thread = std::thread::spawn(move || poll(&path, Some(false), |value| sender.send(value).is_ok(), &flag));

        // A light that goes on is reported once, after a poll.
        led(&dir.0, "input3::capslock", "1");
        assert_eq!(reports.recv_timeout(Duration::from_secs(2)), Ok(Some(true)));
        // A keyboard that is plugged in, with its light on, is listed again within `RELIST`: the light of the first one goes off
        // at once, and the new one turns it on again after the listing.
        led(&dir.0, "input7::capslock", "1");
        led(&dir.0, "input3::capslock", "0");
        assert_eq!(reports.recv_timeout(Duration::from_millis(500)), Ok(Some(false)));
        assert_eq!(reports.recv_timeout(Duration::from_secs(4)), Ok(Some(true)));
        // The flag ends the thread: nothing more is reported.
        stop.store(true, Ordering::Relaxed);
        thread.join().expect("the polling thread ends");
        assert!(reports.try_recv().is_err(), "nothing is reported after the end");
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
        assert_eq!(service.start_following(), Some(false));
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
        assert_eq!(service.value(), None, "nothing is read without a follower");
        service.release(&[]);
        assert!(!service.polling());
        assert_eq!(service.value(), None, "still nothing is read");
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
        assert_eq!(service.start_following(), Some(false), "the light is read once, for the cell");
        service.follow(cell(1));
        assert!(service.polling(), "a followed light is polled");
        assert_eq!(service.start_following(), Some(false));
        service.follow(cell(2));
        service.release(&[cell(1)]);
        assert!(service.polling(), "one cell is still there");
        service.release(&[cell(2)]);
        assert!(!service.polling(), "the last cell ends the polling");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
