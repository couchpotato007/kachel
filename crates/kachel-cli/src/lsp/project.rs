//! Projects: which project a file belongs to, the analysis of a project, and the diagnostics it keeps (#203).

use super::embedded;
use kachel_diag::{Diagnostic, Report};
use kachel_sema::{Analysis, Arg, Overlay, Policy};
use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// What a project is checked from: a root directory (a project, with its packages), a file on its own, or an embedded
/// standard package (`std/str`) whose files are in the cache directory (#204). An embedded project has no diagnostics
/// and no watch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Root(PathBuf),
    Alone(PathBuf),
    Embedded(String),
}

impl Key {
    /// The analysis argument of the project: the root directory, or the file (the package path for an embedded one).
    pub fn arg(&self) -> Arg {
        let path = match self {
            Key::Root(path) | Key::Alone(path) => path.clone(),
            Key::Embedded(package) => PathBuf::from(package),
        };
        Arg { display: path.display().to_string(), path }
    }
}

/// The project of `file`: the longest of `roots` that contains it; else the nearest directory upwards with a
/// `main.kl` (on disk or unsaved); else the file on its own. A file of the directory of embedded packages is the
/// embedded project of its package, before any other rule.
pub fn key_of(file: &Path, roots: &[PathBuf], overlay: &Overlay) -> Key {
    if let Some(package) = embedded::package_of_path(file) {
        return Key::Embedded(package);
    }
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
    /// The analysis of the last successful check: the requests (hover, definition, ...) answer from it.
    pub analysis: Option<Analysis>,
}

impl Project {
    pub fn new(key: Key) -> Project {
        Project { key, dirty: true, due: Instant::now(), diagnostics: BTreeMap::new(), analysis: None }
    }
}

/// The result of checking a project: the analysis (which the requests keep) and the diagnostics, or the reason the
/// check failed (a panic of the checker or an I/O error), in which case the last diagnostics and analysis stay.
pub fn analyse(key: &Key, overlay: &Overlay) -> Result<(Analysis, Vec<Diagnostic>), String> {
    if let Key::Embedded(package) = key {
        // An embedded package has no diagnostics for the server: its checked texts are the embedded ones.
        return caught(|| Ok((kachel_sema::analyze_std(package).map_err(|e| e.to_string())?, Vec::new())));
    }
    analyse_args(&[key.arg()], overlay)
}

/// `analyse` for the project of `args`, as `kachel query rename` names it.
pub fn analyse_args(args: &[Arg], overlay: &Overlay) -> Result<(Analysis, Vec<Diagnostic>), String> {
    caught(|| {
        let mut analysis = kachel_sema::analyze_overlay(args, Policy::Machine, overlay).map_err(|e| e.to_string())?;
        let mut report = Report { diagnostics: Vec::new(), files_checked: 0 };
        crate::finish_report(&mut analysis, &mut report);
        Ok((analysis, report.diagnostics))
    })
}

/// The result of `run`, with a panic as its error.
fn caught<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match panic::catch_unwind(AssertUnwindSafe(run)) {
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
