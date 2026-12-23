//! The fonts of a program as its nodes carry them (M7-13, ADR 0079): the catalogue of `fonts/`, shared by the looks of
//! one generation, and the face that a text in a `font` is drawn in.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use kachel_font::{Catalogue, Face};
use kachel_render::FONT_FAMILY;

/// The fonts of one program: its catalogue, the literal names the checker warned about, and the names a run has warned
/// about (W0018, once per name).
#[derive(Debug, Default)]
struct Project {
    catalogue: Catalogue,
    checked_unknown: Vec<String>,
    warned: Mutex<BTreeSet<String>>,
}

/// The fonts of the project, shared by the looks of its nodes. Two values are equal when they hold the same project
/// (`Arc::ptr_eq`), so a look compares in constant time.
#[derive(Debug, Clone, Default)]
pub struct Fonts(Option<Arc<Project>>);

impl PartialEq for Fonts {
    fn eq(&self, other: &Fonts) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Fonts {
    /// The fonts of a program: its catalogue, or none when the program does not use `font`, and the literal names the
    /// checker warned about.
    pub fn of(catalogue: Option<&Catalogue>, checked_unknown: &[String]) -> Fonts {
        Fonts(catalogue.map(|catalogue| {
            Arc::new(Project {
                catalogue: catalogue.clone(),
                checked_unknown: checked_unknown.to_vec(),
                warned: Mutex::new(BTreeSet::new()),
            })
        }))
    }

    /// Whether the program uses `font`, so that its `fonts/` directory is read and watched (M7-13).
    pub fn is_used(&self) -> bool {
        self.0.is_some()
    }

    /// The face that a text in `font` at `weight` is drawn in, or `None` for the bundled font. `font` is `None` or the
    /// empty name for the bundled font, and so is a name that the project has no face of. The face is the nearest one
    /// of the family to `weight` (`Catalogue::nearest`).
    pub fn face(&self, font: Option<&str>, weight: i64) -> Option<&Face> {
        let name = font.filter(|name| !name.is_empty())?;
        let catalogue = &self.0.as_deref()?.catalogue;
        let family = catalogue.find(name)?;
        catalogue.nearest(family, u16::try_from(weight.clamp(1, 1000)).ok()?)
    }

    /// The family a text in the font `name` is drawn in, as the scene shows it: the family the file gives, or the
    /// bundled family when the name is not found.
    pub fn family(&self, name: &str) -> &str {
        self.0.as_deref().and_then(|project| project.catalogue.find(name)).unwrap_or(FONT_FAMILY)
    }

    /// Says on stderr that a run does not find the font `font`, once for each name (W0018), unless the checker has
    /// warned about that name already. The text is drawn in the bundled font.
    pub fn warn_unknown(&self, font: Option<&str>) {
        let Some(name) = font.filter(|name| !name.is_empty()) else { return };
        let Some(project) = self.0.as_deref() else { return };
        if project.catalogue.find(name).is_some() || project.checked_unknown.iter().any(|known| known == name) {
            return;
        }
        let mut warned = project.warned.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if warned.insert(name.to_string()) {
            kachel_ir::logged_eprintln!(
                "warning[W0018]: the font `{name}` is not in the project (the bundled font is used)"
            );
        }
    }
}

/// A font name as a value that lives as long as the program: a `Computed` is a copy, and a name is kept once for each
/// distinct spelling (a program names a few families).
pub fn intern(name: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = names.get(name) {
        return known;
    }
    let kept: &'static str = Box::leak(name.into());
    names.insert(kept);
    kept
}
