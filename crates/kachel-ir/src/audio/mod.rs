//! `kachel/audio` (ADR 0113, #287): the PipeWire side, in Rust. `pod` reads the binary values, `model` keeps the listing, `thread`
//! owns the connection. `ffi` is the only file with raw C types.

mod capture;
pub mod fake;
mod ffi;
mod model;
mod pod;
pub mod service;
pub mod spectrum;
mod thread;

pub use capture::SpectrumFrame;
pub use fake::{parse_fake_audio, FakeAudio, FakeEvent, FakeFile};
pub use model::{Card, Device, Listing, Plug, Port, Profile, Route, Stream};
pub use service::{Backend, Service, Setting};
pub use thread::Audio;
