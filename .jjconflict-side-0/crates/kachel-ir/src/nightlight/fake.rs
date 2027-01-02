//! The fake of `kachel/nightlight` for `--fake nightlight=FILE` (ADR 0121, #347). The file gives the outputs, whether another program
//! controls the colours (`taken`), and whether the compositor is missing (`missing`). Its `events` are the script: each
//! `{"after_ms": N, ...}` replaces what it names when its time comes. The file is checked as a whole when it is read (E0513): two
//! outputs with one name and a negative `after_ms` are refused, and the message names the place.
//!
//! The fake does not glide: a set shows its temperature at once. Every set, off and new output is logged (`--fake-log`).

use serde::Deserialize;

/// A file of the fake: the state at the start, and the script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub outputs: Vec<String>,
    #[serde(default)]
    pub taken: bool,
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub events: Vec<FakeEvent>,
}

/// One scripted event: what it names is replaced when `after_ms` has passed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub after_ms: i64,
    #[serde(default)]
    pub outputs: Option<Vec<String>>,
    #[serde(default)]
    pub taken: Option<bool>,
    #[serde(default)]
    pub missing: Option<bool>,
}

/// Reads the contents of a fake nightlight file. The error is the message of E0513.
pub fn parse_fake_nightlight(text: &str) -> Result<FakeFile, String> {
    let file: FakeFile =
        serde_json::from_str(text).map_err(|e| format!("the fake nightlight file is not valid: {e}"))?;
    check_outputs(&file.outputs, "").map_err(|why| format!("the fake nightlight file: {why}"))?;
    for (index, event) in file.events.iter().enumerate() {
        let place = format!("events[{index}].");
        if event.after_ms < 0 {
            return Err(format!(
                "the fake nightlight file: events[{index}].after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
        if let Some(outputs) = &event.outputs {
            check_outputs(outputs, &place).map_err(|why| format!("the fake nightlight file: {why}"))?;
        }
    }
    Ok(file)
}

/// The check of one list of outputs: no name twice, and no empty name.
fn check_outputs(outputs: &[String], place: &str) -> Result<(), String> {
    let mut names = std::collections::BTreeSet::new();
    for (index, name) in outputs.iter().enumerate() {
        if name.is_empty() {
            return Err(format!("{place}outputs[{index}] must not be empty"));
        }
        if !names.insert(name.as_str()) {
            return Err(format!("{place}outputs: two entries have the name {name}"));
        }
    }
    Ok(())
}

/// The state of the fake while the program runs: the outputs, the control of another program, the missing compositor, the
/// events that still wait, and the log of the actions. A reload takes the state and the waiting events over.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeNightlight {
    pub outputs: Vec<String>,
    pub taken: bool,
    pub missing: bool,
    pub events: Vec<FakeEvent>,
    /// The control was refused or lost while the night light is on: shown as Taken until the next set asks again, as the thread does.
    pub refused: bool,
    /// The actions, one JSON line each (`--fake-log`), for example `{"Nightlight":{"set":4000,"over_ms":2000}}`.
    pub log: Vec<String>,
}

impl FakeNightlight {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeNightlight {
        FakeNightlight {
            outputs: file.outputs,
            taken: file.taken,
            missing: file.missing,
            events: file.events,
            refused: false,
            log: Vec::new(),
        }
    }

    /// Applies an event: what it names is replaced, nothing else. Returns the outputs that the event adds.
    pub fn apply(&mut self, event: &FakeEvent) -> Vec<String> {
        if let Some(taken) = event.taken {
            self.taken = taken;
        }
        if let Some(missing) = event.missing {
            self.missing = missing;
        }
        let mut added = Vec::new();
        if let Some(outputs) = &event.outputs {
            for name in outputs {
                if !self.outputs.contains(name) {
                    added.push(name.clone());
                }
            }
            self.outputs = outputs.clone();
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gives_outputs_and_a_script() {
        let file = parse_fake_nightlight(
            r#"{"outputs": ["eDP-1"], "events": [{"after_ms": 1000, "outputs": ["eDP-1", "DP-1"]}, {"after_ms": 2000, "taken": true}]}"#,
        )
        .expect("a valid file");
        assert_eq!(file.outputs, vec!["eDP-1".to_string()]);
        assert!(!file.taken && !file.missing);
        assert_eq!(file.events.len(), 2);
        assert_eq!(file.events[1].taken, Some(true));
        assert_eq!(file.events[1].outputs, None, "an event that names no outputs keeps them");
    }

    #[test]
    fn an_event_that_adds_an_output_says_which_one_is_new() {
        let file = parse_fake_nightlight(
            r#"{"outputs": ["eDP-1"], "events": [{"after_ms": 5, "outputs": ["eDP-1", "DP-1"]}]}"#,
        )
        .unwrap();
        let mut fake = FakeNightlight::new(file.clone());
        let added = fake.apply(&file.events[0]);
        assert_eq!(added, vec!["DP-1".to_string()]);
        assert_eq!(fake.outputs.len(), 2);
    }

    #[test]
    fn two_outputs_with_one_name_are_refused_with_the_place() {
        let error = parse_fake_nightlight(r#"{"outputs": ["eDP-1", "eDP-1"]}"#).unwrap_err();
        assert!(error.contains("two entries have the name eDP-1"), "{error}");
        let error = parse_fake_nightlight(r#"{"events": [{"after_ms": 1, "outputs": ["a", "a"]}]}"#).unwrap_err();
        assert!(error.contains("events[0].outputs"), "{error}");
    }

    #[test]
    fn a_negative_time_is_refused() {
        let error = parse_fake_nightlight(r#"{"events": [{"after_ms": -1}]}"#).unwrap_err();
        assert!(error.contains("events[0].after_ms must be zero or more"), "{error}");
    }

    #[test]
    fn an_unknown_field_is_refused() {
        assert!(parse_fake_nightlight(r#"{"outputz": []}"#).is_err());
    }
}
