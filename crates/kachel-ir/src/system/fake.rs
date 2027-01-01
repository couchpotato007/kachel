//! The fake of `kachel/system` for `--fake system=FILE` (ADR 0121, #344, #345). The file gives the processor, the memory, the
//! graphics cards, the temperatures, the fans, the traffic of the adapters and the disks at the start, and a script of `events`
//! that replace what they name (null clears a list) when their time comes. The readers see the values at their own interval,
//! under the fake clock. The file is checked as a whole when it is read (E0513).

use serde::{Deserialize, Deserializer};

use super::disks::Disk;
use super::graphics::Graphic;
use super::reading::{Cpu, Memory};
use super::sensors::{Fan, Temperature, PARTS};
use super::series::{Kind, Sample};
use super::traffic::Rate;

/// A file of the fake: the state at the start, and the script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub cpu: Option<FakeCpu>,
    #[serde(default)]
    pub memory: Option<FakeMemory>,
    #[serde(default)]
    pub graphics: Vec<FakeGraphic>,
    #[serde(default)]
    pub temperatures: Vec<FakeTemperature>,
    #[serde(default)]
    pub fans: Vec<FakeFan>,
    #[serde(default)]
    pub traffic: Vec<FakeRate>,
    #[serde(default)]
    pub disks: Vec<FakeDisk>,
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

/// A graphics card of the file: what the driver does not tell is left out (null or absent).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeGraphic {
    pub name: String,
    pub driver: String,
    #[serde(default)]
    pub load: Option<f64>,
    #[serde(default)]
    pub memory_total: Option<i64>,
    #[serde(default)]
    pub memory_used: Option<i64>,
}

/// A temperature of the file, in degrees Celsius.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeTemperature {
    pub name: String,
    pub part: String,
    pub celsius: f64,
    #[serde(default)]
    pub high: Option<f64>,
    #[serde(default)]
    pub critical: Option<f64>,
}

/// A fan of the file, in revolutions per minute.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFan {
    pub name: String,
    pub part: String,
    pub rpm: i64,
}

/// The rate of an adapter of the file, in bytes per second.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeRate {
    pub adapter: String,
    pub received: f64,
    pub sent: f64,
}

/// A disk of the file: its mount point, its device, its file system type and its space in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeDisk {
    pub path: String,
    pub device: String,
    pub kind: String,
    pub total: i64,
    pub used: i64,
    pub available: i64,
}

/// One scripted event: what it names is replaced when `after_ms` has passed. A field that is absent is not named; `null`
/// clears it (`Some(None)`, for a list the empty one); a value sets it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub after_ms: i64,
    #[serde(default, deserialize_with = "double_option")]
    pub cpu: Option<Option<FakeCpu>>,
    #[serde(default, deserialize_with = "double_option")]
    pub memory: Option<Option<FakeMemory>>,
    #[serde(default, deserialize_with = "double_option")]
    pub graphics: Option<Option<Vec<FakeGraphic>>>,
    #[serde(default, deserialize_with = "double_option")]
    pub temperatures: Option<Option<Vec<FakeTemperature>>>,
    #[serde(default, deserialize_with = "double_option")]
    pub fans: Option<Option<Vec<FakeFan>>>,
    #[serde(default, deserialize_with = "double_option")]
    pub traffic: Option<Option<Vec<FakeRate>>>,
    #[serde(default, deserialize_with = "double_option")]
    pub disks: Option<Option<Vec<FakeDisk>>>,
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
    let fail = |why: String| format!("the fake system file: {why}");
    check(file.cpu.as_ref(), file.memory.as_ref(), "").map_err(fail)?;
    check_lists(&file.graphics, &file.temperatures, &file.fans, &file.traffic, &file.disks, "").map_err(fail)?;
    for (index, event) in file.events.iter().enumerate() {
        let place = format!("events[{index}].");
        if event.after_ms < 0 {
            return Err(fail(format!("events[{index}].after_ms must be zero or more, found {}", event.after_ms)));
        }
        check(event.cpu.as_ref().and_then(|c| c.as_ref()), event.memory.as_ref().and_then(|m| m.as_ref()), &place)
            .map_err(fail)?;
        check_lists(
            event.graphics.as_ref().and_then(|l| l.as_deref()).unwrap_or(&[]),
            event.temperatures.as_ref().and_then(|l| l.as_deref()).unwrap_or(&[]),
            event.fans.as_ref().and_then(|l| l.as_deref()).unwrap_or(&[]),
            event.traffic.as_ref().and_then(|l| l.as_deref()).unwrap_or(&[]),
            event.disks.as_ref().and_then(|l| l.as_deref()).unwrap_or(&[]),
            &place,
        )
        .map_err(fail)?;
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

/// The check of the lists of one state (or of one event): the values as the kinds give them.
fn check_lists(
    graphics: &[FakeGraphic],
    temperatures: &[FakeTemperature],
    fans: &[FakeFan],
    traffic: &[FakeRate],
    disks: &[FakeDisk],
    place: &str,
) -> Result<(), String> {
    for g in graphics {
        if let Some(load) = g.load.filter(|l| !(0.0..=1.0).contains(l)) {
            return Err(format!("{place}graphics.load must be 0.0 to 1.0, found {load}"));
        }
        if g.memory_total.is_some_and(|m| m < 0) || g.memory_used.is_some_and(|m| m < 0) {
            return Err(format!("{place}graphics.memory must be zero or more"));
        }
    }
    for t in temperatures {
        if !PARTS.contains(&t.part.as_str()) {
            return Err(format!("{place}temperatures.part must be one of {}, found {}", PARTS.join(", "), t.part));
        }
        if !(-50.0..=200.0).contains(&t.celsius) {
            return Err(format!("{place}temperatures.celsius must be -50 to 200, found {}", t.celsius));
        }
    }
    for f in fans {
        if !PARTS.contains(&f.part.as_str()) {
            return Err(format!("{place}fans.part must be one of {}, found {}", PARTS.join(", "), f.part));
        }
        if f.rpm < 0 {
            return Err(format!("{place}fans.rpm must be zero or more, found {}", f.rpm));
        }
    }
    for r in traffic {
        if r.received < 0.0 || r.sent < 0.0 {
            return Err(format!("{place}traffic must be zero or more bytes per second"));
        }
    }
    for d in disks {
        if d.total < 0 || d.used < 0 || d.available < 0 || d.used > d.total || d.available > d.total {
            return Err(format!("{place}disks: the space must be zero or more and within the total"));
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
    pub graphics: Vec<Graphic>,
    pub temperatures: Vec<Temperature>,
    pub fans: Vec<Fan>,
    pub traffic: Vec<Rate>,
    pub disks: Vec<Disk>,
    pub events: Vec<FakeEvent>,
}

impl FakeSystem {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeSystem {
        FakeSystem {
            cpu: file.cpu.map(into_cpu),
            memory: file.memory.map(into_memory),
            graphics: file.graphics.into_iter().map(into_graphic).collect(),
            temperatures: file.temperatures.into_iter().map(into_temperature).collect(),
            fans: file.fans.into_iter().map(into_fan).collect(),
            traffic: file.traffic.into_iter().map(into_rate).collect(),
            disks: file.disks.into_iter().map(into_disk).collect(),
            events: file.events,
        }
    }

    /// Applies an event: what it names is replaced, nothing else.
    pub fn apply(&mut self, event: &FakeEvent) {
        if let Some(cpu) = &event.cpu {
            self.cpu = cpu.clone().map(into_cpu);
        }
        if let Some(memory) = &event.memory {
            self.memory = memory.map(into_memory);
        }
        if let Some(list) = &event.graphics {
            self.graphics = list.clone().unwrap_or_default().into_iter().map(into_graphic).collect();
        }
        if let Some(list) = &event.temperatures {
            self.temperatures = list.clone().unwrap_or_default().into_iter().map(into_temperature).collect();
        }
        if let Some(list) = &event.fans {
            self.fans = list.clone().unwrap_or_default().into_iter().map(into_fan).collect();
        }
        if let Some(list) = &event.traffic {
            self.traffic = list.clone().unwrap_or_default().into_iter().map(into_rate).collect();
        }
        if let Some(list) = &event.disks {
            self.disks = list.clone().unwrap_or_default().into_iter().map(into_disk).collect();
        }
    }

    /// The sample that a reader of `kind` takes now (None for the processor and the memory when the file names none).
    pub fn sample(&self, kind: Kind) -> Option<Sample> {
        match kind {
            Kind::Cpu => self.cpu.clone().map(Sample::Load),
            Kind::Memory => self.memory.map(Sample::Memory),
            Kind::Graphics => Some(Sample::Graphics(self.graphics.clone())),
            Kind::Temperatures => Some(Sample::Temperatures(self.temperatures.clone())),
            Kind::Fans => Some(Sample::Fans(self.fans.clone())),
            Kind::Traffic => Some(Sample::Rates(self.traffic.clone())),
            Kind::Disks => Some(Sample::Disks(self.disks.clone())),
        }
    }
}

fn into_cpu(cpu: FakeCpu) -> Cpu {
    Cpu { load: cpu.load, cores: cpu.cores }
}

fn into_memory(m: FakeMemory) -> Memory {
    Memory { total: m.total, used: m.used, available: m.available, swap_total: m.swap_total, swap_used: m.swap_used }
}

fn into_graphic(g: FakeGraphic) -> Graphic {
    Graphic { name: g.name, driver: g.driver, load: g.load, memory_total: g.memory_total, memory_used: g.memory_used }
}

fn into_temperature(t: FakeTemperature) -> Temperature {
    Temperature { name: t.name, part: t.part, celsius: t.celsius, high: t.high, critical: t.critical }
}

fn into_fan(f: FakeFan) -> Fan {
    Fan { name: f.name, part: f.part, rpm: f.rpm }
}

fn into_rate(r: FakeRate) -> Rate {
    Rate { adapter: r.adapter, received: r.received, sent: r.sent }
}

fn into_disk(d: FakeDisk) -> Disk {
    Disk { path: d.path, device: d.device, kind: d.kind, total: d.total, used: d.used, available: d.available }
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

    #[test]
    fn the_lists_are_read_and_an_event_replaces_or_clears_one() {
        let file = parse_fake_system(
            r#"{"graphics": [{"name": "AMD graphics", "driver": "amdgpu", "load": 0.5, "memory_total": 100, "memory_used": 10}],
                "fans": [{"name": "Fan 1", "part": "board", "rpm": 900}],
                "events": [{"after_ms": 200, "graphics": [{"name": "Intel graphics", "driver": "i915"}], "fans": null}]}"#,
        )
        .expect("a valid file");
        let mut state = FakeSystem::new(file);
        assert_eq!(state.graphics[0].load, Some(0.5));
        assert_eq!(state.fans.len(), 1);
        state.apply(&state.events[0].clone());
        assert_eq!(
            state.graphics,
            vec![Graphic {
                name: "Intel graphics".into(),
                driver: "i915".into(),
                load: None,
                memory_total: None,
                memory_used: None
            }]
        );
        assert!(state.fans.is_empty(), "null clears a list");
    }

    #[test]
    fn a_list_value_is_checked_too() {
        let part = r#"{"temperatures": [{"name": "x", "part": "kitchen", "celsius": 20}]}"#;
        assert!(parse_fake_system(part).unwrap_err().contains("temperatures.part must be one of"));
        let disk = r#"{"disks": [{"path": "/", "device": "/dev/x", "kind": "ext4", "total": 10, "used": 11, "available": 0}]}"#;
        assert!(parse_fake_system(disk).unwrap_err().contains("disks: the space must be zero or more"));
        let event = r#"{"events": [{"after_ms": 5, "fans": [{"name": "f", "part": "board", "rpm": -1}]}]}"#;
        assert!(
            parse_fake_system(event).unwrap_err().contains("events[0].")
                || parse_fake_system(event).unwrap_err().contains("fans.rpm")
        );
    }

    #[test]
    fn the_samples_of_the_lists_are_the_values_as_they_are() {
        let file =
            parse_fake_system(r#"{"traffic": [{"adapter": "eth0", "received": 5.0, "sent": 2.0}]}"#).expect("valid");
        let state = FakeSystem::new(file);
        assert_eq!(
            state.sample(Kind::Traffic),
            Some(Sample::Rates(vec![Rate { adapter: "eth0".into(), received: 5.0, sent: 2.0 }]))
        );
        assert_eq!(
            state.sample(Kind::Fans),
            Some(Sample::Fans(Vec::new())),
            "a list that the file does not name is empty"
        );
        assert_eq!(state.sample(Kind::Cpu), None);
    }
}
