//! The space of the disks (ADR 0121, #345): the real file systems of `/proc/self/mountinfo`, each with its `statvfs`. Only a
//! device under `/dev/`, a zfs or btrfs pool, and a network file system are disks; a mount of another device is left out, and
//! so is a mount under `/nix/store`. A second mount of the same source keeps its shortest path.
//!
//! A `statvfs` of a hung network disk must not hold up anything: each call runs on a worker of its own, the answers wait at
//! most one second in all, and a disk whose call still hangs is not asked again until that call ends.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long the answers of one reading may take in all.
pub const LIMIT: Duration = Duration::from_secs(1);

/// A mount of a real file system: its mount point, its source (the device) and its file system type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub path: String,
    pub device: String,
    pub kind: String,
}

/// The space of a file system in bytes: the total, the used and the space that a user may still use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub total: i64,
    pub used: i64,
    pub available: i64,
}

/// One disk: a mount with its space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub path: String,
    pub device: String,
    pub kind: String,
    pub total: i64,
    pub used: i64,
    pub available: i64,
}

/// The mount points whose call is still running: a disk in here is not asked again.
pub type Busy = Arc<Mutex<HashSet<String>>>;

/// The call of `statvfs` for one mount point; None when it fails.
pub type Stat = Arc<dyn Fn(&str) -> Option<Space> + Send + Sync>;

/// The real file systems of the mount table `dir/self/mountinfo` (`dir` is `/proc`, or the stand-in of the tests); None when the
/// file is missing.
pub fn read_mounts(proc_dir: &Path) -> Option<Vec<Mount>> {
    std::fs::read_to_string(proc_dir.join("self/mountinfo")).ok().map(|text| parse_mountinfo(&text))
}

/// The real file systems of `/proc/self/mountinfo` text: one mount per source (the shortest path), sorted by path. The
/// fields are those of `proc(5)`: the mount point is the fifth, and the file system type and the source come after the
/// separator `-`.
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    let mut mounts: Vec<Mount> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(separator) = fields.iter().skip(6).position(|f| *f == "-").map(|i| i + 6) else {
            continue;
        };
        let (Some(path), Some(kind), Some(device)) =
            (fields.get(4), fields.get(separator + 1), fields.get(separator + 2))
        else {
            continue;
        };
        let path = unescape(path);
        if path == "/nix/store" || path.starts_with("/nix/store/") || !is_real(kind, device) {
            continue;
        }
        let mount = Mount { path, device: device.to_string(), kind: kind.to_string() };
        match mounts.iter_mut().find(|m| m.device == mount.device) {
            Some(known) if mount.path.len() < known.path.len() => *known = mount,
            Some(_) => {}
            None => mounts.push(mount),
        }
    }
    mounts.sort_by(|a, b| a.path.cmp(&b.path));
    mounts
}

/// Whether a mount of `kind` from `device` is a disk: a device under `/dev/`, a zfs or btrfs pool, or a network file system. An
/// image (squashfs, erofs, iso9660) is always full and is none, also on a loop device.
pub fn is_real(kind: &str, device: &str) -> bool {
    if matches!(kind, "squashfs" | "erofs" | "iso9660") {
        return false;
    }
    device.starts_with("/dev/") || matches!(kind, "zfs" | "btrfs" | "nfs" | "nfs4" | "cifs" | "smb3")
}

/// The mount table's escapes: a space, a tab, a newline and a backslash are written in octal (`\040`).
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes.get(i + 1..i + 4).filter(|_| bytes[i] == b'\\').and_then(|d| {
            let d = std::str::from_utf8(d).ok()?;
            u8::from_str_radix(d, 8).ok()
        });
        match octal {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The space of each mount, in the order of `mounts`. A call that hangs past `LIMIT` leaves its disk out, and so does a disk
/// whose call still runs from an earlier reading (`busy`).
pub fn read_disks(mounts: &[Mount], busy: &Busy, stat: &Stat) -> Vec<Disk> {
    let (sender, answers) = mpsc::channel::<(String, Option<Space>)>();
    let mut asked = 0;
    for mount in mounts {
        {
            let mut busy = busy.lock().expect("the busy set");
            if busy.contains(&mount.path) {
                continue;
            }
            busy.insert(mount.path.clone());
        }
        asked += 1;
        let (sender, busy, stat, path) = (sender.clone(), Arc::clone(busy), Arc::clone(stat), mount.path.clone());
        thread::spawn(move || {
            let space = stat(&path);
            busy.lock().expect("the busy set").remove(&path);
            let _ = sender.send((path, space));
        });
    }
    drop(sender);
    let mut spaces: HashMap<String, Space> = HashMap::new();
    let until = Instant::now() + LIMIT;
    for _ in 0..asked {
        let remaining = until.saturating_duration_since(Instant::now());
        match answers.recv_timeout(remaining) {
            Ok((path, Some(space))) => {
                spaces.insert(path, space);
            }
            Ok((_, None)) => {}
            Err(_) => break,
        }
    }
    mounts
        .iter()
        .filter_map(|m| {
            let space = spaces.get(&m.path)?;
            Some(Disk {
                path: m.path.clone(),
                device: m.device.clone(),
                kind: m.kind.clone(),
                total: space.total,
                used: space.used,
                available: space.available,
            })
        })
        .collect()
}

/// The call of `statvfs` for `path`: the sizes in bytes (the fragment size times the blocks). None when the call fails.
pub fn statvfs(path: &str) -> Option<Space> {
    let c_path = CString::new(path).ok()?;
    // SAFETY: a zeroed `statvfs` is a valid output buffer; the call writes it, and the path is a valid C string.
    let mut buf: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: the pointers are valid for the call, which only writes into `buf`.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut buf) } != 0 {
        return None;
    }
    let unit = buf.f_frsize as u64;
    let total = (buf.f_blocks as u64).checked_mul(unit)?;
    let free = (buf.f_bfree as u64).checked_mul(unit)?;
    let available = (buf.f_bavail as u64).checked_mul(unit)?;
    Some(Space {
        total: i64::try_from(total).ok()?,
        used: i64::try_from(total.saturating_sub(free)).ok()?,
        available: i64::try_from(available).ok()?,
    })
}

/// The busy set of a run: empty, and shared by the readings of the thread.
pub fn new_busy() -> Busy {
    Arc::new(Mutex::new(HashSet::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MOUNTINFO: &str = "\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
23 22 0:5 / /dev rw,nosuid shared:2 - devtmpfs udev rw
24 22 0:6 / /tmp rw shared:3 - tmpfs tmpfs rw
25 22 259:2 /@home /home rw shared:4 - btrfs /dev/nvme0n1p2 rw
26 22 259:2 /nix/store /nix/store ro shared:5 - ext4 /dev/nvme0n1p2 ro
27 22 0:40 / /var/lib/x\\040y rw - fuse.portal portal rw
28 22 0:41 / /mnt/share rw - nfs4 server:/export rw
29 22 0:42 / /run/overlay rw - overlay overlay rw
30 22 259:3 / /media/data rw - vfat /dev/sdb1 rw
31 22 0:43 / /mnt/again rw - ext4 /dev/sdb1 rw
32 22 7:0 / /snap/core ro - squashfs /dev/loop0 ro
";

    #[test]
    fn the_real_file_systems_are_the_disks_with_the_shortest_path_per_device() {
        let mounts = parse_mountinfo(MOUNTINFO);
        let paths: Vec<(&str, &str, &str)> =
            mounts.iter().map(|m| (m.path.as_str(), m.device.as_str(), m.kind.as_str())).collect();
        assert_eq!(
            paths,
            vec![
                ("/", "/dev/nvme0n1p2", "ext4"),
                ("/mnt/again", "/dev/sdb1", "ext4"),
                ("/mnt/share", "server:/export", "nfs4"),
            ],
            "tmpfs, devtmpfs, fuse, overlay, an image on a loop device and /nix/store are left out; /home is the same device as /, and the shorter /mnt/again is the same as /media/data"
        );
    }

    #[test]
    fn an_escape_in_a_mount_point_is_read_back() {
        assert_eq!(unescape("/var/lib/x\\040y"), "/var/lib/x y");
        assert_eq!(unescape("/plain"), "/plain");
    }

    fn mount(path: &str) -> Mount {
        Mount { path: path.to_string(), device: format!("/dev{path}"), kind: "ext4".to_string() }
    }

    fn space(total: i64) -> Space {
        Space { total, used: total / 2, available: total / 4 }
    }

    #[test]
    fn a_hung_disk_is_left_out_and_the_others_are_read_within_the_limit() {
        let stat: Stat = Arc::new(|path: &str| {
            if path == "/hung" {
                // A call that does not end in this test; its worker stays until the test ends.
                thread::sleep(Duration::from_secs(5));
                None
            } else {
                Some(space(100))
            }
        });
        let busy = new_busy();
        let started = Instant::now();
        let disks = read_disks(&[mount("/"), mount("/hung")], &busy, &stat);
        assert!(started.elapsed() < Duration::from_millis(2500), "the answers wait one second in all");
        assert_eq!(disks.len(), 1);
        assert_eq!((disks[0].path.as_str(), disks[0].total, disks[0].used, disks[0].available), ("/", 100, 50, 25));
        assert!(busy.lock().unwrap().contains("/hung"), "the hung call is still running");
    }

    #[test]
    fn a_disk_whose_call_still_hangs_is_not_asked_again() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&asked);
        let stat: Stat = Arc::new(move |path: &str| {
            if path == "/hung" {
                counter.fetch_add(1, Ordering::SeqCst);
                thread::sleep(Duration::from_secs(3));
            }
            Some(space(10))
        });
        let busy = new_busy();
        let first = read_disks(&[mount("/hung")], &busy, &stat);
        assert!(first.is_empty());
        let second = read_disks(&[mount("/hung")], &busy, &stat);
        assert!(second.is_empty(), "still busy: left out without a call");
        assert_eq!(asked.load(Ordering::SeqCst), 1, "the second reading did not ask");
    }

    #[test]
    fn a_call_that_fails_leaves_its_disk_out() {
        let stat: Stat = Arc::new(|_: &str| None);
        assert!(read_disks(&[mount("/")], &new_busy(), &stat).is_empty());
    }

    #[test]
    fn statvfs_of_the_root_is_a_real_space() {
        let space = statvfs("/").expect("the root has a space");
        assert!(space.total > 0 && space.used >= 0 && space.available <= space.total);
    }
}
