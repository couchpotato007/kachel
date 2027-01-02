//! The fake of `kachel/audio` for `--fake audio=FILE` (ADR 0113, #287, #330). The file gives the cards, the devices and the
//! streams, and its `events` are the script: each `{"after_ms": N, ...}` replaces what it names (`connected`, `cards`, `devices`,
//! `streams`; a list is replaced as a whole) when its time comes. The file is checked as a whole when it is read (E0513): a
//! volume that is negative or not finite, two entries with one id (the cards share the id space with the devices and the
//! streams), a repeated index, a reference to a card, a device or a port that the file does not have, a balance outside -1..1,
//! and a negative `after_ms` are refused, and the message names the place.
//!
//! While `connected` is false the program sees an empty listing; the lists come back with it.
//!
//! The cards (#330): a card without `profile` is off. A device with a `card` is listed only while its card has a profile, and,
//! when it gives `profiles`, while that profile is one of them; a device without `card` is always listed. A stream without
//! `device` follows the default of its kind; its listing gives the device it plays on now.

use std::path::PathBuf;

use serde::Deserialize;

use super::model::{check_route, Card, Device, Listing, Plug, Port, Profile, Route, Stream};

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
    pub cards: Vec<FakeCard>,
    #[serde(default)]
    pub devices: Vec<FakeDevice>,
    #[serde(default)]
    pub streams: Vec<FakeStream>,
    #[serde(default)]
    pub events: Vec<FakeEvent>,
    /// The tones of the spectrum over time (#355): each entry is a script event from its `at_ms` on.
    #[serde(default)]
    pub spectrum: Vec<FakeSpectrum>,
}

/// A card of the file. Its `title` is its `name` when the file gives none; `profile` is the active profile, and a card without
/// it is off.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeCard {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub profile: Option<u32>,
    #[serde(default)]
    pub profiles: Vec<FakeProfile>,
}

/// A profile of a card. `available` is false when PipeWire says "no" (the profile can still be chosen).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeProfile {
    pub index: u32,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "yes")]
    pub available: bool,
}

/// A port of a device. `plugged` is "yes", "no" or "unknown" (the default).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakePort {
    pub index: u32,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub plugged: FakePlugged,
}

/// What a file says about a port's plug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FakePlugged {
    Yes,
    No,
    #[default]
    Unknown,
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
    /// The card of the device; a device without one is not on a card.
    #[serde(default)]
    pub card: Option<u32>,
    /// The profiles of its card that list it; absent: any profile of the card.
    #[serde(default)]
    pub profiles: Option<Vec<u32>>,
    #[serde(default)]
    pub ports: Vec<FakePort>,
    /// The chosen port (one of `ports`).
    #[serde(default)]
    pub port: Option<u32>,
    /// The balance, -1.0 to 1.0; absent is 0.0 (even).
    #[serde(default)]
    pub balance: Option<f64>,
    /// True for a device with one channel: it has no balance.
    #[serde(default)]
    pub mono: bool,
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
    /// The device the stream was moved to; absent: it follows the default of its kind.
    #[serde(default)]
    pub device: Option<u32>,
}

/// One scripted event: what it names is replaced when `after_ms` has passed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub after_ms: i64,
    #[serde(default)]
    pub connected: Option<bool>,
    #[serde(default)]
    pub cards: Option<Vec<FakeCard>>,
    #[serde(default)]
    pub devices: Option<Vec<FakeDevice>>,
    #[serde(default)]
    pub streams: Option<Vec<FakeStream>>,
    /// The tones that the spectrum is made of from this event on (`spectrum` of the file, #355).
    #[serde(default)]
    pub tones: Option<Vec<FakeTone>>,
}

/// A tone of the fake's spectrum: its frequency in Hz and its level, 0.0 (silent) to 1.0 (full scale).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeTone {
    pub hz: f64,
    pub level: f64,
}

/// A change of the tones of the spectrum at `at_ms` (the same clock as the script's `after_ms`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeSpectrum {
    pub at_ms: i64,
    pub tones: Vec<FakeTone>,
}

/// Reads the contents of a fake audio file. The error is the message of E0513.
pub fn parse_fake_audio(text: &str) -> Result<FakeFile, String> {
    let file: FakeFile = serde_json::from_str(text).map_err(|e| format!("the fake audio file is not valid: {e}"))?;
    // The references (a device's card, a stream's device) may name an entry of any state of the file.
    let mut known_cards: Vec<u32> = file.cards.iter().map(|c| c.id).collect();
    let mut known_devices: Vec<u32> = file.devices.iter().map(|d| d.id).collect();
    for event in &file.events {
        known_cards.extend(event.cards.iter().flatten().map(|c| c.id));
        known_devices.extend(event.devices.iter().flatten().map(|d| d.id));
    }
    let known = Known { cards: known_cards, devices: known_devices };
    check_state(&file.cards, &file.devices, &file.streams, "", &known)
        .map_err(|why| format!("the fake audio file: {why}"))?;
    for (index, event) in file.events.iter().enumerate() {
        let place = format!("events[{index}]");
        if event.after_ms < 0 {
            return Err(format!(
                "the fake audio file: {place}.after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
        if event.cards.is_some() || event.devices.is_some() || event.streams.is_some() {
            let cards = event.cards.clone().unwrap_or_default();
            let devices = event.devices.clone().unwrap_or_default();
            let streams = event.streams.clone().unwrap_or_default();
            check_state(&cards, &devices, &streams, &format!("{place}."), &known)
                .map_err(|why| format!("the fake audio file: {why}"))?;
        }
    }
    for (index, entry) in file.spectrum.iter().enumerate() {
        let place = format!("spectrum[{index}]");
        if entry.at_ms < 0 {
            return Err(format!("the fake audio file: {place}.at_ms must be zero or more, found {}", entry.at_ms));
        }
        for (tone, fake) in entry.tones.iter().enumerate() {
            if !(fake.hz.is_finite() && fake.hz > 0.0) {
                return Err(format!(
                    "the fake audio file: {place}.tones[{tone}].hz must be above zero, found {}",
                    fake.hz
                ));
            }
            if !(fake.level.is_finite() && (0.0..=1.0).contains(&fake.level)) {
                return Err(format!(
                    "the fake audio file: {place}.tones[{tone}].level must be from 0.0 to 1.0, found {}",
                    fake.level
                ));
            }
        }
    }
    Ok(file)
}

/// The ids that the references of a file may name.
struct Known {
    cards: Vec<u32>,
    devices: Vec<u32>,
}

/// The check of one state of lists: volumes are zero or more and finite, and no two entries share an id; the ports, profiles,
/// balances and references of each entry are consistent with the file.
fn check_state(
    cards: &[FakeCard],
    devices: &[FakeDevice],
    streams: &[FakeStream],
    prefix: &str,
    known: &Known,
) -> Result<(), String> {
    let mut ids = std::collections::BTreeSet::new();
    for (index, card) in cards.iter().enumerate() {
        if !ids.insert(card.id) {
            return Err(format!("{prefix}cards[{index}]: two entries have the id {}", card.id));
        }
        let mut indices = std::collections::BTreeSet::new();
        for profile in &card.profiles {
            if !indices.insert(profile.index) {
                return Err(format!("{prefix}cards[{index}]: two profiles have the index {}", profile.index));
            }
        }
        if let Some(active) = card.profile {
            if !card.profiles.iter().any(|p| p.index == active) {
                return Err(format!("{prefix}cards[{index}].profile {active} is not one of its profiles"));
            }
        }
    }
    for (index, device) in devices.iter().enumerate() {
        check_volume(device.volume, &format!("{prefix}devices[{index}]"))?;
        if !ids.insert(device.id) {
            return Err(format!("{prefix}devices[{index}]: two entries have the id {}", device.id));
        }
        check_device(device, cards, &format!("{prefix}devices[{index}]"), known)?;
    }
    for (index, stream) in streams.iter().enumerate() {
        check_volume(stream.volume, &format!("{prefix}streams[{index}]"))?;
        if !ids.insert(stream.id) {
            return Err(format!("{prefix}streams[{index}]: two entries have the id {}", stream.id));
        }
        if let Some(device) = stream.device {
            if !known.devices.contains(&device) {
                return Err(format!("{prefix}streams[{index}].device {device} is not a device of the file"));
            }
        }
    }
    Ok(())
}

fn check_device(device: &FakeDevice, cards: &[FakeCard], place: &str, known: &Known) -> Result<(), String> {
    let mut indices = std::collections::BTreeSet::new();
    for port in &device.ports {
        if !indices.insert(port.index) {
            return Err(format!("{place}: two ports have the index {}", port.index));
        }
    }
    if let Some(port) = device.port {
        if !device.ports.iter().any(|p| p.index == port) {
            return Err(format!("{place}.port {port} is not one of its ports"));
        }
    }
    if let Some(card) = device.card {
        if !known.cards.contains(&card) {
            return Err(format!("{place}.card {card} is not a card of the file"));
        }
    }
    if let Some(profiles) = &device.profiles {
        let Some(card) = device.card else {
            return Err(format!("{place}.profiles needs a card"));
        };
        // The card may be in another state of the file: then its profiles are not checked here.
        if let Some(card) = cards.iter().find(|c| c.id == card) {
            for profile in profiles {
                if !card.profiles.iter().any(|p| p.index == *profile) {
                    return Err(format!("{place}.profiles {profile} is not a profile of its card"));
                }
            }
        }
    }
    if let Some(balance) = device.balance {
        if device.mono {
            return Err(format!("{place}: mono and balance cannot both be given"));
        }
        if !(-1.0..=1.0).contains(&balance) {
            return Err(format!("{place}.balance must be from -1 to 1, found {balance}"));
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
    /// The tones of the spectrum now: the last `tones` event (none is silence).
    pub tones: Vec<FakeTone>,
    pub connected: bool,
    pub cards: Vec<FakeCard>,
    pub devices: Vec<FakeDevice>,
    pub streams: Vec<FakeStream>,
    pub events: Vec<FakeEvent>,
    /// The accepted actions, one JSON line each (`--fake-log`): `{"AudioVolume":{...}}`, `{"AudioMute":{...}}`, `{"AudioDefault":{...}}`,
    /// and `{"AudioProfile":{...}}`, `{"AudioPort":{...}}`, `{"AudioBalance":{...}}`, `{"AudioStreamDevice":{...}}`.
    pub log: Vec<String>,
    /// The file of `--fake-log`: each accepted action is appended to it as well (`log` keeps the lines too).
    pub log_file: Option<PathBuf>,
}

impl FakeAudio {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeAudio {
        // The spectrum's changes are script events too: they wait with the others and are scheduled by the loop.
        let mut events = file.events;
        events.extend(file.spectrum.into_iter().map(|entry| FakeEvent {
            after_ms: entry.at_ms,
            connected: None,
            cards: None,
            devices: None,
            streams: None,
            tones: Some(entry.tones),
        }));
        FakeAudio {
            tones: Vec::new(),
            connected: file.connected,
            cards: file.cards,
            devices: file.devices,
            streams: file.streams,
            events,
            log: Vec::new(),
            log_file: None,
        }
    }

    /// Applies an event: what it names is replaced, nothing else.
    pub fn apply(&mut self, event: &FakeEvent) {
        if let Some(tones) = &event.tones {
            self.tones = tones.clone();
        }
        if let Some(connected) = event.connected {
            self.connected = connected;
        }
        if let Some(cards) = &event.cards {
            self.cards = cards.clone();
        }
        if let Some(devices) = &event.devices {
            self.devices = devices.clone();
        }
        if let Some(streams) = &event.streams {
            self.streams = streams.clone();
        }
    }

    /// The values of the spectrum for `bands` bands from the tones now: the level of the loudest tone in each band (0.0 where
    /// there is none), on the same band edges as the real spectrum (#355). While not connected every value is 0.0.
    pub fn spectrum(&self, bands: usize) -> Vec<f64> {
        if !self.connected {
            return vec![0.0; bands];
        }
        let edges = super::spectrum::band_edges(bands);
        (0..bands)
            .map(|b| {
                self.tones
                    .iter()
                    .filter(|t| t.hz >= edges[b] && t.hz < edges[b + 1])
                    .fold(0.0, |loudest: f64, t| loudest.max(t.level))
            })
            .collect()
    }

    /// Sets the volume of a device or a stream, limited to 0.0 to 1.5, and logs it. The checks come in this order: the
    /// connection, the id, the number. A refused action changes nothing and logs nothing.
    pub fn set_volume(&mut self, id: u32, volume: f64) -> Result<(), String> {
        self.check_target(id)?;
        if volume.is_nan() {
            return Err("the volume is not a number".to_string());
        }
        let volume = volume.clamp(0.0, 1.5);
        if let Some(device) = self.devices.iter_mut().find(|d| d.id == id) {
            device.volume = volume;
        } else if let Some(stream) = self.streams.iter_mut().find(|s| s.id == id) {
            stream.volume = volume;
        }
        self.record(serde_json::json!({"AudioVolume": {"id": id, "volume": volume}}));
        Ok(())
    }

    /// Mutes or unmutes a device or a stream, and logs it. The volume stays.
    pub fn set_muted(&mut self, id: u32, muted: bool) -> Result<(), String> {
        self.check_target(id)?;
        if let Some(device) = self.devices.iter_mut().find(|d| d.id == id) {
            device.muted = muted;
        } else if let Some(stream) = self.streams.iter_mut().find(|s| s.id == id) {
            stream.muted = muted;
        }
        self.record(serde_json::json!({"AudioMute": {"id": id, "muted": muted}}));
        Ok(())
    }

    /// Makes a device the default of its kind (an output or a microphone); the others of its kind lose the flag. A stream
    /// cannot be a default.
    pub fn set_default(&mut self, id: u32) -> Result<(), String> {
        self.check_target(id)?;
        let Some(input) = self.devices.iter().find(|d| d.id == id).map(|d| d.input) else {
            return Err(format!("the stream {id} cannot be a default device"));
        };
        for device in self.devices.iter_mut().filter(|d| d.input == input) {
            device.default = device.id == id;
        }
        self.record(serde_json::json!({"AudioDefault": {"id": id}}));
        Ok(())
    }

    /// Sets a card's profile, a device's port or balance, or the device of a stream, as `check_route` allows (on the listing
    /// as it is now), and logs it. A balance above 1.0 (or below -1.0) is limited to it, as the volume is.
    pub fn set_route(&mut self, route: Route) -> Result<(), String> {
        check_route(&self.listing(), &route)?;
        match route {
            Route::Profile { card, profile } => {
                if let Some(card) = self.cards.iter_mut().find(|c| i64::from(c.id) == card) {
                    card.profile = u32::try_from(profile).ok();
                }
                self.record(serde_json::json!({"AudioProfile": {"card": card, "profile": profile}}));
            }
            Route::Port { device, port } => {
                if let Some(device) = self.devices.iter_mut().find(|d| i64::from(d.id) == device) {
                    device.port = u32::try_from(port).ok();
                }
                self.record(serde_json::json!({"AudioPort": {"id": device, "port": port}}));
            }
            Route::Balance { device, balance } => {
                let balance = balance.clamp(-1.0, 1.0);
                if let Some(device) = self.devices.iter_mut().find(|d| i64::from(d.id) == device) {
                    device.balance = Some(balance);
                }
                self.record(serde_json::json!({"AudioBalance": {"id": device, "balance": balance}}));
            }
            Route::StreamDevice { stream, device } => {
                let chosen = device.and_then(|d| u32::try_from(d).ok());
                if let Some(stream) = self.streams.iter_mut().find(|s| i64::from(s.id) == stream) {
                    stream.device = chosen;
                }
                self.record(serde_json::json!({"AudioStreamDevice": {"id": stream, "device": device}}));
            }
        }
        Ok(())
    }

    /// Logs an accepted action: one line in `log`, and appended to the log file when there is one.
    fn record(&mut self, line: serde_json::Value) {
        let line = line.to_string();
        if let Some(path) = &self.log_file {
            crate::fs::append_log(path, &line);
        }
        self.log.push(line);
    }

    /// The connection and the id, in this order: the errors of an action on a missing device or stream.
    fn check_target(&self, id: u32) -> Result<(), String> {
        if !self.connected {
            return Err("PipeWire is not connected".to_string());
        }
        if !self.devices.iter().any(|d| d.id == id) && !self.streams.iter().any(|s| s.id == id) {
            return Err(format!("there is no device or stream with the id {id}"));
        }
        Ok(())
    }

    /// Whether a device is in the listing: one without a card always is; one on a card is while the card has a profile, and
    /// that profile is one of the device's `profiles` when it gives any.
    fn is_listed(&self, device: &FakeDevice) -> bool {
        let Some(card_id) = device.card else {
            return true;
        };
        let Some(card) = self.cards.iter().find(|c| c.id == card_id) else {
            return false;
        };
        match card.profile {
            None => false,
            Some(active) => device.profiles.as_ref().is_none_or(|list| list.contains(&active)),
        }
    }

    /// The listing as the program sees it now: empty while not connected; cards by title then id; devices by title then id;
    /// streams by id.
    pub fn listing(&self) -> Listing {
        if !self.connected {
            return Listing::default();
        }
        let mut cards: Vec<Card> = self.cards.iter().map(card_of_file).collect();
        cards.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        let mut devices: Vec<Device> = self.devices.iter().filter(|d| self.is_listed(d)).map(device_of_file).collect();
        devices.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        let mut streams: Vec<Stream> = self
            .streams
            .iter()
            .map(|s| {
                // The chosen device while it is listed; else the default of the stream's kind.
                let chosen = s.device.filter(|id| devices.iter().any(|d| d.id == *id));
                let device =
                    chosen.or_else(|| devices.iter().find(|d| d.default && d.input == s.recording).map(|d| d.id));
                Stream {
                    id: s.id,
                    app: s.app.clone(),
                    title: s.title.clone(),
                    binary: s.binary.clone(),
                    icon: s.icon.clone(),
                    volume: s.volume,
                    muted: s.muted,
                    recording: s.recording,
                    listens: s.listens,
                    device,
                    follows: s.device.is_none(),
                }
            })
            .collect();
        streams.sort_by_key(|s| s.id);
        Listing { connected: true, devices, streams, cards }
    }
}

fn card_of_file(card: &FakeCard) -> Card {
    Card {
        id: card.id,
        name: card.name.clone(),
        title: card.title.clone().unwrap_or_else(|| card.name.clone()),
        profile: card.profile,
        profiles: card
            .profiles
            .iter()
            .map(|p| Profile {
                index: p.index,
                name: p.name.clone(),
                title: p.title.clone().unwrap_or_else(|| p.name.clone()),
                available: p.available,
            })
            .collect(),
    }
}

fn device_of_file(device: &FakeDevice) -> Device {
    Device {
        id: device.id,
        name: device.name.clone(),
        title: device.title.clone().unwrap_or_else(|| device.name.clone()),
        input: device.input,
        volume: device.volume,
        muted: device.muted,
        default: device.default,
        card: device.card,
        ports: device
            .ports
            .iter()
            .map(|p| Port {
                index: p.index,
                name: p.name.clone(),
                title: p.title.clone().unwrap_or_else(|| p.name.clone()),
                plug: match p.plugged {
                    FakePlugged::Yes => Plug::Plugged,
                    FakePlugged::No => Plug::Unplugged,
                    FakePlugged::Unknown => Plug::Unknown,
                },
                chosen: device.port == Some(p.index),
            })
            .collect(),
        balance: if device.mono { None } else { Some(device.balance.unwrap_or(0.0)) },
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
        let event =
            FakeEvent { after_ms: 1, connected: None, devices: Some(vec![]), streams: None, cards: None, tones: None };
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
        fake.apply(&FakeEvent {
            after_ms: 1,
            connected: Some(false),
            devices: None,
            streams: None,
            cards: None,
            tones: None,
        });
        assert_eq!(fake.listing(), Listing::default());
        fake.apply(&FakeEvent {
            after_ms: 2,
            connected: Some(true),
            devices: None,
            streams: None,
            cards: None,
            tones: None,
        });
        let listing = fake.listing();
        assert_eq!((listing.devices.len(), listing.streams.len()), (1, 1));
    }

    #[test]
    fn while_not_connected_the_spectrum_is_silent_and_the_tones_come_back() {
        let mut fake = FakeAudio::new(file(r#"{"devices": [{"id": 40, "name": "speakers"}]}"#));
        fake.tones = vec![FakeTone { hz: 1000.0, level: 0.8 }];
        let loudest = |fake: &FakeAudio| fake.spectrum(32).into_iter().fold(0.0, f64::max);
        assert_eq!(loudest(&fake), 0.8);
        fake.connected = false;
        assert_eq!(loudest(&fake), 0.0);
        fake.connected = true;
        assert_eq!(loudest(&fake), 0.8);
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

    fn device_volume(fake: &FakeAudio, id: u32) -> f64 {
        fake.listing().devices.iter().find(|d| d.id == id).expect("the device is listed").volume
    }

    fn fake_with_devices() -> FakeAudio {
        FakeAudio::new(file(
            r#"{"devices": [
                {"id": 40, "name": "speakers", "title": "Speakers", "default": true, "volume": 0.5},
                {"id": 41, "name": "headphones", "title": "Headphones"},
                {"id": 42, "name": "mic", "title": "Mic", "input": true, "default": true}],
              "streams": [{"id": 70, "app": "Firefox", "volume": 0.6}]}"#,
        ))
    }

    #[test]
    fn a_volume_is_applied_and_logged_as_it_is_limited() {
        let mut fake = fake_with_devices();
        fake.set_volume(40, 0.45).unwrap();
        fake.set_volume(70, 1.7).unwrap();
        assert_eq!(device_volume(&fake, 40), 0.45);
        assert_eq!(fake.listing().streams[0].volume, 1.5, "a volume is limited to 1.5");
        assert_eq!(
            fake.log,
            vec![r#"{"AudioVolume":{"id":40,"volume":0.45}}"#, r#"{"AudioVolume":{"id":70,"volume":1.5}}"#]
        );
    }

    #[test]
    fn a_mute_is_applied_and_logged_and_keeps_the_volume() {
        let mut fake = fake_with_devices();
        fake.set_muted(40, true).unwrap();
        let speakers = fake.listing().devices.into_iter().find(|d| d.id == 40).unwrap();
        assert!(speakers.muted);
        assert_eq!(speakers.volume, 0.5, "a mute does not change the volume");
        assert_eq!(fake.log, vec![r#"{"AudioMute":{"id":40,"muted":true}}"#]);
    }

    #[test]
    fn a_default_output_takes_the_flag_from_the_other_outputs_only() {
        let mut fake = fake_with_devices();
        fake.set_default(41).unwrap();
        let listing = fake.listing();
        let defaults: Vec<_> = listing.devices.iter().map(|d| (d.id, d.default)).collect();
        assert_eq!(defaults, vec![(41, true), (42, true), (40, false)], "the microphone keeps its default");
        assert_eq!(fake.log, vec![r#"{"AudioDefault":{"id":41}}"#]);
    }

    #[test]
    fn a_default_microphone_is_chosen_by_its_kind() {
        let mut fake = fake_with_devices();
        fake.apply(&FakeEvent {
            after_ms: 1,
            connected: None,
            tones: None,
            devices: Some(vec![
                FakeDevice {
                    id: 42,
                    name: "mic".into(),
                    title: None,
                    input: true,
                    volume: 1.0,
                    muted: false,
                    default: true,
                    card: None,
                    profiles: None,
                    ports: Vec::new(),
                    port: None,
                    balance: None,
                    mono: false,
                },
                FakeDevice {
                    id: 43,
                    name: "mic2".into(),
                    title: None,
                    input: true,
                    volume: 1.0,
                    muted: false,
                    default: false,
                    card: None,
                    profiles: None,
                    ports: Vec::new(),
                    port: None,
                    balance: None,
                    mono: false,
                },
            ]),
            streams: None,
            cards: None,
        });
        fake.set_default(43).unwrap();
        let defaults: Vec<_> = fake.listing().devices.iter().map(|d| (d.id, d.default)).collect();
        assert_eq!(defaults, vec![(42, false), (43, true)]);
    }

    #[test]
    fn an_action_on_a_gone_id_or_without_a_connection_is_an_error_and_logs_nothing() {
        let mut fake = fake_with_devices();
        assert_eq!(fake.set_volume(7, 0.5), Err("there is no device or stream with the id 7".to_string()));
        assert_eq!(fake.set_muted(7, true), Err("there is no device or stream with the id 7".to_string()));
        assert_eq!(fake.set_default(7), Err("there is no device or stream with the id 7".to_string()));
        assert!(fake.log.is_empty());
        fake.apply(&FakeEvent {
            after_ms: 1,
            connected: Some(false),
            devices: None,
            streams: None,
            cards: None,
            tones: None,
        });
        assert_eq!(
            fake.set_volume(40, 0.5),
            Err("PipeWire is not connected".to_string()),
            "the connection is checked first"
        );
        assert!(fake.log.is_empty());
    }

    #[test]
    fn an_accepted_action_goes_to_the_log_file_and_a_refused_one_does_not() {
        let path = std::env::temp_dir().join(format!("kachel-audio-log-test-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut fake = fake_with_devices();
        fake.log_file = Some(path.clone());
        assert_eq!(fake.set_volume(40, 2.0), Ok(()));
        assert_eq!(fake.set_muted(40, true), Ok(()));
        assert_eq!(fake.set_default(41), Ok(()));
        assert!(fake.set_volume(7, 0.5).is_err());
        let expected = [
            r#"{"AudioVolume":{"id":40,"volume":1.5}}"#,
            r#"{"AudioMute":{"id":40,"muted":true}}"#,
            r#"{"AudioDefault":{"id":41}}"#,
        ];
        assert_eq!(fake.log, expected);
        let written = std::fs::read_to_string(&path).expect("the log file is written");
        let _ = std::fs::remove_file(&path);
        assert_eq!(written, format!("{}\n{}\n{}\n", expected[0], expected[1], expected[2]));
    }

    #[test]
    fn a_stream_cannot_be_a_default_and_a_volume_that_is_not_a_number_is_refused() {
        let mut fake = fake_with_devices();
        assert_eq!(fake.set_default(70), Err("the stream 70 cannot be a default device".to_string()));
        assert_eq!(fake.set_volume(40, f64::NAN), Err("the volume is not a number".to_string()));
        assert_eq!(fake.set_volume(40, -1.0), Ok(()));
        assert_eq!(device_volume(&fake, 40), 0.0, "below zero is zero");
        assert_eq!(fake.log.len(), 1, "only the accepted action is logged");
    }

    /// Two cards and their devices: card 31 is on its profile 0 (`off`, which lists no device of it), card 30 has no
    /// profile at all; the output 41 is on the headset card, with three ports and a balance; 42 is a mono output.
    const CARDS: &str = r#"{
        "cards": [
          {"id": 31, "name": "usb", "title": "USB card", "profile": 0,
           "profiles": [{"index": 0, "name": "off", "title": "Off"}, {"index": 1, "name": "analog"}]},
          {"id": 30, "name": "headset",
           "profiles": [{"index": 0, "name": "off"}, {"index": 1, "name": "a2dp", "available": false},
                        {"index": 2, "name": "hfp", "title": "Headset"}]}
        ],
        "devices": [
          {"id": 40, "name": "speakers", "title": "Speakers", "card": 31, "profiles": [1]},
          {"id": 41, "name": "headset-out", "title": "Headset", "card": 30, "profiles": [1, 2],
           "ports": [{"index": 0, "name": "p0"}, {"index": 1, "name": "p1", "title": "Front", "plugged": "yes"},
                     {"index": 2, "name": "p2", "plugged": "no"}],
           "port": 1, "balance": 0.5},
          {"id": 42, "name": "mono-out", "title": "Mono", "mono": true},
          {"id": 43, "name": "tv", "title": "TV", "default": true},
          {"id": 50, "name": "mic", "input": true, "default": true}
        ],
        "streams": [
          {"id": 70, "app": "Firefox", "device": 42},
          {"id": 71, "app": "Recorder", "recording": true},
          {"id": 72, "app": "cava", "listens": true}
        ]
    }"#;

    fn with_cards() -> FakeAudio {
        FakeAudio::new(file(CARDS))
    }

    fn listed_ids(fake: &FakeAudio) -> Vec<u32> {
        fake.listing().devices.iter().map(|d| d.id).collect()
    }

    #[test]
    fn cards_are_listed_by_title_then_id_with_their_profiles() {
        let listing = with_cards().listing();
        let cards: Vec<(u32, &str, Option<u32>)> =
            listing.cards.iter().map(|c| (c.id, c.title.as_str(), c.profile)).collect();
        assert_eq!(cards, vec![(31, "USB card", Some(0)), (30, "headset", None)], "a card without a profile is listed");
        let profiles: Vec<(u32, &str, bool)> =
            listing.cards[1].profiles.iter().map(|p| (p.index, p.title.as_str(), p.available)).collect();
        assert_eq!(profiles, vec![(0, "off", true), (1, "a2dp", false), (2, "Headset", true)]);
    }

    #[test]
    fn a_card_without_a_profile_or_on_another_profile_hides_its_devices() {
        let mut fake = with_cards();
        assert_eq!(listed_ids(&fake), vec![42, 43, 50], "the devices of both cards are hidden");
        fake.set_route(Route::Profile { card: 30, profile: 2 }).unwrap();
        assert_eq!(listed_ids(&fake), vec![41, 42, 43, 50], "the profile shows the device of its card");
        fake.set_route(Route::Profile { card: 31, profile: 1 }).unwrap();
        assert!(listed_ids(&fake).contains(&40), "the analog profile of the USB card shows its output");
    }

    #[test]
    fn a_device_of_a_card_knows_the_card_its_ports_and_its_balance() {
        let mut fake = with_cards();
        fake.set_route(Route::Profile { card: 30, profile: 2 }).unwrap();
        let headset = fake.listing().devices.into_iter().find(|d| d.id == 41).expect("listed");
        assert_eq!(headset.card, Some(30));
        assert_eq!(headset.balance, Some(0.5));
        let ports: Vec<(u32, &str, &str, Plug, bool)> =
            headset.ports.iter().map(|p| (p.index, p.name.as_str(), p.title.as_str(), p.plug, p.chosen)).collect();
        assert_eq!(
            ports,
            vec![
                (0, "p0", "p0", Plug::Unknown, false),
                (1, "p1", "Front", Plug::Plugged, true),
                (2, "p2", "p2", Plug::Unplugged, false),
            ],
            "the ports keep the file's order; a port without `plugged` is unknown"
        );
        let mono = fake.listing().devices.into_iter().find(|d| d.id == 42).expect("listed");
        assert_eq!((mono.card, mono.balance, mono.ports.len()), (None, None, 0));
        let mic = fake.listing().devices.into_iter().find(|d| d.id == 50).expect("listed");
        assert_eq!(mic.balance, Some(0.0), "a device without `mono` has a balance, even or 0.0");
    }

    #[test]
    fn a_stream_plays_on_its_chosen_device_or_on_the_default_of_its_kind() {
        let fake = with_cards();
        let listing = fake.listing();
        let firefox = listing.streams.iter().find(|s| s.id == 70).expect("listed");
        assert_eq!((firefox.device, firefox.follows), (Some(42), false), "the chosen device is where it plays");
        let recorder = listing.streams.iter().find(|s| s.id == 71).expect("listed");
        assert_eq!((recorder.device, recorder.follows), (Some(50), true), "a recording follows the default microphone");
        let cava = listing.streams.iter().find(|s| s.id == 72).expect("listed");
        assert_eq!((cava.device, cava.follows), (Some(43), true), "a playing stream follows the default output");
    }

    #[test]
    fn a_stream_whose_device_leaves_follows_the_default_and_goes_back_when_it_returns() {
        let mut fake = with_cards();
        let original = fake.devices.clone();
        let plays_on = |fake: &FakeAudio| fake.listing().streams.iter().find(|s| s.id == 70).and_then(|s| s.device);
        fake.apply(&FakeEvent {
            after_ms: 1,
            connected: None,
            devices: Some(vec![]),
            streams: None,
            cards: None,
            tones: None,
        });
        assert_eq!(plays_on(&fake), None, "no default output is left");
        fake.apply(&FakeEvent {
            after_ms: 2,
            connected: None,
            devices: Some(original),
            streams: None,
            cards: None,
            tones: None,
        });
        assert_eq!(plays_on(&fake), Some(42), "the chosen device is back");
    }

    #[test]
    fn a_profile_port_balance_and_stream_device_are_set_and_logged() {
        let mut fake = with_cards();
        fake.set_route(Route::Profile { card: 30, profile: 2 }).unwrap();
        fake.set_route(Route::Port { device: 41, port: 2 }).unwrap();
        fake.set_route(Route::Balance { device: 41, balance: -0.5 }).unwrap();
        fake.set_route(Route::Balance { device: 41, balance: 2.0 }).unwrap();
        fake.set_route(Route::StreamDevice { stream: 72, device: Some(41) }).unwrap_err();
        fake.set_route(Route::StreamDevice { stream: 71, device: Some(43) }).unwrap_err();
        fake.set_route(Route::StreamDevice { stream: 70, device: None }).unwrap();
        let listing = fake.listing();
        let headset = listing.devices.iter().find(|d| d.id == 41).expect("listed");
        assert_eq!(headset.balance, Some(1.0), "a balance above 1 is 1");
        assert!(headset.ports[2].chosen, "the port is chosen");
        let firefox = listing.streams.iter().find(|s| s.id == 70).expect("listed");
        assert_eq!((firefox.device, firefox.follows), (Some(43), true), "the stream follows the default again");
        assert_eq!(
            fake.log,
            vec![
                r#"{"AudioProfile":{"card":30,"profile":2}}"#,
                r#"{"AudioPort":{"id":41,"port":2}}"#,
                r#"{"AudioBalance":{"id":41,"balance":-0.5}}"#,
                r#"{"AudioBalance":{"id":41,"balance":1.0}}"#,
                r#"{"AudioStreamDevice":{"id":70,"device":null}}"#,
            ],
            "the accepted actions are logged; the refused ones are not"
        );
    }

    #[test]
    fn a_route_is_refused_with_its_reason_and_changes_nothing() {
        let mut fake = with_cards();
        let refusal = |fake: &mut FakeAudio, route: Route| fake.set_route(route).expect_err("refused");
        assert_eq!(refusal(&mut fake, Route::Profile { card: 7, profile: 0 }), "there is no card with the id 7");
        assert_eq!(refusal(&mut fake, Route::Profile { card: 30, profile: 4 }), "the card 30 has no profile 4");
        fake.set_route(Route::Profile { card: 30, profile: 2 }).unwrap();
        assert_eq!(refusal(&mut fake, Route::Port { device: 41, port: 3 }), "the device 41 has no port 3");
        assert_eq!(refusal(&mut fake, Route::Port { device: 40, port: 0 }), "there is no device with the id 40");
        assert_eq!(
            refusal(&mut fake, Route::Balance { device: 42, balance: 0.2 }),
            "the device 42 has no left and right channel"
        );
        assert_eq!(refusal(&mut fake, Route::Balance { device: 41, balance: f64::NAN }), "the balance is not a number");
        assert_eq!(
            refusal(&mut fake, Route::StreamDevice { stream: 72, device: None }),
            "the stream 72 listens to an output: its device cannot be set"
        );
        assert_eq!(
            refusal(&mut fake, Route::StreamDevice { stream: 70, device: Some(50) }),
            "the stream 70 plays: it takes an output"
        );
        assert_eq!(
            refusal(&mut fake, Route::StreamDevice { stream: 71, device: Some(43) }),
            "the stream 71 records: it takes a microphone"
        );
        assert_eq!(
            refusal(&mut fake, Route::StreamDevice { stream: 9, device: None }),
            "there is no stream with the id 9"
        );
        assert_eq!(
            refusal(&mut fake, Route::StreamDevice { stream: 70, device: Some(9) }),
            "there is no device with the id 9"
        );
        assert_eq!(fake.log, vec![r#"{"AudioProfile":{"card":30,"profile":2}}"#], "nothing else is logged");
    }

    #[test]
    fn an_event_replaces_the_cards() {
        let mut fake = with_cards();
        fake.apply(&FakeEvent {
            after_ms: 1,
            connected: None,
            devices: None,
            streams: None,
            cards: Some(vec![]),
            tones: None,
        });
        assert!(fake.listing().cards.is_empty(), "the cards of the event are the cards now");
        assert_eq!(
            listed_ids(&fake),
            vec![42, 43, 50],
            "the devices of a card that is gone are hidden, the others stay"
        );
    }

    fn refused_with(text: &str) -> String {
        parse_fake_audio(text).expect_err("a file that is refused")
    }

    #[test]
    fn a_bad_card_or_device_route_is_refused_with_its_place() {
        let why = refused_with(r#"{"cards": [{"id": 40, "name": "c"}], "devices": [{"id": 40, "name": "d"}]}"#);
        assert!(why.contains("id 40"), "{why}");
        let why = refused_with(
            r#"{"cards": [{"id": 30, "name": "c", "profiles": [{"index": 1, "name": "a"}, {"index": 1, "name": "b"}]}]}"#,
        );
        assert!(why.contains("cards[0]") && why.contains("index 1"), "{why}");
        let why = refused_with(
            r#"{"cards": [{"id": 30, "name": "c", "profile": 3, "profiles": [{"index": 1, "name": "a"}]}]}"#,
        );
        assert!(why.contains("cards[0]") && why.contains('3'), "{why}");
        let why = refused_with(
            r#"{"devices": [{"id": 41, "name": "d", "ports": [{"index": 0, "name": "a"}, {"index": 0, "name": "b"}]}]}"#,
        );
        assert!(why.contains("devices[0]") && why.contains("index 0"), "{why}");
        let why =
            refused_with(r#"{"devices": [{"id": 41, "name": "d", "ports": [{"index": 0, "name": "a"}], "port": 5}]}"#);
        assert!(why.contains("devices[0]") && why.contains('5'), "{why}");
        let why = refused_with(r#"{"devices": [{"id": 41, "name": "d", "card": 99}]}"#);
        assert!(why.contains("devices[0]") && why.contains("99"), "{why}");
        let why = refused_with(r#"{"devices": [{"id": 41, "name": "d", "profiles": [1]}]}"#);
        assert!(why.contains("devices[0]"), "{why}");
        let why = refused_with(
            r#"{"cards": [{"id": 30, "name": "c", "profiles": [{"index": 1, "name": "a"}]}],
                "devices": [{"id": 41, "name": "d", "card": 30, "profiles": [4]}]}"#,
        );
        assert!(why.contains("devices[0]") && why.contains('4'), "{why}");
        let why = refused_with(r#"{"devices": [{"id": 41, "name": "d", "balance": 1.5}]}"#);
        assert!(why.contains("devices[0]") && why.contains("1.5"), "{why}");
        let why = refused_with(r#"{"devices": [{"id": 41, "name": "d", "mono": true, "balance": 0.0}]}"#);
        assert!(why.contains("devices[0]") && why.contains("mono"), "{why}");
        let why = refused_with(r#"{"streams": [{"id": 70, "app": "a", "device": 99}]}"#);
        assert!(why.contains("streams[0]") && why.contains("99"), "{why}");
        let why =
            refused_with(r#"{"events": [{"after_ms": 5, "cards": [{"id": 9, "name": "a"}, {"id": 9, "name": "b"}]}]}"#);
        assert!(why.contains("events[0]") && why.contains("id 9"), "{why}");
        assert!(parse_fake_audio(
            r#"{"devices": [{"id": 41, "name": "d", "ports": [{"index": 0, "name": "a", "plugged": "maybe"}]}]}"#
        )
        .is_err());
    }

    #[test]
    fn a_file_with_the_new_fields_and_the_old_ones_is_valid() {
        assert!(parse_fake_audio(CARDS).is_ok());
        assert!(parse_fake_audio(
            r#"{"devices": [{"id": 40, "name": "speakers", "card": 31}], "cards": [{"id": 31, "name": "c"}]}"#
        )
        .is_ok());
    }
}
