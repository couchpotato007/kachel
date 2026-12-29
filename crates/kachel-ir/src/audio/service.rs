//! The run's side of `kachel/audio` (ADR 0113, #287): which backend answers (the real thread, the fake of `--fake audio=FILE`,
//! or none), the cells that show the listing, and what a reloaded run takes over. The real thread starts at the first use
//! of the package (`ensure_started`), never at the start of the run; this run listens to it with its own sender, so the
//! event loop writes the cells on each change. A reload takes the same thread over (the `Arc`), and the new run listens too.

use std::sync::Arc;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::fake::{FakeAudio, FakeEvent};
use super::{Audio, Listing};
use crate::signal::NodeId;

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

/// The package's service of one run: the backend, the sender that the listings go to, and the cells that show the listing.
pub struct Service {
    backend: Backend,
    sender: Sender<Listing>,
    headless: bool,
    listening: bool,
    cells: Vec<NodeId>,
}

impl Service {
    /// A run's service with no backend yet (`set_backend`). Its listings go to `sender`, which the event loop reads.
    pub fn new(sender: Sender<Listing>, headless: bool) -> Service {
        Service { backend: Backend::None, sender, headless, listening: false, cells: Vec::new() }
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

    /// Remembers a source cell that shows the list: a new list is written to it.
    pub fn subscribe(&mut self, cell: NodeId) {
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
        }
    }

    /// The cells that show the list.
    pub fn cells(&self) -> &[NodeId] {
        &self.cells
    }

    /// Forgets the cells that were released.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.cells.retain(|cell| !cells.contains(cell));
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
