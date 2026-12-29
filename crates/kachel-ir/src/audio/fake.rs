//! The fake of `kachel/audio` for `--fake audio=FILE` (ADR 0113, #287). The file gives the devices and the streams, and its
//! `events` are the script: each `{"after_ms": N, ...}` replaces what it names (`connected`, `devices`, `streams`; a list is
//! replaced as a whole) when its time comes. The file is checked as a whole when it is read (E0513): a volume that is
//! negative or not finite, two entries with one id, and a negative `after_ms` are refused, and the message names the place.
//!
//! While `connected` is false the program sees an empty listing; the lists come back with it.

use serde::Deserialize;

use super::model::{Device, Listing, Stream};

fn yes() -> bool {
    true
}

fn one() -> f64 {
    1.0
}

/// A file of the fake: the state at the start, and the script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default = "yes")]
    pub connected: bool,
    #[serde(default)]
    pub devices: Vec<FakeDevice>,
    #[serde(default)]
    pub streams: Vec<FakeStream>,
    #[serde(default)]
    pub events: Vec<FakeEvent>,
}

/// A device of the file. Its `title` is its `name` when the file gives none.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeDevice {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub input: bool,
    #[serde(default = "one")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub default: bool,
}

/// A stream of the file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeStream {
    pub id: u32,
    pub app: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub binary: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default = "one")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub recording: bool,
    #[serde(default)]
    pub listens: bool,
}

/// One scripted event: what it names is replaced when `after_ms` has passed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub after_ms: i64,
    #[serde(default)]
    pub connected: Option<bool>,
    #[serde(default)]
    pub devices: Option<Vec<FakeDevice>>,
    #[serde(default)]
    pub streams: Option<Vec<FakeStream>>,
}

/// Reads the contents of a fake audio file. The error is the message of E0513.
pub fn parse_fake_audio(text: &str) -> Result<FakeFile, String> {
    let file: FakeFile = serde_json::from_str(text).map_err(|e| format!("the fake audio file is not valid: {e}"))?;
    check_lists(&file.devices, &file.streams, "").map_err(|why| format!("the fake audio file: {why}"))?;
    for (index, event) in file.events.iter().enumerate() {
        let place = format!("events[{index}]");
        if event.after_ms < 0 {
            return Err(format!(
                "the fake audio file: {place}.after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
        if event.devices.is_some() || event.streams.is_some() {
            let devices = event.devices.clone().unwrap_or_default();
            let streams = event.streams.clone().unwrap_or_default();
            check_lists(&devices, &streams, &place).map_err(|why| format!("the fake audio file: {why}"))?;
        }
    }
    Ok(file)
}

/// The check of one state of lists: volumes are zero or more and finite, and no two entries share an id.
fn check_lists(devices: &[FakeDevice], streams: &[FakeStream], place: &str) -> Result<(), String> {
    let prefix = if place.is_empty() { String::new() } else { format!("{place}.") };
    let mut ids = std::collections::BTreeSet::new();
    for (index, device) in devices.iter().enumerate() {
        check_volume(device.volume, &format!("{prefix}devices[{index}]"))?;
        if !ids.insert(device.id) {
            return Err(format!("{prefix}devices[{index}]: two entries have the id {}", device.id));
        }
    }
    for (index, stream) in streams.iter().enumerate() {
        check_volume(stream.volume, &format!("{prefix}streams[{index}]"))?;
        if !ids.insert(stream.id) {
            return Err(format!("{prefix}streams[{index}]: two entries have the id {}", stream.id));
        }
    }
    Ok(())
}

fn check_volume(volume: f64, place: &str) -> Result<(), String> {
    if volume.is_finite() && volume >= 0.0 {
        Ok(())
    } else {
        Err(format!("{place}.volume must be zero or more and finite, found {volume}"))
    }
}

/// The state of the fake while the program runs: the lists as the last event (or the file) left them, and the events
/// that still wait. The loop schedules the waiting events; a reload takes the state and the waiting events over.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeAudio {
    pub connected: bool,
    pub devices: Vec<FakeDevice>,
    pub streams: Vec<FakeStream>,
    pub events: Vec<FakeEvent>,
}

impl FakeAudio {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeAudio {
        FakeAudio { connected: file.connected, devices: file.devices, streams: file.streams, events: file.events }
    }

    /// Applies an event: what it names is replaced, nothing else.
    pub fn apply(&mut self, event: &FakeEvent) {
        if let Some(connected) = event.connected {
            self.connected = connected;
        }
        if let Some(devices) = &event.devices {
            self.devices = devices.clone();
        }
        if let Some(streams) = &event.streams {
            self.streams = streams.clone();
        }
    }

    /// The listing as the program sees it now: empty while not connected; devices by title then id, streams by id.
    pub fn listing(&self) -> Listing {
        if !self.connected {
            return Listing::default();
        }
        let mut devices: Vec<Device> = self
            .devices
            .iter()
            .map(|d| Device {
                id: d.id,
                name: d.name.clone(),
                title: d.title.clone().unwrap_or_else(|| d.name.clone()),
                input: d.input,
                volume: d.volume,
                muted: d.muted,
                default: d.default,
            })
            .collect();
        devices.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        let mut streams: Vec<Stream> = self
            .streams
            .iter()
            .map(|s| Stream {
                id: s.id,
                app: s.app.clone(),
                title: s.title.clone(),
                binary: s.binary.clone(),
                icon: s.icon.clone(),
                volume: s.volume,
                muted: s.muted,
                recording: s.recording,
                listens: s.listens,
            })
            .collect();
        streams.sort_by_key(|s| s.id);
        Listing { connected: true, devices, streams }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> FakeFile {
        parse_fake_audio(text).expect("a valid file")
    }

    fn refused(text: &str) -> String {
        parse_fake_audio(text).expect_err("a file that is refused")
    }

    #[test]
    fn a_device_needs_an_id_and_a_name_and_takes_the_defaults() {
        let listing = FakeAudio::new(file(r#"{"devices": [{"id": 40, "name": "speakers"}]}"#)).listing();
        assert!(listing.connected);
        let device = &listing.devices[0];
        assert_eq!((device.id, device.name.as_str(), device.title.as_str()), (40, "speakers", "speakers"));
        assert_eq!((device.input, device.volume, device.muted, device.default), (false, 1.0, false, false));
        assert!(parse_fake_audio(r#"{"devices": [{"name": "speakers"}]}"#).is_err(), "an id is required");
        assert!(parse_fake_audio(r#"{"devices": [{"id": 40}]}"#).is_err(), "a name is required");
    }

    #[test]
    fn a_stream_needs_an_id_and_an_app() {
        assert!(parse_fake_audio(r#"{"streams": [{"id": 70}]}"#).is_err());
        assert!(parse_fake_audio(r#"{"streams": [{"app": "Firefox"}]}"#).is_err());
        let listing = FakeAudio::new(file(r#"{"streams": [{"id": 70, "app": "Firefox"}]}"#)).listing();
        let stream = &listing.streams[0];
        assert_eq!((stream.id, stream.app.as_str(), stream.title.as_str()), (70, "Firefox", ""));
        assert_eq!((stream.volume, stream.muted, stream.recording, stream.listens), (1.0, false, false, false));
    }

    #[test]
    fn an_unknown_field_is_refused() {
        assert!(parse_fake_audio(r#"{"devicez": []}"#).is_err());
        assert!(parse_fake_audio(r#"{"devices": [{"id": 1, "name": "a", "colour": "red"}]}"#).is_err());
    }

    #[test]
    fn a_negative_or_missing_volume_is_refused_with_its_place() {
        let why = refused(r#"{"devices": [{"id": 1, "name": "a", "volume": -0.5}]}"#);
        assert!(why.contains("devices[0].volume") && why.contains("-0.5"), "{why}");
        let why = refused(r#"{"streams": [{"id": 1, "app": "a", "volume": -1}]}"#);
        assert!(why.contains("streams[0].volume"), "{why}");
        let why = refused(r#"{"events": [{"after_ms": 5, "devices": [{"id": 1, "name": "a", "volume": -2}]}]}"#);
        assert!(why.contains("events[0].devices[0].volume"), "{why}");
    }

    #[test]
    fn two_entries_with_one_id_are_refused_with_their_place() {
        let why = refused(r#"{"devices": [{"id": 40, "name": "a"}, {"id": 40, "name": "b"}]}"#);
        assert!(why.contains("devices[1]") && why.contains("id 40"), "{why}");
        let why = refused(r#"{"devices": [{"id": 40, "name": "a"}], "streams": [{"id": 40, "app": "b"}]}"#);
        assert!(why.contains("streams[0]") && why.contains("id 40"), "{why}");
        let why =
            refused(r#"{"events": [{"after_ms": 5, "streams": [{"id": 9, "app": "a"}, {"id": 9, "app": "b"}]}]}"#);
        assert!(why.contains("events[0].streams[1]"), "{why}");
    }

    #[test]
    fn a_negative_after_ms_is_refused_with_its_place() {
        let why = refused(r#"{"events": [{"after_ms": 1}, {"after_ms": -5, "connected": false}]}"#);
        assert!(why.contains("events[1].after_ms") && why.contains("-5"), "{why}");
    }

    #[test]
    fn an_event_replaces_what_it_names_and_nothing_else() {
        let mut fake = FakeAudio::new(file(
            r#"{"devices": [{"id": 40, "name": "speakers"}], "streams": [{"id": 70, "app": "Firefox"}]}"#,
        ));
        let event = FakeEvent { after_ms: 1, connected: None, devices: Some(vec![]), streams: None };
        fake.apply(&event);
        assert!(fake.devices.is_empty());
        assert_eq!(fake.streams.len(), 1, "the streams are kept");
        assert!(fake.connected, "the connection is kept");
    }

    #[test]
    fn while_not_connected_the_listing_is_empty_and_the_lists_come_back() {
        let mut fake = FakeAudio::new(file(
            r#"{"devices": [{"id": 40, "name": "speakers"}], "streams": [{"id": 70, "app": "Firefox"}]}"#,
        ));
        fake.apply(&FakeEvent { after_ms: 1, connected: Some(false), devices: None, streams: None });
        assert_eq!(fake.listing(), Listing::default());
        fake.apply(&FakeEvent { after_ms: 2, connected: Some(true), devices: None, streams: None });
        let listing = fake.listing();
        assert_eq!((listing.devices.len(), listing.streams.len()), (1, 1));
    }

    #[test]
    fn devices_are_by_title_then_id_and_streams_by_id() {
        let listing = FakeAudio::new(file(
            r#"{"devices": [
                {"id": 50, "name": "b", "title": "Zeta"},
                {"id": 41, "name": "c", "title": "Alpha"},
                {"id": 40, "name": "d", "title": "Alpha"}],
              "streams": [{"id": 90, "app": "x"}, {"id": 70, "app": "y"}]}"#,
        ))
        .listing();
        let ids: Vec<u32> = listing.devices.iter().map(|d| d.id).collect();
        assert_eq!(ids, [40, 41, 50]);
        let streams: Vec<u32> = listing.streams.iter().map(|s| s.id).collect();
        assert_eq!(streams, [70, 90]);
    }

    #[test]
    fn a_volume_above_one_is_shown_as_it_is() {
        let listing = FakeAudio::new(file(r#"{"devices": [{"id": 1, "name": "a", "volume": 1.4}]}"#)).listing();
        assert_eq!(listing.devices[0].volume, 1.4);
    }
}
