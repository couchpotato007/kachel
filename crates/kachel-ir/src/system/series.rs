//! The series of one measurement (ADR 0121, #344): a kind and an interval, with the previous counters, the last value that
//! was shown and the number of samples. The same code runs for the real thread and for the fake clock; only the source of
//! the sample differs.

use super::reading::{load_between, Counters, Cpu, Memory};

/// The shortest interval of a measurement; a shorter one counts as this.
pub const MIN_MS: i64 = 100;

/// The second sample of a processor comes this soon after the first one at most (the rest follows the interval).
const FIRST_GAP_MS: i64 = 250;

/// What a reader asks for: the processor or the memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Cpu,
    Memory,
}

/// A measurement: its kind and its interval in milliseconds (never below `MIN_MS`). Readers with one key share it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub kind: Kind,
    pub interval: i64,
}

impl Key {
    /// The key of a reader that asks for `kind` every `interval_ms`.
    pub fn new(kind: Kind, interval_ms: i64) -> Key {
        Key { kind, interval: interval_ms.max(MIN_MS) }
    }
}

/// What a measurement shows: the processor (None until two samples exist) or the memory (None when it cannot be read).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Cpu(Option<Cpu>),
    Memory(Option<Memory>),
}

impl Value {
    /// The value that shows nothing yet for `kind`.
    pub fn none(kind: Kind) -> Value {
        match kind {
            Kind::Cpu => Value::Cpu(None),
            Kind::Memory => Value::Memory(None),
        }
    }
}

/// One sample: the counters of the processor (the real source), a processor load that is already known (the fake), or the
/// memory. A sample that could not be read is None when it is passed to `take`.
#[derive(Debug, Clone, PartialEq)]
pub enum Sample {
    Counters(Counters),
    Load(Cpu),
    Memory(Memory),
}

/// The series of one key: it remembers the previous counters, the last value it gave, and how many samples it took.
#[derive(Debug, Clone)]
pub struct Series {
    key: Key,
    /// Whether the samples are the real kernel's: only those have the quick second sample of a processor (see `delay`).
    real: bool,
    samples: u32,
    previous: Option<Counters>,
    last: Value,
}

impl Series {
    /// A new series of the kernel's samples that has taken none yet.
    pub fn new(key: Key) -> Series {
        Series { key, real: true, samples: 0, previous: None, last: Value::none(key.kind) }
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
    /// None. A failed read or a counter that ran backwards starts the processor again from the next sample.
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
            (Kind::Cpu, _) => {
                self.previous = None;
                Value::Cpu(None)
            }
            (Kind::Memory, _) => Value::Memory(None),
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
}
