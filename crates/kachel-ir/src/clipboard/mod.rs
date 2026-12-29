//! `kachel/clipboard` (ADR 0115, #292): the history of the copies, in memory. `history` is the pure list, `preview`
//! makes the pictures' previews on a thread, `fake` is the file of `--fake clipboard=FILE`, `service` is the run's side,
//! and `wayland` is the real clipboard of a display (part B), with `choice` and `pipe` as its pure parts.

pub mod choice;
pub mod fake;
pub mod hide;
pub mod history;
pub mod pipe;
pub mod preview;
pub mod service;
pub mod wayland;

pub use fake::{parse_fake_clipboard, FakeClipboard, FakeCopy, FakeEvent, FakeFile};
pub use history::{Content, History, Item, Kind, Limits, Preview, DEFAULT_LIMITS};
pub use service::{Backend, Service};
pub use wayland::{Real, Report};
