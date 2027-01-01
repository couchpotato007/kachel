//! The traffic of the network adapters (ADR 0121, #345): the byte counters of `/proc/net/dev`, and the rates between two of them.
//! The loopback adapter `lo` is not part of it. An adapter that is new, or whose counter went back, has no rate until the next
//! sample; an adapter that is gone leaves the list.

use std::fs;
use std::path::Path;

/// The byte counters of one adapter, as `/proc/net/dev` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counter {
    pub adapter: String,
    pub received: u64,
    pub sent: u64,
}

/// The rate of one adapter in bytes per second.
#[derive(Debug, Clone, PartialEq)]
pub struct Rate {
    pub adapter: String,
    pub received: f64,
    pub sent: f64,
}

/// Reads the counters of `dir/net/dev` (`dir` is `/proc`, or the stand-in in the tests); None when the file is missing or broken.
pub fn read_counters(proc_dir: &Path) -> Option<Vec<Counter>> {
    parse_net_dev(&fs::read_to_string(proc_dir.join("net/dev")).ok()?)
}

/// Reads the counters of `/proc/net/dev` text: two header lines, then `adapter: rx-bytes ... tx-bytes ...` (the transmitted bytes
/// are the ninth number). None when a line is broken. The loopback adapter is left out.
pub fn parse_net_dev(text: &str) -> Option<Vec<Counter>> {
    let mut counters = Vec::new();
    for line in text.lines().skip(2) {
        let (name, numbers) = line.split_once(':')?;
        let adapter = name.trim();
        if adapter.is_empty() || adapter == "lo" {
            continue;
        }
        let numbers: Vec<u64> = numbers.split_whitespace().map(|n| n.parse().ok()).collect::<Option<Vec<u64>>>()?;
        if numbers.len() < 9 {
            return None;
        }
        counters.push(Counter { adapter: adapter.to_string(), received: numbers[0], sent: numbers[8] });
    }
    Some(counters)
}

/// The rates between two samples that are `seconds` apart. An adapter has a rate when it is in both samples, its counters did
/// not go back, and some time passed; the rest is left out, as the module says.
pub fn rates_between(before: &[Counter], now: &[Counter], seconds: f64) -> Vec<Rate> {
    if seconds <= 0.0 {
        return Vec::new();
    }
    now.iter()
        .filter_map(|counter| {
            let earlier = before.iter().find(|b| b.adapter == counter.adapter)?;
            if counter.received < earlier.received || counter.sent < earlier.sent {
                return None;
            }
            Some(Rate {
                adapter: counter.adapter.clone(),
                received: (counter.received - earlier.received) as f64 / seconds,
                sent: (counter.sent - earlier.sent) as f64 / seconds,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET_DEV: &str = "Inter-|   Receive                                                |  Transmit\n \
face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    \
lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0\n  \
wlan0: 5000 50 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n  \
eth0: 700 7 0 0 0 0 0 0 300 3 0 0 0 0 0 0\n";

    fn counter(adapter: &str, received: u64, sent: u64) -> Counter {
        Counter { adapter: adapter.to_string(), received, sent }
    }

    #[test]
    fn the_counters_are_read_without_the_loopback_adapter() {
        let counters = parse_net_dev(NET_DEV).expect("a valid net/dev");
        assert_eq!(counters, vec![counter("wlan0", 5000, 2000), counter("eth0", 700, 300)]);
    }

    #[test]
    fn a_broken_line_is_none() {
        assert_eq!(parse_net_dev("h\nh\nwlan0: 1 2 3\n"), None, "fewer than nine numbers");
        assert_eq!(parse_net_dev("h\nh\nwlan0: a 2 3 4 5 6 7 8 9\n"), None);
    }

    #[test]
    fn a_rate_is_the_difference_over_the_time_between_two_samples() {
        let before = vec![counter("wlan0", 5000, 2000)];
        let now = vec![counter("wlan0", 7000, 2500)];
        let rates = rates_between(&before, &now, 2.0);
        assert_eq!(rates, vec![Rate { adapter: "wlan0".to_string(), received: 1000.0, sent: 250.0 }]);
    }

    #[test]
    fn a_new_adapter_or_a_counter_that_went_back_has_no_rate_and_a_gone_one_leaves_the_list() {
        let before = vec![counter("wlan0", 5000, 2000), counter("eth0", 700, 300)];
        let now = vec![counter("wlan0", 4000, 2100), counter("wg0", 10, 10)];
        assert_eq!(rates_between(&before, &now, 1.0), Vec::new(), "wlan0 went back, wg0 is new, eth0 is gone");
        let again = vec![counter("wlan0", 4100, 2200), counter("wg0", 20, 30)];
        let rates = rates_between(&now, &again, 1.0);
        assert_eq!(rates.len(), 2, "after one more sample both have a rate");
    }

    #[test]
    fn no_time_between_samples_gives_no_rate() {
        let before = vec![counter("wlan0", 1, 1)];
        assert!(rates_between(&before, &before, 0.0).is_empty());
    }

    #[test]
    fn a_missing_net_dev_is_none() {
        let absent = std::env::temp_dir().join("kachel-traffic-absent-directory");
        assert_eq!(read_counters(&absent), None);
    }
}
