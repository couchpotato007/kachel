//! `kachel/idle` (ADR 0118, #311): whether the user has done nothing for a time. `service` keeps the watches of the run (one
//! for each distinct time) and their cells, `fake` is the file of `--fake idle=FILE`. The sources and the timers are the
//! scheduler's (`event.rs`); this module decides what they write.

pub mod fake;
pub mod service;
pub mod wayland;

pub use fake::{parse_fake_idle, FakeIdle};
pub use service::{watch_ms, Backend, Service, Watch, MAX_MS, MIN_MS};
pub use wayland::{Real, Report};
