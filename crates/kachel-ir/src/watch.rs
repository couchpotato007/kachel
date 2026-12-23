//! The `.kl` and `.wgsl` files of a project, watched with inotify for hot reload (SPEC 10.6, ADR 0034, ADR 0079). The
//! watch covers the project directory and its subdirectories, except those whose name starts with a dot (such as
//! `.git`). It is a file descriptor that the event loop reads (`Runtime::watch_files`); reading never blocks.

use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The events that change a file or the tree of directories.
const EVENTS: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO;

/// The inotify watches of a project directory.
pub struct FileWatch {
    fd: OwnedFd,
    root: PathBuf,
    /// The directories whose watch failed, which were reported (W0010) once each.
    reported: HashSet<PathBuf>,
}

impl FileWatch {
    /// Watches `root` and its subdirectories. The error is the one of `inotify_init1`.
    pub fn new(root: &Path) -> io::Result<FileWatch> {
        // SAFETY: inotify_init1 takes flags only; a negative result is an error, handled below.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a new descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut watch = FileWatch { fd, root: root.to_path_buf(), reported: HashSet::new() };
        watch.add_tree(root);
        Ok(watch)
    }

    /// A duplicate of the descriptor, which is readable when events wait (the event loop waits on it).
    pub fn try_clone_fd(&self) -> io::Result<OwnedFd> {
        self.fd.try_clone()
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
    /// (its watch is then added, so that the files in it are seen too).
    pub fn read_changes(&mut self) -> bool {
        let mut changed = false;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: the buffer is valid for `buf.len()` bytes; the descriptor is ours.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            changed |= is_change(&buf[..n as usize]);
        }
        if changed {
            let root = self.root.clone();
            self.add_tree(&root);
        }
        changed
    }
}

/// Whether the inotify records in `bytes` are a change: a `.kl` or `.wgsl` file, a directory made or removed, or an
/// overflow of the queue (events were lost, so the project is checked again).
fn is_change(bytes: &[u8]) -> bool {
    let structural = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO;
    let mut changed = false;
    let mut at = 0;
    while at + 16 <= bytes.len() {
        let mask = u32::from_ne_bytes(bytes[at + 4..at + 8].try_into().expect("four bytes"));
        let len = u32::from_ne_bytes(bytes[at + 12..at + 16].try_into().expect("four bytes")) as usize;
        let name = &bytes[at + 16..(at + 16 + len).min(bytes.len())];
        let name = name.split(|b| *b == 0).next().unwrap_or(&[]);
        let is_dir = mask & libc::IN_ISDIR != 0;
        if name.ends_with(b".kl")
            || name.ends_with(b".wgsl")
            || (is_dir && mask & structural != 0)
            || mask & libc::IN_Q_OVERFLOW != 0
        {
            changed = true;
        }
        at += 16 + len;
    }
    changed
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
