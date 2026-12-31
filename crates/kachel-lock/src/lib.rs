//! The password check of the session lock (ADR 0117, #307, slice 1): PAM, on a thread of its own.
//!
//! A check runs in `pam_authenticate` of the service `kachel` (or `login`, see `service_for`) for the user of the process.
//! The answer comes over a channel, and the wake callback of the owner is called with it. Only a successful check makes a
//! `Granted`, the proof that the session may be unlocked. The password is in no answer, no `Debug` and no panic message.

mod checker;
mod pam;
mod secret;
#[cfg(test)]
mod tests;

pub use checker::{Answer, Busy, Checker};
pub use pam::ready;

/// The proof of a successful check. It has no public constructor and no `Clone`: only the checker makes one.
#[derive(Debug)]
pub struct Granted(());

/// A refused check, with the text that the lock shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(String);

impl Refused {
    pub(crate) fn new(text: impl Into<String>) -> Refused {
        Refused(text.into())
    }

    /// The text of the refusal: "wrong password", "too many attempts" or "the password cannot be checked: ...".
    pub fn text(&self) -> &str {
        &self.0
    }
}
