//! The run's side of `kachel/brightness` (ADR 0114): which backend answers (the displays of the kernel, the fake of
//! `--fake brightness=FILE`, or none), the open sets, and the cells that show the listing. The real backend reads the
//! displays at the first use of the package and again on a backlight event of the kernel (a netlink socket that the event
//! loop watches) and when the last set of a display is answered. There is no polling. A display with open sets shows the
//! last value asked for, and the events do not overwrite it.

use std::collections::BTreeMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;

use super::fake::{FakeBrightness, FakeEvent};
use super::sysfs::{backlight_dir, drm_dir, level_of, read_displays, Display};
use super::uevent;
use crate::signal::NodeId;

/// Why a set is refused without a call to logind: no display has the name, the value is not a number, or the fake refuses
/// as logind does. Its `code` is the number of the kind in `kachel/brightness` (`Kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Logind,
    NoDisplay,
    NotANumber,
}

impl Refusal {
    /// The number of the kind: 3 `Refused`, 4 `NoDisplay`, 5 `Invalid`.
    pub fn code(self) -> i64 {
        match self {
            Refusal::Logind => 3,
            Refusal::NoDisplay => 4,
            Refusal::NotANumber => 5,
        }
    }
}

/// The answer of `begin`: the refusal with its text, the level that logind is asked for, or done already (the fake).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begin {
    Refused(Refusal, String),
    Ask(i64),
    Done,
}

/// The open sets of one display: how many sets wait for logind, and the level that the last one asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Open {
    count: u32,
    asked: i64,
}

/// The real backend: the directory of the displays, the directory of the connectors, the listing as it was last read, the
/// open sets, and the netlink socket of the kernel's events (none until it opens, or when it cannot).
#[derive(Debug)]
pub struct Real {
    dir: PathBuf,
    drm: PathBuf,
    listed: Vec<Display>,
    open: BTreeMap<String, Open>,
    socket: Option<Arc<OwnedFd>>,
    /// Whether the socket's senders are checked to be the kernel (`nl_pid` 0). A test's socket pair has no such sender.
    from_kernel: bool,
}

/// Which backend answers the package in a run.
#[derive(Debug, Default)]
pub enum Backend {
    #[default]
    None,
    Real(Real),
    Fake(FakeBrightness),
}

/// The package's service of one run: its backend, the listing that the cells show, and the cells.
#[derive(Debug, Default)]
pub struct Service {
    backend: Backend,
    shown: Vec<Display>,
    cells: Vec<NodeId>,
    listening: bool,
}

impl Real {
    /// The real backend of the kernel's displays, with the directories of `KACHEL_BACKLIGHT_DIR` or `/sys/class/backlight` and
    /// of `KACHEL_DRM_DIR` or `/sys/class/drm`.
    pub fn new() -> Real {
        Real::in_dirs(backlight_dir(), drm_dir())
    }

    /// The real backend of the displays in `dir` and the connectors in `drm`, with no socket yet.
    pub fn in_dirs(dir: PathBuf, drm: PathBuf) -> Real {
        Real { dir, drm, listed: Vec::new(), open: BTreeMap::new(), socket: None, from_kernel: true }
    }

    /// The real backend that reads `socket` for the kernel's events, whose senders are not checked (tests only).
    #[cfg(test)]
    pub fn with_socket(dir: PathBuf, drm: PathBuf, socket: OwnedFd) -> Real {
        Real { socket: Some(Arc::new(socket)), from_kernel: false, ..Real::in_dirs(dir, drm) }
    }
}

impl Service {
    /// A service with no backend.
    pub fn new() -> Service {
        Service::default()
    }

    /// Chooses the backend of the run.
    pub fn set_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    /// Reads the displays once, at the first use of the package. A real backend opens the kernel's socket; the event loop
    /// watches the descriptor it returns. A socket that cannot open gives W0027 once, and the values are then read only
    /// after each set.
    pub fn ensure_started(&mut self) -> Option<Arc<OwnedFd>> {
        if self.listening {
            return None;
        }
        self.listening = true;
        let opened = match &mut self.backend {
            Backend::None => None,
            Backend::Fake(_) => None,
            Backend::Real(real) => {
                real.listed = read_displays(&real.dir, &real.drm);
                if real.socket.is_some() {
                    None
                } else {
                    match uevent::open_netlink() {
                        Ok(fd) => {
                            real.socket = Some(Arc::new(fd));
                            real.socket.clone()
                        }
                        Err(error) => {
                            crate::logged_eprintln!(
                                "warning[W0027]: kachel/brightness cannot follow the backlight: {error}"
                            );
                            None
                        }
                    }
                }
            }
        };
        self.shown = self.listing();
        opened
    }

    /// The listing as it is now: empty for no backend, the fake's displays, or the displays read, with the open sets.
    pub fn listing(&self) -> Vec<Display> {
        match &self.backend {
            Backend::None => Vec::new(),
            Backend::Fake(fake) => fake.listing(),
            Backend::Real(real) => real
                .listed
                .iter()
                .map(|display| match real.open.get(&display.name) {
                    Some(open) => Display { brightness: open.asked, ..display.clone() },
                    None => display.clone(),
                })
                .collect(),
        }
    }

    /// Asks for a level of the display `name`: refused (the text), or the level that logind is asked for, or done (the fake).
    pub fn begin(&mut self, name: &str, value: f64) -> Begin {
        match &mut self.backend {
            Backend::None => Begin::Refused(Refusal::NoDisplay, missing(name)),
            Backend::Fake(fake) => fake_begin(fake, name, value),
            Backend::Real(real) => {
                let Some(display) = real.listed.iter().find(|d| d.name == name) else {
                    return Begin::Refused(Refusal::NoDisplay, missing(name));
                };
                if value.is_nan() {
                    return Begin::Refused(Refusal::NotANumber, NOT_A_NUMBER.to_string());
                }
                let level = level_of(value, display.max);
                let open = real.open.entry(name.to_string()).or_insert(Open { count: 0, asked: level });
                open.count += 1;
                open.asked = level;
                Begin::Ask(level)
            }
        }
    }

    /// The end of one answered set of `name`: when the last one of the display ends, its listing is read again.
    pub fn done(&mut self, name: &str) {
        let Backend::Real(real) = &mut self.backend else {
            return;
        };
        let last = match real.open.get_mut(name) {
            Some(open) => {
                open.count = open.count.saturating_sub(1);
                open.count == 0
            }
            None => return,
        };
        if last {
            real.open.remove(name);
            real.listed = read_displays(&real.dir, &real.drm);
        }
    }

    /// The kernel's socket has something to read: a backlight event (or lost messages) reads the displays again. Returns the
    /// listing when it changed.
    pub fn on_wake(&mut self) -> Option<Vec<Display>> {
        {
            let Backend::Real(real) = &mut self.backend else {
                return None;
            };
            let socket = real.socket.clone()?;
            let drained = uevent::drain(socket.as_raw_fd(), real.from_kernel);
            if drained.backlight || drained.overflow {
                real.listed = read_displays(&real.dir, &real.drm);
            }
        }
        self.refresh()
    }

    /// The listing when it differs from the one last shown, which becomes the new one; None when it did not change.
    pub fn refresh(&mut self) -> Option<Vec<Display>> {
        let listing = self.listing();
        if listing == self.shown {
            return None;
        }
        self.shown = listing.clone();
        Some(listing)
    }

    /// Applies an event of the fake's script; the listing it leaves, when that changed it (see `refresh`).
    pub fn fake_event(&mut self, event: &FakeEvent) -> Option<Vec<Display>> {
        let Backend::Fake(fake) = &mut self.backend else {
            return None;
        };
        fake.apply(event);
        self.refresh()
    }

    /// Remembers a source cell that shows the listing.
    pub fn subscribe(&mut self, cell: NodeId) {
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
        }
    }

    /// The cells that show the listing.
    pub fn cells(&self) -> &[NodeId] {
        &self.cells
    }

    /// Forgets the cells that were released.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.cells.retain(|cell| !cells.contains(cell));
    }

    /// What the next generation takes over: the fake with its state and the `waiting` events of its script. A real backend
    /// is opened again by the next generation (its descriptor closes with the old one).
    pub fn carry(&self, waiting: Vec<FakeEvent>) -> Backend {
        match &self.backend {
            Backend::None => Backend::None,
            Backend::Real(real) => Backend::Real(Real::in_dirs(real.dir.clone(), real.drm.clone())),
            Backend::Fake(fake) => Backend::Fake(FakeBrightness { events: waiting, ..fake.clone() }),
        }
    }

    /// The lines of the fake's log (`fake.log service=brightness`), or None when no fake answers.
    pub fn fake_log(&self) -> Option<Vec<String>> {
        match &self.backend {
            Backend::Fake(fake) => Some(fake.log.clone()),
            _ => None,
        }
    }
}

/// The error of a set for a name that no display has.
fn missing(name: &str) -> String {
    format!("there is no display with the name \"{name}\"")
}

/// The error of a set whose value is not a number.
const NOT_A_NUMBER: &str = "the brightness is not a number";

/// A set of the fake: checked by name, then the number, then the refusal. An accepted one sets the level at once and logs it.
fn fake_begin(fake: &mut FakeBrightness, name: &str, value: f64) -> Begin {
    let Some(index) = fake.displays.iter().position(|d| d.name == name) else {
        return Begin::Refused(Refusal::NoDisplay, missing(name));
    };
    if value.is_nan() {
        return Begin::Refused(Refusal::NotANumber, NOT_A_NUMBER.to_string());
    }
    if let Some(text) = &fake.refuse {
        return Begin::Refused(Refusal::Logind, format!("logind refused: {text}"));
    }
    let level = level_of(value, fake.displays[index].max);
    fake.displays[index].brightness = level;
    let line = serde_json::json!({"Brightness": {"name": name, "level": level}}).to_string();
    if let Some(path) = &fake.log_file {
        crate::fs::append_log(path, &line);
    }
    fake.log.push(line);
    Begin::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brightness::fake::parse_fake_brightness;
    use std::fs;
    use std::os::unix::net::UnixDatagram;

    const BACKLIGHT: &[u8] = b"change@/devices/backlight/intel_backlight\0ACTION=change\0SUBSYSTEM=backlight\0";
    const OTHER: &[u8] = b"change@/devices/power_supply/BAT0\0ACTION=change\0SUBSYSTEM=power_supply\0";

    /// A backlight directory with one display at 400 of 1000, and a socket pair: the first end is the service's, the second
    /// is the kernel's.
    fn setup(name: &str) -> (PathBuf, UnixDatagram, Service) {
        let dir = std::env::temp_dir().join(format!("kachel-brightness-service-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("intel_backlight")).expect("the display");
        write_level(&dir, 400);
        let (kernel, ours) = UnixDatagram::pair().expect("a pair");
        let mut service = Service::new();
        service.set_backend(Backend::Real(Real::with_socket(dir.clone(), dir.join("no-drm"), OwnedFd::from(ours))));
        assert!(service.ensure_started().is_none(), "a socket that is there is not opened again");
        (dir, kernel, service)
    }

    fn write_level(dir: &std::path::Path, level: i64) {
        let display = dir.join("intel_backlight");
        fs::write(display.join("max_brightness"), "1000").expect("max");
        fs::write(display.join("brightness"), level.to_string()).expect("brightness");
        fs::write(display.join("type"), "raw").expect("type");
    }

    fn value_of(service: &Service) -> f64 {
        service.listing().first().expect("a display").value()
    }

    fn fake(text: &str) -> Service {
        let mut service = Service::new();
        service.set_backend(Backend::Fake(FakeBrightness::new(parse_fake_brightness(text).expect("valid"))));
        service
    }

    const FAKE: &str = r#"{"displays": [{"name": "intel_backlight", "brightness": 400, "max": 1000}]}"#;

    #[test]
    fn the_kernel_event_reads_the_file_again_and_nothing_else_does() {
        let (dir, kernel, mut service) = setup("events");
        assert_eq!(value_of(&service), 0.4, "read at the start");
        write_level(&dir, 700);
        assert_eq!(value_of(&service), 0.4, "without an event the listing stays old: no polling");
        kernel.send(OTHER).expect("sent");
        assert_eq!(service.on_wake(), None, "another subsystem reads nothing");
        assert_eq!(value_of(&service), 0.4);
        kernel.send(BACKLIGHT).expect("sent");
        let shown = service.on_wake().expect("the listing changed");
        assert_eq!(shown[0].value(), 0.7, "the event reads the file: the new value is shown");
        assert_eq!(value_of(&service), 0.7);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_open_set_holds_its_value_until_the_last_answer() {
        let (dir, _kernel, mut service) = setup("open");
        assert_eq!(service.begin("intel_backlight", 0.5), Begin::Ask(500));
        assert_eq!(value_of(&service), 0.5, "the reading after the set is the value asked for");
        assert_eq!(service.begin("intel_backlight", 0.3), Begin::Ask(300));
        write_level(&dir, 900);
        assert_eq!(value_of(&service), 0.3, "the file does not overwrite an open set");
        service.done("intel_backlight");
        assert_eq!(value_of(&service), 0.3, "one set is still open");
        service.done("intel_backlight");
        assert_eq!(value_of(&service), 0.9, "the last answer reads the file again");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_that_is_missing_and_a_value_that_is_not_a_number_are_refused() {
        let (dir, _kernel, mut service) = setup("refused");
        assert_eq!(
            service.begin("nothing", 0.5),
            Begin::Refused(Refusal::NoDisplay, "there is no display with the name \"nothing\"".to_string())
        );
        assert_eq!(
            service.begin("intel_backlight", f64::NAN),
            Begin::Refused(Refusal::NotANumber, "the brightness is not a number".to_string())
        );
        assert_eq!(value_of(&service), 0.4, "a refusal changes nothing");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_backend_has_no_display() {
        let mut service = Service::new();
        assert!(service.listing().is_empty());
        assert_eq!(
            service.begin("intel_backlight", 0.5),
            Begin::Refused(Refusal::NoDisplay, "there is no display with the name \"intel_backlight\"".to_string())
        );
    }

    #[test]
    fn the_fake_sets_at_once_clamps_rounds_and_logs() {
        let mut service = fake(FAKE);
        assert_eq!(service.begin("intel_backlight", 0.4554), Begin::Done);
        assert_eq!(value_of(&service), 0.455, "rounded to the nearest level");
        assert_eq!(service.begin("intel_backlight", -2.0), Begin::Done);
        assert_eq!(value_of(&service), 0.0, "clamped below zero, the light can be switched off");
        assert_eq!(service.begin("intel_backlight", 7.0), Begin::Done);
        assert_eq!(value_of(&service), 1.0, "clamped above one");
        assert_eq!(
            service.fake_log(),
            Some(vec![
                r#"{"Brightness":{"name":"intel_backlight","level":455}}"#.to_string(),
                r#"{"Brightness":{"name":"intel_backlight","level":0}}"#.to_string(),
                r#"{"Brightness":{"name":"intel_backlight","level":1000}}"#.to_string(),
            ])
        );
    }

    #[test]
    fn the_fake_refuses_with_logind_text_and_logs_nothing() {
        let mut service =
            fake(r#"{"displays": [{"name": "intel_backlight", "brightness": 400, "max": 1000}], "refuse": "busy"}"#);
        assert_eq!(
            service.begin("intel_backlight", 0.5),
            Begin::Refused(Refusal::Logind, "logind refused: busy".to_string())
        );
        assert_eq!(value_of(&service), 0.4);
        assert_eq!(service.fake_log(), Some(Vec::new()));
    }

    #[test]
    fn refresh_says_only_when_the_listing_changed() {
        let mut service = fake(FAKE);
        assert_eq!(service.refresh(), Some(service.listing()), "the first listing is new");
        assert_eq!(service.refresh(), None, "nothing changed");
        service.begin("intel_backlight", 0.5);
        assert!(service.refresh().is_some(), "a set changes it");
    }
}
