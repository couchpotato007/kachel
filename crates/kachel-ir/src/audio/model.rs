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

use super::pod;

/// The state of `kachel/audio` as the program sees it. Empty and not connected while PipeWire is away.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Listing {
    pub connected: bool,
    pub devices: Vec<Device>,
    pub streams: Vec<Stream>,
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
    /// A node went away.
    Removed { id: u32 },
    /// A key of the `default` metadata: `default.audio.sink` or `default.audio.source`, with the JSON value `{"name": ...}`, or
    /// `None` when the key was removed. Other keys are ignored.
    Default { key: String, value: Option<String> },
}

/// The parameters of a node that the listing needs.
#[derive(Debug, Clone, PartialEq, Default)]
struct Params {
    volume: Option<f32>,
    channel_volumes: Vec<f32>,
    muted: bool,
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
}

impl Model {
    /// An empty model, not connected.
    pub fn new() -> Model {
        Model::default()
    }

    /// Applies one event.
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
                if let Some(params) = parse_params(&pod) {
                    self.nodes.entry(id).or_default().params = Some(params);
                }
            }
            Event::Removed { id } => {
                self.nodes.remove(&id);
                self.clients.remove(&id);
            }
            Event::Default { key, value } => {
                let name = value.as_deref().and_then(default_name);
                match key.as_str() {
                    "default.audio.sink" => self.default_sink = name,
                    "default.audio.source" => self.default_source = name,
                    _ => {}
                }
            }
        }
    }

    /// The listing as it is now.
    pub fn listing(&self) -> Listing {
        let mut devices = Vec::new();
        let mut streams = Vec::new();
        for (&id, node) in &self.nodes {
            let (Some(props), Some(params)) = (&node.props, &node.params) else {
                continue;
            };
            let get = |key: &str| props.get(key).filter(|value| !value.is_empty()).cloned();
            let volume = match params.channel_volumes.first() {
                Some(&first) => volume_of(first),
                None => volume_of(params.volume.unwrap_or(1.0)),
            };
            let muted = params.muted;
            match props.get("media.class").map(String::as_str) {
                Some(class @ ("Audio/Sink" | "Audio/Duplex" | "Audio/Source" | "Audio/Source/Virtual")) => {
                    let input = class.starts_with("Audio/Source");
                    let name = props.get("node.name").cloned().unwrap_or_default();
                    let default_name = if input { &self.default_source } else { &self.default_sink };
                    devices.push(Device {
                        id,
                        title: get("node.description").or_else(|| get("node.nick")).unwrap_or_else(|| name.clone()),
                        default: default_name.as_deref() == Some(name.as_str()),
                        name,
                        input,
                        volume,
                        muted,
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
                    });
                }
                _ => {}
            }
        }
        devices.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        Listing { connected: self.connected, devices, streams }
    }
}

/// A linear volume as the number that `wpctl` shows: the cube root; zero or less (and anything not finite) is 0.
pub fn volume_of(linear: f32) -> f64 {
    if !linear.is_finite() || linear <= 0.0 {
        return 0.0;
    }
    f64::from(linear).cbrt()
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
            pod::PROP_CHANNEL_VOLUMES => params.channel_volumes = pod::floats(prop.value).unwrap_or_default(),
            pod::PROP_MUTE => params.muted = pod::bool(prop.value).unwrap_or(false),
            _ => {}
        }
    }
    Some(params)
}

/// The `name` of a default metadata value (`{"name": ...}`); `None` for anything else.
fn default_name(value: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(value).ok()?;
    json.get("name")?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let listing = model.listing();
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
        assert!(model.listing().devices.is_empty());
        model.apply(props_event(32, Some(linear(0.5)), None, None));
        assert_eq!(model.listing().devices.len(), 1);
    }

    #[test]
    fn props_without_a_node_are_not_listed() {
        let model = connected_with(vec![props_event(32, Some(0.5), None, None)]);
        assert!(model.listing().devices.is_empty());
        assert!(model.listing().streams.is_empty());
    }

    #[test]
    fn a_broken_props_pod_does_not_list_the_node() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            Event::Props { id: 32, pod: vec![0xff, 0xff, 0xff, 0xff, 6, 0, 0, 0] },
        ]);
        assert!(model.listing().devices.is_empty());
    }

    #[test]
    fn a_props_object_of_another_type_is_refused() {
        let mut bytes = props_pod(Some(0.5), None, None);
        bytes[4..8].copy_from_slice(&pod::TYPE_FLOAT.to_le_bytes()); // a float, not an object
        let model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), Event::Props { id: 32, pod: bytes }]);
        assert!(model.listing().devices.is_empty());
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
        let titles: Vec<_> = model.listing().devices.iter().map(|d| d.title.clone()).collect();
        assert_eq!(titles, vec!["Described", "Nicked", "c"]);
    }

    #[test]
    fn the_first_channel_is_the_volume_and_unequal_channels_keep_it() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, None, Some(&[linear(0.8), linear(0.1)]), None),
        ]);
        assert!(close(model.listing().devices[0].volume, 0.8));
    }

    #[test]
    fn a_volume_above_one_is_kept_as_it_is() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, None, Some(&[linear(1.4), linear(1.4)]), None),
        ]);
        assert!(close(model.listing().devices[0].volume, 1.4));
    }

    #[test]
    fn without_channel_volumes_the_volume_property_is_taken() {
        let model = connected_with(vec![
            node(32, SINK, &[("node.name", "speakers")]),
            props_event(32, Some(0.125), None, None),
        ]);
        assert!(close(model.listing().devices[0].volume, 0.5));
    }

    #[test]
    fn without_any_volume_the_device_is_at_one_and_its_mute_is_read() {
        let model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, None, None, Some(true))]);
        let device = &model.listing().devices[0];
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
        let listing = model.listing();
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
        assert!(model.listing().devices[0].default);
        model.apply(Event::Default { key: "default.audio.sink".into(), value: None });
        assert!(!model.listing().devices[0].default);
    }

    #[test]
    fn the_default_source_marks_a_microphone_and_other_keys_are_ignored() {
        let model = connected_with(vec![
            node(34, SOURCE, &[("node.name", "mic"), ("node.description", "Mic")]),
            props_event(34, Some(1.0), None, None),
            Event::Default { key: "default.audio.source".into(), value: Some(r#"{"name": "mic"}"#.into()) },
            Event::Default { key: "default.configured.audio.sink".into(), value: Some(r#"{"name": "mic"}"#.into()) },
        ]);
        let mic = &model.listing().devices[0];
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
        assert!(!model.listing().devices[0].default);
    }

    #[test]
    fn a_removed_node_disappears() {
        let mut model =
            connected_with(vec![node(32, SINK, &[("node.name", "speakers")]), props_event(32, Some(1.0), None, None)]);
        assert_eq!(model.listing().devices.len(), 1);
        model.apply(Event::Removed { id: 32 });
        assert!(model.listing().devices.is_empty());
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
        let listing = model.listing();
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
        let ids: Vec<_> = model.listing().devices.iter().map(|d| d.id).collect();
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
        let stream = &model.listing().streams[0];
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
        assert_eq!(model.listing().streams[0].app, "pw-cat");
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
        let stream = model.listing().streams[0].clone();
        assert_eq!((&*stream.app, &*stream.title, &*stream.binary, &*stream.icon), ("mpv", "First", "mpv-bin", ""));
        model.apply(Event::Info { id: 50, props: owned(&[("media.name", "Second")]) });
        assert_eq!(model.listing().streams[0].title, "Second");
        model.apply(Event::Removed { id: 40 });
        assert_eq!(model.listing().streams[0].binary, "");
    }

    #[test]
    fn an_input_stream_is_a_recording() {
        let model = connected_with(vec![
            node(51, STREAM_IN, &[("application.name", "Mumble")]),
            props_event(51, Some(1.0), None, None),
        ]);
        assert!(model.listing().streams[0].recording);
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
        let listens: Vec<_> = model.listing().streams.iter().map(|s| (s.id, s.listens)).collect();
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
        let ids: Vec<_> = model.listing().streams.iter().map(|s| s.id).collect();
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
        assert_eq!(model.listing(), Listing::default());
        model.apply(Event::Connected);
        assert!(model.listing().connected);
        assert!(model.listing().devices.is_empty());
        model.apply(node(32, SINK, &[("node.name", "speakers")]));
        model.apply(props_event(32, Some(1.0), None, None));
        assert!(!model.listing().devices[0].default, "the old default is not kept");
    }

    #[test]
    fn a_new_model_is_empty_and_not_connected() {
        assert_eq!(Model::new().listing(), Listing { connected: false, devices: vec![], streams: vec![] });
    }
}
