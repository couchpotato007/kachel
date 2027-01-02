//! Memory the process gives back after it has compiled a shell's program (ADR 0058). Linux only in effect: the calls are
//! `madvise(MADV_PAGEOUT)` on the executable's clean read-only mappings and `malloc_trim(0)`. A failure of either changes
//! memory, not behaviour, so it is ignored.

/// The address ranges `[start, end)` of the mappings of `exe` that are clean and read-only, from the text of
/// `/proc/self/smaps` (`smaps`). A mapping starts with a header line in the layout of `/proc/self/maps`
/// (`start-end perms offset dev inode path`), followed by `Key: value kB` lines. The path must equal `exe`. A range is
/// returned when its perms are `r-xp` or `r--p` and its `Private_Dirty` is `0 kB`; a mapping without a `Private_Dirty`
/// line is left out. `rw-p` is never returned.
///
/// Why `Private_Dirty`: a `r--p` mapping with dirty pages is RELRO, relocated at startup. Its pages are anonymous copies,
/// and `MADV_PAGEOUT` would write them to swap. Clean pages are dropped and read back from the file.
pub fn clean_executable_ranges(smaps: &str, exe: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    // The range of the mapping being read, when its header is a candidate, and whether its `Private_Dirty` said 0 kB.
    let mut current: Option<(usize, usize)> = None;
    let mut clean = false;
    for line in smaps.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        if first.contains('-') {
            if let (Some(range), true) = (current, clean) {
                ranges.push(range);
            }
            current = parse_header(line, exe);
            clean = false;
        } else if let (Some(value), Some(_)) = (line.strip_prefix("Private_Dirty:"), current) {
            clean = value.split_whitespace().next() == Some("0");
        }
    }
    if let (Some(range), true) = (current, clean) {
        ranges.push(range);
    }
    ranges
}

/// The range of a header line whose path is `exe` and whose perms are `r-xp` or `r--p`.
fn parse_header(line: &str, exe: &str) -> Option<(usize, usize)> {
    let mut fields = line.splitn(6, ' ');
    let range = fields.next()?;
    let perms = fields.next()?;
    let _offset = fields.next()?;
    let _dev = fields.next()?;
    let _inode = fields.next()?;
    let path = fields.next()?.trim_start();
    if path != exe || (perms != "r-xp" && perms != "r--p") {
        return None;
    }
    let (start, end) = range.split_once('-')?;
    Some((usize::from_str_radix(start, 16).ok()?, usize::from_str_radix(end, 16).ok()?))
}

/// Gives back what the process no longer needs after compiling a shell's program (ADR 0058, points 1 and 2): the resident
/// pages of the executable, which the idle loop faults back in when it uses them, and the free heap of the calling
/// thread's arenas. It is called on the thread that compiled. Failures are ignored: they change memory, not behaviour.
pub fn release_startup_memory() {
    release_executable_pages();
    trim_heap();
}

/// Asks the kernel to page out the executable's clean read-only mappings (`MADV_PAGEOUT`), see
/// `clean_executable_ranges`. Clean file pages only: they come back on the next access.
#[cfg(target_os = "linux")]
fn release_executable_pages() {
    let (Ok(exe), Ok(smaps)) = (std::fs::read_link("/proc/self/exe"), std::fs::read_to_string("/proc/self/smaps"))
    else {
        return;
    };
    let Some(exe) = exe.to_str() else { return };
    for (start, end) in clean_executable_ranges(&smaps, exe) {
        // SAFETY: `[start, end)` is a mapping of this process's executable, read from /proc/self/maps just now. MADV_PAGEOUT
        // does not unmap or change the mapping; it only evicts clean file-backed pages, which are read back from the file.
        unsafe {
            libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_PAGEOUT);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn release_executable_pages() {}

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
    use super::clean_executable_ranges;

    const SMAPS: &str = "\
55d1c2a00000-55d1c2a01000 r--p 00000000 08:01 1234                       /home/dev/bin/kachel
Size:                  4 kB
Private_Dirty:         0 kB
55d1c2a01000-55d1c2b40000 r-xp 00001000 08:01 1234                       /home/dev/bin/kachel
Size:               1276 kB
Private_Dirty:         0 kB
55d1c2b40000-55d1c2b70000 rw-p 00140000 08:01 1234                       /home/dev/bin/kachel
Size:                192 kB
Private_Dirty:       192 kB
55d1c3000000-55d1c3021000 rw-p 00000000 00:00 0                          [heap]
Size:                132 kB
Private_Dirty:         0 kB
7f1f20000000-7f1f20010000 r-xp 00000000 08:01 99                         /nix/store/abc-glibc/lib/libc.so.6
Size:                 64 kB
Private_Dirty:         0 kB
7fff00000000-7fff00020000 r-xp 00000000 00:00 0                          [vdso]
Size:                128 kB
Private_Dirty:         0 kB
";

    #[test]
    fn picks_only_the_clean_read_only_mappings_of_the_executable() {
        assert_eq!(
            clean_executable_ranges(SMAPS, "/home/dev/bin/kachel"),
            vec![(0x55d1c2a00000, 0x55d1c2a01000), (0x55d1c2a01000, 0x55d1c2b40000)]
        );
    }

    #[test]
    fn another_path_has_no_ranges() {
        assert_eq!(clean_executable_ranges(SMAPS, "/home/dev/bin/other"), vec![]);
    }

    #[test]
    fn a_path_that_only_shares_a_prefix_does_not_match() {
        assert_eq!(clean_executable_ranges(SMAPS, "/home/dev/bin/kach"), vec![]);
    }

    #[test]
    fn several_executable_mappings_are_all_returned() {
        let smaps = "\
400000-401000 r-xp 00000000 08:01 1 /x/kachel
Private_Dirty:         0 kB
500000-501000 r-xp 00000000 08:01 1 /x/kachel
Private_Dirty:         0 kB
";
        assert_eq!(clean_executable_ranges(smaps, "/x/kachel"), vec![(0x400000, 0x401000), (0x500000, 0x501000)]);
    }

    #[test]
    fn a_clean_read_only_data_mapping_is_returned() {
        let smaps = "\
400000-401000 r--p 00000000 08:01 1 /x/kachel
Private_Dirty:         0 kB
";
        assert_eq!(clean_executable_ranges(smaps, "/x/kachel"), vec![(0x400000, 0x401000)]);
    }

    #[test]
    fn a_read_only_mapping_with_dirty_pages_is_not_returned() {
        let smaps = "\
400000-401000 r--p 00000000 08:01 1 /x/kachel
Private_Dirty:         8 kB
";
        assert_eq!(clean_executable_ranges(smaps, "/x/kachel"), vec![]);
    }

    #[test]
    fn a_writable_mapping_is_never_returned_even_when_clean() {
        let smaps = "\
400000-401000 rw-p 00000000 08:01 1 /x/kachel
Private_Dirty:         0 kB
";
        assert_eq!(clean_executable_ranges(smaps, "/x/kachel"), vec![]);
    }

    #[test]
    fn a_header_without_a_private_dirty_line_is_not_returned() {
        let smaps = "\
400000-401000 r-xp 00000000 08:01 1 /x/kachel
Size:                  4 kB
";
        assert_eq!(clean_executable_ranges(smaps, "/x/kachel"), vec![]);
    }

    #[test]
    fn each_mapping_is_judged_by_its_own_lines() {
        let smaps = "\
400000-401000 r-xp 00000000 08:01 1 /x/kachel
Private_Dirty:         4 kB
500000-501000 r--p 00000000 08:01 1 /x/kachel
Private_Dirty:         0 kB
600000-601000 r-xp 00000000 08:01 1 /x/kachel
";
        assert_eq!(clean_executable_ranges(smaps, "/x/kachel"), vec![(0x500000, 0x501000)]);
    }

    #[test]
    fn empty_or_malformed_text_has_no_ranges() {
        assert_eq!(clean_executable_ranges("", "/x/kachel"), vec![]);
        assert_eq!(clean_executable_ranges("garbage\n400000 r-xp", "/x/kachel"), vec![]);
        assert_eq!(clean_executable_ranges("Private_Dirty: 0 kB\n", "/x/kachel"), vec![]);
    }
}
