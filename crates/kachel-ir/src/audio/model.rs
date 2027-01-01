//! The model of `kachel/audio` (ADR 0113, #287): the registry events and the parameters of the nodes, as a `Listing`. Pure: the
//! thread sends events in, and reads the listing out. It never touches PipeWire itself.
//!
//! Volumes: a volume is the number that `wpctl get-volume` shows. WirePlumber's mixer (`modules/module-mixer-api.c`, the
//! `SCALE_CUBIC` that `wpctl` selects, `src/tools/wpctl.c`) reports `cbrt` of the first channel of `channelVolumes`, and of the
//! `volume` property when there are no channel volumes; a node without a `volume` is at 1.0. So a volume is the cube root of
//! the linear value, with the first channel taken, and it is not limited above (a linear 2.744 shows as 1.4).
//!
//! Streams that listen (`listens`): a monitor stream, which records what a sink plays (`stream.monitor = true`, documented in
//! `pipewire/keys.h`), or a capture of a sink (`stream.capture.sink = true`, the same header). No other property is taken as a sign.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::pod;

/// How long a set value is shown after it was sent, when PipeWire has not reported it: 500 ms after the send.
pub const WANT_TIMEOUT: Duration = Duration::from_millis(500);
/// A volume that PipeWire reports this close to a set value is that value (it is the value that was set).
const VOLUME_EPSILON: f64 = 0.001;

/// A value that the program has set and PipeWire has not reported yet (ADR 0113: the listing shows it at once).
#[derive(Debug, Clone, PartialEq)]
pub enum Want {
    Volume {
        id: u32,
        volume: f64,
    },
    Mute {
        id: u32,
        muted: bool,
    },
    /// The default output (`input` false) or microphone, by `node.name`.
    Default {
        input: bool,
        name: String,
    },
}

/// A wanted value with the time it was sent; `None` while it waits to be sent.
#[derive(Debug, Clone, PartialEq)]
struct Wanted<T> {
    value: T,
    sent: Option<Instant>,
}

impl Wanted<String> {
    /// Whether PipeWire reports this name after it was sent.
    fn reported(&self, name: Option<&str>) -> bool {
        self.sent.is_some() && name == Some(self.value.as_str())
    }
}

impl<T: Clone> Wanted<T> {
    /// The value, while it is shown: not yet sent, or sent less than [`WANT_TIMEOUT`] ago.
    fn shown(&self, now: Instant) -> Option<T> {
        if self.expired(now) {
            None
        } else {
            Some(self.value.clone())
        }
    }

    /// Whether the value was sent [`WANT_TIMEOUT`] ago or more.
    fn expired(&self, now: Instant) -> bool {
        self.sent.is_some_and(|sent| now >= sent + WANT_TIMEOUT)
    }
}

/// The state of `kachel/audio` as the program sees it. Empty and not connected while PipeWire is away.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Listing {
    pub connected: bool,
    pub devices: Vec<Device>,
    pub streams: Vec<Stream>,
    /// The cards, by title then id; a card that is off (no profile) is in it.
    pub cards: Vec<Card>,
}

/// A card of the sound server, with the profiles it can take (ADR 0113, #330). The codec of a headset is one of its profiles.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub id: u32,
    /// `device.name`.
    pub name: String,
    /// `device.description`, else `device.nick`, else `name`.
    pub title: String,
    /// The index of the active profile; None when the card has none (it is off).
    pub profile: Option<u32>,
    pub profiles: Vec<Profile>,
}

/// A profile of a card. `available` is false only when PipeWire says so.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub index: u32,
    pub name: String,
    pub title: String,
    pub available: bool,
}

/// The plug state of a port, as PipeWire says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plug {
    Plugged,
    Unplugged,
    Unknown,
}

/// A port of a device (a jack or an output of a card).
#[derive(Debug, Clone, PartialEq)]
pub struct Port {
    pub index: u32,
    pub name: String,
    pub title: String,
    pub plug: Plug,
    /// Whether it is the chosen port of its device.
    pub chosen: bool,
}

/// A setting that is not a volume, a mute or a default: a card's profile, a device's port, a device's balance, or the device
/// of a stream. Its checks are `check_route`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Route {
    Profile {
        card: i64,
        profile: i64,
    },
    Port {
        device: i64,
        port: i64,
    },
    Balance {
        device: i64,
        balance: f64,
    },
    /// `None` makes the stream follow the default of its kind again.
    StreamDevice {
        stream: i64,
        device: Option<i64>,
    },
}

const NOT_CONNECTED: &str = "PipeWire is not connected";

/// The checks of a route, on the listing as it is now, in this order: the connection, the ids (a card, a stream, a device),
/// the profile or port, the balance (a number, then a left and a right channel), and the kind of the stream (a device of its
/// kind). Nothing is sent when one of them refuses.
pub fn check_route(listing: &Listing, route: &Route) -> Result<(), String> {
    if !listing.connected {
        return Err(NOT_CONNECTED.to_string());
    }
    match *route {
        Route::Profile { card, profile } => {
            let Some(card_of) = listing.cards.iter().find(|c| i64::from(c.id) == card) else {
                return Err(format!("there is no card with the id {card}"));
            };
            if card_of.profiles.iter().any(|p| i64::from(p.index) == profile) {
                Ok(())
            } else {
                Err(format!("the card {card} has no profile {profile}"))
            }
        }
        Route::Port { device, port } => {
            let device_of = find_device(listing, device)?;
            if device_of.ports.iter().any(|p| i64::from(p.index) == port) {
                Ok(())
            } else {
                Err(format!("the device {device} has no port {port}"))
            }
        }
        Route::Balance { device, balance } => {
            let device_of = find_device(listing, device)?;
            if balance.is_nan() {
                Err("the balance is not a number".to_string())
            } else if device_of.balance.is_none() {
                Err(format!("the device {device} has no left and right channel"))
            } else {
                Ok(())
            }
        }
        Route::StreamDevice { stream, device } => {
            let Some(stream_of) = listing.streams.iter().find(|s| i64::from(s.id) == stream) else {
                return Err(format!("there is no stream with the id {stream}"));
            };
            let chosen = match device {
                Some(id) => Some(find_device(listing, id)?),
                None => None,
            };
            if stream_of.listens {
                return Err(format!("the stream {stream} listens to an output: its device cannot be set"));
            }
            match chosen {
                Some(device_of) if !stream_of.recording && device_of.input => {
                    Err(format!("the stream {stream} plays: it takes an output"))
                }
                Some(device_of) if stream_of.recording && !device_of.input => {
                    Err(format!("the stream {stream} records: it takes a microphone"))
                }
                _ => Ok(()),
            }
        }
    }
}

fn find_device(listing: &Listing, id: i64) -> Result<&Device, String> {
    listing.devices.iter().find(|d| i64::from(d.id) == id).ok_or_else(|| format!("there is no device with the id {id}"))
}

/// The cards of a listing as the package reads them, with what a change of them means: the cards, and per device its card
/// and its ports. A volume does not change it.
#[derive(Debug, Clone, PartialEq)]
pub struct CardsView {
    pub cards: Vec<Card>,
    pub routes: Vec<(u32, Option<u32>, Vec<Port>)>,
}

impl CardsView {
    pub fn of(listing: &Listing) -> CardsView {
        let routes = listing.devices.iter().map(|d| (d.id, d.card, d.ports.clone())).collect();
        CardsView { cards: listing.cards.clone(), routes }
    }
}

/// A device: an output (a sink) or a microphone (a source).
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: u32,
    /// `node.name`: the name that `wpctl set-default` and the default metadata use.
    pub name: String,
    /// `node.description`, else `node.nick`, else `name`.
    pub title: String,
    pub input: bool,
    pub volume: f64,
    pub muted: bool,
    /// The default output (for an output) or the default microphone (for an input).
    pub default: bool,
    /// The card of the device; None for a device that is not on a card (a virtual one).
    pub card: Option<u32>,
    /// The ports in PipeWire's order; empty for a device without ports.
    pub ports: Vec<Port>,
    /// The balance (-1.0 left, 0.0 even, 1.0 right); None when the device has not both a left and a right channel.
    pub balance: Option<f64>,
}

/// A program's stream: playback (`recording` false) or recording (`recording` true).
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub id: u32,
    /// `application.name` (of the stream, else of its client, as for `binary` and `icon`), else `node.name`.
    pub app: String,
    /// `media.name`.
    pub title: String,
    /// `application.process.binary`.
    pub binary: String,
    /// `application.icon-name`.
    pub icon: String,
    pub volume: f64,
    pub muted: bool,
    pub recording: bool,
    pub listens: bool,
    /// The device the stream plays on or records from now (the chosen one, else the default of its kind); None when it has none.
    pub device: Option<u32>,
    /// Whether no device was chosen for the stream: it follows the default.
    pub follows: bool,
}

/// What the thread tells the model.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The connection to PipeWire is up.
    Connected,
    /// The connection ended or failed: everything is forgotten.
    Disconnected,
    /// A node of the registry, with the properties of its global.
    Node { id: u32, props: Vec<(String, String)> },
    /// All properties of a node, from its info. The registry leaves out what a stream plays, its binary, its icon and whether
    /// it listens; PipeWire sends the info again when a property changes (a new song).
    Info { id: u32, props: Vec<(String, String)> },
    /// The properties of the client of a stream: they stand in for the ones that the stream does not have itself.
    Client { id: u32, props: Vec<(String, String)> },
    /// A node's `Props` parameter, as the POD bytes that PipeWire gives.
    Props { id: u32, pod: Vec<u8> },
    /// A Route of a device (`index` is the route's index, `profile_device` the card profile device it belongs to).
    Route { device: u32, index: u32, profile_device: u32 },
    /// A node went away (or a device, whose routes go with it).
    Removed { id: u32 },
    /// A key of the `default` metadata: `default.audio.sink` or `default.audio.source`, with the JSON value `{"name": ...}`, or
    /// `None` when the key was removed. Other keys are ignored.
    Default { key: String, value: Option<String> },
}

/// The parameters of a node that the listing needs. A node sends several Props objects (its adapter, then its follower), and
/// each object sets only the fields it has: `Model::apply` merges them, so a field stays until an object gives it again.
#[derive(Debug, Clone, PartialEq, Default)]
struct Params {
    volume: Option<f32>,
    /// Never empty when it is set: an empty array counts as absent.
    channel_volumes: Option<Vec<f32>>,
    muted: Option<bool>,
}

/// A node as far as the events have told it: its properties once its global came, and its parameters once its `Props` came.
#[derive(Debug, Clone, PartialEq, Default)]
struct Node {
    props: Option<BTreeMap<String, String>>,
    params: Option<Params>,
}

/// The model: the nodes, and the defaults by name (a default may be named before its node exists).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    connected: bool,
    nodes: BTreeMap<u32, Node>,
    clients: BTreeMap<u32, BTreeMap<String, String>>,
    default_sink: Option<String>,
    default_source: Option<String>,
    volumes: BTreeMap<u32, Wanted<f64>>,
    mutes: BTreeMap<u32, Wanted<bool>>,
    want_sink: Option<Wanted<String>>,
    want_source: Option<Wanted<String>>,
    /// Per node: the channel factors (channel / first channel) of its last non-zero first channel, for a balance at zero.
    factors: BTreeMap<u32, Vec<f64>>,
    /// Per device (its `device.id`) and profile device: the index of its Route, for the set of a volume.
    routes: BTreeMap<(u32, u32), u32>,
}

/// The largest linear value of one channel: a volume of 1.5 cubed.
pub const MAX_LINEAR: f64 = 1.5 * 1.5 * 1.5;

impl Model {
    /// An empty model, not connected.
    pub fn new() -> Model {
        Model::default()
    }

    /// Applies one event. A wanted value ends when PipeWire reports it, or when its object goes. A report ends only a value
    /// that was sent: before that it is a late one of an older set.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Connected => self.connected = true,
            Event::Disconnected => *self = Model { connected: false, ..Model::default() },
            Event::Node { id, props } => {
                self.nodes.entry(id).or_default().props = Some(props.into_iter().collect());
            }
            Event::Info { id, props } => {
                self.nodes.entry(id).or_default().props.get_or_insert_default().extend(props);
            }
            Event::Client { id, props } => {
                self.clients.insert(id, props.into_iter().collect());
            }
            Event::Props { id, pod } => {
                // An object without any of the fields changes nothing, and does not make the parameters exist.
                if let Some(incoming) = parse_params(&pod).filter(|p| !p.is_empty()) {
                    let stored = self.nodes.entry(id).or_default().params.get_or_insert_default();
                    if incoming.volume.is_some() {
                        stored.volume = incoming.volume;
                    }
                    if incoming.channel_volumes.is_some() {
                        stored.channel_volumes = incoming.channel_volumes.clone();
                    }
                    if incoming.muted.is_some() {
                        stored.muted = incoming.muted;
                    }
                    let merged = stored.clone();
                    // A wanted volume ends only with an object that tells it: its channels, or a volume while no channels are known.
                    let reported = match (&incoming.channel_volumes, &merged.channel_volumes, incoming.volume) {
                        (Some(channels), _, _) => Some(volume_of(channels[0])),
                        (None, None, Some(volume)) => Some(volume_of(volume)),
                        _ => None,
                    };
                    if let (Some(reported), Some(wanted)) = (reported, self.volumes.get(&id)) {
                        if wanted.sent.is_some() && (reported - wanted.value).abs() < VOLUME_EPSILON {
                            self.volumes.remove(&id);
                        }
                    }
                    if let Some(muted) = incoming.muted {
                        if self.mutes.get(&id).is_some_and(|wanted| wanted.sent.is_some() && wanted.value == muted) {
                            self.mutes.remove(&id);
                        }
                    }
                    if let Some(&first) =
                        incoming.channel_volumes.as_ref().and_then(|c| c.first()).filter(|&&f| f > 0.0)
                    {
                        let channels = incoming.channel_volumes.as_deref().unwrap_or_default();
                        let factors = channels.iter().map(|&c| f64::from(c) / f64::from(first)).collect();
                        self.factors.insert(id, factors);
                    }
                }
            }
            Event::Route { device, index, profile_device } => {
                self.routes.insert((device, profile_device), index);
            }
            Event::Removed { id } => {
                self.nodes.remove(&id);
                self.clients.remove(&id);
                self.volumes.remove(&id);
                self.mutes.remove(&id);
                self.factors.remove(&id);
                self.routes.retain(|&(device, _), _| device != id);
            }
            Event::Default { key, value } => {
                let name = value.as_deref().and_then(default_name);
                match key.as_str() {
                    "default.audio.sink" => {
                        self.default_sink = name.clone();
                        if self.want_sink.as_ref().is_some_and(|wanted| wanted.reported(name.as_deref())) {
                            self.want_sink = None;
                        }
                    }
                    "default.audio.source" => {
                        self.default_source = name.clone();
                        if self.want_source.as_ref().is_some_and(|wanted| wanted.reported(name.as_deref())) {
                            self.want_source = None;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Records a value that the program has set. A newer value replaces a waiting one; it is not sent yet.
    pub fn want(&mut self, want: Want) {
        match want {
            Want::Volume { id, volume } => {
                self.volumes.insert(id, Wanted { value: volume, sent: None });
            }
            Want::Mute { id, muted } => {
                self.mutes.insert(id, Wanted { value: muted, sent: None });
            }
            Want::Default { input, name } => {
                let slot = if input { &mut self.want_source } else { &mut self.want_sink };
                *slot = Some(Wanted { value: name, sent: None });
            }
        }
    }

    /// The wanted values, sent or not (the tests read them; the thread sends [`Model::unsent`]).
    #[cfg(test)]
    pub fn wants(&self) -> Vec<Want> {
        let mut out = Vec::new();
        out.extend(self.volumes.iter().map(|(&id, w)| Want::Volume { id, volume: w.value }));
        out.extend(self.mutes.iter().map(|(&id, w)| Want::Mute { id, muted: w.value }));
        out.extend(self.want_sink.iter().map(|w| Want::Default { input: false, name: w.value.clone() }));
        out.extend(self.want_source.iter().map(|w| Want::Default { input: true, name: w.value.clone() }));
        out
    }

    /// The wanted values that have not been sent yet.
    pub fn unsent(&self) -> Vec<Want> {
        let mut out = Vec::new();
        out.extend(
            self.volumes.iter().filter(|(_, w)| w.sent.is_none()).map(|(&id, w)| Want::Volume { id, volume: w.value }),
        );
        out.extend(
            self.mutes.iter().filter(|(_, w)| w.sent.is_none()).map(|(&id, w)| Want::Mute { id, muted: w.value }),
        );
        out.extend(
            self.want_sink
                .iter()
                .filter(|w| w.sent.is_none())
                .map(|w| Want::Default { input: false, name: w.value.clone() }),
        );
        out.extend(
            self.want_source
                .iter()
                .filter(|w| w.sent.is_none())
                .map(|w| Want::Default { input: true, name: w.value.clone() }),
        );
        out
    }

    /// Marks a wanted value as sent at `now`. A value that is not the wanted one any more is not marked.
    pub fn mark_sent(&mut self, want: &Want, now: Instant) {
        match want {
            Want::Volume { id, volume } => {
                if let Some(w) = self.volumes.get_mut(id) {
                    stamp(w, w.value == *volume, now);
                }
            }
            Want::Mute { id, muted } => {
                if let Some(w) = self.mutes.get_mut(id) {
                    stamp(w, w.value == *muted, now);
                }
            }
            Want::Default { input, name } => {
                let slot = if *input { &mut self.want_source } else { &mut self.want_sink };
                if let Some(w) = slot {
                    stamp(w, w.value == *name, now);
                }
            }
        }
    }

    /// Drops the wanted values that were sent [`WANT_TIMEOUT`] ago or more: the listing shows what PipeWire reports again.
    pub fn expire(&mut self, now: Instant) {
        self.volumes.retain(|_, w| !w.expired(now));
        self.mutes.retain(|_, w| !w.expired(now));
        if self.want_sink.as_ref().is_some_and(|w| w.expired(now)) {
            self.want_sink = None;
        }
        if self.want_source.as_ref().is_some_and(|w| w.expired(now)) {
            self.want_source = None;
        }
    }

    /// When the first of the sent wanted values expires; `None` when no wanted value was sent.
    pub fn next_deadline(&self) -> Option<Instant> {
        let sent = self
            .volumes
            .values()
            .map(|w| w.sent)
            .chain(self.mutes.values().map(|w| w.sent))
            .chain([self.want_sink.as_ref().and_then(|w| w.sent), self.want_source.as_ref().and_then(|w| w.sent)]);
        sent.flatten().map(|sent| sent + WANT_TIMEOUT).min()
    }

    /// The `device.id` of a node: the device that its Route belongs to. `None` for a node without one.
    pub fn device_of(&self, id: u32) -> Option<u32> {
        let props = self.nodes.get(&id)?.props.as_ref()?;
        props.get("device.id")?.parse().ok()
    }

    /// The linear channel values that give a volume of `target` (linear) for a node: the balance of its channels is kept
    /// (each channel times target over the first channel), and each channel is limited to [`MAX_LINEAR`]. At a first channel
    /// of zero the factors of its last non-zero first channel are used, or every channel gets the target.
    pub fn balanced_channels(&self, id: u32, target: f64) -> Option<Vec<f32>> {
        let channels = self.nodes.get(&id)?.params.as_ref()?.channel_volumes.as_ref()?;
        let count = channels.len();
        if count == 0 {
            return None;
        }
        let first = f64::from(channels[0]);
        let factors: Vec<f64> = if first > 0.0 {
            channels.iter().map(|&c| f64::from(c) / first).collect()
        } else {
            self.factors.get(&id).filter(|f| f.len() == count).cloned().unwrap_or_else(|| vec![1.0; count])
        };
        Some(factors.iter().map(|f| (target * f).clamp(0.0, MAX_LINEAR) as f32).collect())
    }

    /// The card profile device of a node (its `card.profile.device`), which is the device index of its Route.
    pub fn profile_device_of(&self, id: u32) -> Option<u32> {
        let props = self.nodes.get(&id)?.props.as_ref()?;
        props.get("card.profile.device")?.parse().ok()
    }

    /// The Route that a node's volume is set on, as `(device, index)`: the node's device and its route for the node's card
    /// profile device. `None` when the node has no device or no Route for its profile device.
    pub fn route_of(&self, id: u32) -> Option<(u32, u32)> {
        let device = self.device_of(id)?;
        let props = self.nodes.get(&id)?.props.as_ref()?;
        let profile: u32 = props.get("card.profile.device")?.parse().ok()?;
        self.routes.get(&(device, profile)).map(|&index| (device, index))
    }

    /// The listing as it is at `now`: a wanted value that is still shown replaces the one that PipeWire reports.
    pub fn listing(&self, now: Instant) -> Listing {
        let mut devices = Vec::new();
        let mut streams = Vec::new();
        let shown_volume = |id: u32| self.volumes.get(&id).and_then(|w| w.shown(now));
        let shown_mute = |id: u32| self.mutes.get(&id).and_then(|w| w.shown(now));
        for (&id, node) in &self.nodes {
            let (Some(props), Some(params)) = (&node.props, &node.params) else {
                continue;
            };
            let get = |key: &str| props.get(key).filter(|value| !value.is_empty()).cloned();
            let volume = shown_volume(id).unwrap_or_else(|| node_volume(params));
            let muted = shown_mute(id).unwrap_or(params.muted.unwrap_or(false));
            match props.get("media.class").map(String::as_str) {
                Some(class @ ("Audio/Sink" | "Audio/Duplex" | "Audio/Source" | "Audio/Source/Virtual")) => {
                    let input = class.starts_with("Audio/Source");
                    let name = props.get("node.name").cloned().unwrap_or_default();
                    let wanted_default = if input { &self.want_source } else { &self.want_sink };
                    let default_name = match wanted_default.as_ref().and_then(|w| w.shown(now)) {
                        Some(name) => Some(name),
                        None if input => self.default_source.clone(),
                        None => self.default_sink.clone(),
                    };
                    devices.push(Device {
                        id,
                        title: get("node.description").or_else(|| get("node.nick")).unwrap_or_else(|| name.clone()),
                        default: default_name.as_deref() == Some(name.as_str()),
                        name,
                        input,
                        volume,
                        muted,
                        card: None,
                        ports: Vec::new(),
                        balance: None,
                    });
                }
                Some(class @ ("Stream/Output/Audio" | "Stream/Input/Audio")) => {
                    let client = props.get("client.id").and_then(|id| self.clients.get(&id.parse().ok()?));
                    let own =
                        |key: &str| get(key).or_else(|| client?.get(key).filter(|value| !value.is_empty()).cloned());
                    let flag = |key: &str| props.get(key).is_some_and(|value| value == "true");
                    streams.push(Stream {
                        id,
                        app: own("application.name").or_else(|| get("node.name")).unwrap_or_default(),
                        title: get("media.name").unwrap_or_default(),
                        binary: own("application.process.binary").unwrap_or_default(),
                        icon: own("application.icon-name").unwrap_or_default(),
                        volume,
                        muted,
                        recording: class == "Stream/Input/Audio",
                        listens: flag("stream.monitor") || flag("stream.capture.sink"),
                        device: None,
                        follows: true,
                    });
                }
                _ => {}
            }
        }
        devices.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        Listing { connected: self.connected, devices, streams, cards: Vec::new() }
    }
}

/// A linear volume as the number that `wpctl` shows: the cube root; zero or less (and anything not finite) is 0.
pub fn volume_of(linear: f32) -> f64 {
    if !linear.is_finite() || linear <= 0.0 {
        return 0.0;
    }
    f64::from(linear).cbrt()
}

/// Stamps a wanted value as sent when it is the value that was sent.
fn stamp<T>(wanted: &mut Wanted<T>, sent_value: bool, now: Instant) {
    if sent_value {
        wanted.sent = Some(now);
    }
}

/// The volume of a node in the listing's numbers: its first channel, else its `volume`, else 1.
fn node_volume(params: &Params) -> f64 {
    match params.channel_volumes.as_ref().and_then(|c| c.first()) {
        Some(&first) => volume_of(first),
        None => volume_of(params.volume.unwrap_or(1.0)),
    }
}

/// The parameters of a node from its `Props` POD; `None` when the bytes are not a Props object.
fn parse_params(bytes: &[u8]) -> Option<Params> {
    let (value, _) = pod::split(bytes)?;
    let object = pod::object(value)?;
    if object.kind != pod::OBJECT_PROPS {
        return None;
    }
    let mut params = Params::default();
    for prop in &object.props {
        match prop.key {
            pod::PROP_VOLUME => params.volume = pod::float(prop.value),
            pod::PROP_CHANNEL_VOLUMES => params.channel_volumes = pod::floats(prop.value).filter(|c| !c.is_empty()),
            pod::PROP_MUTE => params.muted = pod::bool(prop.value),
            _ => {}
        }
    }
    Some(params)
}

impl Params {
    /// Whether the object had none of the fields.
    fn is_empty(&self) -> bool {
        self.volume.is_none() && self.channel_volumes.is_none() && self.muted.is_none()
    }
}

/// The `name` of a default metadata value (`{"name": ...}`); `None` for anything else.
fn default_name(value: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(value).ok()?;
    json.get("name")?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const SINK: &str = "Audio/Sink";
    const SOURCE: &str = "Audio/Source";
    const STREAM_OUT: &str = "Stream/Output/Audio";
    const STREAM_IN: &str = "Stream/Input/Audio";

    fn props(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn node(id: u32, class: &str, extra: &[(&str, &str)]) -> Event {
        let mut all = vec![("media.class", class)];
        all.extend_from_slice(extra);
        Event::Node { id, props: props(&all) }
    }

    /// A Props POD as PipeWire sends it: an object of the Props type, with the given properties.
    fn props_pod(volume: Option<f32>, channels: Option<&[f32]>, mute: Option<bool>) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&pod::OBJECT_PROPS.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        if let Some(value) = volume {
            push_prop(&mut body, pod::PROP_VOLUME, &scalar(pod::TYPE_FLOAT, &value.to_le_bytes()));
        }
        if let Some(values) = channels {
            let mut array = Vec::new();
            array.extend_from_slice(&4u32.to_le_bytes());
            array.extend_from_slice(&pod::TYPE_FLOAT.to_le_bytes());
            for value in values {
                array.extend_from_slice(&value.to_le_bytes());
            }
            push_prop(&mut body, pod::PROP_CHANNEL_VOLUMES, &scalar(pod::TYPE_ARRAY, &array));
        }
        if let Some(value) = mute {
            push_prop(&mut body, pod::PROP_MUTE, &scalar(pod::TYPE_BOOL, &(value as i32).to_le_bytes()));
        }
        scalar(pod::TYPE_OBJECT, &body)
    }

    fn scalar(kind: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(body);
        while out.len() % 8 != 0 {
            out.push(0);
        }
        out
    }

    fn push_prop(body: &mut Vec<u8>, key: u32, value: &[u8]) {
        body.extend_from_slice(&key.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(value);
    }

    fn props_event(id: u32, volume: Option<f32>, channels: Option<&[f32]>, mute: Option<bool>) -> Event {
        Event::Props { id, pod: props_pod(volume, channels, mute) }
    }

    /// The linear value of a cube-root volume, as the mixer stores it.
    fn linear(volume: f64) -> f32 {
        (volume * volume * volume) as f32
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-5
    }

    fn connected_with(events: Vec<Event>) -> Model {
        let mut model = Model::new();
        model.apply(Event::Connected);
        for event in events {
            model.apply(event);
        }
        model
    }

    #[test]
    fn a_device_with_props_is_listed_with_its_volume_and_mute() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers"), ("node.description", "Speakers")]),
            props_event(32, None, Some(&[linear(0.4), linear(0.4)]), Some(true)),
        ]);
        let listing = model.listing(Instant::now());
        assert!(listing.connected);
        assert_eq!(listing.devices.len(), 1);
        let device = &listing.devices[0];
        assert_eq!(device.id, 32);
        assert_eq!(device.name, "speakers");
        assert_eq!(device.title, "Speakers");
        assert!(!device.input);
        assert!(close(device.volume, 0.4), "{device:?}");
        assert!(device.muted);
        assert!(!device.default);
    }

    #[test]
    fn a_node_is_not_listed_before_its_props_come() {
        let mut model = connected_with(vec![node(32, SINK, &[("node.name", "speakers")])]);
        assert!(model.listing(Instant::now()).devices.is_empty());
        model.apply(props_event(32, Some(linear(0.5)), None, None));
        assert_eq!(model.listing(Instant::now()).devices.len(), 1);
    }

    #[test]
    fn props_without_a_node_are_not_listed() {
        let model = connected_with(vec![props_event(32, Some(0.5), None, None)]);
        assert!(model.listing(Instant::now()).devices.is_empty());
        assert!(model.listing(Instant::now()).streams.is_empty());
    }

    #[test]
    fn a_broken_props_pod_does_not_list_the_node() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            Event::Props { id: 32, pod: vec![0xff, 0xff, 0xff, 0xff, 6, 0, 0, 0] },
        ]);
        assert!(model.listing(Instant::now()).devices.is_empty());
    }

    #[test]
    fn a_props_object_of_another_type_is_refused() {
        let mut bytes = props_pod(Some(0.5), None, None);
        bytes[4..8].copy_from_slice(&pod::TYPE_FLOAT.to_le_bytes()); // a float, not an object
        let model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), Event::Props { id: 32, pod: bytes }]);
        assert!(model.listing(Instant::now()).devices.is_empty());
    }

    #[test]
    fn the_title_falls_back_to_the_nick_and_then_the_name() {
        let model = connected_with(vec![
            node(1, SINK, &[("node.name", "a"), ("node.description", "Described")]),
            node(2, SINK, &[("node.name", "b"), ("node.nick", "Nicked")]),
            node(3, SINK, &[("node.name", "c")]),
            props_event(1, Some(1.0), None, None),
            props_event(2, Some(1.0), None, None),
            props_event(3, Some(1.0), None, None),
        ]);
        let titles: Vec<_> = model.listing(Instant::now()).devices.iter().map(|d| d.title.clone()).collect();
        assert_eq!(titles, vec!["Described", "Nicked", "c"]);
    }

    #[test]
    fn the_first_channel_is_the_volume_and_unequal_channels_keep_it() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, None, Some(&[linear(0.8), linear(0.1)]), None),
        ]);
        assert!(close(model.listing(Instant::now()).devices[0].volume, 0.8));
    }

    #[test]
    fn a_volume_above_one_is_kept_as_it_is() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, None, Some(&[linear(1.4), linear(1.4)]), None),
        ]);
        assert!(close(model.listing(Instant::now()).devices[0].volume, 1.4));
    }

    #[test]
    fn without_channel_volumes_the_volume_property_is_taken() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(0.125), None, None),
        ]);
        assert!(close(model.listing(Instant::now()).devices[0].volume, 0.5));
    }

    #[test]
    fn without_any_volume_the_device_is_at_one_and_its_mute_is_read() {
        let model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, None, None, Some(true))]);
        let device = &model.listing(Instant::now()).devices[0];
        assert!(close(device.volume, 1.0));
        assert!(device.muted);
    }

    #[test]
    fn a_volume_at_or_below_zero_is_zero() {
        assert_eq!(volume_of(0.0), 0.0);
        assert_eq!(volume_of(-1.0), 0.0);
        assert_eq!(volume_of(f32::NAN), 0.0);
        assert!(close(volume_of(0.125), 0.5));
    }

    #[test]
    fn the_default_named_before_its_node_marks_it_when_the_node_comes() {
        let model = connected_with(vec![
            Event::Default { key: "default.audio.sink".into(), value: Some(r#"{"name": "headphones"}"#.into()) },
            node(33, SINK, &[("node.name", "headphones")]),
            props_event(33, Some(1.0), None, None),
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(1.0), None, None),
        ]);
        let listing = model.listing(Instant::now());
        let defaults: Vec<_> = listing.devices.iter().map(|d| (d.name.as_str(), d.default)).collect();
        assert_eq!(defaults, vec![("headphones", true), ("speakers", false)]);
    }

    #[test]
    fn the_default_can_change_and_be_removed() {
        let mut model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(1.0), None, None),
            Event::Default { key: "default.audio.sink".into(), value: Some(r#"{"name": "speakers"}"#.into()) },
        ]);
        assert!(model.listing(Instant::now()).devices[0].default);
        model.apply(Event::Default { key: "default.audio.sink".into(), value: None });
        assert!(!model.listing(Instant::now()).devices[0].default);
    }

    #[test]
    fn the_default_source_marks_a_microphone_and_other_keys_are_ignored() {
        let model = connected_with(vec![
            node(34, SOURCE, &[("node.name", "mic"), ("node.description", "Mic")]),
            props_event(34, Some(1.0), None, None),
            Event::Default { key: "default.audio.source".into(), value: Some(r#"{"name": "mic"}"#.into()) },
            Event::Default { key: "default.configured.audio.sink".into(), value: Some(r#"{"name": "mic"}"#.into()) },
        ]);
        let mic = &model.listing(Instant::now()).devices[0];
        assert!(mic.input);
        assert!(mic.default);
    }

    #[test]
    fn a_default_value_that_is_not_json_names_nothing() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(1.0), None, None),
            Event::Default { key: "default.audio.sink".into(), value: Some("speakers".into()) },
        ]);
        assert!(!model.listing(Instant::now()).devices[0].default);
    }

    #[test]
    fn a_removed_node_disappears() {
        let mut model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, Some(1.0), None, None)]);
        assert_eq!(model.listing(Instant::now()).devices.len(), 1);
        model.apply(Event::Removed { id: 32 });
        assert!(model.listing(Instant::now()).devices.is_empty());
    }

    #[test]
    fn duplex_counts_as_an_output_and_the_classes_are_told_apart() {
        let model = connected_with(vec![
            node(1, "Audio/Duplex", &[("node.name", "duplex")]),
            node(2, "Audio/Source/Virtual", &[("node.name", "virtual")]),
            node(3, "Video/Source", &[("node.name", "camera")]),
            props_event(1, Some(1.0), None, None),
            props_event(2, Some(1.0), None, None),
            props_event(3, Some(1.0), None, None),
        ]);
        let listing = model.listing(Instant::now());
        let devices: Vec<_> = listing.devices.iter().map(|d| (d.name.as_str(), d.input)).collect();
        assert_eq!(devices, vec![("duplex", false), ("virtual", true)]);
        assert!(listing.streams.is_empty());
    }

    #[test]
    fn devices_are_ordered_by_title_then_id() {
        let model = connected_with(vec![
            node(9, SINK, &[("node.name", "b"), ("node.description", "Same")]),
            node(4, SINK, &[("node.name", "a"), ("node.description", "Same")]),
            node(7, SINK, &[("node.name", "c"), ("node.description", "Abc")]),
            props_event(9, Some(1.0), None, None),
            props_event(4, Some(1.0), None, None),
            props_event(7, Some(1.0), None, None),
        ]);
        let ids: Vec<_> = model.listing(Instant::now()).devices.iter().map(|d| d.id).collect();
        assert_eq!(ids, vec![7, 4, 9]);
    }

    #[test]
    fn a_playback_stream_takes_its_fields_from_the_properties() {
        let model = connected_with(vec![
            node(
                50,
                STREAM_OUT,
                &[
                    ("application.name", "Firefox"),
                    ("media.name", "Video"),
                    ("application.process.binary", "firefox"),
                    ("application.icon-name", "firefox"),
                ],
            ),
            props_event(50, Some(linear(0.6)), None, Some(false)),
        ]);
        let stream = &model.listing(Instant::now()).streams[0];
        assert_eq!(stream.id, 50);
        assert_eq!(stream.app, "Firefox");
        assert_eq!(stream.title, "Video");
        assert_eq!(stream.binary, "firefox");
        assert_eq!(stream.icon, "firefox");
        assert!(close(stream.volume, 0.6));
        assert!(!stream.muted);
        assert!(!stream.recording);
        assert!(!stream.listens);
    }

    #[test]
    fn a_stream_without_an_application_name_is_named_by_its_node() {
        let model = connected_with(vec![
            node(50, STREAM_OUT, &[("node.name", "pw-cat")]),
            props_event(50, Some(1.0), None, None),
        ]);
        assert_eq!(model.listing(Instant::now()).streams[0].app, "pw-cat");
    }

    #[test]
    fn the_info_completes_the_properties_and_the_client_stands_in_for_missing_ones() {
        let owned = |props: &[(&str, &str)]| props.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut model = connected_with(vec![
            node(50, STREAM_OUT, &[("application.name", "mpv"), ("client.id", "40")]),
            props_event(50, Some(1.0), None, None),
            Event::Client {
                id: 40,
                props: owned(&[("application.name", "other"), ("application.process.binary", "mpv-bin")]),
            },
            Event::Info { id: 50, props: owned(&[("media.name", "First")]) },
        ]);
        let stream = model.listing(Instant::now()).streams[0].clone();
        assert_eq!((&*stream.app, &*stream.title, &*stream.binary, &*stream.icon), ("mpv", "First", "mpv-bin", ""));
        model.apply(Event::Info { id: 50, props: owned(&[("media.name", "Second")]) });
        assert_eq!(model.listing(Instant::now()).streams[0].title, "Second");
        model.apply(Event::Removed { id: 40 });
        assert_eq!(model.listing(Instant::now()).streams[0].binary, "");
    }

    #[test]
    fn an_input_stream_is_a_recording() {
        let model = connected_with(vec![
            node(51, STREAM_IN, &[("application.name", "Mumble")]),
            props_event(51, Some(1.0), None, None),
        ]);
        assert!(model.listing(Instant::now()).streams[0].recording);
    }

    #[test]
    fn a_monitor_stream_or_a_sink_capture_listens() {
        let model = connected_with(vec![
            node(60, STREAM_IN, &[("stream.monitor", "true")]),
            node(61, STREAM_IN, &[("stream.capture.sink", "true")]),
            node(62, STREAM_IN, &[("stream.monitor", "false")]),
            props_event(60, Some(1.0), None, None),
            props_event(61, Some(1.0), None, None),
            props_event(62, Some(1.0), None, None),
        ]);
        let listens: Vec<_> = model.listing(Instant::now()).streams.iter().map(|s| (s.id, s.listens)).collect();
        assert_eq!(listens, vec![(60, true), (61, true), (62, false)]);
    }

    #[test]
    fn streams_are_ordered_by_id() {
        let model = connected_with(vec![
            node(70, STREAM_OUT, &[("application.name", "b")]),
            node(20, STREAM_OUT, &[("application.name", "a")]),
            props_event(70, Some(1.0), None, None),
            props_event(20, Some(1.0), None, None),
        ]);
        let ids: Vec<_> = model.listing(Instant::now()).streams.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![20, 70]);
    }

    #[test]
    fn disconnect_forgets_everything_and_connect_starts_again() {
        let mut model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(1.0), None, None),
            Event::Default { key: "default.audio.sink".into(), value: Some(r#"{"name": "speakers"}"#.into()) },
        ]);
        model.apply(Event::Disconnected);
        assert_eq!(model.listing(Instant::now()), Listing::default());
        model.apply(Event::Connected);
        assert!(model.listing(Instant::now()).connected);
        assert!(model.listing(Instant::now()).devices.is_empty());
        model.apply(node(32, SINK, &[("node.name", "speakers")]));
        model.apply(props_event(32, Some(1.0), None, None));
        assert!(!model.listing(Instant::now()).devices[0].default, "the old default is not kept");
    }

    #[test]
    fn a_new_model_is_empty_and_not_connected() {
        assert_eq!(
            Model::new().listing(Instant::now()),
            Listing { connected: false, devices: vec![], streams: vec![], cards: vec![] }
        );
    }

    fn wanted_model() -> (Model, Instant) {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(linear(0.4)), None, Some(false)),
            node(33, SINK, &[("node.name", "headphones"), ("node.description", "Headphones")]),
            props_event(33, Some(1.0), None, None),
            Event::Default { key: "default.audio.sink".into(), value: Some(r#"{"name": "speakers"}"#.into()) },
        ]);
        (model, Instant::now())
    }

    fn device(listing: &Listing, id: u32) -> Device {
        listing.devices.iter().find(|d| d.id == id).cloned().expect("the device is listed")
    }

    #[test]
    fn a_set_volume_is_shown_at_once() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        assert!(close(device(&model.listing(now), 32).volume, 0.45));
    }

    #[test]
    fn a_wanted_volume_ends_when_pipewire_reports_it() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.45 }, now);
        model.apply(props_event(32, Some(linear(0.9)), None, None));
        assert!(close(device(&model.listing(now), 32).volume, 0.45), "PipeWire has not reported the value yet");
        model.apply(props_event(32, Some(linear(0.45)), None, None));
        assert!(model.wants().is_empty());
        model.apply(props_event(32, Some(linear(0.6)), None, None));
        assert!(close(device(&model.listing(now), 32).volume, 0.6), "the ended value does not come back");
    }

    #[test]
    fn a_late_report_of_the_same_value_does_not_end_a_wanted_value_that_still_waits() {
        // From A to B and back to A at once: B is under way, and a report of the old A comes in between.
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.6 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.6 }, now);
        model.want(Want::Volume { id: 32, volume: 0.4 });
        model.want(Want::Mute { id: 32, muted: false });
        model.want(Want::Default { input: false, name: "speakers".into() });
        model.apply(props_event(32, Some(linear(0.4)), None, Some(false)));
        model.apply(Event::Default { key: "default.audio.sink".into(), value: Some(r#"{"name": "speakers"}"#.into()) });
        assert_eq!(model.unsent().len(), 3, "all three still have to be sent, else B stays");
    }

    #[test]
    fn a_wanted_value_ends_at_its_deadline_500_ms_after_it_was_sent() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.45 }, now);
        let ms = |n| now + Duration::from_millis(n);
        assert!(close(device(&model.listing(ms(499)), 32).volume, 0.45));
        assert!(close(device(&model.listing(ms(500)), 32).volume, 0.4), "PipeWire's value after the deadline");
    }

    #[test]
    fn a_value_waiting_to_be_sent_has_no_deadline_yet() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        let later = now + Duration::from_secs(10);
        assert!(close(device(&model.listing(later), 32).volume, 0.45));
        assert_eq!(model.unsent(), vec![Want::Volume { id: 32, volume: 0.45 }]);
    }

    #[test]
    fn a_second_set_replaces_the_waiting_one() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.3 });
        model.want(Want::Volume { id: 32, volume: 0.45 });
        assert_eq!(model.wants(), vec![Want::Volume { id: 32, volume: 0.45 }]);
        assert!(close(device(&model.listing(now), 32).volume, 0.45));
    }

    #[test]
    fn marking_an_older_value_as_sent_does_not_stamp_the_newer_one() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.3 });
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.3 }, now);
        assert_eq!(model.unsent(), vec![Want::Volume { id: 32, volume: 0.45 }]);
    }

    #[test]
    fn a_wanted_value_ends_when_its_object_goes_or_the_connection_ends() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.want(Want::Mute { id: 33, muted: true });
        model.apply(Event::Removed { id: 32 });
        assert_eq!(model.wants(), vec![Want::Mute { id: 33, muted: true }]);
        model.apply(Event::Disconnected);
        assert!(model.wants().is_empty());
        assert_eq!(model.listing(now), Listing::default());
    }

    #[test]
    fn a_set_mute_is_shown_and_ends_when_pipewire_reports_it() {
        let (mut model, now) = wanted_model();
        model.want(Want::Mute { id: 32, muted: true });
        assert!(device(&model.listing(now), 32).muted);
        model.mark_sent(&Want::Mute { id: 32, muted: true }, now);
        model.apply(props_event(32, None, None, Some(true)));
        assert!(model.wants().is_empty());
    }

    #[test]
    fn a_set_mute_does_not_change_the_volume() {
        let (mut model, now) = wanted_model();
        model.want(Want::Mute { id: 32, muted: true });
        assert!(close(device(&model.listing(now), 32).volume, 0.4));
    }

    #[test]
    fn a_set_default_is_shown_and_ends_when_pipewire_names_it() {
        let (mut model, now) = wanted_model();
        model.want(Want::Default { input: false, name: "headphones".into() });
        let listing = model.listing(now);
        assert!(device(&listing, 33).default);
        assert!(!device(&listing, 32).default);
        model.mark_sent(&Want::Default { input: false, name: "headphones".into() }, now);
        model.apply(Event::Default {
            key: "default.audio.sink".into(),
            value: Some(r#"{"name": "headphones"}"#.into()),
        });
        assert!(model.wants().is_empty());
    }

    fn stereo(id: u32, first: f32, second: f32) -> Vec<Event> {
        vec![node(id, SINK, &[("node.name", "speakers")]), props_event(id, None, Some(&[first, second]), None)]
    }

    #[test]
    fn a_volume_keeps_the_balance_of_the_channels() {
        let model = connected_with(stereo(32, 0.8, 0.4));
        let channels = model.balanced_channels(32, 0.125).expect("the node has channels");
        assert!(close(f64::from(channels[0]), 0.125), "{channels:?}");
        assert!(close(f64::from(channels[1]), 0.0625), "{channels:?}");
    }

    #[test]
    fn the_balance_comes_back_after_a_zero_first_channel() {
        let mut model = connected_with(stereo(32, 0.8, 0.4));
        model.apply(props_event(32, None, Some(&[0.0, 0.0]), None));
        let channels = model.balanced_channels(32, 0.125).expect("the node has channels");
        assert!(close(f64::from(channels[0]), 0.125), "{channels:?}");
        assert!(close(f64::from(channels[1]), 0.0625), "the remembered factors are used: {channels:?}");
    }

    #[test]
    fn at_zero_without_a_remembered_balance_every_channel_gets_the_target() {
        let model = connected_with(stereo(32, 0.0, 0.0));
        assert_eq!(model.balanced_channels(32, 0.125), Some(vec![0.125, 0.125]));
    }

    #[test]
    fn each_channel_is_limited_to_one_and_a_half_cubed() {
        let model = connected_with(stereo(32, 1.0, 0.5));
        let channels = model.balanced_channels(32, 5.0).expect("the node has channels");
        assert!(close(f64::from(channels[0]), MAX_LINEAR), "{channels:?}");
        assert!(close(f64::from(channels[1]), 2.5), "{channels:?}");
    }

    #[test]
    fn a_node_without_channel_volumes_has_no_balance() {
        let model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, Some(0.5), None, None)]);
        assert_eq!(model.balanced_channels(32, 0.125), None);
    }

    fn routed() -> Model {
        connected_with(vec![
            node(32, SINK, &[("node.name", "speakers"), ("device.id", "7"), ("card.profile.device", "3")]),
            props_event(32, Some(1.0), None, None),
            Event::Route { device: 7, index: 5, profile_device: 3 },
        ])
    }

    #[test]
    fn a_node_sets_its_volume_on_the_route_of_its_profile_device() {
        assert_eq!(routed().route_of(32), Some((7, 5)));
    }

    #[test]
    fn a_later_route_for_the_same_profile_device_replaces_the_index() {
        let mut model = routed();
        model.apply(Event::Route { device: 7, index: 9, profile_device: 3 });
        assert_eq!(model.route_of(32), Some((7, 9)));
    }

    #[test]
    fn no_route_for_the_profile_device_means_no_route() {
        let mut model = routed();
        model.apply(Event::Route { device: 7, index: 5, profile_device: 4 });
        model.apply(Event::Route { device: 7, index: 5, profile_device: 3 });
        let model2 = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers"), ("device.id", "7"), ("card.profile.device", "8")]),
            props_event(32, Some(1.0), None, None),
            Event::Route { device: 7, index: 5, profile_device: 3 },
        ]);
        assert_eq!(model2.route_of(32), None);
        assert_eq!(model.route_of(32), Some((7, 5)));
    }

    #[test]
    fn a_removed_device_forgets_its_routes() {
        let mut model = routed();
        model.apply(Event::Removed { id: 7 });
        assert_eq!(model.route_of(32), None);
    }

    #[test]
    fn a_node_without_a_device_has_no_route() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(1.0), None, None),
            Event::Route { device: 7, index: 5, profile_device: 3 },
        ]);
        assert_eq!(model.route_of(32), None);
    }

    #[test]
    fn a_sent_value_is_expired_500_ms_after_it_was_sent() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.45 }, now);
        model.expire(now + Duration::from_millis(499));
        assert_eq!(model.wants().len(), 1, "still shown 499 ms after the send");
        model.expire(now + WANT_TIMEOUT);
        assert!(model.wants().is_empty(), "dropped at 500 ms after the send");
        assert!(close(device(&model.listing(now + WANT_TIMEOUT), 32).volume, 0.4), "the listing is PipeWire's again");
    }

    #[test]
    fn a_value_that_waits_to_be_sent_is_not_expired() {
        let (mut model, now) = wanted_model();
        model.want(Want::Mute { id: 32, muted: true });
        model.expire(now + Duration::from_secs(60));
        assert_eq!(model.wants(), vec![Want::Mute { id: 32, muted: true }]);
    }

    #[test]
    fn the_next_deadline_is_the_earliest_send_plus_500_ms() {
        let (mut model, now) = wanted_model();
        assert_eq!(model.next_deadline(), None, "nothing sent yet");
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.want(Want::Mute { id: 33, muted: true });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.45 }, now);
        assert_eq!(model.next_deadline(), Some(now + WANT_TIMEOUT));
        model.mark_sent(&Want::Mute { id: 33, muted: true }, now + Duration::from_millis(100));
        assert_eq!(model.next_deadline(), Some(now + WANT_TIMEOUT), "the earliest of the sent values");
        model.expire(now + WANT_TIMEOUT);
        assert_eq!(model.next_deadline(), Some(now + Duration::from_millis(600)), "the rest keeps its own deadline");
    }

    #[test]
    fn profile_device_of_is_the_card_profile_device_of_a_node() {
        assert_eq!(routed().profile_device_of(32), Some(3));
        let plain =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, Some(1.0), None, None)]);
        assert_eq!(plain.profile_device_of(32), None);
    }

    #[test]
    fn device_of_is_the_device_id_of_a_node() {
        let model = routed();
        assert_eq!(model.device_of(32), Some(7));
        assert_eq!(model.device_of(33), None, "an unknown node has no device");
        let plain =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, Some(1.0), None, None)]);
        assert_eq!(plain.device_of(32), None, "a node without device.id has no device");
    }

    // Several Props objects of one node (ADR 0113, "Several Props objects"): each object replaces only the fields it has.

    #[test]
    fn an_object_without_fields_or_without_the_volume_keeps_the_channel_volumes() {
        let mut model = connected_with(stereo(32, linear(0.4), linear(0.4)));
        model.apply(props_event(32, None, None, None));
        model.apply(props_event(32, None, None, Some(false)));
        assert!(close(model.listing(Instant::now()).devices[0].volume, 0.4), "the channels of the first object stay");
    }

    #[test]
    fn an_object_with_only_a_volume_after_channel_volumes_keeps_them() {
        let mut model = connected_with(stereo(32, linear(0.4), linear(0.4)));
        model.apply(props_event(32, Some(linear(1.0)), None, None));
        assert!(close(model.listing(Instant::now()).devices[0].volume, 0.4));
    }

    #[test]
    fn an_object_with_only_channel_volumes_keeps_the_mute() {
        let mut model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, None, Some(&[linear(0.4), linear(0.4)]), Some(true)),
        ]);
        model.apply(props_event(32, None, Some(&[linear(0.5), linear(0.5)]), None));
        assert!(model.listing(Instant::now()).devices[0].muted, "a mute that the object does not have stays");
    }

    #[test]
    fn the_balance_still_answers_after_a_second_object_with_only_a_volume() {
        let mut model = connected_with(stereo(32, 0.8, 0.4));
        model.apply(props_event(32, Some(linear(1.0)), None, None));
        let channels = model.balanced_channels(32, 0.125).expect("the channels are kept");
        assert!(close(f64::from(channels[0]), 0.125), "{channels:?}");
        assert!(close(f64::from(channels[1]), 0.0625), "{channels:?}");
    }

    #[test]
    fn a_wanted_volume_is_not_ended_by_an_object_without_channel_volumes() {
        let now = Instant::now();
        let mut model = connected_with(stereo(32, linear(0.4), linear(0.4)));
        model.want(Want::Volume { id: 32, volume: 0.9 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.9 }, now);
        model.apply(props_event(32, Some(linear(0.9)), None, None));
        assert!(model.wants().contains(&Want::Volume { id: 32, volume: 0.9 }), "only channel volumes end it");
        model.apply(props_event(32, None, Some(&[linear(0.9), linear(0.9)]), None));
        assert!(!model.wants().iter().any(|w| matches!(w, Want::Volume { id: 32, .. })), "the channels end it");
    }

    #[test]
    fn a_wanted_mute_is_not_ended_by_an_object_without_mute() {
        let now = Instant::now();
        let mut model = connected_with(stereo(32, linear(0.4), linear(0.4)));
        model.want(Want::Mute { id: 32, muted: true });
        model.mark_sent(&Want::Mute { id: 32, muted: true }, now);
        model.apply(props_event(32, None, Some(&[linear(0.4), linear(0.4)]), None));
        assert!(model.wants().contains(&Want::Mute { id: 32, muted: true }), "an object without mute does not end it");
        model.apply(props_event(32, None, None, Some(true)));
        assert!(!model.wants().iter().any(|w| matches!(w, Want::Mute { id: 32, .. })), "the mute ends it");
    }

    /// The second Props object of a real ALSA sink: device, deviceName, cardName, latencyOffsetNsec, iec958Codecs and params,
    /// and none of the volume fields (`pw-cli enum-params ID Props` lists it so; the values do not matter here).
    fn follower_pod() -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&pod::OBJECT_PROPS.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        for key in [257u32, 258, 261, 65550, 65553, 524289] {
            push_prop(&mut body, key, &scalar(pod::TYPE_INT, &0i32.to_le_bytes()));
        }
        scalar(pod::TYPE_OBJECT, &body)
    }

    #[test]
    fn the_real_card_shape_keeps_volume_and_mute_after_its_second_object() {
        let mut model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(linear(0.4)), Some(&[linear(0.4), linear(0.4)]), Some(true)),
        ]);
        model.apply(Event::Props { id: 32, pod: follower_pod() });
        let device = &model.listing(Instant::now()).devices[0];
        assert!(close(device.volume, 0.4), "the volume of the first object stays: {}", device.volume);
        assert!(device.muted, "the mute of the first object stays");
        assert!(model.balanced_channels(32, 0.2).is_some(), "the channels stay");
    }
}
