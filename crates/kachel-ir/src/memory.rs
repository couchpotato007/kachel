//! Memory the process gives back after it has compiled a shell's program (ADR 0058). Linux only in effect: the calls are
//! `madvise(MADV_PAGEOUT)` on the executable's text and `malloc_trim(0)`. A failure of either changes memory, not behaviour,
//! so it is ignored.

/// The address ranges `[start, end)` of the mappings of `exe` that are readable and executable, from the text of
/// `/proc/self/maps` (`maps`). A line is `start-end perms offset dev inode path`; the path is the rest of the line after
/// the inode, and it must equal `exe`. Other lines (anonymous, shared libraries, the heap) are left out.
pub fn executable_ranges(maps: &str, exe: &str) -> Vec<(usize, usize)> {
    maps.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(6, ' ');
            let range = fields.next()?;
            let perms = fields.next()?;
            let _offset = fields.next()?;
            let _dev = fields.next()?;
            let _inode = fields.next()?;
            let path = fields.next()?.trim_start();
            if perms != "r-xp" || path != exe {
                return None;
            }
            let (start, end) = range.split_once('-')?;
            Some((usize::from_str_radix(start, 16).ok()?, usize::from_str_radix(end, 16).ok()?))
        })
        .collect()
}

/// Gives back what the process no longer needs after compiling a shell's program (ADR 0058, points 1 and 2): the resident
/// pages of the executable's text, which the idle loop faults back in when it uses them, and the free heap of the calling
/// thread's arenas. It is called on the thread that compiled. Failures are ignored: they change memory, not behaviour.
pub fn release_startup_memory() {
    release_text_pages();
    trim_heap();
}

/// Asks the kernel to page out the executable's readable and executable mappings (`MADV_PAGEOUT`). Clean file pages only:
/// they come back on the next access.
#[cfg(target_os = "linux")]
fn release_text_pages() {
    let (Ok(exe), Ok(maps)) = (std::fs::read_link("/proc/self/exe"), std::fs::read_to_string("/proc/self/maps")) else {
        return;
    };
    let Some(exe) = exe.to_str() else { return };
    for (start, end) in executable_ranges(&maps, exe) {
        // SAFETY: `[start, end)` is a mapping of this process's executable, read from /proc/self/maps just now. MADV_PAGEOUT
        // does not unmap or change the mapping; it only evicts clean file-backed pages, which are read back from the file.
        unsafe {
            libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_PAGEOUT);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn release_text_pages() {}

/// Returns the free memory of the heap to the system (`malloc_trim`). glibc only: other C libraries have no such call.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_heap() {
    // SAFETY: `malloc_trim` takes no pointers and is safe to call from any thread; it only releases free heap memory.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_heap() {}

#[cfg(test)]
mod tests {
    use super::executable_ranges;

    const MAPS: &str = "\
55d1c2a00000-55d1c2a01000 r--p 00000000 08:01 1234                       /home/dev/bin/kachel
55d1c2a01000-55d1c2b40000 r-xp 00001000 08:01 1234                       /home/dev/bin/kachel
55d1c2b40000-55d1c2b70000 rw-p 00140000 08:01 1234                       /home/dev/bin/kachel
55d1c3000000-55d1c3021000 rw-p 00000000 00:00 0                          [heap]
7f1f20000000-7f1f20010000 r-xp 00000000 08:01 99                         /nix/store/abc-glibc/lib/libc.so.6
7fff00000000-7fff00020000 r-xp 00000000 00:00 0                          [vdso]
";

    #[test]
    fn picks_only_the_executable_mapping_that_is_readable_and_executable() {
        assert_eq!(executable_ranges(MAPS, "/home/dev/bin/kachel"), vec![(0x55d1c2a01000, 0x55d1c2b40000)]);
    }

    #[test]
    fn another_path_has_no_ranges() {
        assert_eq!(executable_ranges(MAPS, "/home/dev/bin/other"), vec![]);
    }

    #[test]
    fn a_path_that_only_shares_a_prefix_does_not_match() {
        assert_eq!(executable_ranges(MAPS, "/home/dev/bin/kach"), vec![]);
    }

    #[test]
    fn several_executable_mappings_are_all_returned() {
        let maps = "\
400000-401000 r-xp 00000000 08:01 1 /x/kachel
500000-501000 r-xp 00000000 08:01 1 /x/kachel
";
        assert_eq!(executable_ranges(maps, "/x/kachel"), vec![(0x400000, 0x401000), (0x500000, 0x501000)]);
    }

    #[test]
    fn empty_or_malformed_text_has_no_ranges() {
        assert_eq!(executable_ranges("", "/x/kachel"), vec![]);
        assert_eq!(executable_ranges("garbage\n400000 r-xp", "/x/kachel"), vec![]);
    }
}
