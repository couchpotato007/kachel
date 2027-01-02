//! The pulse of a lock program on a display (ADR 0117, #309): what the watchdog of `kachel lock` reads to end a program that
//! hangs. The runtime marks when it is busy (the program runs, not the wait for an event); the shell marks the first output
//! and the first presented frame; the watchdog asks `watchdog_reason` every 100 ms. A thread cannot stop a hanging program,
//! so the watchdog ends the process. The limit is a constant: no flag or variable changes it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// The longest a lock program may stay busy without a pause, and the longest it may show nothing once an output is there: 5 s.
pub const WATCHDOG_LIMIT_MS: u64 = 5_000;

/// What the pulse says at one moment, in milliseconds of `now_ms`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PulseState {
    /// The time the program became busy, None while it waits for an event.
    pub busy_since: Option<u64>,
    /// The time the first output was there.
    pub first_output: Option<u64>,
    /// Whether a lock screen presented a frame.
    pub shown: bool,
}

/// The pulse of one lock program. Shared by the runtime, the shell and the watchdog thread.
#[derive(Default)]
pub struct Pulse {
    state: Mutex<PulseState>,
    off: AtomicBool,
}

impl Pulse {
    /// A new pulse, busy from its start: the program is read and started before the first wait.
    pub fn new() -> Arc<Pulse> {
        let pulse = Pulse::default();
        pulse.busy();
        Arc::new(pulse)
    }

    /// The program waits for an event: it is not busy.
    pub fn idle(&self) {
        self.lock().busy_since = None;
    }

    /// The program runs: it is busy from now.
    pub fn busy(&self) {
        self.lock().busy_since = Some(now_ms());
    }

    /// An output is there (the first time only).
    pub fn output(&self) {
        let mut state = self.lock();
        if state.first_output.is_none() {
            state.first_output = Some(now_ms());
        }
    }

    /// A lock screen presented a frame.
    pub fn shown(&self) {
        self.lock().shown = true;
    }

    /// The watchdog is over: the program was replaced by the fallback, or its run has ended. A grant does not end it: a program that
    /// hangs in its leaving motion would keep the session locked for ever.
    pub fn off(&self) {
        self.off.store(true, Ordering::SeqCst);
    }

    /// Whether the watchdog is over.
    pub fn is_off(&self) -> bool {
        self.off.load(Ordering::SeqCst)
    }

    /// The pulse at this moment.
    pub fn state(&self) -> PulseState {
        *self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, PulseState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Milliseconds since the first call of this process: a monotonic clock for the pulse.
pub fn now_ms() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The reason the watchdog ends the lock program at `now`, or None (ADR 0117, #309). `watch_from` is when the watchdog started.
/// A program busy for `WATCHDOG_LIMIT_MS` without a pause did not answer. With an output there and no frame shown, it showed
/// nothing for the limit, counted from the start or from the first output, whichever is later.
pub fn watchdog_reason(state: &PulseState, now: u64, watch_from: u64) -> Option<String> {
    let limit = WATCHDOG_LIMIT_MS;
    if state.busy_since.is_some_and(|since| now.saturating_sub(since) >= limit) {
        return Some("it did not answer for 5 s".to_string());
    }
    if !state.shown {
        if let Some(first) = state.first_output {
            if now.saturating_sub(first.max(watch_from)) >= limit {
                return Some("it showed nothing for 5 s".to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program busy for the limit did not answer; a pause (idle) or a shorter busy time is no reason (ADR 0117, #309).
    #[test]
    fn a_busy_program_is_ended_at_the_limit() {
        let busy = PulseState { busy_since: Some(1_000), ..Default::default() };
        assert_eq!(watchdog_reason(&busy, 1_000 + WATCHDOG_LIMIT_MS - 1, 0), None);
        assert_eq!(watchdog_reason(&busy, 1_000 + WATCHDOG_LIMIT_MS, 0).as_deref(), Some("it did not answer for 5 s"));
        let idle = PulseState::default();
        assert_eq!(watchdog_reason(&idle, 60_000, 0), None);
    }

    /// Outputs there and no frame for the limit: "it showed nothing"; no output is no reason; a frame ends the check.
    #[test]
    fn a_program_that_shows_nothing_is_ended_once_an_output_waited_the_limit() {
        let output = PulseState { first_output: Some(0), ..Default::default() };
        assert_eq!(watchdog_reason(&output, WATCHDOG_LIMIT_MS - 1, 0), None);
        assert_eq!(watchdog_reason(&output, WATCHDOG_LIMIT_MS, 0).as_deref(), Some("it showed nothing for 5 s"));
        let none = PulseState::default();
        assert_eq!(watchdog_reason(&none, 60_000, 0), None);
        let shown = PulseState { first_output: Some(0), shown: true, ..Default::default() };
        assert_eq!(watchdog_reason(&shown, 60_000, 0), None);
    }

    /// The time of the first output counts from the later of the start and the output: a late output has its own five seconds.
    #[test]
    fn a_late_output_has_its_own_limit() {
        let output = PulseState { first_output: Some(8_000), ..Default::default() };
        assert_eq!(watchdog_reason(&output, 12_999, 0), None);
        assert_eq!(watchdog_reason(&output, 13_000, 0).as_deref(), Some("it showed nothing for 5 s"));
        assert_eq!(watchdog_reason(&output, 13_000, 9_000), None);
    }
}
