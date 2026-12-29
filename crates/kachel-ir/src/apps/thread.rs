//! The thread of `kachel/apps` (ADR 0112). It owns the inotify watches of the directories, the reading and the waiting. It
//! sends each new list to the event loop over a calloop channel (as `covers.rs` does), and it ends with its owner: the
//! owner writes an eventfd that the thread's `poll` waits on, so dropping never waits for a reading. The event loop never
//! touches the disk for the list.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::FileType;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use crate::follow::{interests_with, Inotify, Interests, Matters, What, ENTRY_EVENTS, SELF_EVENTS};
use crate::signal::NodeId;

use super::{Config, Reading, RealDisk};

/// A list of the programs, shared between the thread, the event loop and the sources.
pub type Listing = Arc<Vec<super::Desktop>>;

/// The reading of a run: it reads the directories of the config (the real file system, or a test's).
pub type Reader = Box<dyn Fn(&Config) -> Reading + Send>;

/// The reading of the real file system.
pub fn real_reader() -> Reader {
    Box::new(|config| super::read(&mut RealDisk, config))
}

/// A change is read when nothing changed for this long ...
pub const SETTLE: Duration = Duration::from_millis(300);
/// ... or at the latest this long after the first change.
pub const LONGEST: Duration = Duration::from_secs(2);
/// The most readings that one change may need: each one may add watches for the directories it found.
const MAX_ROUNDS: usize = 4;

/// What is below it is never changed in place: a new version has a new path.
const NIX_STORE: &str = "/nix/store";

/// What the thread shares with its owner: the latest list (empty before the first one), and a signal when it changed.
#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Listing>>,
    ready: Condvar,
}

fn lock(shared: &Shared) -> MutexGuard<'_, Option<Listing>> {
    shared.latest.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What a new generation of a reloaded run takes over: the list that the old one last had, so that it is not empty in
/// between (the carry of `covers.rs`).
#[derive(Default, Clone)]
pub struct Carry {
    latest: Option<Listing>,
}

/// The programs of one run: the thread that keeps them up to date, started by the first source or start.
pub struct Apps {
    config: Config,
    headless: bool,
    reader: Option<Reader>,
    sender: Sender<Listing>,
    shared: Arc<Shared>,
    stop: Option<Arc<OwnedFd>>,
    cells: Vec<NodeId>,
}

impl Apps {
    /// A run's programs, not yet read: the thread starts with `ensure_started`.
    pub fn new(sender: Sender<Listing>, config: Config, reader: Reader, headless: bool) -> Apps {
        Apps {
            config,
            headless,
            reader: Some(reader),
            sender,
            shared: Arc::new(Shared::default()),
            stop: None,
            cells: Vec::new(),
        }
    }

    /// Starts the thread, once. A headless run waits here for the first list, so that its runs are deterministic.
    pub fn ensure_started(&mut self) {
        let Some(reader) = self.reader.take() else {
            return;
        };
        // SAFETY: eventfd takes two flags and an initial value; a negative result is an error, handled below.
        let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if raw < 0 {
            crate::logged_eprintln!(
                "warning[W0010]: kachel/apps cannot start its thread: {}",
                std::io::Error::last_os_error()
            );
            return;
        }
        // SAFETY: `raw` is a new descriptor that nothing else owns.
        let stop = Arc::new(unsafe { OwnedFd::from_raw_fd(raw) });
        self.stop = Some(stop.clone());
        let (config, sender, shared) = (self.config.clone(), self.sender.clone(), self.shared.clone());
        let finish = Finish(shared.clone());
        // The thread is not joined: it ends after its current reading, at the latest (see `Drop`).
        let spawned = thread::Builder::new().name("kachel-apps".into()).spawn(move || {
            let _finish = finish;
            run(config, reader, sender, shared, stop);
        });
        if let Err(error) = spawned {
            crate::logged_eprintln!("warning[W0010]: kachel/apps cannot start its thread: {error}");
        }
        if self.headless {
            let mut latest = lock(&self.shared);
            while latest.is_none() {
                latest = self.shared.ready.wait(latest).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }

    /// The list as it is now: empty until the first reading ends.
    pub fn latest(&self) -> Listing {
        lock(&self.shared).clone().unwrap_or_default()
    }

    /// Takes over the list of the old generation.
    pub fn carry_in(&mut self, carry: Carry) {
        if let Some(latest) = carry.latest {
            let mut slot = lock(&self.shared);
            if slot.is_none() {
                *slot = Some(latest);
            }
        }
    }

    /// The list of this generation, for the next one.
    pub fn carry(&self) -> Carry {
        Carry { latest: lock(&self.shared).clone() }
    }

    /// Remembers a source cell that shows the list: a new list is written to it.
    pub fn subscribe(&mut self, cell: NodeId) {
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
        }
    }

    /// The cells that show the list.
    pub fn cells(&self) -> &[NodeId] {
        &self.cells
    }

    /// Forgets the cells that were released.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.cells.retain(|cell| !cells.contains(cell));
    }
}

impl Drop for Apps {
    fn drop(&mut self) {
        // Ends the thread with its current reading; the thread is not waited for.
        if let Some(stop) = &self.stop {
            let one: u64 = 1;
            // SAFETY: the descriptor is ours (shared with the thread), and the buffer holds eight bytes.
            unsafe { libc::write(stop.as_raw_fd(), (&one as *const u64).cast(), 8) };
        }
    }
}

/// The kind of a piece of a path, `None` when it is missing.
type Look<'a> = dyn FnMut(&Path) -> Option<FileType> + 'a;

/// What is watched: the way to each configured directory (as `follow.rs` watches a path) and each directory `known` to be
/// read, all without links in them. What is in the Nix store never changes, so only the links to it are watched.
fn ways(config: &Config, known: &BTreeSet<PathBuf>, look: &mut Look<'_>) -> Interests {
    let mut out = Interests::new();
    for dir in &config.dirs {
        out.extend(interests_with(dir, What::Entries, look));
    }
    out.extend(known.iter().map(|dir| (dir.clone(), Matters::All)));
    out.retain(|(dir, _)| !dir.starts_with(NIX_STORE));
    out
}

/// The events that each directory is watched for.
fn masks(ways: &Interests) -> BTreeMap<PathBuf, u32> {
    let mut masks: BTreeMap<PathBuf, u32> = BTreeMap::new();
    for (dir, matters) in ways {
        let entries = if *matters == Matters::Stays { 0 } else { ENTRY_EVENTS };
        *masks.entry(dir.clone()).or_default() |= SELF_EVENTS | entries;
    }
    masks
}

/// The watches of the thread and what matters in them.
struct Watches {
    /// None when the system has no inotify left: the list is then read once.
    inotify: Option<Inotify>,
    ways: Interests,
    /// The directories of the last reading, without links in them.
    known: BTreeSet<PathBuf>,
    /// The directories whose failed watch was reported.
    reported: HashSet<PathBuf>,
}

impl Watches {
    fn new() -> Watches {
        let inotify = Inotify::new("kachel/apps");
        if let Err(error) = &inotify {
            crate::logged_eprintln!("warning[W0010]: kachel/apps cannot watch the programs: {error}");
        }
        Watches { inotify: inotify.ok(), ways: Interests::new(), known: BTreeSet::new(), reported: HashSet::new() }
    }

    /// Brings the watches in line with the disk. A link can change between the look and its watch, so it looks until
    /// nothing is new; each look asks for a piece of a path once.
    fn aim(&mut self, config: &Config) {
        let Some(inotify) = &mut self.inotify else {
            return;
        };
        for _ in 0..MAX_ROUNDS {
            let mut seen: HashMap<PathBuf, Option<FileType>> = HashMap::new();
            let ways = ways(config, &self.known, &mut |path| {
                *seen
                    .entry(path.to_path_buf())
                    .or_insert_with(|| std::fs::symlink_metadata(path).ok().map(|m| m.file_type()))
            });
            if ways == self.ways {
                break;
            }
            let masks = masks(&ways);
            inotify.set(&masks.iter().map(|(dir, mask)| (dir.as_path(), *mask)).collect(), &mut self.reported);
            self.ways = ways;
        }
    }

    /// Watches, and then reads, so that no change between them is missed. It reads again only when the reading found
    /// directories that were not watched before it.
    fn read(&mut self, config: &Config, reader: &Reader) -> Reading {
        let mut round = 0;
        loop {
            self.aim(config);
            let reading = reader(config);
            self.known = reading
                .dirs
                .iter()
                .filter_map(|dir| dir.canonicalize().ok())
                .filter(|dir| !dir.starts_with(NIX_STORE))
                .collect();
            round += 1;
            let covered = self.known.iter().all(|dir| self.ways.contains(&(dir.clone(), Matters::All)));
            if covered || self.inotify.is_none() || round >= MAX_ROUNDS {
                return reading;
            }
        }
    }

    /// Takes the waiting events, and tells whether one of them can change the list: in most directories on a way only one
    /// name matters, and others may change all the time.
    fn changed(&mut self) -> bool {
        let Some(inotify) = &mut self.inotify else {
            return false;
        };
        let mut changed = false;
        for record in inotify.read() {
            if record.mask & libc::IN_Q_OVERFLOW != 0 {
                changed = true;
                continue;
            }
            // A watch that was taken away has no directory here any more.
            let Some(dir) = inotify.dirs.get(&record.wd).cloned() else {
                continue;
            };
            if record.mask & (SELF_EVENTS | libc::IN_IGNORED | libc::IN_UNMOUNT) != 0 {
                inotify.forget_below(&dir);
                // The watches are set again even when the directory is back at its place by then.
                self.ways.retain(|(at, _)| !at.starts_with(&dir));
                changed = true;
                continue;
            }
            let name = OsStr::from_bytes(&record.name);
            changed |= self.ways.contains(&(dir.clone(), Matters::All))
                || self.ways.contains(&(dir, Matters::Entry(name.to_os_string())));
        }
        changed
    }
}

/// What the thread waits for next.
enum Next {
    Stop,
    Changed,
}

/// Waits for a change in a watched directory, and then until the changes settle (see `SETTLE` and `LONGEST`).
fn wait_for_change(watches: &mut Watches, stop: i32) -> Next {
    let mut first: Option<Instant> = None;
    let mut last = Instant::now();
    loop {
        let timeout = match first {
            None => -1,
            Some(start) => {
                let until = (last + SETTLE).min(start + LONGEST);
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Next::Changed;
                }
                left.as_millis().max(1) as i32
            }
        };
        let mut fds = vec![libc::pollfd { fd: stop, events: libc::POLLIN, revents: 0 }];
        if let Some(inotify) = &watches.inotify {
            fds.push(libc::pollfd { fd: inotify.raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        // SAFETY: the array is valid for `fds.len()` entries for the duration of the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if n < 0 {
            continue;
        }
        if fds[0].revents != 0 {
            return Next::Stop;
        }
        if fds.len() > 1 && fds[1].revents != 0 && watches.changed() {
            last = Instant::now();
            first.get_or_insert(last);
        }
    }
}

/// Publishes an empty list when the thread ends without one (it could not start, or the reading panicked), so that a
/// headless run does not wait for ever.
struct Finish(Arc<Shared>);

impl Drop for Finish {
    fn drop(&mut self) {
        lock(&self.0).get_or_insert_with(Listing::default);
        self.0.ready.notify_all();
    }
}

/// The thread: read, watch, publish when the list changed, wait for a change, and so on until the owner ends it.
fn run(config: Config, reader: Reader, sender: Sender<Listing>, shared: Arc<Shared>, stop: Arc<OwnedFd>) {
    let stop_fd = stop.as_raw_fd();
    let mut watches = Watches::new();
    loop {
        let reading = watches.read(&config, &reader);
        let listing: Listing = Arc::new(reading.listed);
        let same = lock(&shared).as_ref().is_some_and(|old| **old == *listing);
        if !same {
            *lock(&shared) = Some(listing.clone());
            shared.ready.notify_all();
            if sender.send(listing).is_err() {
                return;
            }
        }
        shared.ready.notify_all();
        if let Next::Stop = wait_for_change(&mut watches, stop_fd) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-apps-thread-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        dir
    }

    fn app(name: &str) -> Vec<u8> {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec=run-{name}\n").into_bytes()
    }

    fn config(dir: &Path) -> Config {
        Config { dirs: vec![dir.to_path_buf()], path: Vec::new(), desktops: Vec::new(), locale: Default::default() }
    }

    fn names(list: &Listing) -> Vec<String> {
        list.iter().map(|d| d.name.clone()).collect()
    }

    /// The lists that the thread sends, until `want` came or five seconds passed.
    fn collect(channel: calloop::channel::Channel<Listing>, want: usize) -> Vec<Listing> {
        let mut event_loop: calloop::EventLoop<Vec<Listing>> = calloop::EventLoop::try_new().unwrap();
        event_loop
            .handle()
            .insert_source(channel, |event, _, out| {
                if let calloop::channel::Event::Msg(list) = event {
                    out.push(list);
                }
            })
            .unwrap();
        let mut out = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while out.len() < want && Instant::now() < until {
            event_loop.dispatch(Some(Duration::from_millis(20)), &mut out).unwrap();
        }
        out
    }

    fn reader_of(list: Vec<&'static str>) -> Reader {
        Box::new(move |_| Reading {
            listed: list
                .iter()
                .map(|name| super::super::desktop::parse(&app(name), name, name, &Default::default()).unwrap())
                .collect(),
            dirs: Vec::new(),
        })
    }

    #[test]
    fn opening_returns_at_once_and_dropping_does_not_wait_for_a_blocked_reading() {
        let (release, blocked) = mpsc::channel::<()>();
        let blocked = Mutex::new(blocked);
        let reader: Reader = Box::new(move |_| {
            let _ = blocked.lock().unwrap().recv();
            Reading::default()
        });
        let (sender, _channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, Config::default(), reader, false);
        let started = Instant::now();
        apps.ensure_started();
        assert!(apps.latest().is_empty(), "the list is empty until the first reading");
        assert!(started.elapsed() < Duration::from_millis(500), "opening does not wait for the reading");
        let dropping = Instant::now();
        drop(apps);
        assert!(dropping.elapsed() < Duration::from_millis(500), "dropping does not wait for the reading");
        let _ = release.send(());
    }

    #[test]
    fn a_list_is_sent_once_and_an_equal_one_is_not_sent_again() {
        let (sender, channel) = calloop::channel::channel::<Listing>();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let reader: Reader = Box::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Reading {
                listed: super::super::desktop::parse(&app("Fixed"), "fixed", "fixed", &Default::default())
                    .into_iter()
                    .collect(),
                dirs: Vec::new(),
            }
        });
        let mut apps = Apps::new(sender, Config::default(), reader, false);
        apps.ensure_started();
        let sent = collect(channel, 1);
        assert_eq!(sent.len(), 1);
        assert_eq!(names(&sent[0]), ["Fixed"]);
        assert_eq!(names(&apps.latest()), ["Fixed"]);
    }

    #[test]
    fn a_file_added_changed_renamed_over_and_removed_is_read_again() {
        let dir = scratch("changes");
        std::fs::write(dir.join("one.desktop"), app("One")).unwrap();
        let (sender, channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, config(&dir), real_reader(), false);
        apps.ensure_started();
        let first = collect(channel, 1);
        assert_eq!(names(&first[0]), ["One"]);
        // A new file, then a change of an existing one, then a rename over it, then a removal.
        std::fs::write(dir.join("two.desktop"), app("Two")).unwrap();
        std::fs::write(dir.join("one.desktop"), app("OneChanged")).unwrap();
        std::fs::write(dir.join("tmp"), app("Renamed")).unwrap();
        std::fs::rename(dir.join("tmp"), dir.join("one.desktop")).unwrap();
        std::fs::remove_file(dir.join("two.desktop")).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && names(&apps.latest()) != ["Renamed"] {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(names(&apps.latest()), ["Renamed"]);
        drop(apps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_that_appears_later_is_seen_and_a_subdirectory_is_watched() {
        let dir = scratch("later");
        let apps_dir = dir.join("applications");
        let (sender, channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, config(&apps_dir), real_reader(), false);
        apps.ensure_started();
        assert!(collect(channel, 1)[0].is_empty());
        std::fs::create_dir_all(apps_dir.join("sub")).unwrap();
        std::fs::write(apps_dir.join("sub").join("deep.desktop"), app("Deep")).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && names(&apps.latest()) != ["Deep"] {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(names(&apps.latest()), ["Deep"]);
        drop(apps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_that_is_changed_is_read_again() {
        let dir = scratch("link");
        let a = dir.join("a");
        let b = dir.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("x.desktop"), app("FromA")).unwrap();
        std::fs::write(b.join("x.desktop"), app("FromB")).unwrap();
        let link = dir.join("apps");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        let (sender, channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, config(&link), real_reader(), false);
        apps.ensure_started();
        assert_eq!(names(&collect(channel, 1)[0]), ["FromA"]);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&b, &link).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && names(&apps.latest()) != ["FromB"] {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(names(&apps.latest()), ["FromB"]);
        drop(apps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_generation_keeps_the_list_of_the_old_one_until_its_own_reading_ends() {
        let (sender, _channel) = calloop::channel::channel::<Listing>();
        let mut old = Apps::new(sender, Config::default(), reader_of(vec!["Kept"]), false);
        old.ensure_started();
        let until = Instant::now() + Duration::from_secs(5);
        while old.latest().is_empty() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        let carry = old.carry();
        drop(old);
        let (sender, _channel) = calloop::channel::channel::<Listing>();
        let (release, blocked) = mpsc::channel::<()>();
        let blocked = Mutex::new(blocked);
        let slow: Reader = Box::new(move |_| {
            let _ = blocked.lock().unwrap().recv();
            Reading::default()
        });
        let mut fresh = Apps::new(sender, Config::default(), slow, false);
        fresh.carry_in(carry);
        fresh.ensure_started();
        assert_eq!(names(&fresh.latest()), ["Kept"], "the list is not empty in between");
        let _ = release.send(());
    }

    #[test]
    fn a_headless_start_waits_for_the_first_list() {
        let (sender, _channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, Config::default(), reader_of(vec!["First"]), true);
        apps.ensure_started();
        assert_eq!(names(&apps.latest()), ["First"]);
    }

    #[test]
    fn a_burst_of_changes_is_read_once_after_it_settles() {
        let dir = scratch("burst");
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let cfg = config(&dir);
        let reader: Reader = Box::new(move |c| {
            counted.fetch_add(1, Ordering::SeqCst);
            super::super::read(&mut RealDisk, c)
        });
        let (sender, channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, cfg, reader, false);
        apps.ensure_started();
        let _ = collect(channel, 1);
        let before = calls.load(Ordering::SeqCst);
        for i in 0..10 {
            std::fs::write(dir.join(format!("n{i}.desktop")), app(&format!("N{i}"))).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && apps.latest().len() != 10 {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(apps.latest().len(), 10);
        let readings = calls.load(Ordering::SeqCst) - before;
        assert!(readings <= 3, "{readings} readings for ten writes");
        drop(apps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The programs of `config` with the real reading, and the count of its readings.
    fn counted(config: Config) -> (Apps, calloop::channel::Channel<Listing>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let reader: Reader = Box::new(move |c| {
            count.fetch_add(1, Ordering::SeqCst);
            super::super::read(&mut RealDisk, c)
        });
        let (sender, channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, config, reader, false);
        apps.ensure_started();
        (apps, channel, calls)
    }

    #[test]
    fn a_change_beside_the_way_to_a_directory_reads_nothing_again() {
        // `applications` is missing, so its parent is watched for that name; the parent also has a link on a way.
        let dir = scratch("beside");
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let dirs = vec![dir.join("applications"), dir.join("link")];
        let (apps, channel, calls) = counted(Config { dirs, ..Default::default() });
        let _ = collect(channel, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the start reads once");
        std::fs::write(dir.join("unrelated"), "x").unwrap();
        std::fs::remove_file(dir.join("unrelated")).unwrap();
        thread::sleep(SETTLE * 3);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "an unrelated file is no change");
        drop(apps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_subdirectory_behind_a_changed_link_is_watched_at_its_new_place() {
        let dir = scratch("sublink");
        for (version, name) in [("a", "FromA"), ("b", "FromB")] {
            std::fs::create_dir_all(dir.join(version).join("sub")).unwrap();
            std::fs::write(dir.join(version).join("sub/x.desktop"), app(name)).unwrap();
        }
        let link = dir.join("apps");
        std::os::unix::fs::symlink(dir.join("a"), &link).unwrap();
        let (apps, _channel, _) = counted(config(&link));
        let wait = |want: &str| {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until && names(&apps.latest()) != [want] {
                thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(names(&apps.latest()), [want]);
        };
        wait("FromA");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(dir.join("b"), &link).unwrap();
        wait("FromB");
        std::fs::write(dir.join("b/sub/x.desktop"), app("Later")).unwrap();
        wait("Later");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_nix_store_is_not_watched() {
        let mut look = |_: &Path| std::fs::symlink_metadata("/").ok().map(|m| m.file_type());
        let cfg = Config { dirs: vec!["/nix/store/abc-x/share/applications".into()], ..Default::default() };
        let watched: Vec<PathBuf> = masks(&ways(&cfg, &BTreeSet::new(), &mut look)).into_keys().collect();
        assert_eq!(watched, [PathBuf::from("/nix")]);
    }

    #[test]
    fn a_reading_that_panics_leaves_a_headless_run_with_an_empty_list() {
        let (sender, _channel) = calloop::channel::channel::<Listing>();
        let mut apps = Apps::new(sender, Config::default(), Box::new(|_| panic!("a broken reader")), true);
        apps.ensure_started();
        assert!(apps.latest().is_empty());
    }

    #[test]
    fn the_watches_look_at_each_path_piece_once_per_reading() {
        // 40 directories under one real base of four pieces: a reading looks at each distinct prefix of them once, and
        // not once per directory (the way of each directory starts with the same pieces).
        let base = scratch("looks").join("one").join("two").join("three").join("four");
        let dirs: Vec<PathBuf> = (0..40).map(|i| base.join(format!("d{i}"))).collect();
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
        }
        let cfg = Config { dirs: dirs.clone(), ..Default::default() };
        let mut prefixes: BTreeSet<PathBuf> = BTreeSet::new();
        for dir in &dirs {
            for ancestor in dir.ancestors().filter(|p| *p != Path::new("/")) {
                prefixes.insert(ancestor.to_path_buf());
            }
        }
        let mut looks = 0usize;
        let mut cache: std::collections::HashMap<PathBuf, Option<FileType>> = Default::default();
        let mut look = |p: &Path| -> Option<FileType> {
            if let Some(kind) = cache.get(p) {
                return *kind;
            }
            looks += 1;
            let kind = std::fs::symlink_metadata(p).ok().map(|m| m.file_type());
            cache.insert(p.to_path_buf(), kind);
            kind
        };
        let masks = masks(&ways(&cfg, &BTreeSet::new(), &mut look));
        assert!(dirs.iter().all(|d| masks.contains_key(d)), "each of the 40 directories is watched");
        assert!(looks <= prefixes.len(), "{looks} looks for {} distinct pieces", prefixes.len());
        let _ = std::fs::remove_dir_all(scratch("looks"));
    }
}
