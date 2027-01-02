//! Tests that a reload with kept packages (`analyze_again`, ADR 0097) gives what a fresh analysis gives. Each test
//! writes a project to a scratch directory, keeps one `Cache` over a list of edits, and after the start and after each
//! edit compares the kept analysis with `analyze_overlay` of the same files: the diagnostics in order, and the checked
//! packages (their names, files, item ids, enums, intrinsics and the symbols of `Query`, as `Query` gives them, since
//! `CheckedPackage` has no `Debug`).

use crate::query::Query;
use crate::{analyze_again, analyze_overlay, Analysis, Arg, Cache, Overlay, Policy};
use std::fs;
use std::path::PathBuf;

/// The files of one edit: each path (relative to the project) with its new text, or `None` to remove the file.
type Edit<'a> = &'a [(&'a str, Option<&'a str>)];

/// A project in a scratch directory, removed when the test ends, with the cache of its kept analysis.
struct Project {
    dir: PathBuf,
    args: Vec<Arg>,
    cache: Cache,
}

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let dir = std::env::temp_dir().join(format!("kachel-again-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the scratch directory is made");
        let project = Project {
            args: vec![Arg { display: dir.display().to_string(), path: dir.clone() }],
            dir,
            cache: Cache::default(),
        };
        project.edit(&files.iter().map(|(path, text)| (*path, Some(*text))).collect::<Vec<_>>());
        project
    }

    /// Writes the files of `edit` (and removes the ones it names with `None`).
    fn edit(&self, edit: Edit) {
        for (path, text) in edit {
            let file = self.dir.join(path);
            match text {
                Some(text) => {
                    fs::create_dir_all(file.parent().expect("a file has a directory")).expect("the directory is made");
                    fs::write(&file, text).expect("the file is written");
                }
                None => fs::remove_file(&file).expect("the file is removed"),
            }
        }
    }

    /// Analyses the project with the kept cache, compares the result with a fresh analysis, and returns the kept one.
    fn check(&mut self, step: &str) -> Analysis {
        let kept = analyze_again(&self.args, Policy::Machine, &Overlay::default(), &mut self.cache)
            .expect("the kept analysis runs");
        let fresh = analyze_overlay(&self.args, Policy::Machine, &Overlay::default()).expect("the fresh analysis runs");
        assert_eq!(kept.diagnostics, fresh.diagnostics, "{step}: the diagnostics differ");
        assert_eq!(summary(&kept), summary(&fresh), "{step}: the checked packages differ");
        kept
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// What the checked packages of an analysis are, as text: the same text for the same packages.
fn summary(analysis: &Analysis) -> String {
    let packages: Vec<_> = analysis
        .packages
        .iter()
        .map(|p| {
            let files: Vec<_> = p.files.iter().map(|f| (f.path.clone(), f.text.clone())).collect();
            let enums: Vec<_> = p.enums.iter().map(|e| (e.global, e.name.clone())).collect();
            let intrinsics: Vec<_> = p.intrinsics.iter().map(|i| (i.global, i.name.clone())).collect();
            (p.name.clone(), p.item_base, p.owned, files, enums, intrinsics)
        })
        .collect();
    let symbols = Query::new(analysis).symbols(&|_: &str| true);
    format!(
        "root {:?}, files {}, items {}\n{packages:?}\n{symbols:?}",
        analysis.root, analysis.files_checked, analysis.item_count
    )
}

/// Runs `edits` one after another on one kept cache, checking after the start and after each edit.
fn rounds(name: &str, files: &[(&str, &str)], edits: &[Edit]) {
    let mut project = Project::new(name, files);
    project.check("the start");
    for (n, edit) in edits.iter().enumerate() {
        project.edit(edit);
        project.check(&format!("edit {}", n + 1));
    }
}

/// The root package `main.kl` imports `geo/shapes`, whose type `Size` the root reads.
const SHAPES: &str = "pub type Size = {width: float, height: float}\n\n\
                      pub fn height(s: Size): float\n  s.height\nend\n";
const MAIN_SHAPES: &str = "import \"geo/shapes\"\n\n\
                           pub fn wide(s: shapes.Size): float\n  s.width\nend\n\n\
                           pub fn area(): float\n  shapes.height({width = 2.0, height = 3.0})\nend\n";

#[test]
fn a_line_in_the_root_package_keeps_the_imports() {
    let files = [("main.kl", MAIN_SHAPES), ("geo/shapes/shapes.kl", SHAPES)];
    let mut project = Project::new("root_line", &files);
    project.check("the start");
    let imported = project.cache.packages.len();
    assert!(imported >= 2, "the imported package is kept: {imported} packages in the cache");

    project.edit(&[("main.kl", Some(&format!("{MAIN_SHAPES}\n-- a comment in the root package\n")))]);
    let kept = project.check("edit 1");
    assert!(kept.diagnostics.is_empty(), "the root package is still correct: {:?}", kept.diagnostics);
}

#[test]
fn an_exported_type_change_shows_in_the_importer_and_back() {
    let renamed = SHAPES.replace("width: float", "w: float");
    rounds(
        "exported_type",
        &[("main.kl", MAIN_SHAPES), ("geo/shapes/shapes.kl", SHAPES)],
        &[&[("geo/shapes/shapes.kl", Some(&renamed))], &[("geo/shapes/shapes.kl", Some(SHAPES))]],
    );
}

#[test]
fn an_exported_type_change_two_imports_away_is_checked_again() {
    let c = "pub type Size = {width: float, height: float}\n\npub fn height(s: Size): float\n  s.height\nend\n";
    let b = "import \"pkg/c\"\n\npub fn height(s: c.Size): float\n  c.height(s)\nend\n";
    let a = "import \"pkg/b\"\n\npub fn height_of(): float\n  b.height({width = 1.0, height = 2.0})\nend\n";
    let main = "import \"pkg/a\"\n\npub fn run(): float\n  a.height_of()\nend\n";
    let renamed = c.replace("width: float", "w: float");
    rounds(
        "two_away",
        &[("main.kl", main), ("pkg/a/a.kl", a), ("pkg/b/b.kl", b), ("pkg/c/c.kl", c)],
        &[&[("pkg/c/c.kl", Some(&renamed))], &[("pkg/c/c.kl", Some(c))]],
    );
}

#[test]
fn a_kept_warning_is_reported_on_the_next_round() {
    // `_` comes first, so the arm `1` is unreachable: W0001, a warning, in the imported package.
    let warned = "pub fn sign(n: int): int\n  match n\n    _ => 0\n    1 => 1\n  end\nend\n";
    let main = "import \"warned\"\n\npub fn run(): int\n  warned.sign(1)\nend\n";
    let mut project = Project::new("kept_warning", &[("main.kl", main), ("warned/warned.kl", warned)]);
    let first = project.check("the start");
    assert!(first.diagnostics.iter().any(|d| d.code == "W0001"), "{:?}", first.diagnostics);

    project.edit(&[("main.kl", Some(&format!("{main}\n-- a comment in the root package\n")))]);
    let second = project.check("edit 1");
    assert!(second.diagnostics.iter().any(|d| d.code == "W0001"), "{:?}", second.diagnostics);
}

#[test]
fn a_syntax_error_in_an_import_is_kept_until_repaired() {
    let broken = "pub fn one(): int\n  1\nend\n";
    let main = "import \"broken\"\n\npub fn run(): int\n  broken.one()\nend\n";
    rounds(
        "syntax_error",
        &[("main.kl", main), ("broken/broken.kl", broken)],
        &[&[("broken/broken.kl", Some("pub fn one(): int\n  1 +\nend\n"))], &[("broken/broken.kl", Some(broken))]],
    );
}

#[test]
fn a_file_added_to_a_package_and_removed_again() {
    let grow = "pub fn one(): int\n  1\nend\n";
    let main = "import \"grow\"\n\npub fn run(): int\n  grow.one()\nend\n";
    rounds(
        "added_file",
        &[("main.kl", main), ("grow/grow.kl", grow)],
        &[&[("grow/more.kl", Some("pub fn two(): int\n  2\nend\n"))], &[("grow/more.kl", None)]],
    );
}

#[test]
fn an_import_added_and_removed_again_moves_the_item_ids() {
    let extra = "pub fn seven(): int\n  7\nend\n";
    let main = "import \"geo/shapes\"\n\npub fn run(): float\n  shapes.height({width = 1.0, height = 2.0})\nend\n";
    let with_import = format!("import \"extra\"\n{main}");
    rounds(
        "import_ids",
        &[("main.kl", main), ("geo/shapes/shapes.kl", SHAPES), ("extra/extra.kl", extra)],
        &[&[("main.kl", Some(&with_import))], &[("main.kl", Some(main))]],
    );
}

#[test]
fn a_line_added_at_the_top_moves_every_span() {
    // The warning of the imported package is reported with its spans: a line above it moves them all.
    let warned = "pub fn sign(n: int): int\n  match n\n    _ => 0\n    1 => 1\n  end\nend\n";
    let main = "import \"warned\"\n\npub fn run(): int\n  warned.sign(1)\nend\n";
    let moved = format!("-- a line added at the top\n{warned}");
    rounds("top_line", &[("main.kl", main), ("warned/warned.kl", warned)], &[&[("warned/warned.kl", Some(&moved))]]);
}

#[test]
fn a_wgsl_file_of_a_package_breaks_and_repairs_alone() {
    let paint = "pub fn name(): string\n  \"paint\"\nend\n";
    let look = "fn paint(in: Input) -> vec4f {\n    return vec4f(1.0, 0.0, 0.0, 1.0);\n}\n";
    let main = "import \"kachel/shell\"\nimport \"paint\"\n\n\
                component Bar()\n  Box { id = \"badge\", width = 40px, height = 20px, \
                paint = [Shader(\"paint/look.wgsl\")] }\nend\n\n\
                pub fn main()\n  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Bar {})\nend\n";
    let mut project = Project::new("wgsl", &[("main.kl", main), ("paint/paint.kl", paint), ("paint/look.wgsl", look)]);
    project.check("the start");

    project.edit(&[("paint/look.wgsl", Some("fn paint(in: Input) -> vec4f {\n    return nothing;\n}\n"))]);
    let broken = project.check("edit 1");
    assert!(broken.diagnostics.iter().any(|d| d.code == "E0337"), "{:?}", broken.diagnostics);

    project.edit(&[("paint/look.wgsl", Some(look))]);
    let repaired = project.check("edit 2");
    assert!(repaired.diagnostics.is_empty(), "{:?}", repaired.diagnostics);
}
