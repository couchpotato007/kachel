//! `kachel/clipboard` (ADR 0115, #292 part A): the history of the copies, in memory. `history` is the pure list, `preview`
//! makes the pictures' previews on a thread, `fake` is the file of `--fake clipboard=FILE`, and `service` is the run's side.

pub mod fake;
pub mod history;
pub mod preview;
pub mod service;

pub use fake::{parse_fake_clipboard, FakeClipboard, FakeCopy, FakeEvent, FakeFile};
pub use history::{Content, History, Item, Kind, Limits, Preview, DEFAULT_LIMITS};
pub use service::{Backend, Service};
