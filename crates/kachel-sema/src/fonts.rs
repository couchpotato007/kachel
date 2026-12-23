//! The fonts of an analysis (M7, ADR 0079, #178). `font = "Name"` names a family of the project's `fonts/` directory.
//! The directory is read once per analysis, and only when the program uses `font`: a program without one reads nothing
//! below `fonts/`. The catalogue goes to the program, so a run finds the same faces that the checker did.

use std::path::{Path, PathBuf};

use kachel_font::Catalogue;

/// The catalogue of one analysis: made at the first `font` prop, from the directory of the project root.
#[derive(Default)]
pub(crate) struct FontFiles {
    catalogue: Option<Catalogue>,
    /// The literal names that no face has, which the checker warned about (W0018): a run does not warn about them
    /// again.
    unknown: Vec<String>,
}

impl FontFiles {
    /// The catalogue of the project at `root`, read on the first request.
    pub(crate) fn get(&mut self, root: &Path) -> &Catalogue {
        self.catalogue.get_or_insert_with(|| Catalogue::project(root))
    }

    /// Records a literal name that no face has, once.
    pub(crate) fn note_unknown(&mut self, name: &str) {
        if !self.unknown.iter().any(|known| known == name) {
            self.unknown.push(name.to_string());
        }
    }

    /// The catalogue, if a program used `font` (and so it was read), and the names the checker warned about.
    pub(crate) fn into_parts(self) -> (Option<Catalogue>, Vec<String>) {
        (self.catalogue, self.unknown)
    }
}

/// The path a font file is named by in a diagnostic: relative to the project root.
pub(crate) fn display_path(file: &str) -> PathBuf {
    Path::new("fonts").join(file)
}
