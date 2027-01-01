//! The model of `kachel/audio` (ADR 0113, #287): the registry events and the parameters of the nodes, as a `Listing`. Pure: the
//! thread sends events in, and reads the listing out. It never touches PipeWire itself.
//!
//! Volumes: a volume is the number that `wpctl get-volume` shows. WirePlumber's mixer (`modules/module-mixer-api.c`, the
//! `SCALE_CUBIC` that `wpctl` selects, `src/tools/wpctl.c`) reports `cbrt` of the first channel of `channelVolumes`, and of the
//! `volume` property when there are no channel volumes; a node without a `volume` is at 1.0. So a volume is the cube root of
//! the linear value, with the loudest channel taken (ADR 0113, #330: a balance to the right leaves the first channel silent),
//! and it is not limited above (a linear 2.744 shows as 1.4).
//!
//! Streams that listen (`listens`): a monitor stream, which records what a sink plays (`stream.monitor = true`, documented in
//! `pipewire/keys.h`), or a capture of a sink (`stream.capture.sink = true`, the same header). No other property is taken as a sign.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::capture::NODE_NAME;
use super::pod;

/// How long a set value is shown after it was sent, when PipeWire has not reported it: 500 ms after the send.
pub const WANT_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a profile is shown after it was sent: a headset needs seconds to change its codec (ADR 0113, #330).
pub const PROFILE_TIMEOUT: Duration = Duration::from_secs(5);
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
    /// The active profile of a card (its id, which is the id of its device).
    Profile {
        card: u32,
        profile: u32,
    },
    /// The port of a device (the id of the device in the listing): the route of the port on its card.
    Port {
        device: u32,
        port: u32,
    },
    /// The balance of a device (-1.0 left, 0.0 even, 1.0 right), set on its channel volumes.
    Balance {
        device: u32,
        balance: f64,
    },
    /// The device of a stream: a listed device, or None to follow the default again (ADR 0113, #330).
    StreamDevice {
        stream: u32,
        device: Option<u32>,
    },
}

/// A wanted value with the time it was sent; `None` while it waits to be sent. It is shown for `limit` after the send.
#[derive(Debug, Clone, PartialEq)]
struct Wanted<T> {
    value: T,
    sent: Option<Instant>,
    limit: Duration,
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
        self.sent.is_some_and(|sent| now >= sent + self.limit)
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
    /// The index of the active profile (off is an ordinary profile, with its index); None until PipeWire has said which one it is.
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

/// A route that a device can take (its EnumRoute parameter), as the model keeps it until it builds a port of it.
#[derive(Debug, Clone, PartialEq)]
pub struct EnumRoute {
    pub index: u32,
    pub name: String,
    pub title: String,
    /// True for an output route, false for an input one.
    pub output: bool,
    pub plug: Plug,
    /// The card profile devices that the route belongs to.
    pub devices: Vec<u32>,
    /// The profiles the route is for; None when it is for every profile.
    pub profiles: Option<Vec<u32>>,
}

/// A device's current route (its Route parameter): the index, and the card profile device it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentRoute {
    pub index: u32,
    pub device: u32,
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
    /// The info of a device (a card): its properties. Sent again when they change.
    DeviceInfo { id: u32, props: Vec<(String, String)> },
    /// A link between two nodes (its global): the output node and the input node.
    Link { id: u32, output: u32, input: u32 },
    /// A `target.object` or `target.node` of a stream (a metadata subject other than the global one); None when it is removed.
    Target { subject: u32, key: String, value: Option<String> },
    /// The whole list of a device's profiles (its EnumProfile parameter); an empty list is a card without profiles.
    Profiles { device: u32, profiles: Vec<Profile> },
    /// The active profile of a device (its Profile parameter); None when PipeWire has none.
    ActiveProfile { device: u32, index: Option<u32> },
    /// The whole list of a device's routes (its EnumRoute parameter).
    EnumRoutes { device: u32, routes: Vec<EnumRoute> },
    /// The whole list of a device's current routes (its Route parameter); empty for a card that is off.
    Routes { device: u32, routes: Vec<CurrentRoute> },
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
    /// The channel of each channel volume, as `SPA_AUDIO_CHANNEL_*`; never empty when it is set.
    channel_map: Option<Vec<u32>>,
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
    /// Per card: the profile that was set, shown until PipeWire reports it (at most [`PROFILE_TIMEOUT`] after the send).
    profiles: BTreeMap<u32, Wanted<u32>>,
    /// Per device node: the port that was set, shown until the route is reported (at most [`WANT_TIMEOUT`] after the send).
    ports: BTreeMap<u32, Wanted<u32>>,
    /// Per device: the balance that was set, shown until its channels report it (at most [`WANT_TIMEOUT`] after the send).
    balances: BTreeMap<u32, Wanted<f64>>,
    /// Per stream: the device that was set, shown until the links say so (at most [`WANT_TIMEOUT`] after the send).
    stream_devices: BTreeMap<u32, Wanted<Option<u32>>>,
    /// Per link (its global id): the output node and the input node.
    links: BTreeMap<u32, (u32, u32)>,
    /// Per stream (the subject of the metadata): its `target.object` and `target.node` values that are set.
    targets: BTreeMap<u32, BTreeMap<String, String>>,
    /// Per node: the channel factors (channel / loudest channel) of its last non-zero loudest channel, for a balance at zero.
    factors: BTreeMap<u32, Vec<f64>>,
    /// Per device (a card, its global id): what its parameters say.
    devices: BTreeMap<u32, DeviceState>,
}

/// What the events say about one device: its properties, profiles, active profile, routes and current routes.
#[derive(Debug, Clone, PartialEq, Default)]
struct DeviceState {
    props: Option<BTreeMap<String, String>>,
    /// The profiles, once their list came: a device with a list is a card.
    profiles: Option<Vec<Profile>>,
    active: Option<u32>,
    enum_routes: Vec<EnumRoute>,
    routes: Vec<CurrentRoute>,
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
                    if incoming.channel_map.is_some() {
                        stored.channel_map = incoming.channel_map.clone();
                    }
                    if incoming.muted.is_some() {
                        stored.muted = incoming.muted;
                    }
                    let merged = stored.clone();
                    if let (Some(wanted), Some(balance)) = (self.balances.get(&id), balance_now(&merged, None)) {
                        if wanted.sent.is_some() && (balance - wanted.value).abs() < VOLUME_EPSILON {
                            self.balances.remove(&id);
                        }
                    }
                    // A wanted volume ends only with an object that tells it: its channels, or a volume while no channels are known.
                    let reported = match (&incoming.channel_volumes, &merged.channel_volumes, incoming.volume) {
                        (Some(channels), _, _) => loudest_of(channels).map(volume_of),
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
                    if let Some(loudest) = incoming.channel_volumes.as_deref().and_then(loudest_of).filter(|&f| f > 0.0)
                    {
                        let channels = incoming.channel_volumes.as_deref().unwrap_or_default();
                        let factors = channels.iter().map(|&c| f64::from(c) / f64::from(loudest)).collect();
                        self.factors.insert(id, factors);
                    }
                }
            }
            Event::DeviceInfo { id, props } => {
                self.devices.entry(id).or_default().props = Some(props.into_iter().collect());
            }
            Event::Profiles { device, profiles } => {
                self.devices.entry(device).or_default().profiles = Some(profiles);
            }
            Event::ActiveProfile { device, index } => {
                self.devices.entry(device).or_default().active = index;
                // A profile that was set ends when PipeWire reports it; an older report is not the answer.
                if self.profiles.get(&device).is_some_and(|w| w.sent.is_some() && index == Some(w.value)) {
                    self.profiles.remove(&device);
                }
            }
            Event::EnumRoutes { device, routes } => {
                self.devices.entry(device).or_default().enum_routes = routes;
            }
            Event::Routes { device, routes } => {
                // A port that was set ends when its route is reported on its card.
                let reported: Vec<u32> = self
                    .ports
                    .iter()
                    .filter(|(node, w)| {
                        w.sent.is_some()
                            && self.card_and_profile_of(**node).is_some_and(|(card, profile)| {
                                card == device && routes.iter().any(|r| r.device == profile && r.index == w.value)
                            })
                    })
                    .map(|(&node, _)| node)
                    .collect();
                for node in reported {
                    self.ports.remove(&node);
                }
                self.devices.entry(device).or_default().routes = routes;
            }
            Event::Link { id, output, input } => {
                self.links.insert(id, (output, input));
                self.end_stream_devices();
            }
            Event::Target { subject, key, value } => {
                let entry = self.targets.entry(subject).or_default();
                match value {
                    Some(value) => {
                        entry.insert(key, value);
                    }
                    None => {
                        entry.remove(&key);
                    }
                }
                if entry.is_empty() {
                    self.targets.remove(&subject);
                }
                self.end_stream_devices();
            }
            Event::Removed { id } => {
                self.nodes.remove(&id);
                self.clients.remove(&id);
                self.volumes.remove(&id);
                self.mutes.remove(&id);
                self.profiles.remove(&id);
                self.ports.remove(&id);
                self.balances.remove(&id);
                self.stream_devices.remove(&id);
                self.links.remove(&id);
                self.targets.remove(&id);
                self.factors.remove(&id);
                self.devices.remove(&id);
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
                self.volumes.insert(id, Wanted { value: volume, sent: None, limit: WANT_TIMEOUT });
            }
            Want::Mute { id, muted } => {
                self.mutes.insert(id, Wanted { value: muted, sent: None, limit: WANT_TIMEOUT });
            }
            Want::Default { input, name } => {
                let slot = if input { &mut self.want_source } else { &mut self.want_sink };
                *slot = Some(Wanted { value: name, sent: None, limit: WANT_TIMEOUT });
            }
            Want::Profile { card, profile } => {
                self.profiles.insert(card, Wanted { value: profile, sent: None, limit: PROFILE_TIMEOUT });
            }
            Want::Port { device, port } => {
                self.ports.insert(device, Wanted { value: port, sent: None, limit: WANT_TIMEOUT });
            }
            Want::Balance { device, balance } => {
                let balance = balance.clamp(-1.0, 1.0);
                let params = self.nodes.get(&device).and_then(|n| n.params.as_ref());
                let at_zero = params
                    .and_then(|p| p.channel_volumes.as_deref())
                    .and_then(loudest_of)
                    .is_some_and(|loudest| loudest == 0.0);
                let map = params.and_then(|p| p.channel_map.clone());
                match map {
                    // At volume zero nothing is sent: the balance is the remembered factors, shown and kept for the next volume.
                    Some(map) if at_zero => {
                        self.balances.remove(&device);
                        let ones = vec![1.0; map.len()];
                        self.factors.insert(device, apply_balance(&map, &ones, balance));
                    }
                    _ => {
                        self.balances.insert(device, Wanted { value: balance, sent: None, limit: WANT_TIMEOUT });
                    }
                }
            }
            Want::StreamDevice { stream, device } => {
                self.stream_devices.insert(stream, Wanted { value: device, sent: None, limit: WANT_TIMEOUT });
            }
        }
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
        out.extend(
            self.profiles
                .iter()
                .filter(|(_, w)| w.sent.is_none())
                .map(|(&card, w)| Want::Profile { card, profile: w.value }),
        );
        out.extend(
            self.ports
                .iter()
                .filter(|(_, w)| w.sent.is_none())
                .map(|(&device, w)| Want::Port { device, port: w.value }),
        );
        out.extend(
            self.balances
                .iter()
                .filter(|(_, w)| w.sent.is_none())
                .map(|(&device, w)| Want::Balance { device, balance: w.value }),
        );
        out.extend(
            self.stream_devices
                .iter()
                .filter(|(_, w)| w.sent.is_none())
                .map(|(&stream, w)| Want::StreamDevice { stream, device: w.value }),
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
            Want::Profile { card, profile } => {
                if let Some(w) = self.profiles.get_mut(card) {
                    stamp(w, w.value == *profile, now);
                }
            }
            Want::Port { device, port } => {
                if let Some(w) = self.ports.get_mut(device) {
                    stamp(w, w.value == *port, now);
                }
            }
            Want::Balance { device, balance } => {
                if let Some(w) = self.balances.get_mut(device) {
                    stamp(w, w.value == *balance, now);
                }
            }
            Want::StreamDevice { stream, device } => {
                if let Some(w) = self.stream_devices.get_mut(stream) {
                    stamp(w, w.value == *device, now);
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
        self.profiles.retain(|_, w| !w.expired(now));
        self.ports.retain(|_, w| !w.expired(now));
        self.balances.retain(|_, w| !w.expired(now));
        self.stream_devices.retain(|_, w| !w.expired(now));
    }

    /// When the first of the sent wanted values expires; `None` when no wanted value was sent.
    pub fn next_deadline(&self) -> Option<Instant> {
        let sent = self
            .volumes
            .values()
            .map(|w| w.sent)
            .chain(self.mutes.values().map(|w| w.sent))
            .chain([self.want_sink.as_ref().and_then(|w| w.sent), self.want_source.as_ref().and_then(|w| w.sent)]);
        let limits = self.profiles.values().chain(self.ports.values()).filter_map(|w| Some(w.sent? + w.limit));
        let limits = limits.chain(self.balances.values().filter_map(|w| Some(w.sent? + w.limit)));
        let limits = limits.chain(self.stream_devices.values().filter_map(|w| Some(w.sent? + w.limit)));
        sent.flatten().map(|sent| sent + WANT_TIMEOUT).chain(limits).min()
    }

    /// The `device.id` of a node: the device that its Route belongs to. `None` for a node without one.
    pub fn device_of(&self, id: u32) -> Option<u32> {
        let props = self.nodes.get(&id)?.props.as_ref()?;
        props.get("device.id")?.parse().ok()
    }

    /// The channel values of a node that the wanted values give (the balance and the volume, each as wanted or, when none is
    /// wanted, as it is now): one set of channels for both. At volume zero the remembered factors are the shape.
    pub fn target_channels(&self, id: u32) -> Option<Vec<f32>> {
        let params = self.nodes.get(&id)?.params.as_ref()?;
        let map = params.channel_map.as_deref()?;
        let current = params.channel_volumes.as_deref()?;
        let shape: Vec<f64> = if loudest_of(current)? > 0.0 {
            current.iter().map(|&v| f64::from(v)).collect()
        } else {
            self.factors.get(&id).filter(|f| f.len() == map.len()).cloned().unwrap_or_else(|| vec![1.0; map.len()])
        };
        let balanced = match self.balances.get(&id) {
            Some(wanted) => apply_balance(map, &shape, wanted.value.clamp(-1.0, 1.0)),
            None => shape,
        };
        let loudest = balanced.iter().copied().fold(0.0, f64::max);
        let channels = match self.volumes.get(&id) {
            Some(wanted) => {
                let target = wanted.value * wanted.value * wanted.value;
                balanced
                    .iter()
                    .map(|&c| if loudest > 0.0 { c * target / loudest } else { target })
                    .collect::<Vec<f64>>()
            }
            None => balanced,
        };
        Some(channels.iter().map(|&c| c.clamp(0.0, MAX_LINEAR) as f32).collect())
    }

    /// The card profile device of a node (its `card.profile.device`), which is the device index of its Route.
    pub fn profile_device_of(&self, id: u32) -> Option<u32> {
        let props = self.nodes.get(&id)?.props.as_ref()?;
        props.get("card.profile.device")?.parse().ok()
    }

    /// The card of a node (its `device.id`) and its card profile device: where its port is set. `None` without either.
    pub fn card_and_profile_of(&self, node: u32) -> Option<(u32, u32)> {
        Some((self.device_of(node)?, self.profile_device_of(node)?))
    }

    /// The Route that a node's volume is set on, as `(device, index)`: the node's device and its route for the node's card
    /// profile device. `None` when the node has no device or no Route for its profile device.
    pub fn route_of(&self, id: u32) -> Option<(u32, u32)> {
        let device = self.device_of(id)?;
        let props = self.nodes.get(&id)?.props.as_ref()?;
        let profile: u32 = props.get("card.profile.device")?.parse().ok()?;
        let current = self.devices.get(&device)?.routes.iter().find(|r| r.device == profile)?;
        Some((device, current.index))
    }

    /// The cards: the devices of the class `Audio/Device` whose profiles came, by title then id. A profile that was set and is
    /// still shown is the active one.
    fn cards(&self, now: Instant) -> Vec<Card> {
        let mut cards: Vec<Card> = self
            .devices
            .iter()
            .filter_map(|(&id, state)| {
                let props = state.props.as_ref()?;
                if props.get("media.class").map(String::as_str) != Some("Audio/Device") {
                    return None;
                }
                let name = props.get("device.name").cloned().unwrap_or_default();
                let title = ["device.description", "device.nick"]
                    .iter()
                    .find_map(|key| props.get(*key).filter(|value| !value.is_empty()).cloned())
                    .unwrap_or_else(|| name.clone());
                let profile = self.profiles.get(&id).and_then(|w| w.shown(now)).or(state.active);
                Some(Card { id, name, title, profile, profiles: state.profiles.clone()? })
            })
            .collect();
        cards.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        cards
    }

    /// The ports of a card's profile device `profile`, for an output or an input: the routes of the card that belong to that
    /// device and to its active profile (a route without profiles counts for every one). `chosen` is the Route of that device,
    /// or the port that was set and is still shown (`shown`).
    fn ports_on(&self, card: u32, profile: u32, output: bool, shown: Option<u32>) -> Vec<Port> {
        let Some(state) = self.devices.get(&card) else {
            return Vec::new();
        };
        state
            .enum_routes
            .iter()
            .filter(|route| route.output == output && route.devices.contains(&profile))
            .filter(|route| {
                route.profiles.as_ref().is_none_or(|profiles| state.active.is_some_and(|a| profiles.contains(&a)))
            })
            .map(|route| Port {
                index: route.index,
                name: route.name.clone(),
                title: route.title.clone(),
                plug: route.plug,
                chosen: match shown {
                    Some(index) => route.index == index,
                    None => {
                        state.routes.iter().any(|current| current.device == profile && current.index == route.index)
                    }
                },
            })
            .collect()
    }

    /// Whether a stream has a target object or node of its own (`-1` and an empty value are none): it does not follow the default.
    fn has_target(&self, stream: u32) -> bool {
        self.targets.get(&stream).is_some_and(|keys| {
            ["target.object", "target.node"]
                .iter()
                .any(|key| keys.get(*key).is_some_and(|value| !value.is_empty() && value != "-1"))
        })
    }

    /// Whether a node is a stream that records (its class is `Stream/Input/Audio`).
    fn is_recording(&self, stream: u32) -> bool {
        self.nodes
            .get(&stream)
            .and_then(|n| n.props.as_ref()?.get("media.class"))
            .is_some_and(|c| c == "Stream/Input/Audio")
    }

    /// Whether a node is a listed device: one of the device classes, with its parameters.
    fn is_listed_device(&self, id: u32) -> bool {
        self.nodes.get(&id).is_some_and(|n| {
            n.params.is_some()
                && n.props.as_ref().and_then(|p| p.get("media.class")).is_some_and(|c| {
                    matches!(c.as_str(), "Audio/Sink" | "Audio/Duplex" | "Audio/Source" | "Audio/Source/Virtual")
                })
        })
    }

    /// The listed device that the links of a stream say it is on: the node at its link's input when it plays, at its link's
    /// output when it records.
    fn link_device(&self, stream: u32, recording: bool) -> Option<u32> {
        self.linked_devices(stream, recording).next()
    }

    /// The listed devices that the links of a stream name, in the order of the links.
    fn linked_devices(&self, stream: u32, recording: bool) -> impl Iterator<Item = u32> + '_ {
        self.links
            .values()
            .filter_map(move |&(output, input)| {
                if recording && input == stream {
                    Some(output)
                } else if !recording && output == stream {
                    Some(input)
                } else {
                    None
                }
            })
            .filter(|&node| self.is_listed_device(node))
    }

    /// The object serial of a device, which a stream's target object is set to.
    pub fn serial_of(&self, device: u32) -> Option<u32> {
        self.nodes.get(&device)?.props.as_ref()?.get("object.serial")?.parse().ok()
    }

    /// Whether the links (or, for the default, the targets) show a stream's device set.
    fn stream_reported(&self, stream: u32, device: Option<u32>) -> bool {
        match device {
            Some(device) => self.linked_devices(stream, self.is_recording(stream)).any(|linked| linked == device),
            None => !self.has_target(stream),
        }
    }

    /// Ends the wanted devices of the streams that the links or the targets now show.
    fn end_stream_devices(&mut self) {
        let done: Vec<u32> = self
            .stream_devices
            .iter()
            .filter(|(&stream, w)| w.sent.is_some() && self.stream_reported(stream, w.value))
            .map(|(&stream, _)| stream)
            .collect();
        for stream in done {
            self.stream_devices.remove(&stream);
        }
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
                        balance: self
                            .balances
                            .get(&id)
                            .and_then(|w| w.shown(now))
                            .or_else(|| balance_now(params, self.factors.get(&id))),
                    });
                }
                Some(class @ ("Stream/Output/Audio" | "Stream/Input/Audio")) => {
                    let client = props.get("client.id").and_then(|id| self.clients.get(&id.parse().ok()?));
                    let own =
                        |key: &str| get(key).or_else(|| client?.get(key).filter(|value| !value.is_empty()).cloned());
                    let flag = |key: &str| props.get(key).is_some_and(|value| value == "true");
                    // The spectrum's own stream is no program's stream: its name, and the process of this run (#355).
                    let own_pid = std::process::id().to_string();
                    if get("node.name").as_deref() == Some(NODE_NAME)
                        && own("application.process.id").as_deref() == Some(&own_pid)
                    {
                        continue;
                    }
                    let recording = class == "Stream/Input/Audio";
                    let wanted_device = self.stream_devices.get(&id).and_then(|w| w.shown(now));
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
                        device: wanted_device.flatten().or_else(|| self.link_device(id, recording)),
                        follows: match wanted_device {
                            Some(Some(_)) => false,
                            Some(None) => true,
                            None => !self.has_target(id),
                        },
                    });
                }
                _ => {}
            }
        }
        let cards = self.cards(now);
        for device in &mut devices {
            // The card of a node is its `device.id`, when that is a listed card; its ports are on the card profile device.
            let Some(card) = self.device_of(device.id).filter(|card| cards.iter().any(|c| c.id == *card)) else {
                continue;
            };
            device.card = Some(card);
            if let Some(profile) = self.profile_device_of(device.id) {
                let shown = self.ports.get(&device.id).and_then(|w| w.shown(now));
                device.ports = self.ports_on(card, profile, !device.input, shown);
            }
        }
        devices.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        Listing { connected: self.connected, devices, streams, cards }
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

/// The volume of a node in the listing's numbers: its loudest channel, else its `volume`, else 1.
fn node_volume(params: &Params) -> f64 {
    match params.channel_volumes.as_deref().and_then(loudest_of) {
        Some(loudest) => volume_of(loudest),
        None => volume_of(params.volume.unwrap_or(1.0)),
    }
}

/// Which side of a balance a channel is on: `Some(true)` for the left, `Some(false)` for the right, `None` for no side.
fn side_of(channel: u32) -> Option<bool> {
    if pod::LEFT_CHANNELS.contains(&channel) {
        Some(true)
    } else if pod::RIGHT_CHANNELS.contains(&channel) {
        Some(false)
    } else {
        None
    }
}

/// The balance (-1.0 left, 0.0 even, 1.0 right) of channel values (linear) with their channel map. Each side is the cube root of
/// its loudest channel: the quieter side is the one away from the balance, as a ratio. `None` without a channel of each side.
fn balance_of_channels(map: &[u32], values: &[f64]) -> Option<f64> {
    let side_max = |left: bool| {
        map.iter().zip(values).filter(|(&c, _)| side_of(c) == Some(left)).map(|(_, &v)| v).reduce(f64::max)
    };
    let left = side_max(true)?.cbrt();
    let right = side_max(false)?.cbrt();
    Some(if right > left {
        1.0 - left / right
    } else if left > right {
        right / left - 1.0
    } else {
        0.0
    })
}

/// The channel values of a balance `balance` (already limited to -1.0..1.0) on channel values with their channel map: the side
/// away from the balance is turned down to `(1 - |balance|)` cubed of the loudest channel (its level in linear values), the
/// other side is at the loudest level. The channels of a side keep their ratio; a silent side gets the level on every channel.
/// The channels of no side stay as they are.
fn apply_balance(map: &[u32], values: &[f64], balance: f64) -> Vec<f64> {
    let loudest = values.iter().copied().fold(0.0, f64::max);
    let level = |left: bool| {
        if left {
            if balance > 0.0 {
                loudest * (1.0 - balance).powi(3)
            } else {
                loudest
            }
        } else if balance < 0.0 {
            loudest * (1.0 + balance).powi(3)
        } else {
            loudest
        }
    };
    let side_max = |left: bool| {
        map.iter().zip(values).filter(|(&c, _)| side_of(c) == Some(left)).map(|(_, &v)| v).fold(0.0, f64::max)
    };
    let (left_max, right_max) = (side_max(true), side_max(false));
    map.iter()
        .zip(values)
        .map(|(&channel, &value)| match side_of(channel) {
            Some(left) => {
                let (max, target) = if left { (left_max, level(true)) } else { (right_max, level(false)) };
                if max > 0.0 {
                    value * target / max
                } else {
                    target
                }
            }
            None => value,
        })
        .collect()
}

/// The balance that a node's channels show now: from its channel volumes, or at volume zero from the remembered factors (none:
/// even).
fn balance_now(params: &Params, factors: Option<&Vec<f64>>) -> Option<f64> {
    let map = params.channel_map.as_deref()?;
    let volumes = params.channel_volumes.as_deref()?;
    if loudest_of(volumes)? > 0.0 {
        let values: Vec<f64> = volumes.iter().map(|&v| f64::from(v)).collect();
        balance_of_channels(map, &values)
    } else {
        let values = factors.filter(|f| f.len() == map.len()).cloned().unwrap_or_else(|| vec![1.0; map.len()]);
        balance_of_channels(map, &values)
    }
}

/// The loudest of some channel values (linear); `None` for no channels.
fn loudest_of(channels: &[f32]) -> Option<f32> {
    channels.iter().copied().reduce(f32::max)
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
            pod::PROP_CHANNEL_MAP => params.channel_map = pod::ids(prop.value).filter(|c| !c.is_empty()),
            pod::PROP_MUTE => params.muted = pod::bool(prop.value),
            _ => {}
        }
    }
    Some(params)
}

impl Params {
    /// Whether the object had none of the fields.
    fn is_empty(&self) -> bool {
        self.volume.is_none() && self.channel_volumes.is_none() && self.channel_map.is_none() && self.muted.is_none()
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

    /// The wanted values, sent or not: the tests read them (the thread sends [`Model::unsent`]).
    fn wants(model: &Model) -> Vec<Want> {
        let mut out = Vec::new();
        out.extend(model.volumes.iter().map(|(&id, w)| Want::Volume { id, volume: w.value }));
        out.extend(model.mutes.iter().map(|(&id, w)| Want::Mute { id, muted: w.value }));
        out.extend(model.want_sink.iter().map(|w| Want::Default { input: false, name: w.value.clone() }));
        out.extend(model.want_source.iter().map(|w| Want::Default { input: true, name: w.value.clone() }));
        out.extend(model.profiles.iter().map(|(&card, w)| Want::Profile { card, profile: w.value }));
        out.extend(model.ports.iter().map(|(&device, w)| Want::Port { device, port: w.value }));
        out.extend(model.balances.iter().map(|(&device, w)| Want::Balance { device, balance: w.value }));
        out.extend(model.stream_devices.iter().map(|(&stream, w)| Want::StreamDevice { stream, device: w.value }));
        out
    }

    /// The channels of a node at a volume `target` (linear, as the listing reads it): the wanted volume is its cube root.
    fn channels_at(model: &Model, id: u32, target: f64) -> Option<Vec<f32>> {
        let mut model = model.clone();
        model.want(Want::Volume { id, volume: target.cbrt() });
        model.target_channels(id)
    }

    /// The channels of a node with a balance wanted and no volume wanted: the channels as they are, balanced.
    fn channels_with_balance(model: &Model, id: u32, balance: f64) -> Option<Vec<f32>> {
        let mut model = model.clone();
        model.want(Want::Balance { device: id, balance });
        model.target_channels(id)
    }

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

    /// The spectrum's own stream (#355) is no program's stream: it is left out when it is of this process, and listed when the
    /// name is another's or the process is.
    #[test]
    fn the_own_spectrum_stream_is_left_out_and_another_one_with_the_name_is_not() {
        let own_pid = std::process::id().to_string();
        let mine = |id: u32| {
            node(id, STREAM_OUT, &[("node.name", "kachel-spectrum"), ("application.process.id", own_pid.as_str())])
        };
        let model = connected_with(vec![
            mine(56),
            props_event(56, Some(1.0), None, None),
            node(57, STREAM_OUT, &[("node.name", "kachel-spectrum"), ("application.process.id", "1")]),
            props_event(57, Some(1.0), None, None),
            node(58, STREAM_OUT, &[("node.name", "player"), ("application.process.id", own_pid.as_str())]),
            props_event(58, Some(1.0), None, None),
        ]);
        let ids: Vec<u32> = model.listing(Instant::now()).streams.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![57, 58]);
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
        assert!(wants(&model).is_empty());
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
        assert_eq!(wants(&model), vec![Want::Volume { id: 32, volume: 0.45 }]);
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
        assert_eq!(wants(&model), vec![Want::Mute { id: 33, muted: true }]);
        model.apply(Event::Disconnected);
        assert!(wants(&model).is_empty());
        assert_eq!(model.listing(now), Listing::default());
    }

    #[test]
    fn a_set_mute_is_shown_and_ends_when_pipewire_reports_it() {
        let (mut model, now) = wanted_model();
        model.want(Want::Mute { id: 32, muted: true });
        assert!(device(&model.listing(now), 32).muted);
        model.mark_sent(&Want::Mute { id: 32, muted: true }, now);
        model.apply(props_event(32, None, None, Some(true)));
        assert!(wants(&model).is_empty());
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
        assert!(wants(&model).is_empty());
    }

    fn stereo(id: u32, first: f32, second: f32) -> Vec<Event> {
        vec![
            node(id, SINK, &[("node.name", "speakers")]),
            stereo_props(id, &[first, second], &[pod::CHANNEL_FL, pod::CHANNEL_FR]),
        ]
    }

    #[test]
    fn a_volume_keeps_the_balance_of_the_channels() {
        let model = connected_with(stereo(32, 0.8, 0.4));
        let channels = channels_at(&model, 32, 0.125).expect("the node has channels");
        assert!(close(f64::from(channels[0]), 0.125), "{channels:?}");
        assert!(close(f64::from(channels[1]), 0.0625), "{channels:?}");
    }

    #[test]
    fn the_balance_comes_back_after_a_zero_first_channel() {
        let mut model = connected_with(stereo(32, 0.8, 0.4));
        model.apply(props_event(32, None, Some(&[0.0, 0.0]), None));
        let channels = channels_at(&model, 32, 0.125).expect("the node has channels");
        assert!(close(f64::from(channels[0]), 0.125), "{channels:?}");
        assert!(close(f64::from(channels[1]), 0.0625), "the remembered factors are used: {channels:?}");
    }

    #[test]
    fn at_zero_without_a_remembered_balance_every_channel_gets_the_target() {
        let model = connected_with(stereo(32, 0.0, 0.0));
        assert_eq!(channels_at(&model, 32, 0.125), Some(vec![0.125, 0.125]));
    }

    #[test]
    fn each_channel_is_limited_to_one_and_a_half_cubed() {
        let model = connected_with(stereo(32, 1.0, 0.5));
        let channels = channels_at(&model, 32, 5.0).expect("the node has channels");
        assert!(close(f64::from(channels[0]), MAX_LINEAR), "{channels:?}");
        assert!(close(f64::from(channels[1]), 2.5), "{channels:?}");
    }

    #[test]
    fn a_node_without_channel_volumes_has_no_balance() {
        let model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, Some(0.5), None, None)]);
        assert_eq!(channels_at(&model, 32, 0.125), None);
    }

    fn routed() -> Model {
        connected_with(vec![
            node(32, SINK, &[("node.name", "speakers"), ("device.id", "7"), ("card.profile.device", "3")]),
            props_event(32, Some(1.0), None, None),
            Event::Routes { device: 7, routes: vec![CurrentRoute { index: 5, device: 3 }] },
        ])
    }

    #[test]
    fn a_node_sets_its_volume_on_the_route_of_its_profile_device() {
        assert_eq!(routed().route_of(32), Some((7, 5)));
    }

    #[test]
    fn a_later_list_of_routes_replaces_the_one_before() {
        let mut model = routed();
        model.apply(Event::Routes { device: 7, routes: vec![CurrentRoute { index: 9, device: 3 }] });
        assert_eq!(model.route_of(32), Some((7, 9)));
    }

    #[test]
    fn no_route_for_the_profile_device_means_no_route() {
        let mut model = routed();
        model.apply(Event::Routes { device: 7, routes: vec![CurrentRoute { index: 5, device: 4 }] });
        assert_eq!(model.route_of(32), None, "the route is for another profile device");
        model.apply(Event::Routes { device: 7, routes: vec![CurrentRoute { index: 5, device: 3 }] });
        let model2 = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers"), ("device.id", "7"), ("card.profile.device", "8")]),
            props_event(32, Some(1.0), None, None),
            Event::Routes { device: 7, routes: vec![CurrentRoute { index: 5, device: 3 }] },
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
            Event::Routes { device: 7, routes: vec![CurrentRoute { index: 5, device: 3 }] },
        ]);
        assert_eq!(model.route_of(32), None);
    }

    #[test]
    fn a_sent_value_is_expired_500_ms_after_it_was_sent() {
        let (mut model, now) = wanted_model();
        model.want(Want::Volume { id: 32, volume: 0.45 });
        model.mark_sent(&Want::Volume { id: 32, volume: 0.45 }, now);
        model.expire(now + Duration::from_millis(499));
        assert_eq!(wants(&model).len(), 1, "still shown 499 ms after the send");
        model.expire(now + WANT_TIMEOUT);
        assert!(wants(&model).is_empty(), "dropped at 500 ms after the send");
        assert!(close(device(&model.listing(now + WANT_TIMEOUT), 32).volume, 0.4), "the listing is PipeWire's again");
    }

    #[test]
    fn a_value_that_waits_to_be_sent_is_not_expired() {
        let (mut model, now) = wanted_model();
        model.want(Want::Mute { id: 32, muted: true });
        model.expire(now + Duration::from_secs(60));
        assert_eq!(wants(&model), vec![Want::Mute { id: 32, muted: true }]);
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
        let channels = channels_at(&model, 32, 0.125).expect("the channels are kept");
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
        assert!(wants(&model).contains(&Want::Volume { id: 32, volume: 0.9 }), "only channel volumes end it");
        model.apply(props_event(32, None, Some(&[linear(0.9), linear(0.9)]), None));
        assert!(!wants(&model).iter().any(|w| matches!(w, Want::Volume { id: 32, .. })), "the channels end it");
    }

    #[test]
    fn a_wanted_mute_is_not_ended_by_an_object_without_mute() {
        let now = Instant::now();
        let mut model = connected_with(stereo(32, linear(0.4), linear(0.4)));
        model.want(Want::Mute { id: 32, muted: true });
        model.mark_sent(&Want::Mute { id: 32, muted: true }, now);
        model.apply(props_event(32, None, Some(&[linear(0.4), linear(0.4)]), None));
        assert!(wants(&model).contains(&Want::Mute { id: 32, muted: true }), "an object without mute does not end it");
        model.apply(props_event(32, None, None, Some(true)));
        assert!(!wants(&model).iter().any(|w| matches!(w, Want::Mute { id: 32, .. })), "the mute ends it");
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
            stereo_props(32, &[linear(0.4), linear(0.4)], &[pod::CHANNEL_FL, pod::CHANNEL_FR]),
        ]);
        model.apply(Event::Props { id: 32, pod: follower_pod() });
        let device = &model.listing(Instant::now()).devices[0];
        assert!(close(device.volume, 0.4), "the volume of the first object stays: {}", device.volume);
        assert!(device.muted, "the mute of the first object stays");
        assert!(channels_at(&model, 32, 0.2).is_some(), "the channels stay");
    }

    /// The events of a card (device 57, with the title "Test Card") whose profiles came, with the profile `active`.
    fn card_events(active: Option<u32>) -> Vec<Event> {
        let mut events = vec![Event::DeviceInfo {
            id: 57,
            props: props(&[
                ("media.class", "Audio/Device"),
                ("device.name", "test_card"),
                ("device.description", "Test Card"),
            ]),
        }];
        events.push(Event::Profiles {
            device: 57,
            profiles: vec![
                Profile { index: 0, name: "off".into(), title: "Off".into(), available: true },
                Profile { index: 1, name: "analog".into(), title: "Analog".into(), available: true },
                Profile { index: 2, name: "headset".into(), title: "Headset".into(), available: false },
            ],
        });
        events.push(Event::ActiveProfile { device: 57, index: active });
        events
    }

    /// The routes of the card: speaker (index 0, for profile 1, unknown plug) and headphones (index 1, for every profile, unplugged).
    fn card_routes() -> Vec<Event> {
        vec![
            Event::EnumRoutes {
                device: 57,
                routes: vec![
                    EnumRoute {
                        index: 0,
                        name: "speaker".into(),
                        title: "Speaker".into(),
                        output: true,
                        plug: Plug::Unknown,
                        devices: vec![0],
                        profiles: Some(vec![1]),
                    },
                    EnumRoute {
                        index: 1,
                        name: "headphones".into(),
                        title: "Headphones".into(),
                        output: true,
                        plug: Plug::Unplugged,
                        devices: vec![0],
                        profiles: None,
                    },
                ],
            },
            Event::Routes { device: 57, routes: vec![CurrentRoute { index: 0, device: 0 }] },
        ]
    }

    /// A sink of the card: node 32, device 57, card profile device 0, with its Props.
    fn card_sink() -> Vec<Event> {
        vec![
            node(32, SINK, &[("node.name", "card_sink"), ("device.id", "57"), ("card.profile.device", "0")]),
            props_event(32, Some(1.0), None, None),
        ]
    }

    #[test]
    fn a_card_is_listed_once_its_profiles_came() {
        let mut model = connected_with(vec![Event::DeviceInfo {
            id: 57,
            props: props(&[
                ("media.class", "Audio/Device"),
                ("device.name", "test_card"),
                ("device.description", "Test Card"),
            ]),
        }]);
        assert!(model.listing(Instant::now()).cards.is_empty(), "no profiles yet");
        model.apply(Event::Profiles {
            device: 57,
            profiles: vec![Profile { index: 1, name: "analog".into(), title: "Analog".into(), available: true }],
        });
        let listing = model.listing(Instant::now());
        assert_eq!(listing.cards.len(), 1);
        let card = &listing.cards[0];
        assert_eq!((card.id, card.name.as_str(), card.title.as_str()), (57, "test_card", "Test Card"));
        assert_eq!(card.profile, None, "no Profile param came yet");
        assert_eq!(card.profiles.len(), 1);
    }

    #[test]
    fn a_card_that_is_off_is_listed_with_its_off_profile() {
        let model = connected_with(card_events(Some(0)));
        let card = &model.listing(Instant::now()).cards[0];
        assert_eq!(card.profile, Some(0));
        assert_eq!(
            card.profiles[2],
            Profile { index: 2, name: "headset".into(), title: "Headset".into(), available: false }
        );
    }

    #[test]
    fn cards_are_sorted_by_title_then_id() {
        let mut events = card_events(Some(1));
        events.push(Event::DeviceInfo {
            id: 70,
            props: props(&[("media.class", "Audio/Device"), ("device.name", "b"), ("device.description", "A")]),
        });
        events.push(Event::Profiles { device: 70, profiles: vec![] });
        events.push(Event::DeviceInfo {
            id: 50,
            props: props(&[("media.class", "Audio/Device"), ("device.name", "c"), ("device.description", "Test Card")]),
        });
        events.push(Event::Profiles { device: 50, profiles: vec![] });
        let model = connected_with(events);
        let ids: Vec<u32> = model.listing(Instant::now()).cards.iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![70, 50, 57]);
    }

    #[test]
    fn a_device_of_a_card_has_the_card_and_its_ports() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.extend(card_sink());
        let model = connected_with(events);
        let listing = model.listing(Instant::now());
        let device = &listing.devices[0];
        assert_eq!(device.card, Some(57));
        let ports: Vec<(u32, &str, Plug, bool)> =
            device.ports.iter().map(|p| (p.index, p.name.as_str(), p.plug, p.chosen)).collect();
        assert_eq!(ports, vec![(0, "speaker", Plug::Unknown, true), (1, "headphones", Plug::Unplugged, false)]);
        assert_eq!(device.ports[0].title, "Speaker");
    }

    #[test]
    fn a_port_of_another_profile_device_or_direction_is_left_out() {
        let mut events = card_events(Some(1));
        events.push(Event::EnumRoutes {
            device: 57,
            routes: vec![
                EnumRoute {
                    index: 0,
                    name: "for_headset".into(),
                    title: "H".into(),
                    output: true,
                    plug: Plug::Plugged,
                    devices: vec![0],
                    profiles: Some(vec![2]),
                },
                EnumRoute {
                    index: 1,
                    name: "other_device".into(),
                    title: "O".into(),
                    output: true,
                    plug: Plug::Plugged,
                    devices: vec![1],
                    profiles: None,
                },
                EnumRoute {
                    index: 2,
                    name: "input".into(),
                    title: "I".into(),
                    output: false,
                    plug: Plug::Plugged,
                    devices: vec![0],
                    profiles: None,
                },
                EnumRoute {
                    index: 3,
                    name: "kept".into(),
                    title: "K".into(),
                    output: true,
                    plug: Plug::Plugged,
                    devices: vec![0],
                    profiles: None,
                },
            ],
        });
        events.extend(card_sink());
        let model = connected_with(events);
        let ports = &model.listing(Instant::now()).devices[0].ports;
        let names: Vec<&str> = ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["kept"]);
    }

    #[test]
    fn the_chosen_port_is_the_route_of_the_profile_device() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.push(Event::Routes { device: 57, routes: vec![CurrentRoute { index: 1, device: 0 }] });
        events.extend(card_sink());
        let model = connected_with(events);
        let ports = &model.listing(Instant::now()).devices[0].ports;
        assert!(!ports[0].chosen && ports[1].chosen, "{ports:?}");
    }

    #[test]
    fn a_device_without_a_card_profile_device_has_no_ports_and_no_card() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.push(node(32, SINK, &[("node.name", "card_sink"), ("device.id", "57")]));
        events.push(props_event(32, Some(1.0), None, None));
        let model = connected_with(events);
        let device = &model.listing(Instant::now()).devices[0];
        assert!(device.ports.is_empty());
        assert_eq!(device.card, Some(57));
    }

    #[test]
    fn a_device_of_a_virtual_card_has_no_card() {
        let model = connected_with(vec![node(32, SINK, &[("node.name", "speakers"), ("device.id", "99")])]);
        assert_eq!(model.listing(Instant::now()).devices.len(), 0, "no Props yet");
        let mut model = connected_with(vec![node(32, SINK, &[("node.name", "speakers"), ("device.id", "99")])]);
        model.apply(Event::Props { id: 32, pod: props_pod(Some(0.5), None, None) });
        assert_eq!(model.listing(Instant::now()).devices[0].card, None);
    }

    #[test]
    fn route_of_uses_the_routes_of_the_device_and_none_when_there_are_none() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.extend(card_sink());
        events.push(Event::Props { id: 32, pod: props_pod(Some(0.5), None, None) });
        let mut model = connected_with(events);
        assert_eq!(model.route_of(32), Some((57, 0)));
        model.apply(Event::Routes { device: 57, routes: vec![] });
        assert_eq!(model.route_of(32), None, "an off card has no route");
    }

    #[test]
    fn a_removed_card_goes_with_its_ports() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.extend(card_sink());
        let mut model = connected_with(events);
        model.apply(Event::Removed { id: 57 });
        let listing = model.listing(Instant::now());
        assert!(listing.cards.is_empty());
        assert!(listing.devices.iter().all(|d| d.card.is_none() && d.ports.is_empty()));
    }

    #[test]
    fn a_list_of_profiles_replaces_the_one_before() {
        let mut model = connected_with(card_events(Some(1)));
        model.apply(Event::Profiles { device: 57, profiles: vec![] });
        assert!(model.listing(Instant::now()).cards[0].profiles.is_empty());
    }

    #[test]
    fn with_the_off_profile_active_only_the_routes_for_every_profile_are_ports() {
        let mut events = card_events(Some(0));
        events.extend(card_routes());
        events.extend(card_sink());
        let model = connected_with(events);
        let listing = model.listing(Instant::now());
        let ports: Vec<&str> = listing.devices[0].ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(ports, vec!["headphones"], "the speaker is for the analog profile only");
    }

    #[test]
    fn a_profile_set_is_shown_at_once_and_ends_when_pipewire_reports_it() {
        let mut model = connected_with(card_events(Some(1)));
        let now = Instant::now();
        let want = Want::Profile { card: 57, profile: 2 };
        model.want(want.clone());
        assert_eq!(model.listing(now).cards[0].profile, Some(2), "shown at once");
        assert_eq!(model.unsent(), vec![want.clone()]);
        model.mark_sent(&want, now);
        model.apply(Event::ActiveProfile { device: 57, index: Some(1) });
        assert_eq!(model.listing(now).cards[0].profile, Some(2), "an older report is not the answer");
        model.apply(Event::ActiveProfile { device: 57, index: Some(2) });
        assert!(wants(&model).is_empty(), "the report of the profile ends the set");
        assert_eq!(model.listing(now).cards[0].profile, Some(2));
    }

    #[test]
    fn a_profile_set_that_is_not_reported_is_shown_for_five_seconds_then_the_listing_is_pipewires() {
        let mut model = connected_with(card_events(Some(1)));
        let now = Instant::now();
        let want = Want::Profile { card: 57, profile: 2 };
        model.want(want.clone());
        model.mark_sent(&want, now);
        model.expire(now + Duration::from_millis(4999));
        assert_eq!(model.listing(now + Duration::from_millis(4999)).cards[0].profile, Some(2));
        model.expire(now + Duration::from_secs(5));
        assert!(wants(&model).is_empty());
        assert_eq!(model.listing(now + Duration::from_secs(5)).cards[0].profile, Some(1));
    }

    #[test]
    fn a_port_set_is_chosen_at_once_and_ends_when_the_route_is_reported() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.extend(card_sink());
        let mut model = connected_with(events);
        let now = Instant::now();
        let want = Want::Port { device: 32, port: 1 };
        model.want(want.clone());
        let ports = model.listing(now).devices[0].ports.clone();
        assert!(!ports[0].chosen && ports[1].chosen, "the headphones are chosen at once: {ports:?}");
        model.mark_sent(&want, now);
        model.apply(Event::Routes { device: 57, routes: vec![CurrentRoute { index: 1, device: 0 }] });
        assert!(wants(&model).is_empty(), "the route of the port is reported");
        let ports = model.listing(now).devices[0].ports.clone();
        assert!(!ports[0].chosen && ports[1].chosen);
    }

    #[test]
    fn a_port_set_that_is_not_reported_is_shown_for_500_ms() {
        let mut events = card_events(Some(1));
        events.extend(card_routes());
        events.extend(card_sink());
        let mut model = connected_with(events);
        let now = Instant::now();
        let want = Want::Port { device: 32, port: 1 };
        model.want(want.clone());
        model.mark_sent(&want, now);
        model.expire(now + WANT_TIMEOUT);
        let ports = model.listing(now + WANT_TIMEOUT).devices[0].ports.clone();
        assert!(ports[0].chosen && !ports[1].chosen, "back to PipeWire's route: {ports:?}");
    }

    #[test]
    fn the_volume_of_a_node_is_its_loudest_channel_not_its_first() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, None, Some(&[0.0, 0.729]), None),
        ]);
        let listing = model.listing(Instant::now());
        assert!(close(listing.devices[0].volume, 0.9), "{:?}", listing.devices[0]);
    }

    #[test]
    fn a_volume_keeps_the_channels_relative_to_the_loudest_one() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            stereo_props(32, &[0.4, 0.8], &[pod::CHANNEL_FL, pod::CHANNEL_FR]),
        ]);
        let channels = channels_at(&model, 32, 0.125).expect("channels");
        assert!(close(f64::from(channels[0]), 0.0625) && close(f64::from(channels[1]), 0.125), "{channels:?}");
    }

    #[test]
    fn at_a_volume_of_zero_the_factors_of_the_loudest_channel_are_kept() {
        let mut model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            stereo_props(32, &[0.8, 0.4], &[pod::CHANNEL_FL, pod::CHANNEL_FR]),
        ]);
        model.apply(props_event(32, None, Some(&[0.0, 0.0]), None));
        let channels = channels_at(&model, 32, 0.125).expect("channels");
        assert!(close(f64::from(channels[0]), 0.125) && close(f64::from(channels[1]), 0.0625), "{channels:?}");
    }

    /// A node's Props with its channel volumes and channel map, as PipeWire sends them.
    fn stereo_props(id: u32, channels: &[f32], map: &[u32]) -> Event {
        let body = pod::build_object(
            pod::OBJECT_PROPS,
            2,
            &[
                (pod::PROP_CHANNEL_VOLUMES, pod::build_float_array(channels)),
                (pod::PROP_CHANNEL_MAP, pod::build_id_array(map)),
            ],
        );
        Event::Props { id, pod: body }
    }

    fn speakers_with(channels: &[f32], map: &[u32]) -> Model {
        connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), stereo_props(32, channels, map)])
    }

    #[test]
    fn the_balance_of_a_device_is_read_from_the_cube_roots_of_its_sides() {
        // The cube root of 0.5 is 0.794, of 1.0 is 1: the right side is louder, 1 - 0.794 = 0.206.
        let model = speakers_with(&[0.5, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        let listing = model.listing(Instant::now());
        assert_eq!(listing.devices[0].balance.map(|b| (b * 1000.0).round()), Some(206.0), "{:?}", listing.devices[0]);
        // 0.125 is the cube of 0.5: the left side is half as loud as the right one in the listing's numbers.
        let model = speakers_with(&[0.125, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        assert_eq!(model.listing(Instant::now()).devices[0].balance.map(|b| (b * 1000.0).round()), Some(500.0));
        let model = speakers_with(&[0.5, 0.5], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        assert_eq!(model.listing(Instant::now()).devices[0].balance, Some(0.0), "even");
    }

    #[test]
    fn a_mono_device_has_no_balance() {
        let model = speakers_with(&[1.0], &[pod::CHANNEL_MONO]);
        assert_eq!(model.listing(Instant::now()).devices[0].balance, None);
        let route = Route::Balance { device: 32, balance: 0.5 };
        assert_eq!(
            check_route(&model.listing(Instant::now()), &route),
            Err("the device 32 has no left and right channel".to_string())
        );
    }

    #[test]
    fn the_balance_channels_turn_the_other_side_down_by_the_cube_of_the_balance() {
        let model = speakers_with(&[1.0, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        assert_eq!(
            channels_with_balance(&model, 32, 0.5),
            Some(vec![0.125, 1.0]),
            "right: the left is (1 - 0.5)^3 down"
        );
        assert_eq!(channels_with_balance(&model, 32, -1.0), Some(vec![1.0, 0.0]), "left: the right is silent");
        assert_eq!(channels_with_balance(&model, 32, 0.0), Some(vec![1.0, 1.0]), "even");
        let model = speakers_with(&[0.5, 0.5], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        assert_eq!(channels_with_balance(&model, 32, -0.5), Some(vec![0.5, 0.0625]), "0.5 times (1 - 0.5)^3");
    }

    #[test]
    fn a_balance_outside_minus_one_to_one_is_limited_in_the_channels_and_the_listing() {
        let mut model = speakers_with(&[1.0, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        assert_eq!(channels_with_balance(&model, 32, 2.0), Some(vec![0.0, 1.0]), "no negative channel");
        assert_eq!(channels_with_balance(&model, 32, -2.0), Some(vec![1.0, 0.0]));
        model.want(Want::Balance { device: 32, balance: 5.0 });
        assert_eq!(model.listing(Instant::now()).devices[0].balance, Some(1.0), "shown limited to 1");
        assert_eq!(model.unsent(), vec![Want::Balance { device: 32, balance: 1.0 }], "sent limited to 1");
    }

    #[test]
    fn a_surround_device_turns_down_the_rear_channels_of_its_side() {
        // FL, FR, RL, RR: the rear left channel is a left one, the rear right one a right one.
        let model = speakers_with(&[1.0, 1.0, 1.0, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR, 12, 13]);
        assert_eq!(channels_with_balance(&model, 32, 0.5), Some(vec![0.125, 1.0, 0.125, 1.0]));
    }

    #[test]
    fn a_silent_side_gets_the_level_on_every_channel_and_other_channels_stay() {
        let model = speakers_with(&[0.0, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        assert_eq!(
            channels_with_balance(&model, 32, 0.5),
            Some(vec![0.125, 1.0]),
            "the silent left side gets the turned-down level"
        );
        assert_eq!(
            channels_with_balance(&model, 32, -0.5),
            Some(vec![1.0, 0.125]),
            "the silent left side is the loud one"
        );
        let model = speakers_with(&[1.0, 1.0, 0.5], &[pod::CHANNEL_FL, pod::CHANNEL_FR, 6]);
        assert_eq!(channels_with_balance(&model, 32, 0.5), Some(vec![0.125, 1.0, 0.5]), "LFE is of no side");
    }

    #[test]
    fn a_balance_set_is_shown_at_once_and_ends_when_the_channels_report_it() {
        let mut model = speakers_with(&[1.0, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        let now = Instant::now();
        let want = Want::Balance { device: 32, balance: 0.5 };
        model.want(want.clone());
        assert_eq!(model.listing(now).devices[0].balance.map(|b| (b * 1000.0).round()), Some(500.0), "shown at once");
        assert_eq!(model.unsent(), vec![want.clone()]);
        model.mark_sent(&want, now);
        model.apply(stereo_props(32, &[1.0, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]));
        assert!(!wants(&model).is_empty(), "the old channels are not the answer");
        model.apply(stereo_props(32, &[0.125, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]));
        assert!(wants(&model).is_empty(), "the channels that hold the balance end the set");
    }

    #[test]
    fn a_balance_at_volume_zero_is_not_refused_is_shown_at_once_and_stays_shown() {
        let mut model = speakers_with(&[0.0, 0.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        let route = Route::Balance { device: 32, balance: 0.5 };
        assert_eq!(check_route(&model.listing(Instant::now()), &route), Ok(()), "a silent device can have a balance");
        model.want(Want::Balance { device: 32, balance: 0.5 });
        let now = Instant::now();
        assert_eq!(model.listing(now).devices[0].balance, Some(0.5), "shown at once");
        assert!(model.unsent().is_empty(), "nothing is sent at volume zero");
        assert_eq!(model.listing(now + Duration::from_secs(10)).devices[0].balance, Some(0.5), "and stays shown");
    }

    #[test]
    fn the_next_volume_uses_the_balance_kept_at_volume_zero() {
        let mut model = speakers_with(&[0.0, 0.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        model.want(Want::Balance { device: 32, balance: 0.5 });
        // The left side is the turned-down one: 0.125 of the right; a volume of 0.5 (0.125 linear) keeps that.
        let channels = channels_at(&model, 32, 0.125).expect("channels");
        assert!(close(f64::from(channels[0]), 0.015625) && close(f64::from(channels[1]), 0.125), "{channels:?}");
    }

    #[test]
    fn at_volume_zero_the_balance_is_the_remembered_one() {
        let mut model = speakers_with(&[0.125, 1.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]);
        model.apply(stereo_props(32, &[0.0, 0.0], &[pod::CHANNEL_FL, pod::CHANNEL_FR]));
        assert_eq!(model.listing(Instant::now()).devices[0].balance, Some(0.5), "the factors of the last sound");
    }

    /// A speaker (node 32, serial 77), a microphone (33, serial 78), a playing stream (40) and a recording one (41), all with
    /// their parameters.
    fn devices_and_streams() -> Vec<Event> {
        vec![
            node(32, SINK, &[("node.name", "speakers"), ("object.serial", "77")]),
            props_event(32, Some(1.0), None, None),
            node(33, SOURCE, &[("node.name", "mic"), ("object.serial", "78")]),
            props_event(33, Some(1.0), None, None),
            node(40, "Stream/Output/Audio", &[("node.name", "player")]),
            props_event(40, Some(1.0), None, None),
            node(41, "Stream/Input/Audio", &[("node.name", "recorder")]),
            props_event(41, Some(1.0), None, None),
        ]
    }

    fn link(id: u32, output: u32, input: u32) -> Event {
        Event::Link { id, output, input }
    }

    fn target(subject: u32, key: &str, value: Option<&str>) -> Event {
        Event::Target { subject, key: key.to_string(), value: value.map(str::to_string) }
    }

    fn stream_of(model: &Model, id: u32) -> Stream {
        model.listing(Instant::now()).streams.into_iter().find(|s| s.id == id).expect("the stream is listed")
    }

    #[test]
    fn a_playing_stream_is_on_the_device_at_its_link_input() {
        let model = connected_with(devices_and_streams().into_iter().chain([link(60, 40, 32)]).collect());
        let stream = stream_of(&model, 40);
        assert_eq!(stream.device, Some(32));
        assert!(stream.follows, "no target: it follows the default");
    }

    #[test]
    fn a_recording_stream_is_on_the_device_at_its_link_output() {
        let model = connected_with(devices_and_streams().into_iter().chain([link(61, 33, 41)]).collect());
        assert_eq!(stream_of(&model, 41).device, Some(33));
    }

    #[test]
    fn a_link_to_a_node_that_is_no_listed_device_is_no_device() {
        let model = connected_with(devices_and_streams().into_iter().chain([link(62, 40, 99)]).collect());
        assert_eq!(stream_of(&model, 40).device, None);
    }

    #[test]
    fn a_stream_with_a_target_object_does_not_follow_the_default_and_minus_one_does() {
        let model = connected_with(
            devices_and_streams()
                .into_iter()
                .chain([link(60, 40, 32), target(40, "target.object", Some("77"))])
                .collect(),
        );
        assert!(!stream_of(&model, 40).follows, "a target object is set");
        let model = connected_with(
            devices_and_streams().into_iter().chain([target(40, "target.object", Some("-1"))]).collect(),
        );
        assert!(stream_of(&model, 40).follows, "-1 is none");
    }

    #[test]
    fn a_stream_device_set_is_shown_at_once_and_ends_when_the_link_is_made() {
        let mut model = connected_with(devices_and_streams());
        let now = Instant::now();
        let want = Want::StreamDevice { stream: 40, device: Some(33) };
        model.want(want.clone());
        let shown = stream_of(&model, 40);
        assert_eq!((shown.device, shown.follows), (Some(33), false), "shown at once");
        assert_eq!(model.unsent(), vec![want.clone()]);
        model.mark_sent(&want, now);
        model.apply(link(63, 40, 32));
        assert_eq!(stream_of(&model, 40).device, Some(33), "still shown: the link to the wanted device has not come");
        model.apply(link(64, 40, 33));
        assert!(wants(&model).is_empty(), "the link to the wanted device ends the set");
        // PipeWire removes the link to the old device when the stream moves.
        model.apply(Event::Removed { id: 63 });
        assert_eq!(stream_of(&model, 40).device, Some(33));
    }

    #[test]
    fn a_stream_device_set_to_the_default_ends_when_the_target_is_gone() {
        let mut model = connected_with(
            devices_and_streams()
                .into_iter()
                .chain([link(60, 40, 32), target(40, "target.object", Some("77"))])
                .collect(),
        );
        let now = Instant::now();
        let want = Want::StreamDevice { stream: 40, device: None };
        model.want(want.clone());
        assert!(stream_of(&model, 40).follows, "shown at once: it follows the default");
        model.mark_sent(&want, now);
        model.apply(target(40, "target.object", None));
        assert!(wants(&model).is_empty(), "the metadata without the target ends the set");
    }

    #[test]
    fn a_stream_device_set_that_is_not_reported_is_shown_for_500_ms() {
        let mut model = connected_with(devices_and_streams());
        let now = Instant::now();
        let want = Want::StreamDevice { stream: 40, device: Some(33) };
        model.want(want.clone());
        model.mark_sent(&want, now);
        model.expire(now + WANT_TIMEOUT);
        assert_eq!(stream_of(&model, 40).device, None, "back to what the links say");
    }

    #[test]
    fn a_removed_link_or_stream_takes_its_device_and_target_with_it() {
        let mut model = connected_with(
            devices_and_streams()
                .into_iter()
                .chain([link(60, 40, 32), target(40, "target.object", Some("77"))])
                .collect(),
        );
        model.apply(Event::Removed { id: 60 });
        assert_eq!(stream_of(&model, 40).device, None);
        model.apply(Event::Removed { id: 40 });
        assert!(!model.listing(Instant::now()).streams.iter().any(|s| s.id == 40), "the stream is gone");
    }

    #[test]
    fn a_disconnect_empties_the_wants_the_links_and_the_targets() {
        let mut model = connected_with(
            devices_and_streams()
                .into_iter()
                .chain([link(60, 40, 32), target(40, "target.object", Some("77"))])
                .collect(),
        );
        model.want(Want::Profile { card: 57, profile: 2 });
        model.want(Want::Port { device: 32, port: 1 });
        model.want(Want::Balance { device: 32, balance: 0.5 });
        model.want(Want::StreamDevice { stream: 40, device: Some(33) });
        model.apply(Event::Disconnected);
        assert!(wants(&model).is_empty(), "no wanted value is kept");
        model.apply(Event::Connected);
        assert!(model.listing(Instant::now()).streams.is_empty());
        assert_eq!(stream_of_or_none(&model, 40), None, "no link and no target survive the disconnect");
    }

    fn stream_of_or_none(model: &Model, id: u32) -> Option<Stream> {
        model.listing(Instant::now()).streams.into_iter().find(|s| s.id == id)
    }
}
