//! `kachel/keyboard` (ADR 0121, #354): the Caps Lock light of the keyboards. `sysfs` reads the kernel's LEDs (no rights needed),
//! `fake` is the file of `--fake keyboard=FILE`, and `service` is the run's side: which backend answers, the cells that show the
//! light, and the thread that polls the LEDs while a program follows them.

pub mod fake;
pub mod service;
mod sysfs;

pub use fake::{parse_fake_keyboard, FakeEvent, FakeKeyboard};
pub use service::{Backend, Report, Service};
pub use sysfs::{caps_lock_leds, leds_dir, read_caps_lock, read_light};
