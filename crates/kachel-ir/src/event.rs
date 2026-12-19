//! The event loop (SPEC 7, 10.4, ADR 0025): one loop on the program thread, built on calloop. A timer is a calloop timer
//! source. An iteration handles the events that are ready, in order (the handlers, and the sources they update), then
//! runs `flush`, so that the bindings are up to date; the shell's layout and render come after that (SPEC 10.4).
//!
//! The clock is real (`Clock::Real`) or fake (`--fake time=FILE`, `Clock::Fake`). A fake clock does not wait: when nothing
//! is ready, it jumps to the earliest due timer. Those timers wait in a heap ordered by their due time and enter the
//! queue one at a time, so their order is the order of their due times and the same run gives the same output.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle, RegistrationToken};
use chrono_tz::Tz;
use kachel_diag::Span;

use crate::interp::{shorten_overflow, Panic, Session, ROOT_OWNER};
use crate::signal::NodeId;
use crate::{time, FnId, Program, Value};

/// The clock of a program: the real time, or a fake one given by `--fake time=FILE` (ADR 0025).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clock {
    Real,
    Fake(Fake),
}

/// A fake clock: the time it starts at, the time `kachel run` stops at (no timer after it runs), and the zone of
/// `time.format`. All times are milliseconds since the epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fake {
    pub start: i64,
    pub until: i64,
    pub zone: Option<Tz>,
}

/// Reads the `--fake time=FILE` contents: `{"start": RFC 3339, "tz": IANA name (default UTC), "until": RFC 3339 (default
/// start + 60s)}`. The error is the message of E0009.
pub fn parse_fake_time(text: &str) -> Result<Clock, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        start: String,
        tz: Option<String>,
        until: Option<String>,
    }
    let file: File = serde_json::from_str(text).map_err(|e| format!("the fake time file is not valid JSON: {e}"))?;
    let start = time::parse_rfc3339(&file.start)
        .ok_or_else(|| format!("`start` is not an RFC 3339 time: \"{}\"", file.start))?;
    let until = match &file.until {
        Some(text) => time::parse_rfc3339(text).ok_or_else(|| format!("`until` is not an RFC 3339 time: \"{text}\""))?,
        None => start.saturating_add(60_000),
    };
    let zone = match &file.tz {
        Some(name) => Some(time::parse_zone(name).ok_or_else(|| format!("`tz` is not an IANA time zone: \"{name}\""))?),
        None => None,
    };
    Ok(Clock::Fake(Fake { start, until, zone }))
}

/// What a timer does when it is due.
#[derive(Clone)]
pub(crate) enum Action {
    /// The source whose cell is `cell` takes the start of the current interval of `interval` ms, then waits for the next one.
    Tick { cell: NodeId, interval: i64 },
    /// The callback of `time.after`: a closure of the program, called at `span` (the call of `time.after`).
    Once { callback: Value, span: Span },
}

/// A timer that is scheduled and not yet handled: its action, and its calloop token (real time only).
struct Pending {
    action: Action,
    token: Option<RegistrationToken>,
}

/// The state of the loop that the signals of the program need: the clock, the timers, and the queue of timers that are due.
pub(crate) struct Sched {
    fake: Option<Fake>,
    /// The virtual time of a fake clock, in ms; it is the start until the clock moves.
    now: i64,
    handle: LoopHandle<'static, ()>,
    /// The timers that are due, in order: their id and action. Filled by the calloop callbacks (real time) and by the
    /// fake clock.
    queue: Rc<RefCell<VecDeque<(u64, Action)>>>,
    pending: HashMap<u64, Pending>,
    /// The fake timers by (due, id), earliest first. Stale entries (cancelled timers) are skipped when they reach the top.
    heap: BinaryHeap<Reverse<(i64, u64)>>,
    next_id: u64,
}

impl Sched {
    fn new(clock: Clock, handle: LoopHandle<'static, ()>) -> Self {
        let (fake, now) = match clock {
            Clock::Real => (None, 0),
            Clock::Fake(fake) => {
                let now = fake.start;
                (Some(fake), now)
            }
        };
        Sched {
            fake,
            now,
            handle,
            queue: Rc::new(RefCell::new(VecDeque::new())),
            pending: HashMap::new(),
            heap: BinaryHeap::new(),
            next_id: 0,
        }
    }

    /// The current time in ms: the virtual time of a fake clock, else the real time.
    pub(crate) fn now_ms(&self) -> i64 {
        match self.fake {
            Some(_) => self.now,
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
        }
    }

    /// The zone of `time.format`: the one of the fake clock (UTC if it names none), else the one of `TZ` (UTC if none).
    pub(crate) fn zone(&self) -> Option<Tz> {
        match &self.fake {
            Some(fake) => fake.zone,
            None => time::zone_from_env(),
        }
    }

    /// Schedules `action` to be due after `delay` ms (none if it is negative). Returns the id of the timer.
    pub(crate) fn schedule(&mut self, delay: i64, action: Action) -> u64 {
        let delay = delay.max(0);
        let due = self.now_ms().saturating_add(delay);
        let id = self.next_id;
        self.next_id += 1;
        let token = if self.fake.is_none() {
            let queue = Rc::clone(&self.queue);
            let due_action = action.clone();
            let timer = Timer::from_duration(Duration::from_millis(delay as u64));
            let token = self
                .handle
                .insert_source(timer, move |_, _, _| {
                    queue.borrow_mut().push_back((id, due_action.clone()));
                    TimeoutAction::Drop
                })
                .expect("the event loop accepts a timer");
            Some(token)
        } else {
            self.heap.push(Reverse((due, id)));
            None
        };
        self.pending.insert(id, Pending { action, token });
        id
    }

    /// Cancels the timers whose action `matches`. A cancelled timer is never handled.
    pub(crate) fn cancel_where(&mut self, matches: impl Fn(&Action) -> bool) {
        let ids: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| matches(&p.action))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(p) = self.pending.remove(&id) {
                if let Some(token) = p.token {
                    self.handle.remove(token);
                }
            }
        }
    }

    /// The number of timers scheduled and not yet handled.
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Whether nothing is pending: no timer, and no due timer waiting to be handled.
    fn idle(&self) -> bool {
        self.pending.is_empty() && self.queue.borrow().is_empty()
    }

    /// Fake time: moves the clock to the earliest due timer and queues it. False if there is none, or if it is after
    /// `until`, the time the run stops at.
    fn advance_fake(&mut self) -> bool {
        let Some(fake) = self.fake.as_ref() else {
            return false;
        };
        let until = fake.until;
        while let Some(Reverse((due, id))) = self.heap.peek().copied() {
            if !self.pending.contains_key(&id) {
                self.heap.pop();
                continue;
            }
            if due > until {
                return false;
            }
            self.heap.pop();
            self.now = due;
            let action = self.pending[&id].action.clone();
            self.queue.borrow_mut().push_back((id, action));
            return true;
        }
        false
    }
}

/// The runtime of a program: its session of the interpreter and its event loop. `kachel run` and `kachel render` both use
/// one (SPEC 7, ADR 0025).
pub struct Runtime<'a> {
    session: Session<'a>,
    sched: Rc<RefCell<Sched>>,
    events: EventLoop<'static, ()>,
    /// The panics of the callbacks of `time.after`: each aborts its callback only (ADR 0009), and is reported by the caller.
    panics: Vec<Panic>,
}

impl<'a> Runtime<'a> {
    /// A runtime of `program` with `clock`. The top-level lets of the program are set (their panics are returned).
    pub fn new(program: &'a Program, out: &'a mut dyn Write, clock: Clock) -> Result<Self, Panic> {
        let events = EventLoop::try_new().expect("the event loop starts");
        let sched = Rc::new(RefCell::new(Sched::new(clock, events.handle())));
        let session = Session::new(program, out, Rc::clone(&sched))?;
        Ok(Runtime {
            session,
            sched,
            events,
            panics: Vec::new(),
        })
    }

    /// The session of the interpreter, which the UI and the runtime use to make and read signals.
    pub fn session(&mut self) -> &mut Session<'a> {
        &mut self.session
    }

    /// Calls `main`, then runs the loop until nothing is pending (SPEC 7). A panic of `main` is returned and ends the run.
    /// The panics of the callbacks are returned in order, and the other callbacks still run.
    pub fn run_main(&mut self, main: FnId) -> Result<Vec<Panic>, Panic> {
        self.session.call(ROOT_OWNER, main, Vec::new()).map_err(shorten_overflow)?;
        self.run_loop();
        Ok(std::mem::take(&mut self.panics))
    }

    /// One loop, until nothing is pending: wait for the next ready timer (or move the fake clock), handle what is ready,
    /// then flush the signals (SPEC 10.4).
    fn run_loop(&mut self) {
        while self.wait() {
            self.handle_ready();
            self.session.flush();
        }
    }

    /// Waits until a timer is ready. False when the loop has nothing left to wait for.
    fn wait(&mut self) -> bool {
        let fake = self.sched.borrow().fake.is_some();
        if fake {
            return self.sched.borrow_mut().advance_fake();
        }
        if self.sched.borrow().idle() {
            return false;
        }
        self.events.dispatch(None, &mut ()).expect("the event loop dispatches");
        true
    }

    /// Handles the due timers in order. A handler may schedule more timers; they are handled in the next iteration.
    fn handle_ready(&mut self) {
        loop {
            let next = {
                let sched = self.sched.borrow();
                let next = sched.queue.borrow_mut().pop_front();
                next
            };
            let Some((id, action)) = next else {
                break;
            };
            self.sched.borrow_mut().pending.remove(&id);
            match action {
                Action::Tick { cell, interval } => self.tick(cell, interval),
                Action::Once { callback, span } => {
                    if let Err(panic) = self.session.call_closure(ROOT_OWNER, &callback, Vec::new(), span) {
                        self.panics.push(panic);
                    }
                }
            }
        }
    }

    /// A source takes the start of its current interval and waits for the next one. A source that is released is not
    /// updated (its timer is cancelled, and a timer that was already due is skipped here).
    fn tick(&mut self, cell: NodeId, interval: i64) {
        if !self.session.is_live(cell) {
            return;
        }
        let now = self.sched.borrow().now_ms();
        let start = now - now.rem_euclid(interval);
        self.session.write(cell, Value::Time(start));
        let delay = start.saturating_add(interval).saturating_sub(now);
        self.sched
            .borrow_mut()
            .schedule(delay, Action::Tick { cell, interval });
    }
}

/// Runs `main` of `program` on a runtime with `clock`, and writes the program's output to `out` (`kachel run`). Returns the
/// panics of the callbacks; a panic of `main` is the error.
pub fn run_program(program: &Program, main: FnId, out: &mut dyn Write, clock: Clock) -> Result<Vec<Panic>, Panic> {
    let mut runtime = Runtime::new(program, out, clock)?;
    runtime.run_main(main)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program with no functions: the loop is tested without any code of the program.
    fn empty_program() -> Program {
        Program {
            functions: Vec::new(),
            global_count: 0,
            inits: Vec::new(),
            main: None,
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
        }
    }

    fn fake(start: i64, until: i64) -> Clock {
        Clock::Fake(Fake {
            start,
            until,
            zone: None,
        })
    }

    #[test]
    fn the_loop_exits_when_nothing_is_pending() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 60_000)).expect("a runtime");
        runtime.run_loop();
        assert_eq!(runtime.sched.borrow().pending.len(), 0);
    }

    #[test]
    fn a_tick_updates_its_cell_until_the_end_of_the_fake_clock() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 2_500)).expect("a runtime");
        let cell = runtime.session().new_cell(Value::Time(-1));
        runtime
            .sched
            .borrow_mut()
            .schedule(1_000, Action::Tick { cell, interval: 1_000 });
        runtime.run_loop();
        // The ticks at 1000 and 2000 ran; the next one, at 3000, is after `until`, so the loop stopped.
        assert_eq!(runtime.session().peek(cell).expect("a value"), Value::Time(2_000));
        assert_eq!(runtime.sched.borrow().now, 2_000);
        assert_eq!(runtime.sched.borrow().pending.len(), 1);
    }

    #[test]
    fn a_cancelled_timer_never_runs() {
        let program = empty_program();
        let mut out = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, fake(0, 60_000)).expect("a runtime");
        let cell = runtime.session().new_cell(Value::Time(-1));
        runtime
            .sched
            .borrow_mut()
            .schedule(1_000, Action::Tick { cell, interval: 1_000 });
        runtime.sched.borrow_mut().cancel_where(|a| matches!(a, Action::Tick { .. }));
        runtime.run_loop();
        assert_eq!(runtime.session().peek(cell).expect("a value"), Value::Time(-1));
    }

    #[test]
    fn a_fake_file_gives_the_clock_and_its_defaults() {
        let Clock::Fake(fake) = parse_fake_time(r#"{"start": "2026-12-19T12:34:00Z", "tz": "Europe/Berlin"}"#)
            .expect("a clock")
        else {
            panic!("a fake clock")
        };
        assert_eq!(Some(fake.start), time::parse_rfc3339("2026-12-19T12:34:00Z"));
        assert_eq!(fake.until, fake.start + 60_000);
        assert!(fake.zone.is_some());
        assert!(parse_fake_time(r#"{"start": "nope"}"#).is_err());
        assert!(parse_fake_time(r#"{"start": "2026-12-19T12:34:00Z", "tz": "Mars/Base"}"#).is_err());
        assert!(parse_fake_time(r#"{"start": "2026-12-19T12:34:00Z", "speed": 2}"#).is_err());
    }
}
