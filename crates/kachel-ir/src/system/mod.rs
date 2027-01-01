//! `kachel/system` (ADR 0121, #344, #345): the load of the processor, whole and per core, the memory and swap, the graphics cards,
//! the temperatures and fans, the traffic of the adapters and the space of the disks. `reading` reads `/proc/stat` and
//! `/proc/meminfo`, `graphics` the cards of `/sys/class/drm`, `sensors` the hwmon devices, `traffic` `/proc/net/dev` and `disks`
//! the mount table with `statvfs`. `series` is the sampling of one measurement (the same for the thread and the fake), `fake` is
//! the file of `--fake system=FILE`, and `service` is the run's side (the threads, the cells, the fake's ticks).

pub mod disks;
pub mod fake;
pub mod graphics;
pub mod processes;
pub mod reading;
pub mod sensors;
pub mod series;
pub mod service;
pub mod traffic;

pub use disks::Disk;
pub use fake::{parse_fake_system, FakeEvent, FakeFile, FakeSystem};
pub use graphics::Graphic;
pub use reading::{Cpu, Memory};
pub use sensors::{Fan, Temperature};
pub use series::{Key, Kind, Value};
pub use service::{Backend, FakeTick, Real, Service};
pub use traffic::Rate;
