//! The run's side of `kachel/nightlight` (ADR 0121, #347): which backend answers (the thread of the display, the fake of
//! `--fake nightlight=FILE`, or none), the temperature that is wanted, the problem as it is now, and the cells that show both.
//! The thread reports the problem when it changes; a fake reports what its script changes. A run without a backend is Missing
//! and touches nothing.

use calloop::channel::Sender;

use super::fake::{FakeEvent, FakeNightlight};
use super::ramp;
use super::wayland::{Real, Report};
use crate::signal::NodeId;

/// What is wrong: no compositor to set the colours on (`Missing`), or the compositor refused the colours (`Taken`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Missing,
    Taken,
}

/// A problem of the package: its kind, and one line of text that a program can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub kind: Kind,
    pub text: String,
}

/// Which backend answers the package in a run. Without one the package is Missing and sends nothing.
#[derive(Debug, Default)]
pub enum Backend {
    #[default]
    None,
    /// `--fake nightlight=FILE`: the outputs and the script of the fake.
    Fake(FakeNightlight),
    /// The gamma controls of the display: the thread, which a hot reload keeps.
    Real(Real),
}

/// A change that the cells of the package show: the temperature that is wanted, or the problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Temperature(Option<i64>),
    Problem(Option<Problem>),
}

/// What a hot reload carries to the next run: the backend (with the thread) and the temperature that is wanted.
#[derive(Debug, Default)]
pub struct Carried {
    pub backend: Backend,
    pub wanted: Option<i64>,
}

/// The night light of one run.
#[derive(Debug, Default)]
pub struct Service {
    backend: Backend,
    /// The temperature the program wants; None while the night light is off.
    wanted: Option<i64>,
    /// The problem that the thread reported last (a real backend).
    reported: Option<Problem>,
    /// The warning of a problem is given once in a run (W0032).
    warned: bool,
    /// Where the thread's reports go. None in a test.
    reports: Option<Sender<Report>>,
    /// The values the cells show, so that only a change is written.
    last_temperature: Option<i64>,
    last_problem: Option<Problem>,
    temperature_cells: Vec<NodeId>,
    problem_cells: Vec<NodeId>,
}

impl Service {
    /// A service without reports.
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

    /// The backend, for the fake's log and the tests.
    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    /// The temperature the program wants, None while the night light is off.
    pub fn temperature(&self) -> Option<i64> {
        self.wanted
    }

    /// The problem as it is now: no display (Missing), or the compositor refused the colours of an output while the night light is on (Taken).
    pub fn problem(&self) -> Option<Problem> {
        match &self.backend {
            Backend::None => Some(missing("there is no display to set the colours on")),
            Backend::Fake(fake) => fake_problem(fake, self.wanted.is_some()),
            Backend::Real(_) => self.reported.clone(),
        }
    }

    /// Sets the temperature (in Kelvin, kept within 1000 to 10000) over `over_ms`: a glide on the display, at once for 0. Without a
    /// display nothing happens.
    pub fn set(&mut self, kelvin: i64, over_ms: u64) {
        let kelvin = ramp::clamp(kelvin);
        if matches!(&self.backend, Backend::Fake(fake) if fake.missing) {
            // As the thread, which warns when it reports Missing: a set without the manager is warned once in the run.
            self.warn("the compositor offers no zwlr_gamma_control_manager_v1");
            return;
        }
        match &mut self.backend {
            Backend::None => {}
            Backend::Fake(fake) => {
                // As the thread: the set is wanted, and asks the compositor again; a taken output refuses it.
                self.wanted = Some(kelvin);
                fake.refused = fake.taken;
                fake.log.push(format!("{{\"Nightlight\":{{\"set\":{kelvin},\"over_ms\":{over_ms}}}}}"));
            }
            Backend::Real(real) => {
                // A thread that ended (the connection failed, or there is no manager) is started again by the next set.
                if self.reported.as_ref().is_some_and(|problem| problem.kind == Kind::Missing) && real.is_running() {
                    return;
                }
                if let Some(reports) = &self.reports {
                    self.wanted = Some(kelvin);
                    real.set(reports, kelvin, over_ms);
                }
            }
        }
    }

    /// Switches the night light off at once: the colours are given back, and nothing is wanted.
    pub fn off(&mut self) {
        match &mut self.backend {
            Backend::None => {}
            Backend::Fake(fake) => {
                if self.wanted.take().is_some() {
                    fake.log.push("{\"Nightlight\":\"off\"}".to_string());
                }
            }
            Backend::Real(real) => {
                if self.wanted.take().is_some() {
                    real.off();
                }
            }
        }
    }

    /// A report of the thread: the problem as it is now.
    pub fn report(&mut self, report: Report) {
        let Report::Problem(problem) = report;
        if problem.as_ref().is_some_and(|problem| problem.kind == Kind::Missing) {
            // Nothing stays wanted without a compositor (as for a fake).
            self.wanted = None;
        }
        if let Some(problem) = &problem {
            self.warn(&problem.text);
        }
        self.reported = problem;
    }

    /// The warning of W0032, once in a run: the colours cannot be set, and why.
    fn warn(&mut self, reason: &str) {
        if !self.warned {
            self.warned = true;
            crate::logged_eprintln!("warning[W0032]: kachel/nightlight cannot set the colours: {reason}");
        }
    }

    /// A scripted event of the fake: what it names changes. A new output gets the wanted temperature at once, and is logged.
    pub fn fake_event(&mut self, event: &FakeEvent) {
        let wanted = self.wanted;
        if let Backend::Fake(fake) = &mut self.backend {
            let added = fake.apply(event);
            if wanted.is_some() && fake.taken {
                fake.refused = true;
            }
            if let Some(kelvin) = wanted {
                if !fake.missing && !fake.taken {
                    for name in added {
                        fake.log.push(format!("{{\"Nightlight\":{{\"output\":\"{name}\",\"kelvin\":{kelvin}}}}}"));
                    }
                }
            }
        }
    }

    /// The log of the fake's actions, one JSON line each (empty without a fake).
    pub fn fake_log(&self) -> &[String] {
        match &self.backend {
            Backend::Fake(fake) => &fake.log,
            _ => &[],
        }
    }

    /// Subscribes a cell to the temperature that is wanted. Its first value is the current one.
    pub fn subscribe_temperature(&mut self, cell: NodeId) {
        self.temperature_cells.push(cell);
    }

    /// Subscribes a cell to the problem. Its first value is the current one.
    pub fn subscribe_problem(&mut self, cell: NodeId) {
        self.problem_cells.push(cell);
    }

    /// The cells are released: they are no longer written.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.temperature_cells.retain(|cell| !cells.contains(cell));
        self.problem_cells.retain(|cell| !cells.contains(cell));
    }

    /// The cells that show a changed value, with the value. Each value is written once, when it changes.
    pub fn changes(&mut self) -> Vec<(NodeId, Change)> {
        let mut out = Vec::new();
        let temperature = self.wanted;
        if temperature != self.last_temperature {
            self.last_temperature = temperature;
            out.extend(self.temperature_cells.iter().map(|cell| (*cell, Change::Temperature(temperature))));
        }
        let problem = self.problem();
        if problem != self.last_problem {
            self.last_problem = problem.clone();
            out.extend(self.problem_cells.iter().map(|cell| (*cell, Change::Problem(problem.clone()))));
        }
        out
    }

    /// Takes the backend and the wanted temperature for the next run (a hot reload). The thread goes on with the next run.
    pub fn carry(&mut self) -> Carried {
        Carried { backend: std::mem::take(&mut self.backend), wanted: self.wanted.take() }
    }

    /// Starts a run with what a reload carried: the thread reports to this run's loop from now on.
    pub fn start(&mut self, carried: Carried) {
        self.backend = carried.backend;
        self.wanted = carried.wanted;
        self.reported = None;
        self.warned = false;
        self.last_temperature = self.wanted;
        self.last_problem = None;
        if let (Backend::Real(real), Some(reports)) = (&self.backend, &self.reports) {
            if real.is_running() {
                real.retarget(reports);
            }
        }
    }

    /// Whether the run wants anything on the display (the night light is on).
    pub fn is_on(&self) -> bool {
        self.wanted.is_some()
    }
}

/// The problem of a fake: Missing when the file says so, Taken while the night light is on and the file says another program holds
/// the colours.
fn fake_problem(fake: &FakeNightlight, on: bool) -> Option<Problem> {
    if fake.missing {
        return Some(missing("the compositor offers no zwlr_gamma_control_manager_v1"));
    }
    if on && (fake.taken || fake.refused) {
        let text = match fake.outputs.first() {
            Some(name) => {
                format!("the colours of {name} are taken: another program holds them, or the output cannot be set")
            }
            None => "the colours are taken: another program holds them, or the output cannot be set".to_string(),
        };
        return Some(Problem { kind: Kind::Taken, text });
    }
    None
}

fn missing(text: &str) -> Problem {
    Problem { kind: Kind::Missing, text: text.to_string() }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{parse_fake_nightlight, FakeNightlight};
    use super::*;

    fn cell(n: usize) -> NodeId {
        NodeId::from_word(n as u64)
    }

    fn fake(text: &str) -> Backend {
        Backend::Fake(FakeNightlight::new(parse_fake_nightlight(text).unwrap()))
    }

    #[test]
    fn without_a_display_the_problem_is_missing_and_nothing_is_set() {
        let mut service = Service::new();
        assert_eq!(service.problem().map(|p| p.kind), Some(Kind::Missing));
        service.set(4000, 0);
        assert_eq!(service.temperature(), None);
        assert!(service.fake_log().is_empty());
    }

    #[test]
    fn a_fake_logs_the_set_and_the_off_and_shows_the_wanted_temperature() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"]}"#));
        service.set(4000, 2000);
        assert_eq!(service.temperature(), Some(4000));
        assert_eq!(service.fake_log(), &["{\"Nightlight\":{\"set\":4000,\"over_ms\":2000}}".to_string()]);
        service.off();
        assert_eq!(service.temperature(), None);
        assert_eq!(service.fake_log().last().unwrap(), "{\"Nightlight\":\"off\"}");
    }

    #[test]
    fn a_set_on_a_taken_output_is_wanted_logged_and_shown_as_taken_like_the_thread() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"], "taken": true}"#));
        service.set(4000, 0);
        assert_eq!(service.temperature(), Some(4000), "the set is wanted, as with the thread");
        assert_eq!(service.problem().map(|p| p.kind), Some(Kind::Taken));
        assert_eq!(service.fake_log(), &["{\"Nightlight\":{\"set\":4000,\"over_ms\":0}}".to_string()]);
    }

    #[test]
    fn a_taken_output_stays_a_problem_after_it_is_free_until_the_next_set() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"], "taken": true}"#));
        service.set(4000, 0);
        service.fake_event(&FakeEvent { after_ms: 1, outputs: None, taken: Some(false), missing: None });
        assert_eq!(
            service.problem().map(|p| p.kind),
            Some(Kind::Taken),
            "the control is lost until the next set asks again"
        );
        service.set(4000, 0);
        assert_eq!(service.problem(), None, "the next set finds the output free");
    }

    #[test]
    fn a_fake_without_the_manager_wants_nothing_and_logs_nothing() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"], "missing": true}"#));
        service.set(4000, 0);
        assert_eq!(service.temperature(), None);
        assert_eq!(service.problem().map(|p| p.kind), Some(Kind::Missing));
        assert!(service.fake_log().is_empty());
    }

    #[test]
    fn a_missing_report_of_the_thread_takes_the_wanted_temperature_away() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"]}"#));
        service.set(4000, 0);
        service.report(Report::Problem(Some(Problem { kind: Kind::Missing, text: "gone".into() })));
        assert_eq!(service.temperature(), None, "nothing stays wanted when the compositor is missing");
    }

    #[test]
    fn a_taken_output_is_a_kind_once_the_night_light_is_on_and_the_next_set_tries_again() {
        let mut service = Service::new();
        service.set_backend(fake(
            r#"{"outputs": ["eDP-1"], "events": [{"after_ms": 1, "taken": true}, {"after_ms": 2, "taken": false}]}"#,
        ));
        service.set(4000, 0);
        let event = FakeEvent { after_ms: 1, outputs: None, taken: Some(true), missing: None };
        service.fake_event(&event);
        assert_eq!(service.problem().map(|p| p.kind), Some(Kind::Taken));
        assert_eq!(
            service.problem().unwrap().text,
            "the colours of eDP-1 are taken: another program holds them, or the output cannot be set"
        );
    }

    #[test]
    fn a_new_output_gets_the_wanted_temperature_and_is_logged() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"]}"#));
        service.set(4000, 0);
        let event =
            FakeEvent { after_ms: 1, outputs: Some(vec!["eDP-1".into(), "DP-1".into()]), taken: None, missing: None };
        service.fake_event(&event);
        assert_eq!(service.fake_log().last().unwrap(), "{\"Nightlight\":{\"output\":\"DP-1\",\"kelvin\":4000}}");
    }

    #[test]
    fn a_cell_gets_a_value_only_when_it_changes() {
        let mut service = Service::new();
        service.set_backend(fake(r#"{"outputs": ["eDP-1"]}"#));
        service.subscribe_temperature(cell(1));
        assert!(service.changes().is_empty(), "nothing has changed yet");
        service.set(4000, 0);
        assert_eq!(service.changes(), vec![(cell(1), Change::Temperature(Some(4000)))]);
        service.set(4000, 0);
        assert!(service.changes().is_empty(), "the same temperature is not written again");
    }

    #[test]
    fn a_reload_carries_the_backend_and_the_wanted_temperature() {
        let mut first = Service::new();
        first.set_backend(fake(r#"{"outputs": ["eDP-1"]}"#));
        first.set(4000, 0);
        let carried = first.carry();
        assert_eq!(first.temperature(), None, "the old run gives its state up");
        let mut second = Service::new();
        second.start(carried);
        assert_eq!(second.temperature(), Some(4000));
    }
}
