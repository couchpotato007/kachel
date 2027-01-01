//! `kachel/nightlight` (ADR 0121, #347): the colour temperature of the displays. `ramp` has the gains and the glides, `wayland` is
//! the thread that holds the gamma controls of the outputs. `service` is the run's side, `fake` the file of `--fake nightlight=FILE`.

pub mod fake;
pub mod ramp;
pub mod service;
pub mod wayland;

pub use fake::{parse_fake_nightlight, FakeEvent, FakeNightlight};
pub use service::{Backend, Carried, Change, Kind, Problem, Service};
pub use wayland::{Real, Report};
