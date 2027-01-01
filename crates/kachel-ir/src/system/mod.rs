//! `kachel/system` (ADR 0121, #344): the load of the processor, whole and per core, and the memory and swap. `reading` reads
//! `/proc/stat` and `/proc/meminfo`, `series` is the sampling of one measurement (the same for the thread and the fake),
//! `fake` is the file of `--fake system=FILE`, and `service` is the run's side (the thread, the cells, the fake's ticks).

pub mod fake;
pub mod reading;
pub mod series;
pub mod service;

pub use fake::{parse_fake_system, FakeEvent, FakeFile, FakeSystem};
pub use reading::{Cpu, Memory};
pub use series::{Key, Kind, Value};
pub use service::{Backend, FakeTick, Real, Service};
