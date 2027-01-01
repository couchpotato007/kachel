//! The fake of `kachel/keyboard` for `--fake keyboard=FILE` (ADR 0121, #354). The file is `{"caps_lock": true}`, and it may script
//! changes: `"events": [{"after_ms": 500, "caps_lock": false}]`. A missing or null `caps_lock` is a machine without a keyboard light.
//! The file is checked as a whole when it is read (E0513).

use serde::Deserialize;

/// The raw file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    caps_lock: Option<bool>,
    #[serde(default)]
    events: Vec<RawEvent>,
}

/// A raw event of the script.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    after_ms: i64,
    #[serde(default)]
    caps_lock: Option<bool>,
}

/// A checked file: the light at the start, and the changes that happen after a time in ms since the start of the run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeKeyboard {
    pub caps_lock: Option<bool>,
    pub events: Vec<FakeEvent>,
}

/// A change of the light: at `after_ms` the light is `caps_lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeEvent {
    pub after_ms: i64,
    pub caps_lock: Option<bool>,
}

/// Reads the contents of a fake keyboard file. The error is the message of E0513.
pub fn parse_fake_keyboard(text: &str) -> Result<FakeKeyboard, String> {
    let raw: RawFile = serde_json::from_str(text).map_err(|e| format!("the fake keyboard file is not valid: {e}"))?;
    for (index, event) in raw.events.iter().enumerate() {
        if event.after_ms < 0 {
            return Err(format!(
                "the fake keyboard file: events[{index}].after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
    }
    let events = raw.events.into_iter().map(|e| FakeEvent { after_ms: e.after_ms, caps_lock: e.caps_lock }).collect();
    Ok(FakeKeyboard { caps_lock: raw.caps_lock, events })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_and_its_changes_are_read() {
        let file = parse_fake_keyboard(r#"{"caps_lock": true, "events": [{"after_ms": 500, "caps_lock": false}]}"#)
            .expect("a valid file");
        assert_eq!(file.caps_lock, Some(true));
        assert_eq!(file.events, vec![FakeEvent { after_ms: 500, caps_lock: Some(false) }]);
    }

    #[test]
    fn a_file_without_a_light_is_a_machine_without_one() {
        assert_eq!(parse_fake_keyboard("{}").expect("no light").caps_lock, None);
        assert_eq!(parse_fake_keyboard(r#"{"caps_lock": null}"#).expect("null").caps_lock, None);
    }

    #[test]
    fn a_negative_time_and_a_file_of_another_shape_are_refused() {
        let negative = parse_fake_keyboard(r#"{"events": [{"after_ms": -1, "caps_lock": true}]}"#).unwrap_err();
        assert_eq!(negative, "the fake keyboard file: events[0].after_ms must be zero or more, found -1");
        assert!(parse_fake_keyboard(r#"{"caps": true}"#)
            .unwrap_err()
            .starts_with("the fake keyboard file is not valid"));
        assert!(parse_fake_keyboard(r#"{"caps_lock": "on"}"#)
            .unwrap_err()
            .starts_with("the fake keyboard file is not valid"));
    }
}
