//! The sources of `std/fs` (ADR 0093): the content of a file (`fs.watch`) and the entries of a directory (`fs.list`), kept up
//! to date with inotify. A path is followed piece by piece: a file that is missing, is replaced, or is reached over a link
//! is seen when it appears, changes or the link points elsewhere. With `--fake fs=DIR` nothing is watched: the sources are
//! read again after each write of the program.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kachel_rt::{build, str_new, type_info, Owned};
use kachel_sema::Ty;

use crate::fs::{Entry, Files};
use crate::signal::NodeId;
use crate::watch::{records, InotifyFd, Record};

/// The shortest time between two reads of one source, so that a file or a directory that changes all the time does not
/// keep the shell busy.
pub(crate) const REST: Duration = Duration::from_millis(100);

/// The links that a path may go over, as on Linux.
const MAX_LINKS: usize = 40;

/// What tells that an entry of a directory is new, written, gone or has other permissions.
pub(crate) const ENTRY_EVENTS: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_ATTRIB;

/// What tells that a directory itself is gone from its place.
pub(crate) const SELF_EVENTS: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

/// What a source of `std/fs` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    /// The text of a file.
    Text,
    /// The entries of a directory.
    Entries,
}

/// What matters in a directory on the way to a path: the entry of a name, every entry, or only that the directory stays.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Matters {
    Entry(OsString),
    All,
    Stays,
}

/// The directories to watch for a path, without links in them, and what matters in each.
pub(crate) type Interests = BTreeSet<(PathBuf, Matters)>;

/// An open source: its cell (None while it opens), and what it showed last.
struct Target {
    cell: Option<NodeId>,
    what: What,
    path: String,
    interests: Interests,
    shown: Owned,
    read_at: Instant,
    /// Something changed since the last read.
    stale: bool,
}

/// The open sources of `std/fs` of a run, and the inotify that tells about them.
#[derive(Default)]
pub(crate) struct Follow {
    targets: Vec<Target>,
    inotify: Option<Inotify>,
    /// The directories that cannot be watched, which were reported (W0010) once each.
    reported: HashSet<PathBuf>,
}

/// What `Follow::changes` found: the new values of the cells, and when to look again.
pub(crate) struct Changes {
    pub values: Vec<(NodeId, Owned)>,
    pub again_in: Option<Duration>,
}

impl Follow {
    /// Opens a source that follows `path`; `make` makes its cell from its first value. The flag is true if an inotify was
    /// made for it, which the loop waits on (`fd`).
    pub fn open(
        &mut self,
        what: What,
        path: &str,
        files: &Files,
        make: impl FnOnce(Owned) -> NodeId,
    ) -> (NodeId, bool) {
        let mut made = false;
        if files.fake().is_none() && self.inotify.is_none() {
            match Inotify::new("std/fs") {
                Ok(inotify) => {
                    self.inotify = Some(inotify);
                    made = true;
                }
                Err(e) => crate::logged_eprintln!("warning[W0010]: std/fs cannot watch files: {e}"),
            }
        }
        let shown = Owned::new(Vec::new(), type_info(&Ty::Unit));
        let (path, interests, read_at) = (path.to_string(), Interests::new(), Instant::now());
        self.targets.push(Target { cell: None, what, path, interests, shown, read_at, stale: true });
        // The watch comes before the read, so that no change between them is missed.
        self.aim(files);
        let target = self.targets.last_mut().expect("the target was just added");
        target.shown = value(what, &target.path, files);
        target.stale = false;
        let cell = make(target.shown.clone());
        target.cell = Some(cell);
        (cell, made)
    }

    /// The inotify descriptor, for the event loop.
    pub fn fd(&self) -> Option<Arc<InotifyFd>> {
        Some(Arc::clone(&self.inotify.as_ref()?.fd))
    }

    /// Whether files outside the program can still change a source.
    pub fn waits(&self) -> bool {
        self.inotify.is_some()
    }

    pub fn count(&self) -> usize {
        self.targets.len()
    }

    /// Ends the sources of `cells`. True if none is left: the inotify is closed then.
    pub fn release(&mut self, cells: &[NodeId], files: &Files) -> bool {
        let before = self.targets.len();
        self.targets.retain(|t| !t.cell.is_some_and(|cell| cells.contains(&cell)));
        if self.targets.len() == before {
            return false;
        }
        if self.targets.is_empty() {
            self.inotify = None;
            return true;
        }
        self.aim(files);
        false
    }

    /// The program wrote a file of the fake: every source looks again.
    pub fn touch(&mut self) {
        for target in &mut self.targets {
            target.stale = true;
        }
    }

    /// Reads what inotify has to tell, and reads the sources again that it is about: the values that are new. A source that
    /// was read a moment ago waits for `REST`.
    pub fn changes(&mut self, files: &Files) -> Changes {
        self.listen();
        self.aim(files);
        let fake = files.fake().is_some();
        let mut changes = Changes { values: Vec::new(), again_in: None };
        for target in self.targets.iter_mut().filter(|t| t.stale) {
            let rested = target.read_at.elapsed();
            if !fake && rested < REST {
                let left = REST - rested;
                changes.again_in = Some(changes.again_in.map_or(left, |soon| soon.min(left)));
                continue;
            }
            target.stale = false;
            target.read_at = Instant::now();
            let now = value(target.what, &target.path, files);
            if now != target.shown {
                target.shown = now.clone();
                changes.values.extend(target.cell.map(|cell| (cell, now)));
            }
        }
        changes
    }

    /// Marks the sources that the waiting inotify records are about.
    fn listen(&mut self) {
        let Some(inotify) = &mut self.inotify else {
            return;
        };
        for record in inotify.read() {
            if record.mask & libc::IN_Q_OVERFLOW != 0 {
                // Events were lost: every source looks again.
                self.targets.iter_mut().for_each(|t| t.stale = true);
                continue;
            }
            let Some(dir) = inotify.dirs.get(&record.wd).cloned() else {
                continue;
            };
            let gone = record.mask & (SELF_EVENTS | libc::IN_IGNORED | libc::IN_UNMOUNT) != 0;
            if gone {
                inotify.forget_below(&dir);
            }
            let name = OsStr::from_bytes(&record.name);
            // A new file that is still being written is read when it is closed.
            let unfinished = record.mask & libc::IN_CREATE != 0 && !is_complete(&dir.join(name));
            for target in &mut self.targets {
                target.stale |= target.interests.iter().any(|(at, matters)| {
                    *at == dir
                        && match matters {
                            _ if gone => true,
                            Matters::Entry(entry) => entry == name && !unfinished,
                            Matters::All => true,
                            Matters::Stays => false,
                        }
                });
            }
        }
    }

    /// Brings the watches in line with the paths as they are on the disk now.
    fn aim(&mut self, files: &Files) {
        let Some(inotify) = &mut self.inotify else {
            return;
        };
        // A directory can appear between the look and its watch, so it looks until nothing is new.
        for _ in 0..8 {
            let mut same = true;
            for target in self.targets.iter_mut().filter(|t| t.stale) {
                let interests =
                    files.resolve(&target.path).map(|full| interests(&full, target.what)).unwrap_or_default();
                same &= interests == target.interests;
                target.interests = interests;
            }
            let mut wanted: BTreeMap<&Path, u32> = BTreeMap::new();
            for (dir, matters) in self.targets.iter().flat_map(|t| &t.interests) {
                let entries = if *matters == Matters::Stays { 0 } else { ENTRY_EVENTS };
                *wanted.entry(dir).or_default() |= SELF_EVENTS | entries;
            }
            inotify.set(&wanted, &mut self.reported);
            if same {
                break;
            }
        }
    }
}

/// Whether a file that was just made has its content already: a directory, a link, or a second name of a file.
fn is_complete(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map_or(true, |m| !m.is_file() || m.nlink() > 1)
}

/// What to watch for `path`: each directory on the way must stay, and the entries that decide where the way goes (a link, a
/// piece that is missing, and the end of the way) matter by their name. For a list, all entries of its directory matter.
pub(crate) fn interests(path: &Path, what: What) -> Interests {
    interests_with(path, what, &mut |p| std::fs::symlink_metadata(p).ok().map(|m| m.file_type()))
}

/// As `interests`, with the kind of each piece of the way given by `look` (`None` for a piece that is missing), so
/// that a caller can keep the answers of one reading (`kachel/apps` looks at each piece once).
pub(crate) fn interests_with(
    path: &Path,
    what: What,
    look: &mut dyn FnMut(&Path) -> Option<std::fs::FileType>,
) -> Interests {
    let pieces = |path: &Path| -> Vec<OsString> {
        path.components()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name.to_os_string()),
                Component::ParentDir => Some("..".into()),
                _ => None,
            })
            .collect()
    };
    let mut out = Interests::new();
    let mut at = PathBuf::from("/");
    let mut left: VecDeque<OsString> = pieces(path).into();
    let mut links = 0;
    while let Some(name) = left.pop_front() {
        if name == ".." {
            at.pop();
            continue;
        }
        let next = at.join(&name);
        match look(&next) {
            Some(kind) if kind.is_dir() => {
                at = next;
                out.insert((at.clone(), Matters::Stays));
            }
            Some(kind) if kind.is_symlink() && links < MAX_LINKS => {
                links += 1;
                out.insert((at.clone(), Matters::Entry(name)));
                let Ok(to) = std::fs::read_link(&next) else {
                    return out;
                };
                if to.is_absolute() {
                    at = PathBuf::from("/");
                }
                for piece in pieces(&to).into_iter().rev() {
                    left.push_front(piece);
                }
            }
            // A file, or a piece that is missing: the way ends here for now.
            _ => {
                out.insert((at, Matters::Entry(name)));
                return out;
            }
        }
    }
    if what == What::Entries {
        out.insert((at, Matters::All));
    }
    out
}

/// The value of a source now: `(bool, string)` for a text, `(bool, string, [(string, int, Time)])` for the entries. The
/// functions of the package give them their public types.
fn value(what: What, path: &str, files: &Files) -> Owned {
    match what {
        What::Text => {
            let (ok, text) = match files.read(path) {
                Ok(text) => (1, text),
                Err(error) => (0, error),
            };
            Owned::new(vec![ok, str_new(&text)], type_info(&Ty::Tuple(vec![Ty::Bool, Ty::Str])))
        }
        What::Entries => {
            let (ok, error, entries) = match files.list(path) {
                Ok(entries) => (1, String::new(), entries),
                Err(error) => (0, error, Vec::new()),
            };
            let item = Ty::Tuple(vec![Ty::Str, Ty::Int, Ty::Time]);
            let array = Ty::Array(Box::new(item.clone()));
            let info = type_info(&item);
            let words = |e: Entry| vec![vec![str_new(&e.name)], vec![e.kind as u64], vec![e.modified as u64]];
            let items = entries.into_iter().map(|e| build::tuple(info, words(e))).collect();
            let items = build::array(type_info(&array), items);
            let whole = type_info(&Ty::Tuple(vec![Ty::Bool, Ty::Str, array]));
            Owned::new(build::tuple(whole, vec![vec![ok], vec![str_new(&error)], items]), whole)
        }
    }
}

/// An inotify and its watches by directory. Dropping it ends them.
pub(crate) struct Inotify {
    who: &'static str,
    fd: Arc<InotifyFd>,
    /// The directory of each watch.
    pub(crate) dirs: HashMap<i32, PathBuf>,
    /// The watch of each directory, and the events it asks for.
    watches: HashMap<PathBuf, (i32, u32)>,
}

impl Inotify {
    /// `who` watches: the package that a warning names.
    pub(crate) fn new(who: &'static str) -> io::Result<Inotify> {
        Ok(Inotify { who, fd: InotifyFd::new()?, dirs: HashMap::new(), watches: HashMap::new() })
    }

    /// The descriptor, to wait on it.
    pub(crate) fn raw_fd(&self) -> std::os::fd::RawFd {
        self.fd.as_raw_fd()
    }

    /// The descriptor, shared, for the event loop to wait on (the zone watch, `zone.rs`).
    pub(crate) fn descriptor(&self) -> Arc<InotifyFd> {
        Arc::clone(&self.fd)
    }

    /// The records that are waiting; never blocks.
    pub(crate) fn read(&mut self) -> Vec<Record> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: the buffer is valid for `buf.len()` bytes; the descriptor is ours.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return out;
            }
            out.extend(records(&buf[..n as usize]));
        }
    }

    /// Watches exactly the directories `wanted`, each for its events.
    pub(crate) fn set(&mut self, wanted: &BTreeMap<&Path, u32>, reported: &mut HashSet<PathBuf>) {
        let unwanted = |dir: &PathBuf, mask: u32| wanted.get(dir.as_path()) != Some(&mask);
        let stale: Vec<PathBuf> =
            self.watches.iter().filter(|(dir, (_, mask))| unwanted(dir, *mask)).map(|(dir, _)| dir.clone()).collect();
        for dir in stale {
            // The kernel keeps one watch per directory and gives its mask anew, so a changed one is not removed.
            if !wanted.contains_key(dir.as_path()) {
                self.forget(&dir);
            }
        }
        for (dir, mask) in wanted {
            if self.watches.get(*dir).is_some_and(|(_, has)| has == mask) {
                continue;
            }
            let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: `path` is a valid C string for the call; the descriptor is ours.
            let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), mask | libc::IN_ONLYDIR) };
            if wd >= 0 {
                self.dirs.insert(wd, dir.to_path_buf());
                self.watches.insert(dir.to_path_buf(), (wd, *mask));
                continue;
            }
            let error = io::Error::last_os_error();
            // A directory on the way may be closed to the user (only its going away is missed), or be gone already.
            let silent = error.kind() == io::ErrorKind::NotFound || mask & ENTRY_EVENTS == 0;
            if !silent && reported.insert(dir.to_path_buf()) {
                crate::logged_eprintln!("warning[W0010]: {} cannot watch {}: {error}", self.who, dir.display());
            }
        }
    }

    fn forget(&mut self, dir: &Path) {
        if let Some((wd, _)) = self.watches.remove(dir) {
            // SAFETY: the descriptor and the watch are ours; a watch that is gone already is an error without effect.
            unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), wd) };
            self.dirs.remove(&wd);
        }
    }

    /// Forgets the watches of `dir` and of what is below it: the directory is no longer at this path.
    pub(crate) fn forget_below(&mut self, dir: &Path) {
        let below: Vec<PathBuf> = self.watches.keys().filter(|d| d.starts_with(dir)).cloned().collect();
        for dir in below {
            self.forget(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::Signals;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-follow-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a directory");
        // The temporary directory may itself be behind a link.
        fs::canonicalize(&dir).expect("the directory is there")
    }

    /// One source, looked at as the loop does it.
    struct One {
        follow: Follow,
        files: Files,
        cell: NodeId,
    }

    impl One {
        fn open(what: What, path: &Path) -> One {
            let (mut follow, files) = (Follow::default(), Files::default());
            let signals: Signals<Owned, crate::Panic> = Signals::new();
            let (cell, made) = follow.open(what, &path.to_string_lossy(), &files, |first| signals.cell(first));
            assert!(made, "an inotify is made");
            One { follow, files, cell }
        }

        /// The value after the changes made so far were seen, and how often it was new.
        fn settle(&mut self) -> (String, usize) {
            let mut news = 0;
            let mut quiet = 0;
            while quiet < 3 {
                let changes = self.follow.changes(&self.files);
                news += changes.values.len();
                quiet = if changes.values.is_empty() && changes.again_in.is_none() { quiet + 1 } else { 0 };
                std::thread::sleep(changes.again_in.unwrap_or(Duration::from_millis(5)));
            }
            (crate::interp::show_nested_of(&self.follow.targets[0].shown), news)
        }

        fn shows(&mut self, part: &str) {
            let (shown, _) = self.settle();
            assert!(shown.contains(part), "expected {part:?} in {shown}");
        }

        fn watches(&self) -> usize {
            self.follow.inotify.as_ref().map_or(0, |i| i.watches.len())
        }
    }

    #[test]
    fn a_file_is_followed_when_it_is_written_replaced_deleted_and_made_again() {
        let dir = scratch("file");
        let file = dir.join("choice");
        fs::write(&file, "one").expect("a file");
        let mut one = One::open(What::Text, &file);
        one.shows("\"one\"");
        fs::write(&file, "two").expect("written");
        one.shows("\"two\"");
        fs::write(dir.join("new"), "three").expect("a file beside it");
        fs::rename(dir.join("new"), &file).expect("replaced");
        one.shows("\"three\"");
        fs::remove_file(&file).expect("deleted");
        one.shows("there is no such file");
        fs::write(&file, "four").expect("made again");
        one.shows("\"four\"");
        fs::write(dir.join("other"), "x").expect("another file");
        assert_eq!(one.settle().1, 0, "another file is no change");
        fs::write(&file, "four").expect("the same text");
        assert_eq!(one.settle().1, 0, "the same text is no change");
    }

    #[test]
    fn directories_that_are_missing_moved_or_replaced_are_followed() {
        let dir = scratch("dirs");
        let file = dir.join("a/b/choice");
        let mut one = One::open(What::Text, &file);
        one.shows("there is no such file");
        fs::create_dir_all(dir.join("a/b")).expect("directories");
        fs::write(&file, "one").expect("a file");
        one.shows("\"one\"");
        fs::rename(dir.join("a"), dir.join("away")).expect("moved away");
        one.shows("there is no such file");
        fs::write(dir.join("away/b/choice"), "not here").expect("written elsewhere");
        fs::create_dir_all(dir.join("next/b")).expect("directories");
        fs::write(dir.join("next/b/choice"), "two").expect("a file");
        fs::rename(dir.join("next"), dir.join("a")).expect("moved in");
        one.shows("\"two\"");
        fs::remove_dir_all(dir.join("a")).expect("deleted");
        one.shows("there is no such file");
        fs::create_dir_all(dir.join("a/b")).expect("directories");
        fs::write(&file, "three").expect("a file");
        one.shows("\"three\"");
    }

    #[test]
    fn links_are_followed_to_where_they_point_now() {
        let dir = scratch("links");
        for (theme, color) in [("dark", "black"), ("light", "white")] {
            fs::create_dir_all(dir.join(theme)).expect("a directory");
            fs::write(dir.join(theme).join("colors"), color).expect("a file");
        }
        symlink("dark", dir.join("current")).expect("a link");
        symlink(dir.join("current/colors"), dir.join("colors")).expect("a link to a path with a link");
        let mut one = One::open(What::Text, &dir.join("colors"));
        one.shows("\"black\"");
        fs::write(dir.join("dark/colors"), "gray").expect("written behind the links");
        one.shows("\"gray\"");
        symlink("light", dir.join("next")).expect("a link");
        fs::rename(dir.join("next"), dir.join("current")).expect("the link is replaced");
        one.shows("\"white\"");
        fs::write(dir.join("dark/colors"), "no longer").expect("written");
        assert_eq!(one.settle().1, 0, "the old place no longer matters");
        symlink("circle", dir.join("circle")).expect("a link to itself");
        One::open(What::Text, &dir.join("circle")).shows("false");
    }

    #[test]
    fn a_directory_is_listed_by_name_and_followed() {
        let dir = scratch("list");
        let mut one = One::open(What::Entries, &dir.join("pictures"));
        one.shows("there is no such directory");
        fs::create_dir_all(dir.join("pictures/old")).expect("directories");
        fs::write(dir.join("pictures/b.png"), "").expect("a file");
        fs::write(dir.join("pictures/a.png"), "").expect("a file");
        let (shown, _) = one.settle();
        let at = |name: &str| shown.find(name).unwrap_or_else(|| panic!("{name} is in {shown}"));
        assert!(at("(\"a.png\", 0") < at("(\"b.png\", 0") && at("(\"b.png\", 0") < at("(\"old\", 1"), "{shown}");
        fs::rename(dir.join("pictures/a.png"), dir.join("pictures/z.png")).expect("renamed");
        one.shows("z.png");
        fs::remove_file(dir.join("pictures/b.png")).expect("deleted");
        assert!(!one.settle().0.contains("b.png"));
        One::open(What::Entries, &dir.join("pictures/z.png")).shows("it is not a directory");
    }

    #[test]
    fn many_changes_are_few_reads_and_a_released_source_ends_its_watches() {
        let dir = scratch("many");
        let mut one = One::open(What::Entries, &dir);
        let start = Instant::now();
        let mut news = 0;
        for n in 0..300 {
            fs::write(dir.join(format!("{n}")), "x").expect("a file");
            news += one.follow.changes(&one.files).values.len();
        }
        news += one.settle().1;
        let most = start.elapsed().as_millis() / REST.as_millis() + 1;
        assert!(news as u128 <= most, "{news} reads in {:?}", start.elapsed());
        one.shows("\"299\"");
        assert!(one.watches() > 0);
        assert!(one.follow.release(&[one.cell], &one.files), "none is left");
        assert_eq!((one.watches(), one.follow.waits()), (0, false));
    }
}
