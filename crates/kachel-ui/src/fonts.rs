//! The fonts of a program as its nodes carry them (M7-13, M7-14, ADR 0079): the catalogue of `fonts/`, then the system
//! fonts, shared by the looks of one generation, and the face that a text in a `font` is drawn in. A character that the
//! face lacks is drawn in a system face (`Fonts::pieces`).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock};

use kachel_font::{Catalogue, Face, System};
use kachel_render::{FontSystem, Pieces, FONT_FAMILY};

/// The fonts of one program: the catalogue of its project (when it uses `font`), the system fonts, the literal names
/// the checker warned about, and the names a run has warned about (W0018, once per name).
#[derive(Debug)]
struct Project {
    catalogue: Option<Catalogue>,
    system: Arc<System>,
    checked_unknown: Vec<String>,
    warned: Mutex<BTreeSet<String>>,
}

/// The fonts of the program, shared by the looks of its nodes. Two values are equal when they hold the same program
/// (`Arc::ptr_eq`), so a look compares in constant time. The default holds no fonts: the bundled font only.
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

/// The system fonts of a program without any.
fn no_system_fonts() -> &'static System {
    static NONE: OnceLock<System> = OnceLock::new();
    NONE.get_or_init(System::none)
}

impl Fonts {
    /// The fonts of a program: its project's catalogue (`None` when the program does not use `font`), its system fonts,
    /// and the literal names the checker warned about.
    pub fn of(catalogue: Option<&Catalogue>, system: &Arc<System>, checked_unknown: &[String]) -> Fonts {
        Fonts(Some(Arc::new(Project {
            catalogue: catalogue.cloned(),
            system: system.clone(),
            checked_unknown: checked_unknown.to_vec(),
            warned: Mutex::new(BTreeSet::new()),
        })))
    }

    /// Whether the program uses `font`, so that its `fonts/` directory is read and watched (M7-13).
    pub fn is_used(&self) -> bool {
        self.0.as_deref().is_some_and(|project| project.catalogue.is_some())
    }

    /// The system fonts of the program (M7-14), none for a program without any.
    pub fn system(&self) -> &System {
        match self.0.as_deref() {
            Some(project) => &project.system,
            None => no_system_fonts(),
        }
    }

    /// The face that a text in `font` at `weight` is drawn in, or `None` for the bundled font. `font` is `None` or the
    /// empty name for the bundled font, and so is a name that neither the project nor the system has a face of. The
    /// project is looked in first, then the system; the face is the nearest one of the family to `weight`
    /// (`Catalogue::nearest`).
    pub fn face(&self, font: Option<&str>, weight: i64) -> Option<&Face> {
        let name = font.filter(|name| !name.is_empty())?;
        let weight = u16::try_from(weight.clamp(1, 1000)).ok()?;
        let project = self.0.as_deref()?;
        if let Some(catalogue) = project.catalogue.as_ref() {
            if let Some(family) = catalogue.find(name) {
                return catalogue.nearest(family, weight);
            }
        }
        let system = project.system.catalogue();
        let family = system.find(name)?;
        system.nearest(family, weight)
    }

    /// The pieces of a text in `font` at `weight`: the runs of the text, each in the face that draws it (M7-14). A text
    /// that its face covers is one run in that face, as before system fonts.
    pub fn pieces(&self, fs: &mut FontSystem, text: &str, font: Option<&str>, weight: i64) -> Pieces {
        let face = self.face(font, weight);
        kachel_render::text_faces(fs, text, face, weight, self.system())
    }

    /// The families of the system faces that draw the characters of `text` in `font` at `weight`, in the order of first
    /// use (`computed.font_fallback`). Empty when every character is in the face of the text.
    pub fn fallbacks(&self, text: &str, font: Option<&str>, weight: i64) -> Vec<String> {
        let system = self.system();
        let bold = weight >= 600;
        let named = self.face(font, weight).and_then(kachel_font::coverage::of_face);
        let bundled = named.is_none();
        let primary = named.unwrap_or_else(|| kachel_render::bundled_coverage(bold));
        let mut families: Vec<String> = Vec::new();
        let weight = u16::try_from(weight.clamp(1, 1000)).unwrap_or(400);
        for (_, pick) in kachel_font::plan::text_plan(text, &primary, bundled, system, weight) {
            if let Some(face) = pick {
                if !families.contains(&face.family) {
                    families.push(face.family.clone());
                }
            }
        }
        families
    }

    /// The family a text in the font `name` is drawn in, as the scene shows it: the family the file gives, or the
    /// bundled family when the name is not found.
    pub fn family(&self, name: &str) -> &str {
        let Some(project) = self.0.as_deref() else { return FONT_FAMILY };
        if let Some(family) = project.catalogue.as_ref().and_then(|catalogue| catalogue.find(name)) {
            return family;
        }
        project.system.catalogue().find(name).unwrap_or(FONT_FAMILY)
    }

    /// Says on stderr that a run does not find the font `font`, once for each name (W0018), unless the checker has
    /// warned about that name already. The text is drawn in the bundled font.
    pub fn warn_unknown(&self, font: Option<&str>) {
        let Some(name) = font.filter(|name| !name.is_empty()) else { return };
        let Some(project) = self.0.as_deref() else { return };
        if project.catalogue.as_ref().is_some_and(|catalogue| catalogue.find(name).is_some())
            || project.system.catalogue().find(name).is_some()
            || project.checked_unknown.iter().any(|known| known == name)
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// The system test fonts of `tests/golden/system-fonts`, as the system fonts of a run.
    fn system() -> Arc<System> {
        Arc::new(System::new(vec![PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/golden/system-fonts"
        ))]))
    }

    /// A project whose `fonts/` holds a copy of "Kachel Sans": its family is also a system family.
    fn project_with_sans(tag: &str) -> (PathBuf, Catalogue) {
        let root = std::env::temp_dir().join(format!("kachel-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fonts")).unwrap();
        let source =
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts/KachelSans-Regular.ttf"));
        std::fs::copy(source, root.join("fonts/KachelSans-Regular.ttf")).unwrap();
        let catalogue = Catalogue::project(&root);
        (root, catalogue)
    }

    #[test]
    fn a_name_is_looked_up_in_the_project_first_then_the_system() {
        let (root, project) = project_with_sans("fonts");
        let fonts = Fonts::of(Some(&project), &system(), &[]);
        let shadowed = fonts.face(Some("Kachel Sans"), 400).expect("the project's face");
        assert_eq!(
            shadowed.path,
            root.join("fonts/KachelSans-Regular.ttf"),
            "the project's file shadows the system one"
        );
        let cjk = fonts.face(Some("kachel cjk"), 700).expect("a system face, without regard to case");
        // Two faces of weight 700 (the bold file and the second face of the collection): either is the bold face.
        assert_eq!((cjk.family.as_str(), cjk.weight), ("Kachel CJK", 700));
        assert!(cjk.mapped, "a system face is mapped");
        assert!(fonts.face(Some("Nowhere"), 400).is_none(), "no project and no system face: the bundled font");
        assert!(fonts.face(Some(""), 400).is_none(), "the empty name is the bundled font");
        assert_eq!(fonts.family("Kachel CJK"), "Kachel CJK");
        assert_eq!(fonts.family("Nowhere"), FONT_FAMILY);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_program_without_fonts_still_finds_the_system_faces_for_its_missing_characters() {
        let fonts = Fonts::of(None, &system(), &[]);
        assert!(
            fonts.face(Some("Kachel Sans"), 400).is_some(),
            "a system family is found without a `fonts/` directory"
        );
        assert_eq!(fonts.fallbacks("ab日本", None, 400), ["Kachel CJK"], "but a missing character is still found");
        assert!(!fonts.is_used(), "the project's fonts are not read without `font`");
    }

    /// `computed.font_fallback`: the system families that drew characters of the text, in order of first use; none when
    /// the face covers the text.
    #[test]
    fn the_families_that_filled_in_are_named_in_order_of_first_use() {
        let fonts = Fonts::of(None, &system(), &[]);
        assert_eq!(fonts.fallbacks("ab日本a😀", Some("Kachel Sans"), 400), ["Kachel CJK", "Kachel Emoji"]);
        assert_eq!(fonts.fallbacks("😀日", Some("Kachel Sans"), 400), ["Kachel Emoji", "Kachel CJK"]);
        assert!(fonts.fallbacks("abc", Some("Kachel Sans"), 400).is_empty(), "the face covers the text");
        assert!(fonts.fallbacks("x\u{10FFFD}", Some("Kachel Sans"), 400).is_empty(), "no face has the character");
    }

    #[test]
    fn a_text_in_a_face_is_drawn_in_pieces_of_the_faces_that_have_its_characters() {
        let mut fs = kachel_render::font_system();
        let fonts = Fonts::of(None, &system(), &[]);
        let pieces = fonts.pieces(&mut fs, "ab日本", Some("Kachel Sans"), 400);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].1.is_none() || pieces[0].1.as_ref().is_some_and(|face| face.family.contains("Sans")));
        assert_eq!(pieces[1].0, "ab日本".len());
    }

    /// A copy of the test fonts in a directory of its own, so that the system of the test is read by this test only.
    fn private_system(tag: &str) -> Arc<System> {
        let dir = std::env::temp_dir().join(format!("kachel-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts"));
        for name in ["KachelSans-Regular.ttf", "KachelCJK.ttc", "KachelEmoji.ttf"] {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        Arc::new(System::new(vec![dir]))
    }

    /// The system is read only for a name the project lacks, or for a character the face lacks (M7-14).
    #[test]
    fn a_name_of_the_project_and_a_covered_text_leave_the_system_unread() {
        let (root, project) = project_with_sans("project-unread");
        let system = private_system("unread");
        let fonts = Fonts::of(Some(&project), &system, &[]);
        let mut fs = kachel_render::font_system();
        assert!(fonts.face(Some("Kachel Sans"), 400).is_some());
        fonts.warn_unknown(Some("Kachel Sans"));
        fonts.pieces(&mut fs, "abc", Some("Kachel Sans"), 400);
        assert_eq!(fonts.family("Kachel Sans"), "Kachel Sans");
        assert!(!system.is_read(), "a project name and a covered text read no system font");
        fonts.pieces(&mut fs, "日", Some("Kachel Sans"), 400);
        assert!(system.is_read(), "a missing character reads the system fonts");
        let _ = std::fs::remove_dir_all(root);
    }
}
