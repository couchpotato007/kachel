//! The fonts of an analysis (M7, ADR 0079, #178, #179). `font = "Name"` names a family of the project's `fonts/`
//! directory, or else one of the system fonts (M7-14). The directory is read once per analysis, and only when the
//! program uses `font`: a program without one reads nothing below `fonts/`. The catalogues go to the program, so a run
//! finds the same faces that the checker did; the system fonts are read when a name is first looked up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kachel_font::{Catalogue, System};

/// The fonts of one analysis: the project's catalogue (made at the first `font` prop, from the root), the system fonts,
/// and the literal names that no face has, which the checker warned about.
pub(crate) struct FontFiles {
    /// Whether a font was asked for since this was last cleared: the package that asked is checked every time.
    pub used: bool,
    catalogue: Option<Catalogue>,
    system: Arc<System>,
    /// The literal names that no face has, which the checker warned about (W0018): a run does not warn about them
    /// again.
    unknown: Vec<String>,
}

impl FontFiles {
    /// No font read yet; the system fonts are those of `system`.
    pub(crate) fn new(system: Arc<System>) -> FontFiles {
        FontFiles { used: false, catalogue: None, system, unknown: Vec::new() }
    }

    /// The project's catalogue of `root`, read on the first request.
    pub(crate) fn project(&mut self, root: &Path) -> &Catalogue {
        self.used = true;
        self.catalogue.get_or_insert_with(|| Catalogue::project(root))
    }

    /// Whether the project at `root` or the system has a family of this name (without regard to case).
    pub(crate) fn has_family(&mut self, root: &Path, name: &str) -> bool {
        self.project(root).find(name).is_some() || self.system.catalogue().find(name).is_some()
    }

    /// Up to `limit` names close to `name`: those of the project first, then those of the system, without repeats.
    pub(crate) fn similar(&mut self, root: &Path, name: &str, limit: usize) -> Vec<String> {
        let mut names: Vec<String> = self.project(root).similar(name, limit).into_iter().map(str::to_string).collect();
        for family in self.system.catalogue().similar(name, limit) {
            if names.len() >= limit {
                break;
            }
            if !names.iter().any(|known| known == family) {
                names.push(family.to_string());
            }
        }
        names.truncate(limit);
        names
    }

    /// Records a literal name that no face has, once.
    pub(crate) fn note_unknown(&mut self, name: &str) {
        if !self.unknown.iter().any(|known| known == name) {
            self.unknown.push(name.to_string());
        }
    }

    /// The project's catalogue, if a program used `font` (and so it was read), the system fonts, and the names the
    /// checker warned about.
    pub(crate) fn into_parts(self) -> (Option<Catalogue>, Arc<System>, Vec<String>) {
        (self.catalogue, self.system, self.unknown)
    }
}

/// The path a font file is named by in a diagnostic: relative to the project root.
pub(crate) fn display_path(file: &str) -> PathBuf {
    Path::new("fonts").join(file)
}
