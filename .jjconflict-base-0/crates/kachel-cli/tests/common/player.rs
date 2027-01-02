//! A media player that a test offers on a bus (ADR 0104, #273): a connection that owns `org.mpris.MediaPlayer2.NAME`,
//! serves `/org/mpris/MediaPlayer2` with the root and the player interfaces, and records the calls that the shell makes
//! to it. The test sets its state and announces each change with the signal of MPRIS (`PropertiesChanged`, `Seeked`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zbus::ObjectPath;
use zbus::{Connection, OwnedVariant, Variant};

/// The path of the MPRIS objects.
pub const PATH: &str = "/org/mpris/MediaPlayer2";

/// The state of a player: what its properties give. `playback` is `Playing`, `Paused` or `Stopped`.
#[derive(Clone)]
pub struct State {
    pub identity: String,
    pub playback: String,
    pub title: String,
    pub artist: Vec<String>,
    pub album: String,
    /// The address of the cover (`mpris:artUrl`), when the track has one.
    pub art_url: Option<String>,
    /// The length of the track in µs (0 when there is none).
    pub length_us: i64,
    /// The track id: a path, or a text when it is not one, as some players give it.
    pub track: String,
    /// The position in µs.
    pub position_us: i64,
    pub can_control: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
}

impl State {
    /// A player that plays a track of 4 minutes and can do everything.
    pub fn playing(identity: &str) -> State {
        State {
            identity: identity.to_string(),
            playback: "Playing".to_string(),
            title: "Song".to_string(),
            artist: vec!["Artist".to_string()],
            album: "Album".to_string(),
            art_url: None,
            length_us: 240_000_000,
            track: "/org/mpris/MediaPlayer2/Track/1".to_string(),
            position_us: 0,
            can_control: true,
            can_play: true,
            can_pause: true,
            can_next: true,
            can_previous: true,
            can_seek: true,
        }
    }
}

/// The state of a player, shared by its interfaces and the test.
pub type Shared = Arc<Mutex<State>>;

/// The calls that the shell made to a player, as the test reads them: `PlayPause`, `Next`, `Previous`, `Seek OFFSET`,
/// and `SetPosition TRACK POSITION`.
pub type Calls = Arc<Mutex<Vec<String>>>;

/// A player of a test. The connection serves it; dropping it takes the player off the bus.
pub struct Player {
    pub name: String,
    pub state: Shared,
    pub calls: Calls,
    pub connection: Connection,
}

impl Player {
    /// Offers a player named `name` (the well-known name `org.mpris.MediaPlayer2.NAME` is taken by the connection).
    pub fn offer(address: &str, name: &str, state: State) -> Player {
        let state: Shared = Arc::new(Mutex::new(state));
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let well_known = format!("org.mpris.MediaPlayer2.{name}");
        let connection = zbus::block_on(async {
            zbus::connection::Builder::address(address)
                .name(well_known.as_str())
                .serve_at(PATH, Root(state.clone()))
                .serve_at(PATH, PlayerIface { state: state.clone(), calls: calls.clone() })
                .build()
                .await
                .expect("the player connects")
        });
        Player { name: name.to_string(), state, calls, connection }
    }

    /// The well-known name of the player.
    pub fn bus_name(&self) -> String {
        format!("org.mpris.MediaPlayer2.{}", self.name)
    }

    /// Changes the state with `change`, and announces the properties of the player as changed.
    pub fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().expect("the state"));
        self.announce();
    }

    /// The signal `PropertiesChanged` of the player, which says that its properties changed.
    pub fn announce(&self) {
        let changed: HashMap<String, Variant<'_>> = HashMap::new();
        zbus::block_on(self.connection.emit_signal(
            None::<&str>,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &("org.mpris.MediaPlayer2.Player", changed, Vec::<String>::new()),
        ))
        .expect("the signal goes out");
    }

    /// The signal `Seeked` of the player, at `position_us`, and the state that goes with it.
    pub fn seeked(&self, position_us: i64) {
        self.state.lock().expect("the state").position_us = position_us;
        zbus::block_on(self.connection.emit_signal(
            None::<&str>,
            PATH,
            "org.mpris.MediaPlayer2.Player",
            "Seeked",
            &(position_us,),
        ))
        .expect("the signal goes out");
    }

    /// The signal `Seeked` with a text as its argument, which no MPRIS player sends.
    pub fn seeked_text(&self, text: &str) {
        zbus::block_on(self.connection.emit_signal(
            None::<&str>,
            PATH,
            "org.mpris.MediaPlayer2.Player",
            "Seeked",
            &(text,),
        ))
        .expect("the signal goes out");
    }

    /// Offers a player whose name is taken, but whose player interface is not served yet: its first read fails.
    /// `serve_player` serves the interface.
    pub fn offer_unserved(address: &str, name: &str, state: State) -> Player {
        let state: Shared = Arc::new(Mutex::new(state));
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let well_known = format!("org.mpris.MediaPlayer2.{name}");
        let connection = zbus::block_on(async {
            zbus::connection::Builder::address(address)
                .name(well_known.as_str())
                .serve_at(PATH, Root(state.clone()))
                .build()
                .await
                .expect("the player connects")
        });
        Player { name: name.to_string(), state, calls, connection }
    }

    /// Serves the player interface of a player offered by `offer_unserved`.
    pub fn serve_player(&self) {
        let iface = PlayerIface { state: self.state.clone(), calls: self.calls.clone() };
        zbus::block_on(self.connection.object_server().at(PATH, iface)).expect("the interface is served");
    }

    /// The calls that the shell made to the player so far.
    pub fn recorded(&self) -> Vec<String> {
        self.calls.lock().expect("the calls").clone()
    }
}

/// The root interface: `Identity`, which the shell reads for the name of a player.
pub struct Root(Shared);

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    #[zbus(property)]
    fn identity(&self) -> String {
        self.0.lock().expect("the state").identity.clone()
    }
}

/// The player interface: its properties, and the methods of the actions.
pub struct PlayerIface {
    state: Shared,
    calls: Calls,
}

impl PlayerIface {
    fn record(&self, call: String) {
        self.calls.lock().expect("the calls").push(call);
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl PlayerIface {
    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.state.lock().expect("the state").playback.clone()
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        let s = self.state.lock().expect("the state").clone();
        let mut map = HashMap::new();
        map.insert("xesam:title".to_string(), owned(Variant::from(s.title.clone())));
        map.insert("xesam:artist".to_string(), owned(Variant::from(s.artist.clone())));
        map.insert("xesam:album".to_string(), owned(Variant::from(s.album.clone())));
        if let Some(art) = &s.art_url {
            map.insert("mpris:artUrl".to_string(), owned(Variant::from(art.clone())));
        }
        map.insert("mpris:length".to_string(), owned(Variant::from(s.length_us)));
        map.insert(
            "mpris:trackid".to_string(),
            match ObjectPath::try_from(s.track.as_str()) {
                Ok(path) => owned(Variant::from(path)),
                Err(_) => owned(Variant::from(s.track.clone())),
            },
        );
        map
    }

    #[zbus(property)]
    fn position(&self) -> i64 {
        self.state.lock().expect("the state").position_us
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        self.state.lock().expect("the state").can_control
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.state.lock().expect("the state").can_play
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.state.lock().expect("the state").can_pause
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.state.lock().expect("the state").can_next
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.state.lock().expect("the state").can_previous
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.state.lock().expect("the state").can_seek
    }

    fn play_pause(&self) {
        self.record("PlayPause".to_string());
    }

    fn next(&self) {
        self.record("Next".to_string());
    }

    fn previous(&self) {
        self.record("Previous".to_string());
    }

    fn seek(&self, offset: i64) {
        self.record(format!("Seek {offset}"));
    }

    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        self.record(format!("SetPosition {} {position}", track.as_str()));
    }
}

fn owned(value: Variant<'_>) -> OwnedVariant {
    OwnedVariant::try_from(value).expect("a value of a player is not a file descriptor")
}
