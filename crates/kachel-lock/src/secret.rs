//! The password's buffer: overwritten with zeros when it is dropped, and never shown by `Debug`.

use std::fmt;
use std::sync::atomic::{compiler_fence, Ordering};

/// A password. It is taken from a `String`, so the caller's text is moved, not copied.
pub(crate) struct Secret(Vec<u8>);

impl Secret {
    pub(crate) fn new(text: String) -> Secret {
        Secret(text.into_bytes())
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<hidden>)")
    }
}

/// Overwrites the bytes with zeros; the volatile writes are not removed by the optimiser.
pub(crate) fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, exclusive reference into the slice.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}
