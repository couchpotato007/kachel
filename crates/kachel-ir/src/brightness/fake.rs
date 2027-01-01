//! The fake of `kachel/brightness` for `--fake brightness=FILE` (ADR 0114). The file gives the displays, and a `refuse` text
//! that refuses every set as logind does. Its `events` are the script: each `{"after_ms": N, ...}` replaces what it names
//! (`displays` as a whole list, `refuse` with a text or null) when its time comes. The file is checked as a whole when it is
//! read (E0513): a maximum that is not above zero, a brightness outside 0 to the maximum, two displays with one name, an
//! empty output, and a negative `after_ms` are refused, and the message names the place.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer};

use super::sysfs::{sort, Display};

fn raw() -> String {
    "raw".to_string()
}

/// A file of the fake: the state at the start, and the script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub displays: Vec<FakeDisplay>,
    #[serde(default)]
    pub refuse: Option<String>,
    #[serde(default)]
    pub events: Vec<FakeEvent>,
}

/// A display of the file: its name, its level and its maximum, its `type` (`raw` when the file gives none), and its
/// `output`, the connector as niri names it (`eDP-1`); absent means none, as on a machine where it is not known.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeDisplay {
    pub name: String,
    pub brightness: i64,
    pub max: i64,
    #[serde(rename = "type", default = "raw")]
    pub kind: String,
    #[serde(default)]
    pub output: Option<String>,
}

/// One scripted event: what it names is replaced when `after_ms` has passed. `refuse` is None when the event does not
/// name it, `Some(None)` when it clears the refusal, and `Some(Some(text))` when it sets one.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub after_ms: i64,
    #[serde(default)]
    pub displays: Option<Vec<FakeDisplay>>,
    #[serde(default, deserialize_with = "double_option")]
    pub refuse: Option<Option<String>>,
}

/// A field that is present with null is `Some(None)`; an absent one is `None` (see `FakeEvent::refuse`).
fn double_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

/// Reads the contents of a fake brightness file. The error is the message of E0513.
pub fn parse_fake_brightness(text: &str) -> Result<FakeFile, String> {
    let file: FakeFile =
        serde_json::from_str(text).map_err(|e| format!("the fake brightness file is not valid: {e}"))?;
    check_displays(&file.displays, "").map_err(|why| format!("the fake brightness file: {why}"))?;
    for (index, event) in file.events.iter().enumerate() {
        let place = format!("events[{index}].");
        if event.after_ms < 0 {
            return Err(format!(
                "the fake brightness file: events[{index}].after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
        if let Some(displays) = &event.displays {
            check_displays(displays, &place).map_err(|why| format!("the fake brightness file: {why}"))?;
        }
    }
    Ok(file)
}

/// The check of one list of displays: a maximum above zero, a level from zero to the maximum, and no two of one name.
fn check_displays(displays: &[FakeDisplay], place: &str) -> Result<(), String> {
    let mut names = std::collections::BTreeSet::new();
    for (index, display) in displays.iter().enumerate() {
        let here = format!("{place}displays[{index}]");
        if display.max <= 0 {
            return Err(format!("{here}.max must be more than zero, found {}", display.max));
        }
        if display.brightness < 0 || display.brightness > display.max {
            return Err(format!("{here}.brightness must be 0 to {}, found {}", display.max, display.brightness));
        }
        if !names.insert(display.name.as_str()) {
            return Err(format!("{here}: two entries have the name {}", display.name));
        }
        if display.output.as_deref() == Some("") {
            return Err(format!("{here}.output must not be empty"));
        }
    }
    Ok(())
}

/// The state of the fake while the program runs: the displays as the last event (or the file) left them, the refusal, and
/// the events that still wait. A reload takes the state and the waiting events over.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeBrightness {
    pub displays: Vec<FakeDisplay>,
    pub refuse: Option<String>,
    pub events: Vec<FakeEvent>,
    /// The accepted sets, one JSON line each (`--fake-log`): `{"Brightness":{"name":..,"level":..}}`.
    pub log: Vec<String>,
    /// The file of `--fake-log`: each accepted set is appended to it as well.
    pub log_file: Option<PathBuf>,
}

impl FakeBrightness {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeBrightness {
        FakeBrightness {
            displays: file.displays,
            refuse: file.refuse,
            events: file.events,
            log: Vec::new(),
            log_file: None,
        }
    }

    /// Applies an event: what it names is replaced, nothing else.
    pub fn apply(&mut self, event: &FakeEvent) {
        if let Some(displays) = &event.displays {
            self.displays = displays.clone();
        }
        if let Some(refuse) = &event.refuse {
            self.refuse = refuse.clone();
        }
    }

    /// The listing as the program sees it: the displays in the order of the listing.
    pub fn listing(&self) -> Vec<Display> {
        let mut displays: Vec<Display> = self
            .displays
            .iter()
            .map(|d| Display {
                name: d.name.clone(),
                kind: d.kind.clone(),
                brightness: d.brightness,
                max: d.max,
                output: d.output.clone(),
            })
            .collect();
        sort(&mut displays);
        displays
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{
        "displays": [
          {"name": "intel_backlight", "brightness": 400, "max": 1000, "type": "raw"},
          {"name": "amdgpu_bl1", "brightness": 5, "max": 10, "type": "firmware"},
          {"name": "panel", "brightness": 1, "max": 2}
        ],
        "refuse": "busy",
        "events": [
          {"after_ms": 500, "displays": [{"name": "panel", "brightness": 1, "max": 2}]},
          {"after_ms": 900, "refuse": null},
          {"after_ms": 1200, "refuse": "later"}
        ]
    }"#;

    #[test]
    fn a_file_reads_its_displays_refusal_and_script() {
        let file = parse_fake_brightness(FILE).expect("a valid file");
        assert_eq!(file.displays.len(), 3);
        assert_eq!(file.displays[2].kind, "raw", "the type defaults to raw");
        assert_eq!(file.displays[2].output, None, "an output that is absent is none");
        assert_eq!(file.refuse.as_deref(), Some("busy"));
        assert_eq!(file.events[0].refuse, None, "an event that names no refusal");
        assert_eq!(file.events[1].refuse, Some(None), "an event with null clears it");
        assert_eq!(file.events[2].refuse, Some(Some("later".to_string())));
    }

    #[test]
    fn a_file_is_checked_as_a_whole() {
        let zero_max = r#"{"displays": [{"name": "a", "brightness": 0, "max": 0}]}"#;
        assert!(parse_fake_brightness(zero_max)
            .unwrap_err()
            .contains("displays[0].max must be more than zero, found 0"));
        let too_bright = r#"{"displays": [{"name": "a", "brightness": 11, "max": 10}]}"#;
        assert!(parse_fake_brightness(too_bright)
            .unwrap_err()
            .contains("displays[0].brightness must be 0 to 10, found 11"));
        let negative = r#"{"displays": [{"name": "a", "brightness": -1, "max": 10}]}"#;
        assert!(parse_fake_brightness(negative).unwrap_err().contains("brightness must be 0 to 10, found -1"));
        let twins =
            r#"{"displays": [{"name": "a", "brightness": 1, "max": 10}, {"name": "a", "brightness": 2, "max": 10}]}"#;
        assert!(parse_fake_brightness(twins).unwrap_err().contains("displays[1]: two entries have the name a"));
        let late = r#"{"events": [{"after_ms": -1}]}"#;
        assert!(parse_fake_brightness(late).unwrap_err().contains("events[0].after_ms must be zero or more, found -1"));
        let event_twins = r#"{"events": [{"after_ms": 5, "displays": [{"name": "a", "brightness": 1, "max": 10}, {"name": "a", "brightness": 1, "max": 10}]}]}"#;
        assert!(parse_fake_brightness(event_twins)
            .unwrap_err()
            .contains("events[0].displays[1]: two entries have the name a"));
        let empty_output = r#"{"displays": [{"name": "a", "brightness": 1, "max": 10, "output": ""}]}"#;
        assert!(parse_fake_brightness(empty_output).unwrap_err().contains("displays[0].output must not be empty"));
        let unknown = r#"{"displayz": []}"#;
        assert!(parse_fake_brightness(unknown).unwrap_err().starts_with("the fake brightness file is not valid"));
    }

    #[test]
    fn the_listing_is_sorted_by_type_then_name() {
        let state = FakeBrightness::new(parse_fake_brightness(FILE).expect("valid"));
        let names: Vec<String> = state.listing().into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["amdgpu_bl1", "intel_backlight", "panel"]);
    }
}
