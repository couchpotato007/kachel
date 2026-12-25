//! The key repeat of the keyboard (#251): while a key that repeats is held, the same key is sent again at the compositor's
//! rate, after its delay. A plain type without Wayland, so its timing is tested with `Instant`s. The timer is Kachel's own:
//! the loop asks `wake` for the next repeat and `due` for the repeat that is due (ADR 0032 amendment).

use std::time::{Duration, Instant};

/// The key that is held and repeats, with the event it sends again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    raw_code: u32,
    name: String,
    text: String,
    /// When the next repeat is due.
    next: Instant,
}

/// The repeat of the keyboard: at most one key is held at a time.
#[derive(Debug, Default)]
pub(crate) struct Repeat {
    /// The time between two repeats in milliseconds; 0 when the keyboard does not repeat.
    rate_ms: u32,
    /// The delay before the first repeat in milliseconds.
    delay_ms: u32,
    held: Option<Held>,
}

impl Repeat {
    /// The compositor's repeat info: `Some((rate per second, delay in ms))`, or `None` when the keyboard does not repeat.
    /// A rate of 0 does not repeat either. A key that is held when the repeat is turned off stops repeating.
    pub(crate) fn info(&mut self, info: Option<(u32, u32)>) {
        match info {
            Some((rate, delay_ms)) if rate > 0 => {
                self.rate_ms = (1000 / rate).max(1);
                self.delay_ms = delay_ms;
            }
            _ => {
                self.rate_ms = 0;
                self.delay_ms = 0;
                self.held = None;
            }
        }
    }

    /// A key went down. A key that repeats replaces the held one and is due after the delay. A modifier or lock key
    /// (`modifier`) does not repeat and leaves the held key as it is.
    pub(crate) fn press(&mut self, raw_code: u32, modifier: bool, name: &str, text: &str, now: Instant) {
        if modifier || self.rate_ms == 0 {
            return;
        }
        self.held = Some(Held {
            raw_code,
            name: name.to_string(),
            text: text.to_string(),
            next: now + Duration::from_millis(u64::from(self.delay_ms)),
        });
    }

    /// A key went up: the held key stops only if it is that key.
    pub(crate) fn release(&mut self, raw_code: u32) {
        if self.held.as_ref().is_some_and(|held| held.raw_code == raw_code) {
            self.held = None;
        }
    }

    /// Nothing is held any more (the focus went, or the keyboard is gone).
    pub(crate) fn stop(&mut self) {
        self.held = None;
    }

    /// The repeat that is due at `now`, as `(name, text)`. At most one per call; the next one is one interval after `now`,
    /// so a stalled loop gets one repeat, not a burst.
    pub(crate) fn due(&mut self, now: Instant) -> Option<(String, String)> {
        let held = self.held.as_mut()?;
        if now < held.next {
            return None;
        }
        held.next = now + Duration::from_millis(u64::from(self.rate_ms));
        Some((held.name.clone(), held.text.clone()))
    }

    /// When the loop must wake for the next repeat, if a key is held.
    pub(crate) fn wake(&self) -> Option<Instant> {
        self.held.as_ref().map(|held| held.next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repeat_at(rate: u32, delay: u32) -> Repeat {
        let mut repeat = Repeat::default();
        repeat.info(Some((rate, delay)));
        repeat
    }

    #[test]
    fn the_delay_comes_first_then_the_rate() {
        let t0 = Instant::now();
        let mut repeat = repeat_at(10, 300); // 100 ms between repeats
        repeat.press(38, false, "a", "a", t0);
        assert_eq!(repeat.wake(), Some(t0 + Duration::from_millis(300)));
        assert_eq!(repeat.due(t0 + Duration::from_millis(299)), None);
        assert_eq!(repeat.due(t0 + Duration::from_millis(300)), Some(("a".into(), "a".into())));
        assert_eq!(repeat.due(t0 + Duration::from_millis(399)), None);
        assert_eq!(repeat.due(t0 + Duration::from_millis(400)), Some(("a".into(), "a".into())));
    }

    #[test]
    fn releasing_another_key_keeps_the_held_one() {
        let t0 = Instant::now();
        let mut repeat = repeat_at(10, 0);
        repeat.press(38, false, "a", "a", t0);
        repeat.release(39);
        assert!(repeat.due(t0).is_some());
        repeat.release(38);
        assert_eq!(repeat.due(t0 + Duration::from_secs(5)), None);
        assert_eq!(repeat.wake(), None);
    }

    #[test]
    fn a_modifier_does_not_repeat_and_keeps_the_held_key() {
        let t0 = Instant::now();
        let mut repeat = repeat_at(10, 0);
        repeat.press(38, false, "a", "a", t0);
        repeat.press(50, true, "Shift_L", "", t0);
        assert_eq!(repeat.due(t0), Some(("a".into(), "a".into())));
    }

    #[test]
    fn a_stall_gives_one_repeat_not_a_burst() {
        let t0 = Instant::now();
        let mut repeat = repeat_at(10, 0);
        repeat.press(38, false, "a", "a", t0);
        let late = t0 + Duration::from_secs(2);
        assert!(repeat.due(late).is_some());
        assert_eq!(repeat.due(late), None);
        assert_eq!(repeat.wake(), Some(late + Duration::from_millis(100)));
    }

    #[test]
    fn a_disabled_keyboard_does_not_repeat() {
        let t0 = Instant::now();
        let mut repeat = Repeat::default();
        repeat.press(38, false, "a", "a", t0);
        assert_eq!(repeat.wake(), None);
        assert_eq!(repeat.due(t0 + Duration::from_secs(1)), None);

        let mut repeat = repeat_at(10, 0);
        repeat.press(38, false, "a", "a", t0);
        repeat.info(None);
        assert_eq!(repeat.wake(), None);
        assert_eq!(repeat.due(t0 + Duration::from_secs(1)), None);
    }

    #[test]
    fn stop_drops_the_held_key() {
        let t0 = Instant::now();
        let mut repeat = repeat_at(10, 0);
        repeat.press(38, false, "a", "a", t0);
        repeat.stop();
        assert_eq!(repeat.due(t0 + Duration::from_secs(1)), None);
    }
}
