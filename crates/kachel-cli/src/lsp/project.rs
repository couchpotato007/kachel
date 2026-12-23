//! Projects: which project a file belongs to, the analysis of a project, and the diagnostics it keeps (#203).

use kachel_diag::{Diagnostic, Report};
use kachel_sema::{Arg, Overlay, Policy};
use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// What a project is checked from: a root directory (a project, with its packages), or a file on its own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Root(PathBuf),
    Alone(PathBuf),
}

impl Key {
    /// The analysis argument of the project: the root directory, or the file.
    pub fn arg(&self) -> Arg {
        let path = match self {
            Key::Root(path) | Key::Alone(path) => path.clone(),
        };
        Arg { display: path.display().to_string(), path }
    }
}

/// The project of `file`: the longest of `roots` that contains it; else the nearest directory upwards with a
/// `main.kl` (on disk or unsaved); else the file on its own.
pub fn key_of(file: &Path, roots: &[PathBuf], overlay: &Overlay) -> Key {
    if let Some(root) = roots.iter().filter(|root| file.starts_with(root)).max_by_key(|root| root.components().count())
    {
        return Key::Root(root.clone());
    }
    let mut dir = file.parent();
    while let Some(d) = dir {
        let main = d.join("main.kl");
        if overlay.get(&main).is_some() || main.is_file() {
            return Key::Root(d.to_path_buf());
        }
        dir = d.parent();
    }
    Key::Alone(file.to_path_buf())
}

/// One project: its state between checks, and the diagnostics of its last check.
pub struct Project {
    pub key: Key,
    /// A change came in that the check has not seen yet.
    pub dirty: bool,
    /// When the check of a dirty project is due.
    pub due: Instant,
    /// The diagnostics of the last check, by the file they are in (the path as the diagnostic names it).
    pub diagnostics: BTreeMap<String, Vec<Diagnostic>>,
}

impl Project {
    pub fn new(key: Key) -> Project {
        Project { key, dirty: true, due: Instant::now(), diagnostics: BTreeMap::new() }
    }
}

/// The result of checking a project: the diagnostics, or the reason the check failed (a panic of the checker or an I/O
/// error), in which case the last diagnostics stay.
pub fn analyse(key: &Key, overlay: &Overlay) -> Result<Vec<Diagnostic>, String> {
    let args = [key.arg()];
    let run = panic::catch_unwind(AssertUnwindSafe(|| {
        let mut analysis = kachel_sema::analyze_overlay(&args, Policy::Machine, overlay).map_err(|e| e.to_string())?;
        let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
        crate::finish_report(&mut analysis, &mut report);
        Ok(report.diagnostics)
    }));
    match run {
        Ok(result) => result,
        Err(payload) => Err(match payload.downcast_ref::<&str>() {
            Some(text) => text.to_string(),
            None => match payload.downcast_ref::<String>() {
                Some(text) => text.clone(),
                None => "a panic".to_string(),
            },
        }),
    }
}

/// The diagnostics of a check grouped by the file they are in.
pub fn group(diagnostics: Vec<Diagnostic>) -> BTreeMap<String, Vec<Diagnostic>> {
    let mut by_file: BTreeMap<String, Vec<Diagnostic>> = BTreeMap::new();
    for diagnostic in diagnostics {
        by_file.entry(diagnostic.file.clone()).or_default().push(diagnostic);
    }
    by_file
}
