//! The session lock of `kachel lock` in the runtime (ADR 0117, #307, part 2a): the checker of the run, the check in
//! progress and its answer, and whether the run has been granted. The password is never kept here: a check hands it to
//! the checker, and only the answer stays until its event.

use kachel_lock::{Checker, Granted, Refused};

/// The fake of `--fake lock=FILE`: the checker that accepts the password of the file, and the delay of a check in ms.
pub struct Fake {
    pub checker: Checker,
    pub delay_ms: i64,
}

impl Fake {
    /// The fake that accepts exactly `password`, answering after `delay_ms` (none below 0). The caller wipes its own copy.
    pub fn new(password: &str, delay_ms: i64) -> Fake {
        Fake { checker: Checker::fake(password, || {}), delay_ms: delay_ms.max(0) }
    }
}

/// The state of the lock of a run. `checker` is None outside `kachel lock`: every check is then E0518.
#[derive(Default)]
pub(crate) struct Service {
    checker: Option<Checker>,
    delay_ms: i64,
    /// `screen` was called: a second call gives W0029.
    claimed: bool,
    /// A check was asked and its event has not come yet.
    pub checking: bool,
    /// The answer of the check in progress, kept until its event delivers it.
    pending: Option<Result<Granted, Refused>>,
    /// The refusals so far; the text of the last one.
    pub refusals: u64,
    pub last: Option<String>,
    /// The proof of the granted check; the run ends after its callback.
    pub granted: Option<Granted>,
}

impl Service {
    /// Sets the checker of the run from `--fake lock=FILE`.
    pub(crate) fn set_fake(&mut self, fake: Option<Fake>) {
        if let Some(fake) = fake {
            self.checker = Some(fake.checker);
            self.delay_ms = fake.delay_ms;
        }
    }

    /// Whether the run is a lock at all (`kachel lock`).
    pub(crate) fn is_lock(&self) -> bool {
        self.checker.is_some()
    }

    /// `screen`: true for the first call of the run.
    pub(crate) fn claim(&mut self) -> bool {
        !std::mem::replace(&mut self.claimed, true)
    }

    /// Starts a check of `password`. The answer is taken at once (the fake answers at once) and kept for its event, which
    /// comes after the delay. Returns the delay in ms, or None while the event of an earlier check is still to come.
    pub(crate) fn start(&mut self, password: String) -> Option<i64> {
        if self.checking {
            return None;
        }
        let checker = self.checker.as_mut()?;
        checker.check(password).ok()?;
        let answer = checker.try_answer()?;
        self.pending = Some(answer);
        self.checking = true;
        Some(self.delay_ms)
    }

    /// The event of a check: the answer is applied, and the granted flag or the refusal is kept. Returns whether it was granted
    /// and the text of the refusal ("" when granted).
    pub(crate) fn answer(&mut self) -> (bool, String) {
        self.checking = false;
        match self.pending.take() {
            Some(Ok(granted)) => {
                self.granted = Some(granted);
                (true, String::new())
            }
            Some(Err(refused)) => {
                let text = refused.text().to_string();
                self.refusals += 1;
                self.last = Some(text.clone());
                (false, text)
            }
            None => (false, String::new()),
        }
    }

    /// Whether a check was granted: the run ends once its callback has run.
    pub(crate) fn is_granted(&self) -> bool {
        self.granted.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{Fake, Service};

    /// `screen` shows the screens once per run: the second claim is refused (W0029), and a run that is no lock claims nothing.
    #[test]
    fn the_second_claim_of_a_run_is_refused() {
        let mut lock = Service::default();
        assert!(!lock.is_lock());
        lock.set_fake(Some(Fake::new("hunter22", 0)));
        assert!(lock.is_lock());
        assert!(lock.claim(), "the first screen is shown");
        assert!(!lock.claim(), "the second one is not");
    }

    /// The fake answers the check at once, and the answer comes with the event: a wrong password is a refusal with its text,
    /// the right one a grant; the password itself is in no answer.
    #[test]
    fn a_fake_check_is_answered_with_its_event() {
        let mut lock = Service::default();
        lock.set_fake(Some(Fake::new("hunter22", 200)));
        assert_eq!(lock.start("nope".to_string()), Some(200));
        assert!(lock.checking);
        assert_eq!(lock.answer(), (false, "wrong password".to_string()));
        assert!(!lock.checking);
        assert_eq!((lock.refusals, lock.last.as_deref()), (1, Some("wrong password")));
        assert_eq!(lock.start("hunter22".to_string()), Some(200));
        assert_eq!(lock.answer(), (true, String::new()));
        assert!(lock.is_granted());
    }

    /// A check while another one waits for its event is not started: the answer of the first one is kept, and nothing counts.
    #[test]
    fn a_check_while_one_runs_does_not_replace_its_answer() {
        let mut lock = Service::default();
        lock.set_fake(Some(Fake::new("hunter22", 200)));
        assert_eq!(lock.start("nope".to_string()), Some(200));
        assert_eq!(lock.start("hunter22".to_string()), None);
        assert_eq!(lock.answer(), (false, "wrong password".to_string()));
        assert!(!lock.is_granted());
        assert_eq!(lock.refusals, 1);
    }
}
