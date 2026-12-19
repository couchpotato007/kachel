//! Hot reload of a shell (SPEC 10.6, ADR 0033). The shell watches the `.kl` files of its project from its first surface on.
//! When the edits have settled, the project is checked again: with errors the running version stays and the diagnostics are
//! reported; without errors the shell stops, and the driver runs the new program in a new generation.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use kachel_diag::{report_to_json, report_to_text, Report};
use kachel_ir::Program;
use serde_json::Value as Json;

use crate::shell::{SurfaceDesc, SurfaceId};

/// The delay after the last change before the project is checked, on the loop clock (ADR 0033).
pub const QUIET_MS: i64 = 100;

/// The check of a project: the program if it has no errors, else the report of its diagnostics.
pub type Check = Box<dyn FnMut() -> Result<Program, Report>>;

/// A `state` that the next generation keeps (ADR 0033): the instance it belongs to (its path and component), the name
/// and the printed type of the state, and its value in JSON.
#[derive(Debug, Clone)]
pub struct CarriedState {
    pub path: String,
    pub component: String,
    pub name: String,
    pub ty: String,
    pub value: Json,
}

/// A surface that the next generation may reuse (ADR 0033): its id in the backend, what it was opened with, and its frames.
pub struct CarriedSurface {
    pub id: SurfaceId,
    pub desc: SurfaceDesc,
    pub frames: u64,
}

/// What a generation hands on to the next one when the project is reloaded (ADR 0033): the generation number, the
/// states it keeps, and its surfaces.
pub struct Carry {
    pub generation: u64,
    pub states: Vec<CarriedState>,
    pub surfaces: Vec<CarriedSurface>,
}

/// The hot reload of a shell: its generation (the number of the program that runs; the first one is 1), the state of the
/// last reload, and the program a reload gave, which the driver takes (ADR 0033).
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
        match check() {
            Ok(program) => {
                self.generation += 1;
                self.failed = None;
                self.reloaded = Some(program);
                true
            }
            Err(report) => {
                if self.json {
                    eprintln!("{}", report_to_json(&report));
                } else {
                    eprint!("{}", report_to_text(&report));
                }
                self.failed = Some(report);
                false
            }
        }
    }
}
