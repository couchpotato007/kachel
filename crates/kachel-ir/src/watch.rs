//! The `.kl` and `.wgsl` files of a project, watched with inotify for hot reload (SPEC 10.6, ADR 0034, ADR 0079). The
//! watch covers the project directory and its subdirectories, except those whose name starts with a dot (such as
//! `.git`). It is a file descriptor that the event loop reads (`Runtime::watch_files`); reading never blocks.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{CString, OsStr};
use std::fs;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The events that change a file or the tree of directories.
const EVENTS: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO;

/// The events that tell a file was written, moved in, deleted or moved out (M7-12): a picture file that is read again
/// or that is missing.
const FILE_EVENTS: u32 = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_MOVED_FROM;

/// A file that changed: its path (the directory it was seen in, and its name), and the inotify bits of the change
/// (`IN_CLOSE_WRITE`, `IN_MOVED_TO`, `IN_DELETE` or `IN_MOVED_FROM`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEvent {
    pub path: PathBuf,
    pub mask: u32,
}

impl FileEvent {
    /// Whether the file was written or moved in, so that its content is there to be read.
    pub fn written(&self) -> bool {
        self.mask & (libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO) != 0
    }
}

/// The descriptor of an inotify. The kernel takes about 15 ms to close one that has watches, and a reload closes those of
/// the old generation while the user waits for the new one: a thread of its own closes it (#244). The event loop waits on
/// the same descriptor (`Arc`), not on a duplicate, so that the last owner is always this type.
pub(crate) struct InotifyFd(Option<OwnedFd>);

impl InotifyFd {
    pub fn new() -> io::Result<Arc<InotifyFd>> {
        // SAFETY: inotify_init1 takes flags only; a negative result is an error, handled below.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a new descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        Ok(Arc::new(InotifyFd(Some(fd))))
    }
}

impl AsFd for InotifyFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_ref().expect("the descriptor is there until the drop").as_fd()
    }
}

impl AsRawFd for InotifyFd {
    fn as_raw_fd(&self) -> RawFd {
        self.as_fd().as_raw_fd()
    }
}

impl Drop for InotifyFd {
    fn drop(&mut self) {
        let fd = self.0.take();
        // Without a thread the closure is dropped here, and the descriptor is closed with it.
        let _ = std::thread::Builder::new().name("inotify-close".into()).spawn(move || drop(fd));
    }
}

/// The inotify watches of a project directory, and of the directories of pictures outside it (`set_extra`).
pub struct FileWatch {
    fd: Arc<InotifyFd>,
    root: PathBuf,
    /// The directories whose watch failed, which were reported (W0010) once each.
    reported: HashSet<PathBuf>,
    /// The directory of each watch descriptor, to name the files of the events.
    dirs: HashMap<i32, PathBuf>,
    /// The watches of directories outside the project, by directory.
    extra: BTreeMap<PathBuf, i32>,
    /// The file events read since the last `take_files`.
    files: Vec<FileEvent>,
}

/// One record of an inotify read: the watch descriptor, the mask and the name of the file.
pub(crate) struct Record {
    pub wd: i32,
    pub mask: u32,
    pub name: Vec<u8>,
}

/// The records in `bytes`, as the kernel gives them.
pub(crate) fn records(bytes: &[u8]) -> Vec<Record> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 16 <= bytes.len() {
        let wd = i32::from_ne_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
        let mask = u32::from_ne_bytes(bytes[at + 4..at + 8].try_into().expect("four bytes"));
        let len = u32::from_ne_bytes(bytes[at + 12..at + 16].try_into().expect("four bytes")) as usize;
        let raw = &bytes[at + 16..(at + 16 + len).min(bytes.len())];
        let name = raw.split(|b| *b == 0).next().unwrap_or(&[]).to_vec();
        out.push(Record { wd, mask, name });
        at += 16 + len;
    }
    out
}

impl FileWatch {
    /// Watches `root` and its subdirectories. The error is the one of `inotify_init1`.
    pub fn new(root: &Path) -> io::Result<FileWatch> {
        let fd = InotifyFd::new()?;
        let mut watch = FileWatch {
            fd,
            root: root.to_path_buf(),
            reported: HashSet::new(),
            dirs: HashMap::new(),
            extra: BTreeMap::new(),
            files: Vec::new(),
        };
        watch.add_tree(root);
        Ok(watch)
    }

    /// The descriptor, which is readable when events wait (the event loop waits on it).
    pub(crate) fn fd(&self) -> Arc<InotifyFd> {
        Arc::clone(&self.fd)
    }

    /// Adds a watch to `dir` and to its subdirectories that are not hidden. A directory that cannot be watched is reported
    /// once (W0010) and the scan goes on; a directory that cannot be read is skipped.
    fn add_tree(&mut self, dir: &Path) {
        let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: `path` is a valid C string for the call; the descriptor is ours.
        let added = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), EVENTS) };
        if added < 0 {
            let err = io::Error::last_os_error();
            if self.reported.insert(dir.to_path_buf()) {
                crate::logged_eprintln!("warning[W0010]: hot reload cannot watch {}: {err}", dir.display());
            }
        } else {
            self.dirs.insert(added, dir.to_path_buf());
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let hidden = name.as_bytes().first() == Some(&b'.');
            if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                self.add_tree(&entry.path());
            }
        }
    }

    /// Reads the events that are waiting. True if a `.kl` or `.wgsl` file changed, or a directory was made or removed
    /// (its watch is then added, so that the files in it are seen too). The files that were written, moved, or deleted
    /// are kept for `take_files`, whatever their name.
    pub fn read_changes(&mut self) -> bool {
        let mut changed = false;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: the buffer is valid for `buf.len()` bytes; the descriptor is ours.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            let bytes = &buf[..n as usize];
            changed |= is_change(bytes);
            self.note_files(bytes);
        }
        if changed {
            let root = self.root.clone();
            self.add_tree(&root);
        }
        changed
    }

    /// Keeps the file events of `bytes`: the files (not the directories) that were written, moved or deleted.
    fn note_files(&mut self, bytes: &[u8]) {
        for record in records(bytes) {
            if record.mask & libc::IN_ISDIR != 0 || record.name.is_empty() || record.mask & FILE_EVENTS == 0 {
                continue;
            }
            let Some(dir) = self.dirs.get(&record.wd) else {
                continue;
            };
            let path = dir.join(OsStr::from_bytes(&record.name));
            self.files.push(FileEvent { path, mask: record.mask & FILE_EVENTS });
        }
    }

    /// The file events read since the last call, in the order they came.
    pub fn take_files(&mut self) -> Vec<FileEvent> {
        std::mem::take(&mut self.files)
    }

    /// Watches the directories `dirs` that the project watch does not cover (they are outside the project, or
    /// hidden), and stops watching those that are no longer in it (M7-12): the directories of the computed pictures that
    /// are shown.
    pub fn set_extra(&mut self, dirs: &BTreeSet<PathBuf>) {
        let watched = |dir: &PathBuf| self.dirs.values().any(|seen| seen == dir) && !self.extra.contains_key(dir);
        let wanted: Vec<PathBuf> = dirs.iter().filter(|dir| !watched(dir)).cloned().collect();
        let stale: Vec<PathBuf> = self.extra.keys().filter(|dir| !wanted.contains(dir)).cloned().collect();
        for dir in stale {
            if let Some(wd) = self.extra.remove(&dir) {
                // SAFETY: the descriptor and the watch descriptor are ours.
                unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), wd) };
                self.dirs.remove(&wd);
            }
        }
        for dir in wanted {
            if self.extra.contains_key(&dir) {
                continue;
            }
            let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: as in `add_tree`: the path is a valid C string for the call, and the descriptor is ours.
            let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), EVENTS) };
            // A directory that is watched under another spelling gives the same descriptor: it stays the project's.
            if wd >= 0 && !self.dirs.contains_key(&wd) {
                self.dirs.insert(wd, dir.clone());
                self.extra.insert(dir, wd);
            }
        }
    }
}

/// The files of a program that differ from the texts it was compiled from, as file events: a file whose text is not the
/// one it was compiled from was written, and one that cannot be read any more is gone (#265). A watch that starts after
/// the compile does not see the saves made before it, so these are the changes it starts with.
pub(crate) fn changed_since(compiled: &[(PathBuf, String)]) -> Vec<FileEvent> {
    compiled
        .iter()
        .filter_map(|(path, text)| match fs::read_to_string(path) {
            Ok(now) if now == *text => None,
            Ok(_) => Some(FileEvent { path: path.clone(), mask: libc::IN_CLOSE_WRITE }),
            Err(_) => Some(FileEvent { path: path.clone(), mask: libc::IN_DELETE }),
        })
        .collect()
}

/// Whether the inotify records in `bytes` are a change: a `.kl` or `.wgsl` file, a directory made or removed, or an
/// overflow of the queue (events were lost, so the project is checked again).
fn is_change(bytes: &[u8]) -> bool {
    let structural = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO;
    records(bytes).iter().any(|record| {
        let is_dir = record.mask & libc::IN_ISDIR != 0;
        record.name.ends_with(b".kl")
            || record.name.ends_with(b".wgsl")
            || (is_dir && record.mask & structural != 0)
            || record.mask & libc::IN_Q_OVERFLOW != 0
    })
}

impl AsFd for FileWatch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Polls `watch` until it reports a change, for at most two seconds.
    fn changed_within_two_seconds(watch: &mut FileWatch) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if watch.read_changes() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn the_last_owner_of_the_descriptor_closes_it() {
        // The write end of a pipe in place of an inotify: the read end sees the end once it is closed.
        let (mut reader, writer) = std::io::pipe().expect("a pipe");
        let watch = Arc::new(InotifyFd(Some(writer.into())));
        let of_the_loop = Arc::clone(&watch);
        drop(watch);
        // SAFETY: a query of a descriptor that `of_the_loop` keeps open.
        assert!(unsafe { libc::fcntl(of_the_loop.as_raw_fd(), libc::F_GETFD) } >= 0);
        drop(of_the_loop);
        // Blocks until the thread has closed the write end.
        assert_eq!(std::io::Read::read(&mut reader, &mut [0; 1]).expect("the pipe is read"), 0);
    }

    #[test]
    fn a_kl_file_change_is_seen_and_other_files_are_not() {
        let dir = std::env::temp_dir().join(format!("kachel-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).expect("a project directory");
        let mut watch = FileWatch::new(&dir).expect("inotify starts");

        fs::write(dir.join("notes.txt"), "not a program").expect("a text file");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!watch.read_changes(), "a text file is not a change");

        fs::write(dir.join("sub").join("main.kl"), "pub fn main() end").expect("a program file");
        assert!(changed_within_two_seconds(&mut watch), "a .kl file in a subdirectory is a change");
        fs::remove_dir_all(&dir).expect("the test directory is removed");
    }

    #[test]
    fn a_wgsl_file_change_is_seen_like_a_kl_file() {
        let dir = std::env::temp_dir().join(format!("kachel-watch-wgsl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).expect("a project directory");
        let mut watch = FileWatch::new(&dir).expect("inotify starts");

        fs::write(dir.join("sub").join("gloss.wgsl"), "fn paint(in: Input) -> vec4f { return vec4f(1.0); }")
            .expect("a shader file");
        assert!(changed_within_two_seconds(&mut watch), "a .wgsl file in a subdirectory is a change");
        fs::remove_dir_all(&dir).expect("the test directory is removed");
    }

    #[test]
    fn a_queue_overflow_counts_as_a_change() {
        // One inotify record without a name: watch descriptor -1, the overflow mask, cookie 0, length 0.
        let mut record = Vec::new();
        record.extend_from_slice(&(-1i32).to_ne_bytes());
        record.extend_from_slice(&libc::IN_Q_OVERFLOW.to_ne_bytes());
        record.extend_from_slice(&0u32.to_ne_bytes());
        record.extend_from_slice(&0u32.to_ne_bytes());
        assert!(is_change(&record), "lost events mean the project is checked again");
    }

    #[test]
    fn a_directory_that_cannot_be_watched_is_reported_once() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("kachel-watch-locked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let locked = dir.join("locked");
        fs::create_dir_all(&locked).expect("a project directory");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("the directory is locked");
        let mut watch = FileWatch::new(&dir).expect("inotify starts");
        assert!(watch.reported.contains(&locked), "the locked directory is reported");
        assert_eq!(watch.reported.len(), 1);
        watch.add_tree(&dir);
        assert_eq!(watch.reported.len(), 1, "a later scan does not report it again");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("the directory is unlocked");
        fs::remove_dir_all(&dir).expect("the test directory is removed");
    }
}
