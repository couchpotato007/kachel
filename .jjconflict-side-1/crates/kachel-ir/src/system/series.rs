//! The series of one measurement (ADR 0121, #344): a kind and an interval, with the previous counters, the last value that
//! was shown and the number of samples. The same code runs for the real thread and for the fake clock; only the source of
//! the sample differs.

use super::disks::Disk;
use super::graphics::Graphic;
use super::processes::{with_shares, Earlier, Process, Snapshot};
use super::reading::{load_between, Counters, Cpu, Memory};
use super::sensors::{Fan, Temperature};
use super::traffic::{rates_between, Counter, Rate};

/// The shortest interval of a measurement; a shorter one counts as this.
pub const MIN_MS: i64 = 100;

/// The shortest interval of the process list (ADR 0121, #346): it reads every process directory, so it is not sampled faster.
pub const MIN_PROCESSES_MS: i64 = 500;
/// The longest interval: a day. A reader that asks for more gets a day (no overflow of the times of the samples).
pub const MAX_MS: i64 = 86_400_000;

/// The second sample of a processor comes this soon after the first one at most (the rest follows the interval).
const FIRST_GAP_MS: i64 = 250;

/// What a reader asks for: the processor, the memory, the graphics cards, the temperatures, the fans, the traffic of the
/// adapters, the space of the disks, or the list of processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Cpu,
    Memory,
    Graphics,
    Temperatures,
    Fans,
    Traffic,
    Disks,
    Processes,
}

/// A measurement: its kind and its interval in milliseconds (never below `MIN_MS`, never above a day). Readers with one key share it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub kind: Kind,
    pub interval: i64,
}

impl Key {
    /// The key of a reader that asks for `kind` every `interval_ms`.
    pub fn new(kind: Kind, interval_ms: i64) -> Key {
        let min = if kind == Kind::Processes { MIN_PROCESSES_MS } else { MIN_MS };
        Key { kind, interval: interval_ms.clamp(min, MAX_MS) }
    }
}

/// What a measurement shows: the processor (None until two samples exist), the memory (None when it cannot be read), and the
/// lists (empty when there is nothing).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Cpu(Option<Cpu>),
    Memory(Option<Memory>),
    Graphics(Vec<Graphic>),
    Temperatures(Vec<Temperature>),
    Fans(Vec<Fan>),
    Traffic(Vec<Rate>),
    Disks(Vec<Disk>),
    Processes(Vec<Process>),
}

impl Value {
    /// The value that shows nothing yet for `kind`.
    pub fn none(kind: Kind) -> Value {
        match kind {
            Kind::Cpu => Value::Cpu(None),
            Kind::Memory => Value::Memory(None),
            Kind::Graphics => Value::Graphics(Vec::new()),
            Kind::Temperatures => Value::Temperatures(Vec::new()),
            Kind::Fans => Value::Fans(Vec::new()),
            Kind::Traffic => Value::Traffic(Vec::new()),
            Kind::Disks => Value::Disks(Vec::new()),
            Kind::Processes => Value::Processes(Vec::new()),
        }
    }
}

/// One sample. The real source gives the counters of the processor, the counters of the adapters with the time they were read
/// (in seconds from the start of the thread), or the lists as they are now; the fake gives a processor load, the memory, the
/// rates of the adapters, or the lists. A sample that could not be read is None when it is passed to `take`.
#[derive(Debug, Clone, PartialEq)]
pub enum Sample {
    Counters(Counters),
    Load(Cpu),
    Memory(Memory),
    Graphics(Vec<Graphic>),
    Temperatures(Vec<Temperature>),
    Fans(Vec<Fan>),
    Traffic {
        counters: Vec<Counter>,
        at: f64,
    },
    Rates(Vec<Rate>),
    Disks(Vec<Disk>),
    /// The real list: the ticks of `/proc`, whose shares the series works out from the previous sample.
    Snapshot(Snapshot),
    /// The fake's list: the processes as the file gives them, shares included.
    Listed(Vec<Process>),
}

/// The series of one key: it remembers the previous counters, the last value it gave, and how many samples it took.
#[derive(Debug, Clone)]
pub struct Series {
    key: Key,
    /// Whether the samples are the real kernel's: only those have the quick second sample of a processor (see `delay`).
    real: bool,
    samples: u32,
    previous: Option<Counters>,
    /// The adapters' counters of the last sample, and the time they were read.
    traffic: Option<(Vec<Counter>, f64)>,
    /// The ticks of the previous process list (the real source only).
    earlier: Option<Earlier>,
    last: Value,
}

impl Series {
    /// A new series of the kernel's samples that has taken none yet.
    pub fn new(key: Key) -> Series {
        Series {
            key,
            real: true,
            samples: 0,
            previous: None,
            traffic: None,
            earlier: None,
            last: Value::none(key.kind),
        }
    }

    /// A new series of the fake's samples: every sample follows the interval, the first one included.
    pub fn for_fake(key: Key) -> Series {
        Series { real: false, ..Series::new(key) }
    }

    pub fn key(&self) -> Key {
        self.key
    }

    /// The delay in milliseconds until the next sample: the second processor sample comes after the interval or 250 ms, the
    /// shorter of the two; every other sample follows the interval.
    pub fn delay(&self) -> i64 {
        if self.real && self.key.kind == Kind::Cpu && self.samples == 1 {
            self.key.interval.min(FIRST_GAP_MS)
        } else {
            self.key.interval
        }
    }

    /// Takes one sample (None when it could not be read). Returns the value when it differs from the last one shown, else
    /// None. A failed read or a counter that ran backwards starts the processor or the traffic again from the next sample.
    pub fn take(&mut self, sample: Option<Sample>) -> Option<Value> {
        self.samples += 1;
        let value = match (self.key.kind, sample) {
            (Kind::Cpu, Some(Sample::Counters(now))) => {
                let load = self.previous.as_ref().and_then(|before| load_between(before, &now));
                self.previous = Some(now);
                Value::Cpu(load)
            }
            (Kind::Cpu, Some(Sample::Load(cpu))) => Value::Cpu(Some(cpu)),
            (Kind::Memory, Some(Sample::Memory(memory))) => Value::Memory(Some(memory)),
            (Kind::Graphics, Some(Sample::Graphics(cards))) => Value::Graphics(cards),
            (Kind::Temperatures, Some(Sample::Temperatures(sensors))) => Value::Temperatures(sensors),
            (Kind::Fans, Some(Sample::Fans(fans))) => Value::Fans(fans),
            (Kind::Traffic, Some(Sample::Traffic { counters, at })) => {
                let rates = match self.traffic.take() {
                    Some((before, earlier)) => rates_between(&before, &counters, at - earlier),
                    None => Vec::new(),
                };
                self.traffic = Some((counters, at));
                Value::Traffic(rates)
            }
            (Kind::Traffic, Some(Sample::Rates(rates))) => Value::Traffic(rates),
            (Kind::Disks, Some(Sample::Disks(disks))) => Value::Disks(disks),
            (Kind::Processes, Some(Sample::Snapshot(now))) => {
                let (list, next) = with_shares(&now, self.earlier.as_ref());
                self.earlier = Some(next);
                Value::Processes(list)
            }
            (Kind::Processes, Some(Sample::Listed(list))) => Value::Processes(list),
            (kind, _) => {
                self.previous = None;
                self.traffic = None;
                self.earlier = None;
                Value::none(kind)
            }
        };
        if value == self.last {
            return None;
        }
        self.last = value.clone();
        Some(value)
    }

    /// The value that the series showed last.
    pub fn last(&self) -> &Value {
        &self.last
    }
}

#[cfg(test)]
mod tests {
    use super::super::reading::Ticks;
    use super::*;

    /// An interval is kept between its floor and a day: a reader that asks for more than a day gets a day.
    #[test]
    fn an_interval_is_between_its_floor_and_a_day() {
        assert_eq!(Key::new(Kind::Cpu, i64::MAX).interval, MAX_MS);
        assert_eq!(Key::new(Kind::Cpu, 1).interval, MIN_MS);
        assert_eq!(Key::new(Kind::Processes, 1).interval, MIN_PROCESSES_MS);
        assert_eq!(Key::new(Kind::Cpu, 1000).interval, 1000);
    }

    /// Counters with `total` ticks in all, of which `idle` were idle (one core, the same counters).
    fn counters(total: u64, idle: u64) -> Counters {
        Counters { all: Ticks { idle, total }, cores: vec![Ticks { idle, total }] }
    }

    #[test]
    fn the_interval_below_the_minimum_counts_as_the_minimum() {
        assert_eq!(Key::new(Kind::Cpu, 5).interval, 100);
        assert_eq!(Key::new(Kind::Cpu, 1000).interval, 1000);
    }

    #[test]
    fn the_processor_has_no_value_until_two_samples_and_the_second_comes_after_250_ms() {
        let mut series = Series::new(Key::new(Kind::Cpu, 1000));
        assert_eq!(series.take(Some(Sample::Counters(counters(1000, 900)))), None, "the first sample gives nothing");
        assert_eq!(series.delay(), 250, "the second sample comes after 250 ms, not the interval");
        let value = series.take(Some(Sample::Counters(counters(2000, 1400)))).expect("a value");
        assert_eq!(value, Value::Cpu(Some(Cpu { load: 0.5, cores: vec![0.5] })));
        assert_eq!(series.delay(), 1000, "then the interval");
    }

    #[test]
    fn a_short_interval_makes_the_second_sample_come_at_the_interval() {
        let series = Series::new(Key::new(Kind::Cpu, 100));
        assert_eq!(series.delay(), 100);
    }

    #[test]
    fn a_value_is_given_only_when_it_changes() {
        let mut series = Series::new(Key::new(Kind::Memory, 1000));
        let memory = Memory { total: 10, used: 4, available: 6, swap_total: 0, swap_used: 0 };
        assert_eq!(series.take(Some(Sample::Memory(memory))), Some(Value::Memory(Some(memory))));
        assert_eq!(series.take(Some(Sample::Memory(memory))), None, "the same memory again is not new");
        assert_eq!(series.take(None), Some(Value::Memory(None)), "an unreadable file shows nothing");
    }

    #[test]
    fn a_failed_read_starts_the_processor_again() {
        let mut series = Series::new(Key::new(Kind::Cpu, 1000));
        series.take(Some(Sample::Counters(counters(1000, 900))));
        series.take(None);
        assert_eq!(series.take(Some(Sample::Counters(counters(2000, 1400)))), None, "a new baseline, no load yet");
    }

    #[test]
    fn a_list_is_given_when_it_changes_and_an_unreadable_one_is_empty() {
        let mut series = Series::new(Key::new(Kind::Fans, 1000));
        let fan = Fan { name: "Fan 1".to_string(), part: "board".to_string(), rpm: 900 };
        assert_eq!(series.take(Some(Sample::Fans(vec![fan.clone()]))), Some(Value::Fans(vec![fan])));
        assert_eq!(
            series.take(Some(Sample::Fans(vec![]))),
            Some(Value::Fans(vec![])),
            "a list that is empty now is new"
        );
        assert_eq!(series.take(Some(Sample::Fans(vec![]))), None, "the same list again is not new");
        assert_eq!(series.take(None), None, "an unreadable list is the empty one, already shown");
    }

    #[test]
    fn the_traffic_rate_is_the_difference_over_the_time_between_two_samples() {
        let mut series = Series::new(Key::new(Kind::Traffic, 1000));
        let counter = |received, sent| Counter { adapter: "wlan0".to_string(), received, sent };
        assert_eq!(
            series.take(Some(Sample::Traffic { counters: vec![counter(1000, 100)], at: 0.0 })),
            None,
            "no rate yet, and the empty list is shown already"
        );
        let value = series.take(Some(Sample::Traffic { counters: vec![counter(3000, 600)], at: 2.0 }));
        assert_eq!(
            value,
            Some(Value::Traffic(vec![Rate { adapter: "wlan0".to_string(), received: 1000.0, sent: 250.0 }]))
        );
    }

    #[test]
    fn a_fake_traffic_sample_gives_its_rates_as_they_are() {
        let mut series = Series::for_fake(Key::new(Kind::Traffic, 1000));
        let rate = Rate { adapter: "eth0".to_string(), received: 5.0, sent: 2.0 };
        assert_eq!(series.take(Some(Sample::Rates(vec![rate.clone()]))), Some(Value::Traffic(vec![rate])));
    }
}
