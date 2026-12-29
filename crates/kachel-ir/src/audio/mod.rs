//! `kachel/audio` (ADR 0113, #287): the PipeWire side, in Rust. `pod` reads the binary values, `model` keeps the listing, `thread`
//! owns the connection. `ffi` is the only file with raw C types.

pub mod fake;
mod ffi;
mod model;
mod pod;
pub mod service;
mod thread;

pub use fake::{parse_fake_audio, FakeAudio, FakeEvent, FakeFile};
pub use model::{Device, Listing, Stream};
pub use service::{Backend, Service, Setting};
pub use thread::Audio;
