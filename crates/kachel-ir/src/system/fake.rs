//! The fake of `kachel/system` for `--fake system=FILE` (ADR 0121, #344). The file gives the processor and the memory at the
//! start, and a script of `events` that replace what they name (`cpu` or `memory`, null for none) when their time comes. The
//! readers see the values at their own interval, under the fake clock. The file is checked as a whole when it is read (E0513).

use serde::{Deserialize, Deserializer};

use super::reading::{Cpu, Memory};
use super::series::Sample;

/// A file of the fake: the state at the start, and the script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub cpu: Option<FakeCpu>,
    #[serde(default)]
    pub memory: Option<FakeMemory>,
    #[serde(default)]
    pub events: Vec<FakeEvent>,
}

/// The processor of the file: the load and the load of each core, from 0.0 to 1.0.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeCpu {
    pub load: f64,
    #[serde(default)]
    pub cores: Vec<f64>,
}

/// The memory of the file, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeMemory {
    pub total: i64,
    pub used: i64,
    pub available: i64,
    pub swap_total: i64,
    pub swap_used: i64,
}

/// One scripted event: what it names is replaced when `after_ms` has passed. `cpu` and `memory` are None when the event does
/// not name them, `Some(None)` when it clears them (null), and `Some(Some(..))` when it sets them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub after_ms: i64,
    #[serde(default, deserialize_with = "double_option")]
    pub cpu: Option<Option<FakeCpu>>,
    #[serde(default, deserialize_with = "double_option")]
    pub memory: Option<Option<FakeMemory>>,
}

/// A field that is present with null is `Some(None)`; an absent one is `None` (see `FakeEvent`).
fn double_option<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Reads a fake system file. The error is the message of E0513.
pub fn parse_fake_system(text: &str) -> Result<FakeFile, String> {
    let file: FakeFile = serde_json::from_str(text).map_err(|e| format!("the fake system file is not valid: {e}"))?;
    check(file.cpu.as_ref(), file.memory.as_ref(), "").map_err(|why| format!("the fake system file: {why}"))?;
    for (index, event) in file.events.iter().enumerate() {
        let place = format!("events[{index}].");
        if event.after_ms < 0 {
            return Err(format!(
                "the fake system file: events[{index}].after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
        check(event.cpu.as_ref().and_then(|c| c.as_ref()), event.memory.as_ref().and_then(|m| m.as_ref()), &place)
            .map_err(|why| format!("the fake system file: {why}"))?;
    }
    Ok(file)
}

/// The check of one state: loads from 0.0 to 1.0, and memory that is not negative with used and available inside the total.
fn check(cpu: Option<&FakeCpu>, memory: Option<&FakeMemory>, place: &str) -> Result<(), String> {
    if let Some(cpu) = cpu {
        for (name, load) in std::iter::once(("load", cpu.load)).chain(cpu.cores.iter().map(|c| ("cores", *c))) {
            if !(0.0..=1.0).contains(&load) {
                return Err(format!("{place}cpu.{name} must be 0.0 to 1.0, found {load}"));
            }
        }
    }
    if let Some(m) = memory {
        let fields = [
            ("total", m.total),
            ("used", m.used),
            ("available", m.available),
            ("swap_total", m.swap_total),
            ("swap_used", m.swap_used),
        ];
        for (name, value) in fields {
            if value < 0 {
                return Err(format!("{place}memory.{name} must be zero or more, found {value}"));
            }
        }
        if m.used > m.total || m.available > m.total || m.swap_used > m.swap_total {
            return Err(format!("{place}memory: used, available and swap_used must not be above their totals"));
        }
    }
    Ok(())
}

/// The state of the fake while the program runs: the values as the last event (or the file) left them, and the events that
/// still wait. A reload takes the state and the waiting events over.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeSystem {
    pub cpu: Option<Cpu>,
    pub memory: Option<Memory>,
    pub events: Vec<FakeEvent>,
}

impl FakeSystem {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeSystem {
        FakeSystem { cpu: file.cpu.map(into_cpu), memory: file.memory.map(into_memory), events: file.events }
    }

    /// Applies an event: what it names is replaced, nothing else.
    pub fn apply(&mut self, event: &FakeEvent) {
        if let Some(cpu) = &event.cpu {
            self.cpu = cpu.clone().map(into_cpu);
        }
        if let Some(memory) = &event.memory {
            self.memory = memory.map(into_memory);
        }
    }

    /// The sample that a reader of `kind` takes now.
    pub fn sample(&self, kind: super::series::Kind) -> Option<Sample> {
        match kind {
            super::series::Kind::Cpu => self.cpu.clone().map(Sample::Load),
            super::series::Kind::Memory => self.memory.map(Sample::Memory),
        }
    }
}

fn into_cpu(cpu: FakeCpu) -> Cpu {
    Cpu { load: cpu.load, cores: cpu.cores }
}

fn into_memory(m: FakeMemory) -> Memory {
    Memory { total: m.total, used: m.used, available: m.available, swap_total: m.swap_total, swap_used: m.swap_used }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_its_values_and_script() {
        let file = parse_fake_system(
            r#"{"cpu": {"load": 0.25, "cores": [0.5, 0.0]},
                "memory": {"total": 100, "used": 40, "available": 60, "swap_total": 10, "swap_used": 1},
                "events": [{"after_ms": 300, "cpu": null}, {"after_ms": 500, "memory": {"total": 100, "used": 50, "available": 50, "swap_total": 10, "swap_used": 2}}]}"#,
        )
        .expect("a valid file");
        let mut state = FakeSystem::new(file);
        assert_eq!(state.cpu.as_ref().map(|c| c.load), Some(0.25));
        state.apply(&state.events[0].clone());
        assert_eq!(state.cpu, None, "null clears the processor");
        assert_eq!(state.memory.map(|m| m.used), Some(40), "a field the event does not name stays");
        state.apply(&state.events[1].clone());
        assert_eq!(state.memory.map(|m| m.used), Some(50));
    }

    #[test]
    fn a_file_is_checked_as_a_whole() {
        let high = r#"{"cpu": {"load": 1.5}}"#;
        assert!(parse_fake_system(high).unwrap_err().contains("cpu.load must be 0.0 to 1.0, found 1.5"));
        let core = r#"{"cpu": {"load": 0.5, "cores": [0.2, -0.1]}}"#;
        assert!(parse_fake_system(core).unwrap_err().contains("cpu.cores must be 0.0 to 1.0, found -0.1"));
        let used = r#"{"memory": {"total": 10, "used": 11, "available": 0, "swap_total": 0, "swap_used": 0}}"#;
        assert!(parse_fake_system(used).unwrap_err().contains("must not be above their totals"));
        let late = r#"{"events": [{"after_ms": -1}]}"#;
        assert!(parse_fake_system(late).unwrap_err().contains("events[0].after_ms must be zero or more, found -1"));
        let unknown = r#"{"cpus": {}}"#;
        assert!(parse_fake_system(unknown).unwrap_err().starts_with("the fake system file is not valid"));
    }
}
