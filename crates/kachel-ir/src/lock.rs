//! The session lock of `kachel lock` in the runtime (ADR 0117, #307, part 2a): the checker of the run, the check in
//! progress and its answer, and whether the run has been granted. The password is not kept here: a check hands it to
//! the checker, which wipes its copy, and only the answer stays until its event. The strings of the program that shows the lock
//! screen (what is typed so far) are ordinary memory of the process, which is not wiped.

use std::path::PathBuf;

use kachel_diag::Span;
use kachel_lock::{Checker, Granted, Refused};
use kachel_rt::Owned;
use serde_json::{json, Value as Json};

/// What `Service::start` did with a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Started {
    /// The answer is there already (the fake): its event comes after this delay (ms).
    Event(i64),
    /// The answer comes later, from the checker's thread: the caller keeps the callback with `keep`, and the wake
    /// that the checker calls takes it with `poll`.
    Waits,
    /// No check was started: one is running, or the checker refused to start.
    Busy,
}

/// The longest leaving motion of a granted run (`lock.linger`), in ms.
pub(crate) const LINGER_MAX_MS: i64 = 1000;

/// The linger that `lock.linger` asks for, clamped to 0..=1000 ms.
pub(crate) fn linger_of(ms: i64) -> i64 {
    ms.clamp(0, LINGER_MAX_MS)
}

/// The fake of `--fake lock=FILE`: the checker that accepts the password of the file, the delay of a check in ms, and the
/// `--fake-log` file that each line of the log goes to too.
pub struct Fake {
    pub checker: Checker,
    pub delay_ms: i64,
    pub log_file: Option<PathBuf>,
    /// The log lines of the generations before (a rescue keeps them, ADR 0117, #309); empty for a new fake.
    pub(crate) log: Vec<String>,
}

impl Fake {
    /// The fake that accepts exactly `password`, answering after `delay_ms` (none below 0). The caller wipes its own copy.
    pub fn new(password: &str, delay_ms: i64) -> Fake {
        Fake { checker: Checker::fake(password, || {}), delay_ms: delay_ms.max(0), log_file: None, log: Vec::new() }
    }
}

/// The state of the lock of a run. `checker` is None outside `kachel lock`: every check is then E0518.
#[derive(Default)]
pub(crate) struct Service {
    checker: Option<Checker>,
    delay_ms: i64,
    /// The log of the fake: one line per answer, `{"LockChecked":{"granted":...}}`. It never holds a password or a text.
    log: Vec<String>,
    log_file: Option<PathBuf>,
    /// `screen` was called: a second call gives W0029.
    claimed: bool,
    /// A check was asked and its event has not come yet.
    pub checking: bool,
    /// The answer of the check in progress, kept until its event delivers it.
    pending: Option<Result<Granted, Refused>>,
    /// The refusals so far; the text of the last one.
    pub refusals: u64,
    pub last: Option<String>,
    /// The check was granted: the run ends after the linger (`lock.linger`, `Action::LockLeave`).
    pub granted: bool,
    /// The proof of the granted check, until `take_proof` gives it to the render thread (ADR 0117).
    proof: Option<Granted>,
    /// The checker answers later (`lock_with`): a check returns `Started::Waits`, even when its answer is there already.
    waits: bool,
    /// The callback and span of a check that waits, until its answer comes to `poll`.
    waiting: Option<(Owned, Span)>,
    /// The leaving motion after a grant, in ms (`lock.linger`); 0 when the program does not ask for one.
    linger_ms: i64,
    /// The linger is over: the run ends (`Action::LockLeave`).
    pub left: bool,
    /// The reason the built-in fallback replaced the lock program (ADR 0117, #309), None while the program runs.
    fallback: Option<String>,
}

impl Service {
    /// Sets the checker of the run from `--fake lock=FILE`.
    pub(crate) fn set_fake(&mut self, fake: Option<Fake>) {
        if let Some(fake) = fake {
            self.checker = Some(fake.checker);
            self.delay_ms = fake.delay_ms;
            self.log_file = fake.log_file;
            self.log = fake.log;
        }
    }

    /// The fake of this lock, for the next generation of a rescued run (ADR 0117, #309): its checker, delay, log file and log
    /// lines, which leave this service. None outside a headless lock, and for a checker that answers later (a display).
    pub(crate) fn take_fake(&mut self) -> Option<Fake> {
        if self.waits {
            return None;
        }
        Some(Fake {
            checker: self.checker.take()?,
            delay_ms: self.delay_ms,
            log_file: self.log_file.take(),
            log: std::mem::take(&mut self.log),
        })
    }

    /// Names the reason the fallback replaced the lock program (`lock.status`), or clears it.
    pub(crate) fn set_fallback(&mut self, reason: Option<String>) {
        self.fallback = reason;
    }

    /// `lock.linger`: the leaving motion after a grant, clamped (see `linger_of`).
    pub(crate) fn set_linger(&mut self, ms: i64) {
        self.linger_ms = linger_of(ms);
    }

    /// The leaving motion after a grant, in ms.
    pub(crate) fn linger_ms(&self) -> i64 {
        self.linger_ms
    }

    /// Sets a checker whose answer comes later, from its own thread (`Runtime::lock_with`). Its wake calls `poll`.
    pub(crate) fn set_waiting_checker(&mut self, checker: Checker) {
        self.checker = Some(checker);
        self.waits = true;
    }

    /// `fake.log service=lock`: None outside `kachel lock`.
    pub(crate) fn fake_log(&self) -> Option<Vec<String>> {
        self.is_lock().then(|| self.log.clone())
    }

    /// The answer of `lock.status`: None outside `kachel lock` (an error answer).
    pub(crate) fn status(&self) -> Option<Json> {
        self.is_lock()
            .then(|| {
                json!({"locked": true, "checking": self.checking, "refusals": self.refusals, "last": self.last, "granted": self.granted, "fallback": self.fallback})
            })
    }

    /// Appends the line of an answer to the log, and to the `--fake-log` file when there is one.
    fn record(&mut self, granted: bool) {
        let line = format!(r#"{{"LockChecked":{{"granted":{granted}}}}}"#);
        if let Some(path) = &self.log_file {
            crate::fs::append_log(path, &line);
        }
        self.log.push(line);
    }

    /// Whether the run is a lock at all (`kachel lock`).
    pub(crate) fn is_lock(&self) -> bool {
        self.checker.is_some()
    }

    /// `screen`: true for the first call of the run.
    pub(crate) fn claim(&mut self) -> bool {
        !std::mem::replace(&mut self.claimed, true)
    }

    /// Starts a check of `password`. A checker that waits gives `Waits`: the caller then keeps the callback with `keep`.
    /// Otherwise the answer is taken at once and kept for its event, which comes after the delay. `Busy` while the event
    /// of an earlier check is still to come.
    pub(crate) fn start(&mut self, password: String) -> Started {
        if self.checking || self.granted {
            return Started::Busy;
        }
        let Some(checker) = self.checker.as_mut() else {
            return Started::Busy;
        };
        if checker.check(password).is_err() {
            return Started::Busy;
        }
        self.checking = true;
        if self.waits {
            return Started::Waits;
        }
        match checker.try_answer() {
            Some(answer) => {
                self.pending = Some(answer);
                Started::Event(self.delay_ms)
            }
            None => {
                self.checking = false;
                Started::Busy
            }
        }
    }

    /// Keeps the callback and span of a check that waits (`Started::Waits`).
    pub(crate) fn keep(&mut self, callback: Owned, span: Span) {
        self.waiting = Some((callback, span));
    }

    /// The wake of the checker: when the answer of the waiting check has come, it is kept for its event, and the callback
    /// and span are given back so that the caller can schedule the event. None while nothing is ready.
    pub(crate) fn poll(&mut self) -> Option<(Owned, Span)> {
        self.waiting.as_ref()?;
        let answer = self.checker.as_mut()?.try_answer()?;
        self.pending = Some(answer);
        self.waiting.take()
    }

    /// Whether a check that waits has no answer yet: the loop waits for its wake (a check in progress keeps the run alive).
    pub(crate) fn waits_for_answer(&self) -> bool {
        self.checking && self.waiting.is_some()
    }

    /// The event of a check: the answer is applied, and the granted flag or the refusal is kept. Returns whether it was granted
    /// and the text of the refusal ("" when granted).
    pub(crate) fn answer(&mut self) -> (bool, String) {
        self.checking = false;
        match self.pending.take() {
            Some(Ok(granted)) => {
                self.granted = true;
                self.proof = Some(granted);
                self.record(true);
                (true, String::new())
            }
            Some(Err(refused)) => {
                let text = refused.text().to_string();
                self.refusals += 1;
                self.last = Some(text.clone());
                self.record(false);
                (false, text)
            }
            None => (false, String::new()),
        }
    }

    /// Whether a check was granted: the run ends once its callback has run.
    pub(crate) fn is_granted(&self) -> bool {
        self.granted
    }

    /// The proof of the grant, given once to the caller that unlocks (`Runtime::take_lock_granted`).
    pub(crate) fn take_proof(&mut self) -> Option<Granted> {
        self.proof.take()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Fake, Service, Started};
    use crate::words;
    use kachel_diag::{Pos, Span};
    use kachel_lock::Checker;

    fn test_span() -> Span {
        Span { start: Pos { line: 1, col: 1 }, end: Pos { line: 1, col: 1 } }
    }

    /// `fake.log service=lock`: one line per answer, the granted flag only; no password and no text of a refusal.
    #[test]
    fn the_log_has_one_line_per_answer_and_no_password() {
        let mut lock = Service::default();
        assert_eq!(lock.fake_log(), None, "no log outside a lock");
        lock.set_fake(Some(Fake::new("hunter22", 0)));
        assert_eq!(lock.fake_log(), Some(Vec::new()));
        assert_eq!(lock.start("nope".to_string()), Started::Event(0));
        lock.answer();
        assert_eq!(lock.start("hunter22".to_string()), Started::Event(0));
        lock.answer();
        let log = lock.fake_log().expect("a log");
        assert_eq!(
            log,
            vec![r#"{"LockChecked":{"granted":false}}"#.to_string(), r#"{"LockChecked":{"granted":true}}"#.to_string()]
        );
        assert!(log.iter().all(|line| !line.contains("hunter22") && !line.contains("nope")));
    }

    /// `lock.status`: an error outside a lock (None); in a lock the flags and the refusals, `last` null before the first one.
    #[test]
    fn the_status_counts_the_refusals_and_is_none_outside_a_lock() {
        let mut lock = Service::default();
        assert_eq!(lock.status(), None);
        lock.set_fake(Some(Fake::new("hunter22", 200)));
        assert_eq!(
            lock.status(),
            Some(
                json!({"locked": true, "checking": false, "refusals": 0, "last": null, "granted": false, "fallback": null})
            )
        );
        lock.start("nope".to_string());
        assert_eq!(
            lock.status(),
            Some(
                json!({"locked": true, "checking": true, "refusals": 0, "last": null, "granted": false, "fallback": null})
            )
        );
        lock.answer();
        assert_eq!(
            lock.status(),
            Some(
                json!({"locked": true, "checking": false, "refusals": 1, "last": "wrong password", "granted": false, "fallback": null})
            )
        );
    }

    /// A rescue (ADR 0117, #309) hands the lock's fake to the next generation with its log: the checker accepts the same
    /// password there, and the log lines of the first generation are kept. A display lock hands over nothing.
    #[test]
    fn the_fake_of_a_lock_moves_to_the_next_generation_with_its_log() {
        let mut first = Service::default();
        first.set_fake(Some(Fake::new("hunter22", 0)));
        assert_eq!(first.start("nope".to_string()), Started::Event(0));
        first.answer();
        let fake = first.take_fake().expect("the fake of the lock");
        let mut next = Service::default();
        next.set_fake(Some(fake));
        assert_eq!(next.fake_log(), Some(vec![r#"{"LockChecked":{"granted":false}}"#.to_string()]));
        assert_eq!(next.start("hunter22".to_string()), Started::Event(0));
        assert!(next.answer().0, "the same password is accepted in the next generation");
        let mut display = Service::default();
        display.set_waiting_checker(Checker::fake("hunter22", || {}));
        assert!(display.take_fake().is_none(), "a waiting checker of a display is not handed over");
    }

    /// `lock.status` names the reason of the fallback once a lock program failed (ADR 0117, #309): null before, and in a
    /// run that is no lock the answer stays an error.
    #[test]
    fn the_status_names_the_fallback_reason() {
        let mut lock = Service::default();
        lock.set_fake(Some(Fake::new("hunter22", 0)));
        lock.set_fallback(Some("component Bar panicked".to_string()));
        assert_eq!(lock.status().expect("a lock")["fallback"], json!("component Bar panicked"));
        let mut outside = Service::default();
        outside.set_fallback(Some("main panicked".to_string()));
        assert_eq!(outside.status(), None);
    }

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
        assert_eq!(lock.start("nope".to_string()), Started::Event(200));
        assert!(lock.checking);
        assert_eq!(lock.answer(), (false, "wrong password".to_string()));
        assert!(!lock.checking);
        assert_eq!((lock.refusals, lock.last.as_deref()), (1, Some("wrong password")));
        assert_eq!(lock.start("hunter22".to_string()), Started::Event(200));
        assert_eq!(lock.answer(), (true, String::new()));
        assert!(lock.is_granted());
    }

    /// A check while another one waits for its event is not started: the answer of the first one is kept, and nothing counts.
    #[test]
    fn a_check_while_one_runs_does_not_replace_its_answer() {
        let mut lock = Service::default();
        lock.set_fake(Some(Fake::new("hunter22", 200)));
        assert_eq!(lock.start("nope".to_string()), Started::Event(200));
        assert_eq!(lock.start("hunter22".to_string()), Started::Busy);
        assert_eq!(lock.answer(), (false, "wrong password".to_string()));
        assert!(!lock.is_granted());
        assert_eq!(lock.refusals, 1);
    }

    /// A checker that waits (`Runtime::lock_with`): the check gives `Waits`, the callback is kept, and the wake takes the
    /// answer. A second check while the first waits is `Busy`; a refusal is a refusal, the password is in no answer.
    #[test]
    fn a_check_that_waits_is_answered_by_the_wake() {
        let mut lock = Service::default();
        lock.set_waiting_checker(Checker::fake("lock-test-7", || {}));
        assert_eq!(lock.start("nope".to_string()), Started::Waits);
        lock.keep(words::owned_unit(), test_span());
        assert!(lock.waits_for_answer(), "the run waits for the wake");
        assert_eq!(lock.start("lock-test-7".to_string()), Started::Busy, "a second check waits for the first");
        assert!(lock.poll().is_some(), "the wake finds the answer");
        assert!(!lock.waits_for_answer());
        assert_eq!(lock.answer(), (false, "wrong password".to_string()));
        assert_eq!(lock.start("lock-test-7".to_string()), Started::Waits);
        lock.keep(words::owned_unit(), test_span());
        assert!(lock.poll().is_some());
        assert_eq!(lock.answer(), (true, String::new()));
        assert!(lock.is_granted());
        assert!(lock.take_proof().is_some(), "the proof is given once");
        assert!(lock.take_proof().is_none());
        assert!(lock.is_granted(), "the grant stays after the proof is taken");
    }

    /// A wake without a waiting check (or before its answer) takes nothing.
    #[test]
    fn a_wake_without_a_waiting_check_takes_nothing() {
        let mut lock = Service::default();
        lock.set_waiting_checker(Checker::fake("lock-test-7", || {}));
        assert!(lock.poll().is_none(), "no check, no answer");
        assert_eq!(lock.start("lock-test-7".to_string()), Started::Waits);
        assert!(lock.poll().is_none(), "the callback is not kept yet");
    }

    /// `lock.linger`: the leaving motion lasts at most 1 s, and nothing below 0.
    #[test]
    fn the_linger_is_clamped_to_one_second_and_nothing_below_zero() {
        assert_eq!(super::linger_of(-5), 0);
        assert_eq!(super::linger_of(300), 300);
        assert_eq!(super::linger_of(5000), 1000);
        let mut lock = Service::default();
        assert_eq!(lock.linger_ms(), 0, "without `lock.linger` the session opens at once");
        lock.set_linger(5000);
        assert_eq!(lock.linger_ms(), 1000);
    }

    /// After a grant a further check is Busy, and the status says granted: the run is leaving.
    #[test]
    fn a_check_after_the_grant_is_busy_and_the_status_says_granted() {
        let mut lock = Service::default();
        lock.set_fake(Some(Fake::new("hunter22", 0)));
        assert_eq!(lock.start("hunter22".to_string()), Started::Event(0));
        assert_eq!(lock.answer(), (true, String::new()));
        assert_eq!(lock.start("hunter22".to_string()), Started::Busy);
        assert_eq!(
            lock.status(),
            Some(
                json!({"locked": true, "checking": false, "refusals": 0, "last": null, "granted": true, "fallback": null})
            )
        );
    }
}

/// The argv that `lock.start` gives `niri.spawn` (ADR 0117, #310): `kachel lock -- DIR` of the program, started by the
/// compositor. `exe` is the running executable; when that file is gone (Linux appends ` (deleted)` after a rebuild) the
/// path without the suffix is used if it exists, else the word `kachel`. A relative program is below the project root,
/// `~/` is the home directory. Empty `program` starts the built-in lock screen (no directory). In a headless run the argv
/// is `kachel lock -- PROGRAM` as given, so the golden cases are the same on every machine.
pub(crate) fn start_argv(
    program: &str,
    places: &kachel_image::Places,
    exe: Option<PathBuf>,
    exists: &dyn Fn(&std::path::Path) -> bool,
    headless: bool,
) -> Vec<String> {
    if headless {
        let mut argv = vec!["kachel".to_string(), "lock".to_string()];
        if !program.is_empty() {
            argv.extend(["--".to_string(), program.to_string()]);
        }
        return argv;
    }
    let exe = match exe {
        Some(exe) if exists(&exe) => exe.to_string_lossy().into_owned(),
        Some(exe) => {
            let text = exe.to_string_lossy().into_owned();
            match text.strip_suffix(" (deleted)") {
                Some(path) if exists(std::path::Path::new(path)) => path.to_string(),
                _ => "kachel".to_string(),
            }
        }
        None => "kachel".to_string(),
    };
    let mut argv = vec![exe, "lock".to_string()];
    if !program.is_empty() {
        argv.extend(["--".to_string(), places.file(program).to_string_lossy().into_owned()]);
    }
    argv
}

#[cfg(test)]
mod start_argv_tests {
    use super::start_argv;
    use kachel_image::Places;
    use std::path::{Path, PathBuf};

    fn places() -> Places {
        Places { root: "/proj".into(), home: "/home/u".into(), disk: None }
    }

    fn only(paths: &'static [&'static str]) -> impl Fn(&Path) -> bool {
        move |p: &Path| paths.iter().any(|known| Path::new(known) == p)
    }

    /// The running executable is used while it exists.
    #[test]
    fn the_running_executable_is_used_when_it_exists() {
        let argv = start_argv("", &places(), Some(PathBuf::from("/x/kachel")), &only(&["/x/kachel"]), false);
        assert_eq!(argv, ["/x/kachel", "lock"]);
    }

    /// After a rebuild the executable is gone, and the name ends in ` (deleted)`: the path without it, if it exists.
    #[test]
    fn a_deleted_executable_gives_its_path_without_the_suffix() {
        let exe = PathBuf::from("/x/kachel (deleted)");
        let argv = start_argv("", &places(), Some(exe.clone()), &only(&["/x/kachel"]), false);
        assert_eq!(argv, ["/x/kachel", "lock"]);
        let argv = start_argv("", &places(), Some(exe), &only(&[]), false);
        assert_eq!(argv, ["kachel", "lock"], "neither exists: the word kachel");
    }

    /// Without a known executable the word `kachel` is used.
    #[test]
    fn no_executable_gives_the_word_kachel() {
        assert_eq!(start_argv("", &places(), None, &only(&[]), false), ["kachel", "lock"]);
    }

    /// A relative program is below the project root.
    #[test]
    fn a_relative_program_is_below_the_project_root() {
        let argv = start_argv("bar/lock", &places(), Some("/x/kachel".into()), &only(&["/x/kachel"]), false);
        assert_eq!(argv, ["/x/kachel", "lock", "--", "/proj/bar/lock"]);
    }

    /// `~/` is the home directory, and an absolute program stays as it is.
    #[test]
    fn a_tilde_program_is_below_the_home_directory_and_an_absolute_one_stays() {
        let argv = start_argv("~/lock", &places(), Some("/x/kachel".into()), &only(&["/x/kachel"]), false);
        assert_eq!(argv, ["/x/kachel", "lock", "--", "/home/u/lock"]);
        let argv = start_argv("/srv/lock", &places(), Some("/x/kachel".into()), &only(&["/x/kachel"]), false);
        assert_eq!(argv, ["/x/kachel", "lock", "--", "/srv/lock"]);
    }

    /// In a headless run the argv is `kachel lock -- PROGRAM` as given, and empty means the built-in screen.
    #[test]
    fn a_headless_run_gives_the_program_as_given() {
        let argv = start_argv("bar/lock", &places(), Some("/x/kachel".into()), &only(&["/x/kachel"]), true);
        assert_eq!(argv, ["kachel", "lock", "--", "bar/lock"]);
        assert_eq!(start_argv("", &places(), None, &only(&[]), true), ["kachel", "lock"]);
    }
}
