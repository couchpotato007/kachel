//! `kachel/audio` (ADR 0113, #287): the PipeWire side, in Rust. `pod` reads the binary values, `model` keeps the listing, `thread`
//! owns the connection. `ffi` is the only file with raw C types.

mod ffi;
mod model;
mod pod;
mod thread;

pub use model::{Device, Listing, Stream};
pub use thread::Audio;
