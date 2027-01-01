//! The run's side of `kachel/audio` (ADR 0113, #287): which backend answers (the real thread, the fake of `--fake audio=FILE`,
//! or none), the cells that show the listing, and what a reloaded run takes over. The real thread starts at the first use
//! of the package (`ensure_started`), never at the start of the run; this run listens to it with its own sender, so the
//! event loop writes the cells on each change. A reload takes the same thread over (the `Arc`), and the new run listens too.

use std::sync::Arc;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::fake::{FakeAudio, FakeEvent};
use super::model::{check_route, CardsView, Route};
use super::{Audio, Listing, SpectrumFrame};
use crate::signal::NodeId;

/// What a set changes (`set_raw`): a volume, a mute, or the default of the kind of the id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Volume,
    Mute,
    Default,
}

/// The error of a set while PipeWire is away (or no backend answers).
const NOT_CONNECTED: &str = "PipeWire is not connected";

/// The id of a checked route's value: `check_route` has found it in the listing, so it is a valid id.
fn id_of(value: i64) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("there is no id {value}"))
}

/// How long a headless run waits for the first connection before it shows the listing as it is (the wait is for a
/// deterministic first frame). A missing library ends the wait at once, with its warning; a PipeWire that does not
/// answer uses the whole time.
const HEADLESS_WAIT: Duration = Duration::from_secs(3);

/// Which backend answers the package in a run. `Fake` holds the state of the fake and its waiting events; `Real` is the
/// thread, shared with the next generation of a reloaded run.
#[derive(Clone, Default)]
pub enum Backend {
    #[default]
    None,
    Real(Arc<Audio>),
    Fake(FakeAudio),
}

/// A cell that shows the spectrum: its key in the thread (none for the fake), and its number of bands.
struct SpectrumCell {
    cell: NodeId,
    key: Option<u64>,
    bands: usize,
}

/// The package's service of one run: the backend, the sender that the listings go to, and the cells that show the listing.
pub struct Service {
    backend: Backend,
    sender: Sender<Listing>,
    headless: bool,
    listening: bool,
    cells: Vec<NodeId>,
    card_cells: Vec<NodeId>,
    last_cards: Option<CardsView>,
    spectrum_sender: Option<Sender<SpectrumFrame>>,
    spectrum_cells: Vec<SpectrumCell>,
}

impl Service {
    /// A run's service with no backend yet (`set_backend`). Its listings go to `sender`, which the event loop reads.
    pub fn new(sender: Sender<Listing>, headless: bool) -> Service {
        Service {
            backend: Backend::None,
            sender,
            headless,
            listening: false,
            cells: Vec::new(),
            card_cells: Vec::new(),
            last_cards: None,
            spectrum_sender: None,
            spectrum_cells: Vec::new(),
        }
    }

    /// Where the spectrum's frames of the thread go: the event loop reads them (#355).
    pub fn set_spectrum_sender(&mut self, sender: Sender<SpectrumFrame>) {
        self.spectrum_sender = Some(sender);
    }

    /// Opens a reader of the spectrum for `cell`: `bands` values, `rate` a second. The real thread sends its frames to the
    /// event loop under the reader's key; the fake's values come from its tones now. Returns the values to show first.
    pub fn spectrum_open(&mut self, cell: NodeId, bands: usize, rate: u32) -> Vec<f64> {
        let key = match (&self.backend, &self.spectrum_sender) {
            (Backend::Real(audio), Some(sender)) => Some(audio.spectrum_listen(bands, rate, sender.clone())),
            _ => None,
        };
        self.spectrum_cells.push(SpectrumCell { cell, key, bands });
        match &self.backend {
            Backend::Fake(fake) => fake.spectrum(bands),
            _ => vec![0.0; bands],
        }
    }

    /// The cells that show the reader `key` of the thread.
    pub fn spectrum_cells_of(&self, key: u64) -> Vec<NodeId> {
        self.spectrum_cells.iter().filter(|c| c.key == Some(key)).map(|c| c.cell).collect()
    }

    /// The values of each fake spectrum cell now. Empty for the real thread and for no backend.
    pub fn fake_spectrum(&self) -> Vec<(NodeId, Vec<f64>)> {
        match &self.backend {
            Backend::Fake(fake) => self.spectrum_cells.iter().map(|c| (c.cell, fake.spectrum(c.bands))).collect(),
            _ => Vec::new(),
        }
    }

    /// Ends the readers of the cells `cells` (their sources are released): the thread stops the stream when none is left.
    pub fn release_spectrum(&mut self, cells: &[NodeId]) {
        for cell in self.spectrum_cells.iter().filter(|c| cells.contains(&c.cell)) {
            if let (Some(key), Backend::Real(audio)) = (cell.key, &self.backend) {
                audio.spectrum_unlisten(key);
            }
        }
        self.spectrum_cells.retain(|c| !cells.contains(&c.cell));
    }

    /// Chooses the backend of the run.
    pub fn set_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    /// Starts the real thread, once per run, and listens to it. A headless run waits here, for a short time, for the
    /// first connection. A fake needs no start.
    pub fn ensure_started(&mut self) {
        if self.listening {
            return;
        }
        self.listening = true;
        let Backend::Real(audio) = &self.backend else {
            return;
        };
        if let Err(error) = audio.ensure_started() {
            crate::logged_eprintln!("warning[W0026]: kachel/audio cannot start its thread: {error}");
            return;
        }
        audio.listen(self.sender.clone());
        if self.headless {
            let until = Instant::now() + HEADLESS_WAIT;
            while !audio.listing().connected && audio.open_error().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// The listing as it is now: empty and not connected for no backend, and while PipeWire has not answered.
    pub fn latest(&self) -> Listing {
        match &self.backend {
            Backend::None => Listing::default(),
            Backend::Real(audio) => audio.listing(),
            Backend::Fake(fake) => fake.listing(),
        }
    }

    /// Applies an event of the fake's script, and returns the listing it leaves. The fake is part of the loop, so its
    /// listing is written at once: a timer that is due after the event reads it (a real PipeWire answers later, over the
    /// channel). None for another backend.
    pub fn fake_event(&mut self, event: &FakeEvent) -> Option<Listing> {
        let Backend::Fake(fake) = &mut self.backend else {
            return None;
        };
        fake.apply(event);
        Some(fake.listing())
    }

    /// Sends one set to the backend, and returns its error. The checks come in the order of the backends: the connection,
    /// then the id (an id outside u32 is no device or stream), then the value. A mute is muted for a `value` other than 0.0.
    pub fn set(&mut self, setting: Setting, id: i64, value: f64) -> Result<(), String> {
        let id = match u32::try_from(id) {
            Ok(id) => id,
            Err(_) => {
                return Err(if self.latest().connected {
                    format!("there is no device or stream with the id {id}")
                } else {
                    NOT_CONNECTED.to_string()
                });
            }
        };
        match &mut self.backend {
            Backend::None => Err(NOT_CONNECTED.to_string()),
            Backend::Real(audio) => match setting {
                Setting::Volume => audio.set_volume(id, value),
                Setting::Mute => audio.set_muted(id, value != 0.0),
                Setting::Default => audio.set_default(id),
            },
            Backend::Fake(fake) => match setting {
                Setting::Volume => fake.set_volume(id, value),
                Setting::Mute => fake.set_muted(id, value != 0.0),
                Setting::Default => fake.set_default(id),
            },
        }
    }

    /// The lines of the fake's log (`fake.log service=audio`), or None when no fake answers.
    pub fn fake_log(&self) -> Option<Vec<String>> {
        match &self.backend {
            Backend::Fake(fake) => Some(fake.log.clone()),
            _ => None,
        }
    }

    /// Sets a card's profile, a device's port or balance, or a stream's device (`route`), after the checks of `check_route` on
    /// the listing as it is now. The fake applies it. The real thread sends all of them (ADR 0113, #330).
    pub fn route(&mut self, route: Route) -> Result<(), String> {
        match &mut self.backend {
            Backend::None => Err(NOT_CONNECTED.to_string()),
            Backend::Real(audio) => {
                check_route(&audio.listing(), &route)?;
                match route {
                    Route::Profile { card, profile } => audio.set_profile(id_of(card)?, id_of(profile)?),
                    Route::Port { device, port } => audio.set_port(id_of(device)?, id_of(port)?),
                    Route::Balance { device, balance } => audio.set_balance(id_of(device)?, balance),
                    Route::StreamDevice { stream, device } => {
                        let device = device.map(id_of).transpose()?;
                        audio.set_stream_device(id_of(stream)?, device)
                    }
                }
            }
            Backend::Fake(fake) => fake.set_route(route),
        }
    }

    /// Whether the cards differ from the last listing that this was asked about (their profiles, and the card and the ports of
    /// each device), and remembers them. The first listing is a change. A volume is not (ADR 0113, #330).
    pub fn cards_changed(&mut self, listing: &Listing) -> bool {
        let view = CardsView::of(listing);
        if self.last_cards.as_ref() == Some(&view) {
            return false;
        }
        self.last_cards = Some(view);
        true
    }

    /// Remembers a source cell that shows the list: a new list is written to it.
    pub fn subscribe(&mut self, cell: NodeId) {
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
        }
    }

    /// Remembers a source cell that shows the cards: it is written when they change (`cards_changed`).
    pub fn subscribe_cards(&mut self, cell: NodeId) {
        if !self.card_cells.contains(&cell) {
            self.card_cells.push(cell);
        }
    }

    /// The cells that show the cards.
    pub fn card_cells(&self) -> &[NodeId] {
        &self.card_cells
    }

    /// The cells that show the list.
    pub fn cells(&self) -> &[NodeId] {
        &self.cells
    }

    /// Forgets the cells that were released, and ends their spectrum readers.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.cells.retain(|cell| !cells.contains(cell));
        self.card_cells.retain(|cell| !cells.contains(cell));
        self.release_spectrum(cells);
    }

    /// What the next generation takes over: the thread, or the fake with its state and the `waiting` events of its script.
    pub fn carry(&self, waiting: Vec<FakeEvent>) -> Backend {
        match &self.backend {
            Backend::None => Backend::None,
            Backend::Real(audio) => Backend::Real(audio.clone()),
            Backend::Fake(fake) => Backend::Fake(FakeAudio { events: waiting, ..fake.clone() }),
        }
    }
}

impl Drop for Service {
    /// The readers of a run end with it: a reload opens its own, so the thread stops a stream that nothing reads.
    fn drop(&mut self) {
        let cells: Vec<NodeId> = self.spectrum_cells.iter().map(|c| c.cell).collect();
        self.release_spectrum(&cells);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::fake::parse_fake_audio;

    fn fake(text: &str) -> Service {
        let (sender, _) = calloop::channel::channel::<Listing>();
        let mut service = Service::new(sender, true);
        let file = parse_fake_audio(text).expect("a valid file");
        service.set_backend(Backend::Fake(FakeAudio::new(file)));
        service
    }

    const SCRIPT: &str = r#"{"connected": true,
        "devices": [{"id": 40, "name": "speakers", "volume": 0.8}, {"id": 41, "name": "mic", "input": true}],
        "streams": [{"id": 70, "app": "Firefox"}]}"#;

    #[test]
    fn no_backend_is_not_connected_for_any_id() {
        let (sender, _) = calloop::channel::channel::<Listing>();
        let mut service = Service::new(sender, true);
        assert_eq!(service.set(Setting::Volume, 40, 0.5), Err(NOT_CONNECTED.to_string()));
        assert_eq!(service.set(Setting::Volume, 1 << 40, 0.5), Err(NOT_CONNECTED.to_string()));
    }

    #[test]
    fn a_volume_is_set_and_the_listing_shows_it() {
        let mut service = fake(SCRIPT);
        assert_eq!(service.set(Setting::Volume, 40, 0.45), Ok(()));
        assert_eq!(service.latest().devices.iter().find(|d| d.id == 40).map(|d| d.volume), Some(0.45));
    }

    #[test]
    fn a_mute_keeps_the_volume() {
        let mut service = fake(SCRIPT);
        assert_eq!(service.set(Setting::Mute, 40, 1.0), Ok(()));
        let device = service.latest().devices.into_iter().find(|d| d.id == 40).expect("the output");
        assert_eq!((device.muted, device.volume), (true, 0.8));
        assert_eq!(service.set(Setting::Mute, 40, 0.0), Ok(()));
    }

    #[test]
    fn a_default_is_set_for_a_device_and_refused_for_a_stream() {
        let mut service = fake(SCRIPT);
        assert_eq!(service.set(Setting::Default, 41, 0.0), Ok(()));
        assert_eq!(service.set(Setting::Default, 70, 0.0), Err("the stream 70 cannot be a default device".to_string()));
    }

    #[test]
    fn a_missing_id_is_refused_and_an_id_outside_u32_too() {
        let mut service = fake(SCRIPT);
        assert_eq!(service.set(Setting::Volume, 7, 0.5), Err("there is no device or stream with the id 7".to_string()));
        assert_eq!(
            service.set(Setting::Volume, 1 << 40, 0.5),
            Err(format!("there is no device or stream with the id {}", 1i64 << 40))
        );
        assert_eq!(
            service.set(Setting::Volume, -1, 0.5),
            Err("there is no device or stream with the id -1".to_string())
        );
    }

    #[test]
    fn the_connection_is_checked_before_the_id() {
        let mut service = fake(r#"{"connected": false, "devices": [{"id": 40, "name": "speakers"}]}"#);
        assert_eq!(service.set(Setting::Volume, 7, 0.5), Err(NOT_CONNECTED.to_string()));
        assert_eq!(service.set(Setting::Volume, 1 << 40, 0.5), Err(NOT_CONNECTED.to_string()));
    }

    #[test]
    fn a_nan_volume_is_refused() {
        let mut service = fake(SCRIPT);
        assert_eq!(service.set(Setting::Volume, 40, f64::NAN), Err("the volume is not a number".to_string()));
    }

    const CARD_SCRIPT: &str = r#"{"connected": true,
        "cards": [{"id": 30, "name": "headset", "profile": 1, "profiles": [{"index": 1, "name": "a2dp"}, {"index": 2, "name": "hfp"}]}],
        "devices": [{"id": 41, "name": "out", "card": 30, "profiles": [1, 2], "ports": [{"index": 0, "name": "p0"}]},
                    {"id": 40, "name": "speakers", "volume": 0.8}],
        "streams": [{"id": 70, "app": "Firefox"}]}"#;

    #[test]
    fn a_route_is_refused_without_a_backend_or_a_connection() {
        let (sender, _) = calloop::channel::channel::<Listing>();
        let mut service = Service::new(sender, true);
        assert_eq!(service.route(Route::Profile { card: 30, profile: 1 }), Err(NOT_CONNECTED.to_string()));
        let mut away = fake(r#"{"connected": false, "cards": [{"id": 30, "name": "h"}]}"#);
        assert_eq!(away.route(Route::Profile { card: 30, profile: 1 }), Err(NOT_CONNECTED.to_string()));
    }

    #[test]
    fn a_route_is_applied_by_the_fake_and_the_listing_shows_it() {
        let mut service = fake(CARD_SCRIPT);
        assert_eq!(service.route(Route::Profile { card: 30, profile: 2 }), Ok(()));
        assert_eq!(service.route(Route::Port { device: 41, port: 0 }), Ok(()));
        let listing = service.latest();
        assert!(listing.devices.iter().any(|d| d.id == 41 && d.ports[0].chosen), "the port is chosen");
        assert_eq!(
            service.route(Route::Profile { card: 30, profile: 9 }),
            Err("the card 30 has no profile 9".to_string())
        );
    }

    #[test]
    fn the_cards_change_only_when_a_card_or_a_port_changes() {
        let mut service = fake(CARD_SCRIPT);
        let listing = service.latest();
        assert!(service.cards_changed(&listing), "the first listing is the first value");
        assert_eq!(service.set(Setting::Volume, 40, 0.5), Ok(()));
        let listing = service.latest();
        assert!(!service.cards_changed(&listing), "a volume does not change the cards");
        assert_eq!(service.route(Route::Profile { card: 30, profile: 2 }), Ok(()));
        let listing = service.latest();
        assert!(service.cards_changed(&listing), "a profile changes the cards");
    }

    #[test]
    fn a_reload_keeps_the_chosen_route() {
        let mut service = fake(CARD_SCRIPT);
        service.route(Route::Port { device: 41, port: 0 }).unwrap();
        let (sender, _) = calloop::channel::channel::<Listing>();
        let mut next = Service::new(sender, true);
        next.set_backend(service.carry(Vec::new()));
        assert!(next.latest().devices.iter().any(|d| d.id == 41 && d.ports[0].chosen));
    }
}
