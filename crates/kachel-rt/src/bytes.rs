//! The payload of a `Bytes` value (#262, part A): any bytes, not UTF-8 in general. It is one opaque object holding a
//! `Vec<u8>`, counted like a regex object (ADR 0021). Nothing here makes a `str` of the payload.

use crate::heap::{opaque_get, opaque_new};

/// A new `Bytes` object holding a copy of `payload`. The caller owns the one reference it returns.
pub fn bytes_new(payload: &[u8]) -> u64 {
    opaque_new(Box::new(payload.to_vec()))
}

/// The payload of the `Bytes` object `p`.
///
/// # Safety
/// `p` is a live `Bytes` object of this runtime, and the returned slice is not used after the reference to `p` is
/// released.
pub unsafe fn bytes_get<'a>(p: u64) -> &'a [u8] {
    opaque_get(p).downcast_ref::<Vec<u8>>().expect("kachel-rt: a bytes object holds a Vec<u8>").as_slice()
}
