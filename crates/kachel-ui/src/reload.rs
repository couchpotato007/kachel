//! Hot reload of a shell (SPEC 10.6, ADR 0034). The shell watches the `.kl` files of its project from its first surface on.
//! When the edits have settled, the project is checked again: with errors the running version stays and the diagnostics are
//! reported; without errors the shell stops, and the driver runs the new program in a new generation.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use kachel_diag::{report_to_json, report_to_text, Report};
use kachel_ir::{FileEvent, Owned, Program};

use crate::inspect::CarriedInspector;

/// The delay after the last change before the project is checked, on the loop clock (ADR 0034).
pub const QUIET_MS: i64 = 100;

/// The check of a project: the program if it has no errors, else the report of its diagnostics.
pub type Check = Box<dyn FnMut() -> Result<Program, Report>>;

/// A `state` that the next generation keeps (ADR 0034, ADR 0053 point 3): the instance it belongs to (its path and
/// component), the name of the state, the fingerprint of its type (`kachel_ir::fingerprint`), and its value.
#[derive(Debug, Clone)]
pub struct CarriedState {
    pub path: String,
    pub component: String,
    pub name: String,
    pub fingerprint: String,
    pub value: Owned,
}

/// What a generation hands on to the next one when the project is reloaded (ADR 0034), beside the render side with its
/// surfaces: the generation number, the states it keeps, and the time of the reload that runs (`started`, ADR 0053, point 2) and of the last
/// successful one (`ms`).
pub struct Carry {
    pub generation: u64,
    pub states: Vec<CarriedState>,
    pub started: Option<Instant>,
    pub ms: Option<u64>,
    /// The instances the last reload compiled on the JIT (`reload.status`, "compiled"); None on the interpreter.
    pub compiled: Option<usize>,
    /// The inspector of the previous generation, if it had one: its socket, its requests and its parked waits (#122).
    pub inspector: Option<CarriedInspector>,
    /// The revision of the tree (#121): the next generation starts one higher.
    pub revision: u64,
    /// The computed pictures that are read or failed, to be shown at once by the next generation (M7-12).
    pub pictures: Vec<(kachel_image::Key, kachel_image::State)>,
}

/// The hot reload of a shell: its generation (the number of the program that runs; the first one is 1), the state of the
/// last reload, and the program a reload gave, which the driver takes (ADR 0034).
pub(crate) struct Reload {
    pub(crate) generation: u64,
    /// Changes were seen and the reload has not run yet (`reload.status`).
    pub(crate) pending: Rc<Cell<bool>>,
    /// The edits have settled: the project is checked at the next iteration of the loop.
    pub(crate) due: Rc<Cell<bool>>,
    /// The project directory to watch, until the watch is started at the first surface (None: no watch, `--no-reload`).
    pub(crate) watch: Option<PathBuf>,
    pub(crate) check: Option<Check>,
    /// The report of the last reload, if it failed. It stays until the next reload.
    pub(crate) failed: Option<Report>,
    /// Whether the diagnostics of a failed reload are printed as JSON.
    pub(crate) json: bool,
    /// The program of a successful reload, until the driver takes it.
    pub(crate) reloaded: Option<Program>,
    /// When the reload that is running began (the debounce fired), until the new generation has run its `main` (ADR 0053,
    /// point 2).
    pub(crate) started: Option<Instant>,
    /// The wall time of the last successful reload, in ms: from `started` to the end of the new `main` (`reload.status`).
    pub(crate) ms: Option<u64>,
    /// The instances the last reload compiled on the JIT (ADR 0053, point 5), None on the interpreter (`reload.status`).
    pub(crate) compiled: Option<usize>,
    /// The file events of the project watch that the loop has not applied yet (M7-12).
    pub(crate) files: Rc<RefCell<Vec<FileEvent>>>,
    /// Whether the project is watched (from the first surface on): the directories of the pictures are set in the
    /// watch.
    pub(crate) watching: bool,
}

impl Reload {
    pub(crate) fn new() -> Reload {
        Reload {
            generation: 1,
            pending: Rc::new(Cell::new(false)),
            due: Rc::new(Cell::new(false)),
            watch: None,
            check: None,
            failed: None,
            json: false,
            reloaded: None,
            started: None,
            ms: None,
            compiled: None,
            files: Rc::new(RefCell::new(Vec::new())),
            watching: false,
        }
    }

    /// Checks the project if its edits have settled. True if it has no errors, and then `reloaded` holds the new program.
    pub(crate) fn run_due(&mut self) -> bool {
        if !self.due.replace(false) {
            return false;
        }
        let Some(check) = self.check.as_mut() else {
            return false;
        };
        self.pending.set(false);
        let started = Instant::now();
        match check() {
            Ok(program) => {
                self.generation += 1;
                self.failed = None;
                self.reloaded = Some(program);
                self.started = Some(started);
                true
            }
            Err(report) => {
                if self.json {
                    kachel_ir::logged_eprintln!("{}", report_to_json(&report));
                } else {
                    kachel_ir::logged_eprint!("{}", report_to_text(&report));
                }
                self.failed = Some(report);
                false
            }
        }
    }
}
