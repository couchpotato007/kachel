//! The watches of `kachel/idle` (ADR 0118, #311). A watch is one distinct time in ms: it has the value (idle or not) and the
//! cells of the sources that read that time. Two sources with the same time share the watch. A watch without cells is ended.
//! A fake's watch is idle at its `since` plus its time, where `since` is the later of its opening and the last input; an
//! input makes every watch active again. The scheduler owns the timers; this module says what they write.

use calloop::channel::Sender;

use super::fake::FakeIdle;
use super::wayland::{Real, Report};
use crate::signal::NodeId;

/// The shortest time of a watch (a time under it counts as this: 0 s and negative times too).
pub const MIN_MS: u64 = 1000;
/// The longest time of a watch: a time over it counts as this.
pub const MAX_MS: u64 = u32::MAX as u64;

/// The time of the watch for a time in ms: under 1 s counts as 1 s, more than `u32::MAX` ms counts as that.
pub fn watch_ms(time_ms: i64) -> u64 {
    if time_ms < MIN_MS as i64 {
        MIN_MS
    } else {
        (time_ms as u64).min(MAX_MS)
    }
}

/// Which backend answers the package in a run. Without one every source stays false, and no warning is given.
#[derive(Debug, Default)]
pub enum Backend {
    #[default]
    None,
    /// `--fake idle=FILE`: the times of input on the fake clock.
    Fake(FakeIdle),
    /// The compositor's idle notifications on a display (ADR 0118): the thread, which a reload keeps.
    Real(Real),
}

/// One watch: its time, whether the user is idle for it, the time it counts from, and the cells that show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    pub ms: u64,
    pub idle: bool,
    /// The fake clock's time from which the watch counts: its opening, or the last input, whichever is later.
    pub since: i64,
    pub cells: Vec<NodeId>,
}

/// The watches of a run. A carried watch keeps its state into the next run (see `carry`).
#[derive(Debug, Default)]
pub struct Service {
    backend: Backend,
    watches: Vec<Watch>,
    /// Where the thread's reports go (the loop of this run). None in a test.
    reports: Option<Sender<Report>>,
    /// The thread failed in this run: no watch is asked for, and every source stays false.
    failed: bool,
    /// The warning of the failure is given once in a run.
    warned: bool,
}

impl Service {
    /// A service without reports: the watches of a fake, or none.
    pub fn new() -> Service {
        Service::default()
    }

    /// A service whose real thread reports to `reports`.
    pub fn with_reports(reports: Sender<Report>) -> Service {
        Service { reports: Some(reports), ..Service::default() }
    }

    /// Chooses the backend of the run.
    pub fn set_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    /// The backend, for the fake's remaining inputs (see `Scheduler::carry_idle`).
    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    /// Takes the backend for the next run.
    pub fn take_backend(&mut self) -> Backend {
        std::mem::take(&mut self.backend)
    }

    /// Whether the compositor is asked (a real backend that has not failed in this run).
    pub fn is_real(&self) -> bool {
        matches!(self.backend, Backend::Real(_))
    }

    /// The value a new cell of the watch of `ms` starts with: the value of a watch of that time that a reload carried, else false.
    pub fn value_of(&self, ms: u64) -> bool {
        self.watches.iter().find(|w| w.ms == ms).is_some_and(|w| w.idle)
    }

    /// Registers `cell` with the watch of `ms`, opened at `now` when it is new. Returns true when the watch is new: it starts.
    pub fn open(&mut self, ms: u64, cell: NodeId, now: i64) -> bool {
        if let Some(watch) = self.watches.iter_mut().find(|w| w.ms == ms) {
            if !watch.cells.contains(&cell) {
                watch.cells.push(cell);
            }
            return false;
        }
        self.watches.push(Watch { ms, idle: false, since: now, cells: vec![cell] });
        true
    }

    /// A new watch of the compositor: its notification is asked for, and the thread starts if it does not run.
    pub fn real_watch(&mut self, ms: u64) {
        if self.failed {
            return;
        }
        if let (Backend::Real(real), Some(reports)) = (&mut self.backend, &self.reports) {
            if !real.watch(reports, ms) {
                self.failed = true;
            }
        }
    }

    /// The cells are released: the watches that have no cells left are ended, and on a display their notifications are ended
    /// (the thread stops when no watch is left). Returns the times of the ended watches.
    pub fn release(&mut self, cells: &[NodeId]) -> Vec<u64> {
        let mut ended = Vec::new();
        self.watches.retain_mut(|watch| {
            watch.cells.retain(|cell| !cells.contains(cell));
            if watch.cells.is_empty() {
                ended.push(watch.ms);
                false
            } else {
                true
            }
        });
        self.unwatch(&ended);
        ended
    }

    /// Ends the compositor's notifications of the watches `ended`, and the thread when no watch is left.
    fn unwatch(&mut self, ended: &[u64]) {
        if let Backend::Real(real) = &mut self.backend {
            for ms in ended {
                real.unwatch(*ms);
            }
            if self.watches.is_empty() {
                real.stop();
            }
        }
    }

    /// A report of the thread (ADR 0118): the watch changes, or the reason why nothing can be told. A failure is warned once in
    /// the run (W0031); every source stays false from then on. Returns the cells to write, with their values.
    pub fn report(&mut self, report: Report) -> Vec<(NodeId, bool)> {
        match report {
            Report::Idle { ms, idle } => {
                let Some(watch) = self.watches.iter_mut().find(|w| w.ms == ms) else {
                    return Vec::new();
                };
                if watch.idle == idle {
                    return Vec::new();
                }
                watch.idle = idle;
                watch.cells.iter().map(|cell| (*cell, idle)).collect()
            }
            Report::Failed(reason) => {
                self.failed = true;
                if let Backend::Real(real) = &mut self.backend {
                    real.stop();
                }
                if !self.warned {
                    self.warned = true;
                    crate::logged_eprintln!("warning[W0031]: kachel/idle cannot tell when the user is idle: {reason}");
                }
                let mut written = Vec::new();
                for watch in &mut self.watches {
                    if watch.idle {
                        watch.idle = false;
                        written.extend(watch.cells.iter().map(|cell| (*cell, false)));
                    }
                }
                written
            }
        }
    }

    /// The timer of the watch of `ms` is due at `now`: the watch is idle when it counts from exactly `now` minus its time.
    /// Returns the cells to write true, which are none when the timer is stale.
    pub fn timer(&mut self, ms: u64, now: i64) -> Vec<NodeId> {
        let Some(watch) = self.watches.iter_mut().find(|w| w.ms == ms) else {
            return Vec::new();
        };
        if watch.idle || watch.since.saturating_add(ms as i64) != now {
            return Vec::new();
        }
        watch.idle = true;
        watch.cells.clone()
    }

    /// The user gave input at `now`: every watch is active again and counts from `now`. Returns the cells that were idle, which
    /// are to be written false, and the timers to start, as (time, due).
    pub fn input(&mut self, now: i64) -> (Vec<NodeId>, Vec<(u64, i64)>) {
        let mut cleared = Vec::new();
        let mut timers = Vec::new();
        for watch in &mut self.watches {
            if watch.idle {
                watch.idle = false;
                cleared.extend(watch.cells.iter().copied());
            }
            watch.since = now;
            timers.push((watch.ms, now.saturating_add(watch.ms as i64)));
        }
        (cleared, timers)
    }

    /// The timers that the watches of the run need: (time, due) of each watch that is active.
    pub fn timers(&self) -> Vec<(u64, i64)> {
        self.watches.iter().filter(|w| !w.idle).map(|w| (w.ms, w.since.saturating_add(w.ms as i64))).collect()
    }

    /// The watches of a run, taken for the next one: their times count from `now` relative to it (so the next run, which starts
    /// at its own `now`, keeps them), and their cells are dropped, as the cells belong to the program that ends.
    pub fn carry(&mut self, now: i64) -> Vec<Watch> {
        std::mem::take(&mut self.watches)
            .into_iter()
            .map(|watch| Watch { since: watch.since - now, cells: Vec::new(), ..watch })
            .collect()
    }

    /// Starts the run with the watches a reload carried: they count from `now` on, with no cells until a source reads them.
    pub fn start(&mut self, carried: Vec<Watch>, now: i64) {
        self.watches =
            carried.into_iter().map(|watch| Watch { since: now + watch.since, cells: Vec::new(), ..watch }).collect();
        self.failed = false;
        self.warned = false;
        if let (Backend::Real(real), Some(reports)) = (&self.backend, &self.reports) {
            if real.is_running() {
                // The thread goes on, and reports to this run's loop from now on.
                real.retarget(reports);
            } else {
                // The thread failed in the run before: its watches are dead, so the sources of this run ask anew (and are
                // warned anew when it fails again).
                self.watches.clear();
            }
        }
    }

    /// After the start of a run: the carried watches that nothing reads are ended. Returns their times.
    pub fn sweep(&mut self) -> Vec<u64> {
        let mut ended = Vec::new();
        self.watches.retain(|watch| {
            if watch.cells.is_empty() {
                ended.push(watch.ms);
                false
            } else {
                true
            }
        });
        self.unwatch(&ended);
        ended
    }

    /// The cells of the watch of `ms`, if there is one.
    pub fn cells(&self, ms: u64) -> Vec<NodeId> {
        self.watches.iter().find(|w| w.ms == ms).map(|w| w.cells.clone()).unwrap_or_default()
    }

    /// Whether there is a watch.
    pub fn is_empty(&self) -> bool {
        self.watches.is_empty()
    }

    /// The watches, for the inspector and the tests.
    pub fn watches(&self) -> &[Watch] {
        &self.watches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(n: usize) -> NodeId {
        NodeId::from_word(n as u64)
    }

    #[test]
    fn a_time_under_a_second_counts_as_a_second_and_a_long_one_as_u32_max() {
        assert_eq!(watch_ms(0), 1000);
        assert_eq!(watch_ms(-5), 1000);
        assert_eq!(watch_ms(999), 1000);
        assert_eq!(watch_ms(1500), 1500);
        assert_eq!(watch_ms(i64::MAX), u32::MAX as u64);
    }

    #[test]
    fn two_sources_with_one_time_share_the_watch() {
        let mut service = Service::new();
        assert!(service.open(1000, cell(1), 0), "the first opening starts the watch");
        assert!(!service.open(1000, cell(2), 0), "the second one shares it");
        assert_eq!(service.watches().len(), 1);
        assert_eq!(service.cells(1000), vec![cell(1), cell(2)]);
    }

    #[test]
    fn a_watch_ends_when_its_last_cell_is_released() {
        let mut service = Service::new();
        service.open(1000, cell(1), 0);
        service.open(1000, cell(2), 0);
        service.open(2000, cell(3), 0);
        assert_eq!(service.release(&[cell(1)]), Vec::<u64>::new());
        assert_eq!(service.release(&[cell(2), cell(3)]), vec![1000, 2000]);
        assert!(service.is_empty());
    }

    #[test]
    fn a_timer_makes_the_watch_idle_only_at_its_due_time() {
        let mut service = Service::new();
        service.open(2000, cell(1), 100);
        assert_eq!(service.timers(), vec![(2000, 2100)]);
        assert!(service.timer(2000, 2099).is_empty(), "too early");
        assert!(service.timer(3000, 2100).is_empty(), "no such watch");
        assert_eq!(service.timer(2000, 2100), vec![cell(1)]);
        assert!(service.watches()[0].idle);
        assert!(service.timer(2000, 2100).is_empty(), "already idle");
    }

    #[test]
    fn an_input_makes_every_watch_active_and_counts_from_it() {
        let mut service = Service::new();
        service.open(1000, cell(1), 0);
        service.open(2000, cell(2), 0);
        service.timer(1000, 1000);
        let (cleared, timers) = service.input(1000);
        assert_eq!(cleared, vec![cell(1)], "only the idle watch changes");
        assert_eq!(timers, vec![(1000, 2000), (2000, 3000)]);
        assert!(service.timer(1000, 1000).is_empty(), "the timer of the old count is stale");
        assert_eq!(service.timer(2000, 3000), vec![cell(2)]);
    }

    #[test]
    fn a_carried_watch_keeps_its_state_and_counts_on_from_the_new_start() {
        let mut first = Service::new();
        first.open(1000, cell(1), 500);
        first.timer(1000, 1500);
        let carried = first.carry(1600);
        assert!(first.is_empty(), "the old run gives its watches up");
        let mut second = Service::new();
        second.start(carried, 10);
        assert!(second.value_of(1000), "a new cell starts with the watch's value");
        assert!(second.open(1000, cell(7), 10) == false, "the carried watch is shared, not started again");
        assert_eq!(
            second.watches()[0].since,
            10 + (500 - 1600),
            "the time it counts from keeps its distance to the carry"
        );
        assert!(second.sweep().is_empty(), "the watch is read");
        assert_eq!(second.release(&[cell(7)]), vec![1000]);
    }

    #[test]
    fn a_watch_whose_thread_failed_is_not_carried_so_the_next_run_asks_anew() {
        let (reports, _received) = calloop::channel::channel();
        let mut service = Service::with_reports(reports);
        service.set_backend(Backend::Real(Real::new()));
        service.start(vec![Watch { ms: 1000, idle: true, since: 0, cells: Vec::new() }], 0);
        assert!(!service.value_of(1000), "no thread stands behind the carried value");
        assert!(service.open(1000, cell(1), 0), "the source starts a watch of its own");
    }

    #[test]
    fn a_carried_watch_that_nothing_reads_is_ended_by_the_sweep() {
        let mut first = Service::new();
        first.open(3000, cell(1), 0);
        let carried = first.carry(0);
        let mut second = Service::new();
        second.start(carried, 0);
        assert_eq!(second.sweep(), vec![3000]);
        assert!(second.is_empty());
    }
}
