//! The checker: one thread per check (none for the fake), its answer over a channel, and a wake callback that the owner's loop gets.
//!
//! The thread is started by `check`; a second `check` while one runs is refused with `Busy`. The thread sends its answer and
//! calls the wake callback; the owner's loop then takes it with `try_answer`, and only that ends the check, so two answers are
//! never under way. A panic in the thread is an answer of its own, so a check always ends. The password is moved into the thread and wiped when the check ends.

use std::panic::AssertUnwindSafe;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use crate::pam;
use crate::secret::Secret;
use crate::{Granted, Refused};

/// What a check answers: the proof, or the refusal with its text.
pub type Answer = Result<Granted, Refused>;

/// A check was asked while another one runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

/// Where PAM looks for its services: the files of the system, or (in tests only) a directory of the test.
#[derive(Debug, Clone)]
pub(crate) enum Start {
    /// `pam_start`: the system's configuration.
    Default,
    /// `pam_start_confdir` with the directory of a test. Not in a release build.
    #[cfg(test)]
    Confdir(PathBuf),
}

#[derive(Debug, Clone)]
enum Backend {
    Pam {
        service: String,
        start: Start,
    },
    /// Accepts exactly this password; no PAM. Only the headless command makes one.
    Fake(Arc<Secret>),
}

pub struct Checker {
    backend: Backend,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// From `check` until its answer is taken.
    running: bool,
    sender: Sender<Answer>,
    answers: Receiver<Answer>,
}

impl Checker {
    /// A checker for the session lock: the service `kachel` if its file exists, else `login`.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Checker {
        let service = pam::service_for(|path| path.exists());
        Checker::with_backend(Backend::Pam { service: service.to_string(), start: Start::Default }, wake)
    }

    /// A checker that accepts exactly `password` and calls PAM for nothing (the headless lock). Its answer
    /// is there when `check` returns.
    pub fn fake(password: &str, wake: impl Fn() + Send + Sync + 'static) -> Checker {
        Checker::with_backend(Backend::Fake(Arc::new(Secret::new(password.to_string()))), wake)
    }

    #[cfg(test)]
    pub(crate) fn for_test(start: Start, service: &str, wake: impl Fn() + Send + Sync + 'static) -> Checker {
        Checker::with_backend(Backend::Pam { service: service.to_string(), start }, wake)
    }

    fn with_backend(backend: Backend, wake: impl Fn() + Send + Sync + 'static) -> Checker {
        let (sender, answers) = mpsc::channel();
        Checker { backend, wake: Arc::new(wake), running: false, sender, answers }
    }

    /// Starts a check of `password` on a thread of its own. `Err(Busy)` until the answer of the last one is taken.
    pub fn check(&mut self, password: String) -> Result<(), Busy> {
        if self.running {
            return Err(Busy);
        }
        self.running = true;
        let password = Secret::new(password);
        // The fake answers before `check` returns, so a headless run is the same every time.
        if matches!(self.backend, Backend::Fake(_)) {
            let _ = self.sender.send(run(&self.backend, &password));
            (self.wake)();
            return Ok(());
        }
        let backend = self.backend.clone();
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let spawned = std::thread::Builder::new().name("kachel-lock-check".into()).spawn(move || {
            let answer = std::panic::catch_unwind(AssertUnwindSafe(|| run(&backend, &password)))
                .unwrap_or_else(|_| Err(Refused::new("the password cannot be checked: the check failed")));
            drop(password);
            let _ = sender.send(answer);
            wake();
        });
        if spawned.is_err() {
            let _ = self.sender.send(Err(Refused::new("the password cannot be checked: the thread cannot start")));
            (self.wake)();
        }
        Ok(())
    }

    /// The answer of the last check, if it has come.
    pub fn try_answer(&mut self) -> Option<Answer> {
        let answer = self.answers.try_recv().ok()?;
        self.running = false;
        Some(answer)
    }
}

fn run(backend: &Backend, password: &Secret) -> Answer {
    match backend {
        Backend::Pam { service, start } => pam::authenticate(start, service, password),
        Backend::Fake(expected) => {
            if password.bytes() == expected.bytes() {
                Ok(Granted(()))
            } else {
                Err(Refused::new("wrong password"))
            }
        }
    }
}
