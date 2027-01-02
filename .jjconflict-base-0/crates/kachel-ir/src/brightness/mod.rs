//! `kachel/brightness` (ADR 0114, #291 part A): the backlight of the displays that the kernel lists. `sysfs` reads the
//! displays, `uevent` reads the kernel's events, `fake` is the file of `--fake brightness=FILE`, and `service` is the run's
//! side (which backend answers, the open sets, the cells that show the listing).

pub mod ddc;
pub mod fake;
pub mod monitors;
pub mod service;
mod sysfs;
mod uevent;

pub use fake::{parse_fake_brightness, FakeBrightness, FakeEvent, FakeFile};
pub use service::{Backend, Begin, Real, Refusal, Service};
pub use sysfs::{backlight_dir, drm_dir, level_of, read_displays, sort, Display};
