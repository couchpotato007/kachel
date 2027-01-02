//! The kernel's counters of the processor (`/proc/stat`) and the memory (`/proc/meminfo`), read and turned into the values of
//! `kachel/system` (ADR 0121, #344). A file that is missing or broken gives None; nothing is printed. Idle time includes
//! `iowait`; `guest` is part of `user` already, so the total is the sum of the first eight fields of each line.

use std::fs;
use std::path::Path;

/// The counters of one line of `/proc/stat`: the time that was idle (`idle` and `iowait`) and the whole time, in clock ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticks {
    pub idle: u64,
    pub total: u64,
}

/// The counters of the processor: the whole (`cpu` line) and one entry per online core, in the kernel's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counters {
    pub all: Ticks,
    pub cores: Vec<Ticks>,
}

/// The processor's load from 0.0 to 1.0, whole and per core (`cores` in the kernel's order, only the online ones).
#[derive(Debug, Clone, PartialEq)]
pub struct Cpu {
    pub load: f64,
    pub cores: Vec<f64>,
}

/// The memory in bytes. `used` is `MemTotal - MemAvailable`; `swap_used` is `SwapTotal - SwapFree`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub total: i64,
    pub used: i64,
    pub available: i64,
    pub swap_total: i64,
    pub swap_used: i64,
}

/// The text of a file, trimmed; None when the file is missing.
pub fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|text| text.trim().to_string())
}

/// The number in a file, None when the file is missing or is not a number.
pub fn read_int(path: &Path) -> Option<i64> {
    read_trimmed(path)?.parse().ok()
}

/// Whether the device of this directory sleeps (`power/runtime_status` is `suspended`). Reading the status wakes nothing, but
/// reading a value of the device does.
pub fn is_asleep(device: &Path) -> bool {
    read_trimmed(&device.join("power/runtime_status")).as_deref() == Some("suspended")
}

/// Gives each name that occurs more than once a number, in order: `Fan`, `Fan` become `Fan 1`, `Fan 2`.
pub fn number_duplicates(names: &mut [String]) {
    let originals = names.to_vec();
    for (i, name) in originals.iter().enumerate() {
        let total = originals.iter().filter(|other| *other == name).count();
        if total > 1 {
            let nth = originals[..=i].iter().filter(|other| *other == name).count();
            names[i] = format!("{name} {nth}");
        }
    }
}

/// Reads the counters of `dir/stat`, or None when the file is missing or broken.
pub fn read_counters(dir: &Path) -> Option<Counters> {
    parse_stat(&fs::read_to_string(dir.join("stat")).ok()?)
}

/// Reads the memory of `dir/meminfo`, or None when the file is missing or broken.
pub fn read_memory(dir: &Path) -> Option<Memory> {
    parse_meminfo(&fs::read_to_string(dir.join("meminfo")).ok()?)
}

/// Reads the counters of `/proc/stat` text: the `cpu` line, then the `cpuN` lines. None when there is no `cpu` line or a line
/// has fewer than four numbers.
pub fn parse_stat(text: &str) -> Option<Counters> {
    let mut all = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        if name != "cpu" && !(name.starts_with("cpu") && name[3..].chars().all(|c| c.is_ascii_digit())) {
            continue;
        }
        let numbers: Vec<u64> = fields.map(|f| f.parse().ok()).collect::<Option<Vec<u64>>>()?;
        if numbers.len() < 4 {
            return None;
        }
        let ticks = ticks_of(&numbers);
        if name == "cpu" {
            all = Some(ticks);
        } else {
            cores.push(ticks);
        }
    }
    Some(Counters { all: all?, cores })
}

/// The ticks of one line: idle is the fourth and fifth field, the total the first eight (guest is inside user).
fn ticks_of(numbers: &[u64]) -> Ticks {
    let total = numbers.iter().take(8).fold(0u64, |sum, n| sum.saturating_add(*n));
    let idle = numbers[3].saturating_add(numbers.get(4).copied().unwrap_or(0));
    Ticks { idle, total }
}

/// Reads the memory of `/proc/meminfo` text: `MemTotal`, `MemAvailable`, `SwapTotal` and `SwapFree`, in kB, as bytes. None when
/// one of them is missing or not a number, or when the available memory is more than the total.
pub fn parse_meminfo(text: &str) -> Option<Memory> {
    let field = |key: &str| -> Option<i64> {
        let line = text.lines().find(|l| l.split(':').next().map(str::trim) == Some(key))?;
        let kb: i64 = line.split(':').nth(1)?.split_whitespace().next()?.parse().ok()?;
        kb.checked_mul(1024)
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable")?;
    let swap_total = field("SwapTotal")?;
    let swap_free = field("SwapFree")?;
    if available < 0 || available > total || swap_free > swap_total || swap_free < 0 {
        return None;
    }
    Some(Memory { total, used: total - available, available, swap_total, swap_used: swap_total - swap_free })
}

/// The load between two counters, per line: `1 - idle / total` of the time that passed. None when the counters ran backwards
/// (a suspend, a core that went offline), when the cores changed in number, or when no time passed: the caller starts again
/// from the new counters. A load is never below 0.0 or above 1.0.
pub fn load_between(before: &Counters, now: &Counters) -> Option<Cpu> {
    if before.cores.len() != now.cores.len() {
        return None;
    }
    let load = |a: Ticks, b: Ticks| -> Option<f64> {
        if b.total < a.total || b.idle < a.idle {
            return None;
        }
        let total = b.total - a.total;
        if total == 0 {
            return None;
        }
        let idle = b.idle - a.idle;
        Some((1.0 - idle as f64 / total as f64).clamp(0.0, 1.0))
    };
    let all = load(before.all, now.all)?;
    let cores = before.cores.iter().zip(&now.cores).map(|(a, b)| load(*a, *b)).collect::<Option<Vec<f64>>>()?;
    Some(Cpu { load: all, cores })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str =
        "cpu  100 10 50 800 20 5 5 0 0 0\ncpu0 50 5 25 400 10 2 3 0 0 0\ncpu1 50 5 25 400 10 3 2 0 0 0\nintr 12345\n";

    const MEMINFO: &str = "MemTotal:       16000000 kB\nMemFree:         1000000 kB\nMemAvailable:    6000000 kB\nSwapTotal:       2000000 kB\nSwapFree:        1500000 kB\n";

    #[test]
    fn the_counters_of_the_whole_and_each_core_are_read() {
        let counters = parse_stat(STAT).expect("a valid stat");
        // user 100 + nice 10 + system 50 + idle 800 + iowait 20 + irq 5 + softirq 5 + steal 0; idle is idle and iowait.
        assert_eq!(counters.all, Ticks { idle: 820, total: 990 });
        assert_eq!(counters.cores.len(), 2);
        assert_eq!(counters.cores[1], Ticks { idle: 410, total: 495 });
    }

    #[test]
    fn a_stat_without_a_cpu_line_or_with_a_broken_one_is_none() {
        assert_eq!(parse_stat("intr 1 2 3\n"), None);
        assert_eq!(parse_stat("cpu 1 2 x 4\n"), None);
        assert_eq!(parse_stat("cpu 1 2 3\n"), None, "fewer than four numbers");
    }

    #[test]
    fn the_memory_is_read_in_bytes_with_used_as_total_minus_available() {
        let memory = parse_meminfo(MEMINFO).expect("a valid meminfo");
        assert_eq!(memory.total, 16_000_000 * 1024);
        assert_eq!(memory.used, 10_000_000 * 1024);
        assert_eq!(memory.available, 6_000_000 * 1024);
        assert_eq!(memory.swap_total, 2_000_000 * 1024);
        assert_eq!(memory.swap_used, 500_000 * 1024);
    }

    #[test]
    fn a_meminfo_missing_a_field_or_with_impossible_values_is_none() {
        assert_eq!(parse_meminfo(&MEMINFO.replace("MemAvailable", "MemFree2")), None);
        assert_eq!(parse_meminfo(&MEMINFO.replace("MemAvailable:    6000000", "MemAvailable:   17000000")), None);
        assert_eq!(parse_meminfo(&MEMINFO.replace("1500000", "2500000")), None);
    }

    #[test]
    fn the_load_is_the_busy_share_of_the_time_between_two_counters() {
        let before = Counters { all: Ticks { idle: 100, total: 200 }, cores: vec![Ticks { idle: 50, total: 100 }] };
        let now = Counters { all: Ticks { idle: 150, total: 300 }, cores: vec![Ticks { idle: 60, total: 200 }] };
        let cpu = load_between(&before, &now).expect("a load");
        assert!((cpu.load - 0.5).abs() < 1e-12);
        assert!((cpu.cores[0] - 0.9).abs() < 1e-12);
    }

    #[test]
    fn counters_that_ran_backwards_or_changed_in_number_give_no_load() {
        let before = Counters { all: Ticks { idle: 100, total: 200 }, cores: vec![Ticks { idle: 5, total: 10 }] };
        let back = Counters { all: Ticks { idle: 90, total: 300 }, cores: vec![Ticks { idle: 6, total: 20 }] };
        assert_eq!(load_between(&before, &back), None, "a suspend: idle went back");
        let fewer = Counters { cores: vec![], ..before.clone() };
        assert_eq!(load_between(&before, &fewer), None, "a core went offline");
        assert_eq!(load_between(&before, &before), None, "no time passed");
    }
}
