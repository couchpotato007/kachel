//! The zone of the system for a real clock (ADR 0025, amended for M17): a program that shows `time.format` follows the file
//! that names the zone (`/etc/localtime`), so that a change of the system's zone reaches every shown time without a restart.
//! The file is watched with the inotify code of `follow.rs`: its path is followed over its links, as a source of `std/fs`
//! is. The watch only tells that something changed; the zone itself is read by `time::zone_of_clock`.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::follow::{interests, Inotify, Interests, Matters, What, ENTRY_EVENTS, SELF_EVENTS};
use crate::watch::InotifyFd;

/// The watch of the path that names the zone: the directories on its way, and the entries that decide where the way goes.
pub(crate) struct ZoneWatch {
    path: PathBuf,
    inotify: Inotify,
    interests: Interests,
    /// The directories whose watch failed, which were reported (W0010) once each.
    reported: HashSet<PathBuf>,
}

impl ZoneWatch {
    /// Watches `path` (the file that names the zone). The error is the one of `inotify_init1`.
    pub(crate) fn new(path: PathBuf) -> io::Result<ZoneWatch> {
        let mut watch = ZoneWatch {
            path,
            inotify: Inotify::new("kachel/time")?,
            interests: Interests::new(),
            reported: HashSet::new(),
        };
        watch.aim();
        Ok(watch)
    }

    /// The descriptor, which is readable when events wait (the event loop waits on it).
    pub(crate) fn descriptor(&self) -> Arc<InotifyFd> {
        self.inotify.descriptor()
    }

    /// Reads the events that wait, and tells whether one of them is about the path: a change of an entry that the path
    /// follows, or of a directory on its way. The watches then follow the path as it is now. Never blocks.
    pub(crate) fn changed(&mut self) -> bool {
        let mut changed = false;
        for record in self.inotify.read() {
            if record.mask & libc::IN_Q_OVERFLOW != 0 {
                // Events were lost: the zone is read again.
                changed = true;
                continue;
            }
            let Some(dir) = self.inotify.dirs.get(&record.wd).cloned() else {
                continue;
            };
            if record.mask & (SELF_EVENTS | libc::IN_IGNORED | libc::IN_UNMOUNT) != 0 {
                self.inotify.forget_below(&dir);
                changed = true;
                continue;
            }
            let name = OsStr::from_bytes(&record.name);
            changed |= self.interests.iter().any(|(at, matters)| {
                *at == dir
                    && match matters {
                        Matters::Entry(entry) => entry == name,
                        Matters::All => true,
                        Matters::Stays => false,
                    }
            });
        }
        if changed {
            self.aim();
        }
        changed
    }

    /// Brings the interests and the watches in line with the path as it is on the disk now.
    fn aim(&mut self) {
        // A directory can appear between the look and its watch, so the interests are read until they are the same twice.
        for _ in 0..8 {
            let next = interests(&self.path, What::Text);
            let same = next == self.interests;
            self.interests = next;
            if same {
                break;
            }
        }
        let mut wanted: BTreeMap<&Path, u32> = BTreeMap::new();
        for (dir, matters) in &self.interests {
            let entries = if *matters == Matters::Stays { 0 } else { ENTRY_EVENTS };
            *wanted.entry(dir.as_path()).or_default() |= SELF_EVENTS | entries;
        }
        self.inotify.set(&wanted, &mut self.reported);
    }
}
