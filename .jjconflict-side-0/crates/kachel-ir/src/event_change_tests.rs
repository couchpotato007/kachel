//! The change of a session applied by the event loop (ADR 0110, #277, part A5): a `PendingChange` waits for its `ready`, is
//! applied once at the start of an iteration, and is woken by a thread through `change_waker`. The loop does not know the JIT.

use crate::{lower, Clock, PendingChange, Program, Runtime};
use kachel_sema::{analyze, Arg};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SOURCE: &str = "pub fn value()\n  1\nend\n";

fn compile(name: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-event-change-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

/// A change that is applied by setting `applied` (the `apply` gets no session: the loop only calls it).
fn change_when<'a>(ready: Arc<AtomicBool>, applied: Arc<AtomicBool>) -> PendingChange<'a> {
    PendingChange {
        ready: Box::new(move || ready.load(Ordering::SeqCst)),
        apply: Box::new(move |_session| applied.store(true, Ordering::SeqCst)),
    }
}

/// A timer that is due after `delay` ms and runs `log` with `name`: it keeps the loop waiting until it is due.
fn timer_logs(runtime: &mut Runtime<'_>, delay: i64, name: &'static str, log: &Rc<RefCell<Vec<&'static str>>>) {
    let log = Rc::clone(log);
    runtime.debounce(name, delay, Rc::new(move || log.borrow_mut().push(name)));
}

#[test]
fn a_loop_asleep_with_no_timer_near_is_woken_by_another_thread_and_applies_the_change() {
    let program = compile("woken", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    // A timer a minute away keeps the loop waiting: only the wake of the thread can end the wait in time.
    runtime.debounce("far", 60_000, Rc::new(|| {}));
    let ready = Arc::new(AtomicBool::new(false));
    let applied = Arc::new(AtomicBool::new(false));
    runtime.set_change(change_when(Arc::clone(&ready), Arc::clone(&applied)));
    let wake = runtime.change_waker().expect("the waker is made");
    let thread_ready = Arc::clone(&ready);
    let thread = std::thread::spawn(move || {
        thread_ready.store(true, Ordering::SeqCst);
        wake();
    });
    let started = Instant::now();
    assert!(runtime.step(), "the loop waits for its timer");
    thread.join().expect("the thread ends");
    assert!(applied.load(Ordering::SeqCst), "the change is applied by the iteration that the wake ends");
    assert!(started.elapsed() < Duration::from_secs(30), "the wake ends the wait long before the timer");
}

#[test]
fn a_change_is_applied_once_and_before_the_event_of_the_same_iteration() {
    let program = compile("order", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let applied_log = Rc::clone(&log);
    runtime.set_change(PendingChange {
        ready: Box::new(|| true),
        apply: Box::new(move |_session| applied_log.borrow_mut().push("change")),
    });
    // A timer due at once: it is ready in the same iteration as the change.
    timer_logs(&mut runtime, 0, "event", &log);
    assert!(runtime.step());
    runtime.run_pending();
    assert_eq!(*log.borrow(), vec!["change", "event"], "the change is applied once, before the event");
}

#[test]
fn a_cancelled_change_is_never_applied() {
    let program = compile("cancel", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let applied = Arc::new(AtomicBool::new(false));
    runtime.set_change(change_when(Arc::new(AtomicBool::new(true)), Arc::clone(&applied)));
    runtime.cancel_change();
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    timer_logs(&mut runtime, 0, "event", &log);
    runtime.run_pending();
    assert!(!applied.load(Ordering::SeqCst), "the cancelled change is not applied");
    assert_eq!(*log.borrow(), vec!["event"], "the event still runs");
}

#[test]
fn a_pending_change_does_not_keep_a_program_alive() {
    let program = compile("idle", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let applied = Arc::new(AtomicBool::new(false));
    // Never ready: the loop has nothing to wait for, so the run ends as it does without a change.
    runtime.set_change(change_when(Arc::new(AtomicBool::new(false)), Arc::clone(&applied)));
    assert!(!runtime.step(), "the run is over although a change is pending");
    assert!(!applied.load(Ordering::SeqCst), "the change is not applied");
}
