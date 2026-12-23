//! The fonts of a project: the faces of `fonts/*.ttf` and `fonts/*.otf`, found by family name and weight (M7-13, ADR
//! 0079).

pub mod coverage;
pub mod plan;
pub mod system;

pub use system::System;

use std::path::{Path, PathBuf};

/// One face of a font file: its family (the name in the file), its weight (400 is regular, 700 bold), whether it is
/// italic, and the file it is in with its index in that file. A face of a system font is `mapped`: its file is mapped,
/// not read into memory, so that a package that replaces the file by a rename does not hold memory of its own (M7-14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Face {
    pub family: String,
    /// The weight that the file states: for a variable font, that of its default instance.
    pub weight: u16,
    /// The lowest and the highest weight that the face can draw: the `wght` axis of a variable font, else `weight` twice.
    pub weights: (u16, u16),
    pub italic: bool,
    pub path: PathBuf,
    pub index: u32,
    pub mapped: bool,
    /// Whether the face has colour glyphs (a CBDT, sbix, COLR or SVG table): the faces that draw emoji first (M7-14).
    pub color: bool,
}

impl Face {
    /// The weight in which this face draws a text of the weight `wanted`: the nearest one that it has.
    pub fn weight_for(&self, wanted: u16) -> u16 {
        wanted.clamp(self.weights.0, self.weights.1)
    }
}

/// A file of `fonts/` that cannot be read as a font, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    /// The file name, without its directory.
    pub file: String,
    pub reason: String,
}

/// The faces of one project, in the order of their file names.
#[derive(Debug, Clone, Default)]
pub struct Catalogue {
    faces: Vec<Face>,
    broken: Vec<Broken>,
}

impl Catalogue {
    /// Reads `root/fonts`: the files directly in it whose extension is `ttf` or `otf` (in any case), sorted by file
    /// name. Subdirectories and other files are not read. A missing directory is an empty catalogue.
    pub fn project(root: &Path) -> Catalogue {
        let mut files: Vec<PathBuf> = match std::fs::read_dir(root.join("fonts")) {
            Ok(entries) => entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).collect(),
            Err(_) => return Catalogue::default(),
        };
        files.retain(|path| path.is_file() && is_font_file(path));
        files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        let mut catalogue = Catalogue::default();
        for path in files {
            let file = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            match read_faces(&path) {
                Ok(faces) => catalogue.faces.extend(faces),
                Err(reason) => catalogue.broken.push(Broken { file, reason }),
            }
        }
        catalogue
    }

    /// The faces of the font files below each of `dirs` (subdirectories included), in the order of the directories and,
    /// within a directory, of the names of its entries: a subdirectory's files come where its name falls. Every face of
    /// a collection is listed, and each face is `mapped`. A file that cannot be read as a font is skipped: a system
    /// directory holds files that are not fonts, and nothing reports them. M7-14.
    pub fn from_dirs(dirs: &[PathBuf]) -> Catalogue {
        let mut files = Vec::new();
        for dir in dirs {
            collect_font_files(dir, &mut files, 0);
        }
        let mut catalogue = Catalogue::default();
        for path in files {
            // A file that cannot be mapped or parsed is skipped: nothing reports it (M7-14).
            let Ok(data) = map_file(&path) else { continue };
            let Ok(faces) = faces_of(&data, &path, true) else { continue };
            catalogue.faces.extend(faces);
        }
        catalogue
    }

    /// The family name as the file spells it, for a name that is the same without regard to case.
    pub fn find(&self, name: &str) -> Option<&str> {
        self.faces.iter().map(|face| face.family.as_str()).find(|family| family.eq_ignore_ascii_case(name))
    }

    /// The face of `family` that a weight asks for, by the matching rule of CSS (the weights are tried in that order,
    /// upright faces before italic ones). `None` when the family has no face.
    pub fn nearest(&self, family: &str, weight: u16) -> Option<&Face> {
        let faces: Vec<&Face> = self.faces.iter().filter(|face| face.family.eq_ignore_ascii_case(family)).collect();
        // Upright faces are taken before italic ones: the italic ones only when the family has no upright face.
        let upright = faces.iter().any(|face| !face.italic);
        let mut candidates: Vec<&Face> = faces.into_iter().filter(|face| face.italic != upright).collect();
        // The order of CSS font matching (CSS Fonts 4, font-weight): the first face in this order wins, and a weight
        // with a face of its own wins at once. A variable font counts with the weight it would draw.
        let order = |face: &&Face| -> (u8, i32) {
            let w = i32::from(face.weight_for(weight));
            let target = i32::from(weight);
            if (400..=500).contains(&target) {
                if (target..=500).contains(&w) {
                    (0, w)
                } else if w < target {
                    (1, -w)
                } else {
                    (2, w)
                }
            } else if target < 400 {
                if w <= target {
                    (0, -w)
                } else {
                    (1, w)
                }
            } else if w >= target {
                (0, w)
            } else {
                (1, -w)
            }
        };
        candidates.sort_by_key(order);
        candidates.first().copied()
    }

    /// Up to `limit` family names close to `name` (a typo's distance, as the prop hints of the checker), closest first.
    pub fn similar(&self, name: &str, limit: usize) -> Vec<&str> {
        let mut families: Vec<&str> = Vec::new();
        for face in &self.faces {
            if !families.contains(&face.family.as_str()) {
                families.push(face.family.as_str());
            }
        }
        kachel_diag::similar_names(name, families, limit)
    }

    /// The files of `fonts/` that cannot be read as a font, in the order of their names.
    pub fn broken(&self) -> &[Broken] {
        &self.broken
    }

    /// All faces, in the order of their files.
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }
}

/// The family, weight and style of each face of a font file, or the reason it is not a font. The family is the
/// typographic one (name ID 16) when the file has it, else the family name (ID 1).
fn read_faces(path: &Path) -> Result<Vec<Face>, String> {
    let data = std::fs::read(path).map_err(|err| format!("cannot be read: {err}"))?;
    faces_of(&data, path, false)
}

/// The family, weight, style and colour of every face of the font data: one face, or each face of a collection in its
/// order.
fn faces_of(data: &[u8], path: &Path, mapped: bool) -> Result<Vec<Face>, String> {
    let count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    let mut faces = Vec::new();
    for index in 0..count {
        let face = ttf_parser::Face::parse(data, index).map_err(|err| format!("not a font: {err}"))?;
        let name = |id: u16| {
            face.names()
                .into_iter()
                .filter(|record| record.name_id == id)
                .find_map(|record| record.to_string().filter(|text| !text.is_empty()))
        };
        let family = name(16).or_else(|| name(1)).ok_or_else(|| "the font has no family name".to_string())?;
        let tables = face.tables();
        let color = tables.cbdt.is_some() || tables.sbix.is_some() || tables.colr.is_some() || tables.svg.is_some();
        let weight = face.weight().to_number();
        let axis = face.variation_axes().into_iter().find(|axis| axis.tag == ttf_parser::Tag::from_bytes(b"wght"));
        let weights = axis.map_or((weight, weight), |axis| {
            let bound = |value: f32| value.clamp(1.0, 1000.0) as u16;
            (bound(axis.min_value), bound(axis.max_value).max(bound(axis.min_value)))
        });
        faces.push(Face {
            family,
            weight,
            weights,
            italic: face.is_italic(),
            path: path.to_path_buf(),
            index,
            mapped,
            color,
        });
    }
    Ok(faces)
}

/// Whether the file name has a font extension (`ttf`, `otf`, `ttc`, `otc`, in any case).
fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ["ttf", "otf", "ttc", "otc"].iter().any(|known| ext.eq_ignore_ascii_case(known)))
}

/// The font files below `dir`, subdirectories included, in the order of the names of their entries (a subdirectory's
/// files come where its name falls). Symbolic links are followed; a depth of 16 stops a cycle.
fn collect_font_files(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 16 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_font_files(&path, out, depth + 1);
        } else if path.is_file() && is_font_file(&path) {
            out.push(path);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The number of files this thread has mapped: a test reads it to see which faces are mapped (test only).
    pub(crate) static MAPPED_FILES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of a file, mapped rather than read: a system font is large, and only the tables that are read get pages.
pub(crate) fn map_file(path: &Path) -> std::io::Result<memmap2::Mmap> {
    #[cfg(test)]
    MAPPED_FILES.with(|count| count.set(count.get() + 1));
    let file = std::fs::File::open(path)?;
    // SAFETY: the map lives only while the names are read. A file truncated in place while mapped can fault the
    // process; packages replace system fonts by a rename, which leaves the mapped file intact. Nothing is written
    // through the map.
    unsafe { memmap2::Mmap::map(&file) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test fonts of the golden suite: "Kachel Mono", regular and bold (`scripts/make-test-font.sh`).
    fn golden_fonts() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/render/fonts"))
    }

    /// A directory of this test's own, under the test temp directory, with the given files.
    fn project_with(test: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("kachel-font-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fonts")).unwrap();
        for (name, bytes) in files {
            std::fs::write(root.join("fonts").join(name), bytes).unwrap();
        }
        root
    }

    fn face(family: &str, weight: u16, italic: bool) -> Face {
        Face {
            family: family.into(),
            weight,
            weights: (weight, weight),
            italic,
            path: PathBuf::from(format!("{family}-{weight}.ttf")),
            index: 0,
            mapped: false,
            color: false,
        }
    }

    fn catalogue(faces: Vec<Face>) -> Catalogue {
        Catalogue { faces, broken: Vec::new() }
    }

    #[test]
    fn the_project_faces_are_read_from_the_font_files_names_and_weights() {
        let catalogue = Catalogue::project(&golden_fonts());
        let mono: Vec<(&str, u16, bool)> =
            catalogue.faces().iter().map(|f| (f.family.as_str(), f.weight, f.italic)).collect();
        assert_eq!(
            mono,
            [("Kachel Mono", 700, false), ("Kachel Mono", 400, false)],
            "in the order of the file names: Bold before Regular"
        );
        assert!(catalogue.broken().is_empty());
    }

    #[test]
    fn a_family_is_found_without_regard_to_case_and_spelled_as_the_file_has_it() {
        let catalogue = Catalogue::project(&golden_fonts());
        assert_eq!(catalogue.find("kachel mono"), Some("Kachel Mono"));
        assert_eq!(catalogue.find("KACHEL MONO"), Some("Kachel Mono"));
        assert_eq!(catalogue.find("Kachel"), None, "a prefix is not a family");
    }

    #[test]
    fn only_files_directly_in_fonts_with_a_font_extension_are_read() {
        let root = project_with("extensions", &[("LICENSE.txt", b"text"), ("notes.md", b"text")]);
        std::fs::create_dir_all(root.join("fonts/sub")).unwrap();
        std::fs::copy(golden_fonts().join("fonts/KachelMono-Regular.ttf"), root.join("fonts/sub/Hidden.ttf")).unwrap();
        std::fs::copy(golden_fonts().join("fonts/KachelMono-Bold.ttf"), root.join("fonts/MONO.TTF")).unwrap();
        let catalogue = Catalogue::project(&root);
        assert_eq!(
            catalogue.faces().len(),
            1,
            "the upper-case extension counts, the subdirectory and the text files do not"
        );
        assert_eq!(catalogue.faces()[0].weight, 700);
        assert!(catalogue.broken().is_empty(), "a text file is not a font file and is not reported");
        assert_eq!(catalogue.find("Kachel Mono"), Some("Kachel Mono"));
    }

    #[test]
    fn a_missing_fonts_directory_is_an_empty_catalogue() {
        let root = std::env::temp_dir().join(format!("kachel-font-{}-missing", std::process::id()));
        let catalogue = Catalogue::project(&root);
        assert!(catalogue.faces().is_empty() && catalogue.broken().is_empty());
    }

    #[test]
    fn a_font_file_that_cannot_be_read_is_reported_with_its_name_and_reason() {
        let root = project_with("broken", &[("zz-bad.ttf", b"this is not a font")]);
        let catalogue = Catalogue::project(&root);
        assert!(catalogue.faces().is_empty());
        assert_eq!(catalogue.broken().len(), 1);
        assert_eq!(catalogue.broken()[0].file, "zz-bad.ttf");
        assert!(!catalogue.broken()[0].reason.is_empty());
    }

    #[test]
    fn a_weight_picks_the_face_of_the_family_by_the_css_order() {
        let catalogue = catalogue(vec![
            face("Plain", 100, false),
            face("Plain", 300, false),
            face("Plain", 400, false),
            face("Plain", 700, false),
            face("Plain", 900, false),
        ]);
        let picked = |weight| catalogue.nearest("Plain", weight).unwrap().weight;
        assert_eq!(picked(400), 400, "a face of the wanted weight is taken");
        assert_eq!(picked(500), 400, "500 tries 400 before the weights above it");
        assert_eq!(picked(350), 300, "below 400 the lighter faces come first, closest first");
        assert_eq!(picked(200), 100);
        assert_eq!(picked(50), 100, "lighter than every face: the lightest face");
        assert_eq!(picked(600), 700, "above 500 the heavier faces come first");
        assert_eq!(picked(800), 900);
        assert_eq!(picked(1000), 900, "heavier than every face: the heaviest face");
        assert_eq!(picked(700), 700);
    }

    #[test]
    fn a_weight_between_400_and_500_takes_the_heavier_face_up_to_500_first() {
        let catalogue = catalogue(vec![face("Mid", 300, false), face("Mid", 450, false), face("Mid", 600, false)]);
        assert_eq!(
            catalogue.nearest("Mid", 400).unwrap().weight,
            450,
            "400 checks the weights up to 500 in ascending order"
        );
        assert_eq!(catalogue.nearest("Mid", 500).unwrap().weight, 450);
        let no_mid = catalogue_without_mid();
        assert_eq!(no_mid.nearest("Mid", 400).unwrap().weight, 300, "nothing up to 500: the lighter face");
    }

    fn catalogue_without_mid() -> Catalogue {
        catalogue(vec![face("Mid", 300, false), face("Mid", 600, false)])
    }

    #[test]
    fn upright_faces_are_taken_before_italic_ones_of_the_same_family() {
        let catalogue = catalogue(vec![face("Slant", 400, true), face("Slant", 700, false)]);
        assert_eq!(catalogue.nearest("Slant", 400).unwrap().weight, 700, "the upright bold beats the italic regular");
        let only_italic = catalogue_italic_only();
        assert!(only_italic.nearest("Lean", 400).unwrap().italic, "a family with no upright face has its italic one");
    }

    fn catalogue_italic_only() -> Catalogue {
        catalogue(vec![face("Lean", 400, true)])
    }

    #[test]
    fn an_unknown_family_has_no_face() {
        let catalogue = catalogue(vec![face("Plain", 400, false)]);
        assert!(catalogue.nearest("Other", 400).is_none());
    }

    #[test]
    fn similar_names_are_the_families_within_two_edits_closest_first_up_to_the_limit() {
        let catalogue = catalogue(vec![
            face("Kachel Mono", 400, false),
            face("Kachel Sans", 400, false),
            face("Kachel Serif", 400, false),
            face("Kachel Mano", 400, false),
            face("Unrelated", 400, false),
        ]);
        assert_eq!(catalogue.similar("Kachel Mnoo", 3), ["Kachel Mono", "Kachel Mano"]);
        assert_eq!(catalogue.similar("Kachel Mono", 1), ["Kachel Mono"], "an exact name is its own similar name");
        assert_eq!(catalogue.similar("Arial", 3), Vec::<&str>::new(), "a far name has no similar one");
        assert!(catalogue.similar("Kachel Sans Serif Pro", 3).is_empty(), "a long name with extra words is not a typo");
    }

    #[test]
    fn a_face_with_colour_glyphs_is_a_colour_face() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts"));
        let catalogue = Catalogue::from_dirs(&[dir]);
        let colour: Vec<(&str, bool)> = catalogue.faces().iter().map(|f| (f.family.as_str(), f.color)).collect();
        assert_eq!(
            colour,
            [
                ("Kachel CJK", false),
                ("Kachel CJK", false),
                ("Kachel CJK", false),
                ("Kachel Emoji", true),
                ("Kachel Sans", false),
                ("Kachel Var", false),
            ],
            "the CBDT table of Noto Color Emoji makes its face a colour face"
        );
    }

    /// The system test fonts of `tests/golden/system-fonts` (`scripts/make-system-test-fonts.sh`): "Kachel Sans", the
    /// two faces of "Kachel CJK" in one collection, "Kachel Emoji", and the variable "Kachel Var". Read as they are, by family name and weight.
    #[test]
    fn the_system_test_fonts_are_read_with_their_families_and_faces() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts"));
        let catalogue = Catalogue::from_dirs(&[dir]);
        let faces: Vec<(&str, u16, u32, bool)> =
            catalogue.faces().iter().map(|f| (f.family.as_str(), f.weight, f.index, f.mapped)).collect();
        assert_eq!(
            faces,
            [
                ("Kachel CJK", 700, 0, true),
                ("Kachel CJK", 400, 0, true),
                ("Kachel CJK", 700, 1, true),
                ("Kachel Emoji", 400, 0, true),
                ("Kachel Sans", 400, 0, true),
                ("Kachel Var", 100, 0, true),
            ],
            "the directory's files in the order of their names; every face of the collection; each mapped"
        );
        assert!(catalogue.broken().is_empty(), "system directories are not reported");
        assert_eq!(catalogue.find("kachel cjk"), Some("Kachel CJK"));
    }

    /// Subdirectories count, a collection is read face by face, and files that are not fonts are skipped without a
    /// report.
    #[test]
    fn a_system_directory_is_read_below_its_subdirectories_and_skips_what_is_not_a_font() {
        let root = std::env::temp_dir().join(format!("kachel-font-{}-dirs", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fonts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts");
        std::fs::create_dir_all(root.join("deep/er")).unwrap();
        std::fs::copy(format!("{fonts}/KachelCJK.ttc"), root.join("deep/er/Collection.TTC")).unwrap();
        std::fs::copy(format!("{fonts}/KachelSans-Regular.ttf"), root.join("sans.ttf")).unwrap();
        std::fs::write(root.join("README.txt"), "not a font").unwrap();
        std::fs::write(root.join("broken.otf"), "not a font either").unwrap();
        let catalogue = Catalogue::from_dirs(&[root.clone()]);
        let names: Vec<(&str, u32)> = catalogue.faces().iter().map(|f| (f.family.as_str(), f.index)).collect();
        assert_eq!(names, [("Kachel CJK", 0), ("Kachel CJK", 1), ("Kachel Sans", 0)]);
        assert!(catalogue.broken().is_empty());
        let none = Catalogue::from_dirs(&[root.join("missing")]);
        assert!(none.faces().is_empty(), "a missing directory is empty");
    }

    /// A variable font has every weight of its range: it is the nearest face for each of them, whatever its default is.
    #[test]
    fn a_variable_face_has_every_weight_of_its_range() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts"));
        let system = Catalogue::from_dirs(&[dir]);
        let variable = system.nearest("Kachel Var", 400).expect("the variable face");
        assert_eq!((variable.weight, variable.weights), (100, (100, 900)));
        let mut thin = variable.clone();
        thin.family = "Mixed".into();
        let bold = Face { family: "Mixed".into(), weight: 300, weights: (300, 300), ..thin.clone() };
        let mixed = Catalogue { faces: vec![bold, thin], broken: Vec::new() };
        assert_eq!(mixed.nearest("Mixed", 400).expect("a face").weights, (100, 900), "400 is in the range");
        assert_eq!(mixed.nearest("Mixed", 300).expect("a face").weights, (300, 300), "the first of two that have it");
    }
}
