//! Loading packages (ADR 0007): which files a command line names, which directories are packages,
//! and which packages the imports reach. A package is a directory whose `.kl` files share one namespace.
//! A single file given on the command line is a package of its own.

use kachel_diag::{span_of, Diagnostic, Severity};
use kachel_std::PACKAGES as STD;
use kachel_syntax::ast;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// One source file: the path it is reported under, and its text.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub display: String,
    /// The path on disk (empty for embedded standard files).
    pub path: PathBuf,
    pub text: String,
}

/// A command-line argument: the path as the user wrote it (for diagnostics) and the path on disk.
pub struct Arg {
    pub display: String,
    pub path: PathBuf,
}

/// An `import` of a file, resolved to a package index. `target` is `None` when the import did not
/// resolve (`unknown`, or `cyclic` for an import that closes an import cycle).
#[derive(Debug, Clone)]
pub struct Edge {
    pub file: usize,
    pub decl: usize,
    pub target: Option<usize>,
    pub unknown: bool,
    pub cyclic: bool,
    /// For an unknown import: the directory it was looked for in, as the user would write it.
    pub dir_display: String,
}

/// A package before checking.
#[derive(Debug)]
pub struct Package {
    /// The import path relative to the project root (`""` for a root, `std/math` for a std package).
    pub name: String,
    pub std: bool,
    /// The directory that `import` paths are relative to.
    pub root_dir: PathBuf,
    /// The display path of the project root, as the user wrote it.
    pub root_display: String,
    pub files: Vec<SourceFile>,
    pub asts: Vec<Arc<ast::File>>,
    /// The number of node ids of the package; they are dense over all its files.
    pub node_count: usize,
    /// Syntax errors of all files.
    pub syntax: Vec<Diagnostic>,
    pub edges: Vec<Edge>,
}

/// The packages found from the arguments and their imports, in discovery order. The prelude is the first
/// package; the roots of the arguments are the packages `roots` holds the indices of.
pub struct Loaded {
    pub packages: Vec<Package>,
    pub roots: Vec<usize>,
    /// E0005 for the files given on the command line that could not be read.
    pub unreadable: Vec<Diagnostic>,
}

/// Unsaved texts of source files (the language server, #203): the loader reads these instead of the disk. The keys
/// are canonical paths (see `canonical`), so a file that is not on disk yet has a key of its own.
#[derive(Debug, Default, Clone)]
pub struct Overlay {
    files: BTreeMap<PathBuf, String>,
}

impl Overlay {
    /// Puts `text` in place of the file at `path`, which need not exist on disk.
    pub fn insert(&mut self, path: &Path, text: String) {
        self.files.insert(key_of(path), text);
    }

    /// Drops the text of `path`: the loader reads the disk again.
    pub fn remove(&mut self, path: &Path) {
        self.files.remove(&key_of(path));
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The unsaved text of `path`, if the overlay has one.
    pub fn get(&self, path: &Path) -> Option<&String> {
        self.files.get(&key_of(path))
    }

    /// The names of the `.kl` files of the overlay that lie directly in `dir`.
    fn names_in(&self, dir: &Path) -> Vec<String> {
        let Some(dir) = canonical(dir) else { return Vec::new() };
        self.files
            .keys()
            .filter(|key| key.parent() == Some(dir.as_path()))
            .filter_map(|key| key.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".kl"))
            .collect()
    }

    /// The names of the directories below `dir` that hold an overlay file, directly or further down.
    fn subdirs_in(&self, dir: &Path) -> Vec<String> {
        let Some(dir) = canonical(dir) else { return Vec::new() };
        let mut names = BTreeSet::new();
        for key in self.files.keys() {
            if let Ok(rest) = key.strip_prefix(&dir) {
                let mut parts = rest.components();
                if let (Some(Component::Normal(first)), Some(_)) = (parts.next(), parts.next()) {
                    names.insert(first.to_string_lossy().into_owned());
                }
            }
        }
        names.into_iter().collect()
    }

    /// Whether an overlay file lies below `dir`, which may not exist on disk.
    fn has_under(&self, dir: &Path) -> bool {
        match canonical(dir) {
            Some(dir) => self.files.keys().any(|key| key.starts_with(&dir) && *key != dir),
            None => false,
        }
    }
}

/// The key of `path` in an overlay: its canonical path, or the path as given if it has none.
fn key_of(path: &Path) -> PathBuf {
    canonical(path).unwrap_or_else(|| path.to_path_buf())
}

/// The canonical form of `path`, also for a file or directory that is not on disk yet: the canonical form of its
/// nearest existing ancestor, with the rest of the path joined on. `None` if no ancestor exists.
pub fn canonical(path: &Path) -> Option<PathBuf> {
    if let Ok(found) = fs::canonicalize(path) {
        return Some(found);
    }
    let name = path.file_name()?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    Some(canonical(parent)?.join(name))
}

struct Loader {
    packages: Vec<Package>,
    by_key: HashMap<String, usize>,
    unreadable: Vec<Diagnostic>,
    overlay: Overlay,
}

/// E0005 for a source file that could not be read: `reason` is "not valid UTF-8" or the I/O error.
fn unreadable_diag(file: &str, reason: &str) -> Diagnostic {
    Diagnostic {
        code: "E0005".into(),
        severity: Severity::Error,
        message: format!("cannot read source file: {reason}"),
        file: file.into(),
        span: span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    }
}

/// Reads a source file, which must be UTF-8, or takes its text from the overlay. The error is the reason for E0005.
fn read_source(path: &Path, overlay: &Overlay) -> Result<String, String> {
    if let Some(text) = overlay.get(path) {
        return Ok(text.clone());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "not valid UTF-8".to_string())
}

/// Joins display path pieces with `/`, skipping empty pieces.
pub(crate) fn join_display(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).map(|p| p.trim_end_matches('/')).collect::<Vec<_>>().join("/")
}

/// The `.kl` files directly in `dir` (on disk or in the overlay), sorted by name, with their text.
fn kl_files(dir: &Path, overlay: &Overlay) -> io::Result<Vec<(String, Result<String, String>)>> {
    let mut names: Vec<String> = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".kl") && entry.file_type()?.is_file() {
                names.push(name);
            }
        }
    }
    for name in overlay.names_in(dir) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|n| {
            let text = read_source(&dir.join(&n), overlay);
            (n, text)
        })
        .collect())
}

/// Normalises an import path to a relative path with `/` separators, without `.` pieces.
pub(crate) fn normal_path(path: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::ParentDir => parts.push("..".into()),
            _ => {}
        }
    }
    parts.join("/")
}

impl Loader {
    /// Adds a package for the directory `dir` (which has `.kl` files) unless it is already there.
    /// Returns its index, or `None` if the directory has no `.kl` files.
    fn add_dir(&mut self, dir: &Path, name: &str, root_dir: &Path, root_display: &str) -> io::Result<Option<usize>> {
        let real = canonical(dir).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such directory"))?;
        let key = real.to_string_lossy().into_owned();
        if let Some(&i) = self.by_key.get(&key) {
            return Ok(Some(i));
        }
        let texts = kl_files(dir, &self.overlay)?;
        if texts.is_empty() {
            return Ok(None);
        }
        let display_dir = join_display(&[root_display, name]);
        // A file that cannot be read is left out, and its package gets E0005 as a syntax error, so that the
        // package is not type-checked against a file it lacks.
        let mut files = Vec::new();
        let mut unreadable = Vec::new();
        for (n, text) in texts {
            let display = join_display(&[&display_dir, &n]);
            match text {
                Ok(text) => files.push(SourceFile { display, path: dir.join(&n), text }),
                Err(reason) => unreadable.push(unreadable_diag(&display, &reason)),
            }
        }
        let index = self.push(Package {
            name: name.to_string(),
            std: false,
            root_dir: root_dir.to_path_buf(),
            root_display: root_display.to_string(),
            files,
            asts: Vec::new(),
            node_count: 0,
            syntax: unreadable,
            edges: Vec::new(),
        });
        self.by_key.insert(key, index);
        Ok(Some(index))
    }

    /// Adds a package for a single file, which is a package of its own.
    fn add_file(&mut self, path: &Path, display: &str, text: String) -> io::Result<usize> {
        let key = canonical(path).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))?;
        let key = key.to_string_lossy().into_owned();
        let root_dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let root_display = match Path::new(display).parent() {
            Some(p) => p.to_string_lossy().into_owned(),
            None => String::new(),
        };
        let index = self.push(Package {
            name: String::new(),
            std: false,
            root_dir,
            root_display,
            files: vec![SourceFile { display: display.to_string(), path: path.to_path_buf(), text }],
            asts: Vec::new(),
            node_count: 0,
            syntax: Vec::new(),
            edges: Vec::new(),
        });
        self.by_key.insert(key, index);
        Ok(index)
    }

    /// Adds the embedded standard package `path`, if there is one.
    fn add_std(&mut self, path: &str) -> Option<usize> {
        let key = format!("std:{path}");
        if let Some(&i) = self.by_key.get(&key) {
            return Some(i);
        }
        let std = STD.iter().find(|p| p.path == path)?;
        let files = std
            .files
            .iter()
            .map(|(name, text)| SourceFile {
                display: format!("{path}/{name}"),
                path: PathBuf::new(),
                text: text.to_string(),
            })
            .collect();
        let index = self.push(Package {
            name: path.to_string(),
            std: true,
            root_dir: PathBuf::new(),
            root_display: String::new(),
            files,
            asts: Vec::new(),
            node_count: 0,
            syntax: Vec::new(),
            edges: Vec::new(),
        });
        self.by_key.insert(key, index);
        Some(index)
    }

    fn push(&mut self, package: Package) -> usize {
        self.packages.push(package);
        self.packages.len() - 1
    }

    /// Finds the package an import path names, as seen from package `from`.
    fn resolve(&mut self, from: usize, path: &str) -> io::Result<Option<usize>> {
        if path == kachel_std::PRELUDE_PATH {
            return Ok(None);
        }
        if path.starts_with("std/") || path.starts_with("kachel/") {
            return Ok(self.add_std(path));
        }
        if self.packages[from].std {
            // A standard package is embedded: a path relative to the working directory would be wrong.
            panic!(
                "internal error: std package `{}` imports `{path}`: std packages may only import std/... paths",
                self.packages[from].name
            );
        }
        let rel = normal_path(path);
        if rel.is_empty() {
            return Ok(None);
        }
        let root_dir = self.packages[from].root_dir.clone();
        let root_display = self.packages[from].root_display.clone();
        let dir = root_dir.join(&rel);
        if !dir.is_dir() && !self.overlay.has_under(&dir) {
            return Ok(None);
        }
        self.add_dir(&dir, &rel, &root_dir, &root_display)
    }

    /// The display path of the directory an import path names, for the note of E0207.
    fn import_display(&self, from: usize, path: &str) -> String {
        let package = &self.packages[from];
        join_display(&[&package.root_display, &normal_path(path)])
    }
}

/// Loads the packages of the arguments and of everything they import, parses their files, and
/// records the import edges. Syntax errors are kept in `Package::syntax`; checking is not done here. The texts
/// of `overlay` replace the disk texts of their files, and count as files that exist. A file that `parses` holds is not
/// parsed again.
pub fn load(args: &[Arg], std_roots: &[&str], overlay: &Overlay, parses: &mut Parses) -> io::Result<Loaded> {
    let mut loader =
        Loader { packages: Vec::new(), by_key: HashMap::new(), unreadable: Vec::new(), overlay: overlay.clone() };
    // The prelude comes first, so that it is checked before every package that uses it (SPEC 8).
    loader.add_std(kachel_std::PRELUDE_PATH);
    let mut roots = Vec::new();
    for path in std_roots {
        roots.extend(loader.add_std(path));
    }
    for arg in args {
        if arg.path.is_dir() {
            let display = arg.display.trim_end_matches('/').to_string();
            let root = loader.add_dir(&arg.path, "", &arg.path, &display)?.unwrap_or_else(|| {
                // A directory without `.kl` files is still a (empty) root.
                loader.push(Package {
                    name: String::new(),
                    std: false,
                    root_dir: arg.path.clone(),
                    root_display: display.clone(),
                    files: Vec::new(),
                    asts: Vec::new(),
                    node_count: 0,
                    syntax: Vec::new(),
                    edges: Vec::new(),
                })
            });
            roots.push(root);
            // Every directory below the root with `.kl` files is a package too.
            walk(&mut loader, &arg.path, "", &arg.path, &display)?;
        } else {
            match read_source(&arg.path, &loader.overlay) {
                Ok(text) => {
                    let index = loader.add_file(&arg.path, &arg.display, text)?;
                    roots.push(index);
                }
                Err(reason) => loader.unreadable.push(unreadable_diag(&arg.display, &reason)),
            }
        }
    }

    // Parse every package and resolve its imports. Packages found by an import are appended and
    // processed in turn. All packages that are found and not parsed yet are parsed at the same time.
    let mut next = 0;
    let mut parsed = 0;
    while next < loader.packages.len() {
        if next == parsed {
            parse_packages(&mut loader.packages[next..], parses);
            parsed = loader.packages.len();
        }
        if loader.packages[next].std {
            let package = loader.packages[next].name.clone();
            let items = item_names(&loader.packages[next]);
            let intrinsics: Vec<&str> = kachel_std::intrinsics_of(&package).map(|i| i.name).collect();
            check_std_names(&package, &items, &intrinsics);
        }
        let import_list: Vec<(usize, usize, String)> = loader.packages[next]
            .asts
            .iter()
            .enumerate()
            .flat_map(|(f, ast)| ast.imports.iter().enumerate().map(move |(d, imp)| (f, d, imp.path.clone())))
            .collect();
        for (file, decl, path) in import_list {
            let target = loader.resolve(next, &path)?;
            let unknown = target.is_none();
            let dir_display = if unknown { loader.import_display(next, &path) } else { String::new() };
            loader.packages[next].edges.push(Edge { file, decl, target, unknown, cyclic: false, dir_display });
        }
        next += 1;
    }
    parses.end_round();
    Ok(Loaded { packages: loader.packages, roots, unreadable: loader.unreadable })
}

/// The top-level names a package's Kachel files declare.
fn item_names(package: &Package) -> Vec<String> {
    let mut names = Vec::new();
    for ast in &package.asts {
        for item in &ast.items {
            match item {
                ast::Item::Fn(f) => names.push(f.name.name.clone()),
                ast::Item::Enum(_) | ast::Item::Alias(_) => {}
                ast::Item::Let(l) => {
                    if let ast::Pattern::Bind { name, .. } = &l.pattern {
                        names.push(name.name.clone());
                    }
                }
            }
        }
    }
    names
}

/// Panics if a standard package declares a name both as an intrinsic and as a Kachel item. That is a bug in
/// the standard library, not in user code, so it is not a diagnostic.
pub(crate) fn check_std_names(package: &str, items: &[String], intrinsics: &[&str]) {
    for name in intrinsics {
        if items.iter().any(|item| item == name) {
            panic!("internal error: {package} declares `{name}` both as an intrinsic and as a Kachel item");
        }
    }
}

/// The files that the last analysis parsed (ADR 0097): a file with the same path, text and first node id has the same
/// tree. A file that a round does not ask for is forgotten at its end.
#[derive(Default)]
pub struct Parses {
    kept: HashMap<String, Parse>,
    round: Mutex<HashMap<String, Parse>>,
}

/// The parse of one file: what it was made from, and what it gave.
#[derive(Clone)]
struct Parse {
    text: String,
    first: u32,
    ast: Arc<ast::File>,
    errors: Vec<Diagnostic>,
    after: u32,
}

impl Parses {
    fn parse(&self, file: &SourceFile, first: u32) -> Parse {
        let kept = self.kept.get(&file.display).filter(|kept| kept.first == first && kept.text == file.text).cloned();
        let parse = kept.unwrap_or_else(|| {
            let (ast, errors, after) = kachel_syntax::parse_from(&file.text, first);
            let errors = errors
                .into_iter()
                .map(|e| Diagnostic {
                    code: e.code.to_string(),
                    severity: Severity::Error,
                    message: e.message.clone(),
                    file: file.display.clone(),
                    span: span_of(&file.text, e.span.clone()),
                    labels: vec![],
                    notes: vec![],
                    fixes: vec![],
                })
                .collect();
            Parse { text: file.text.clone(), first, ast: Arc::new(ast), errors, after }
        });
        self.round.lock().unwrap_or_else(PoisonError::into_inner).insert(file.display.clone(), parse.clone());
        parse
    }

    fn end_round(&mut self) {
        self.kept = std::mem::take(self.round.get_mut().unwrap_or_else(PoisonError::into_inner));
    }
}

/// The most threads that parse, and the text that is worth a thread of its own: starting one takes about as long as parsing
/// a few kilobytes (#337).
const PARSE_THREADS: usize = 4;
const PARSE_SHARE: usize = 32 << 10;

/// The stack of a thread that parses: that of a main thread, since the parser recurses with the text.
const PARSE_STACK: usize = 8 << 20;

/// Parses `packages`, on several threads when there is enough text that the last round did not parse.
fn parse_packages(packages: &mut [Package], parses: &Parses) {
    let size = |package: &Package| -> usize {
        let new = |file: &&SourceFile| parses.kept.get(&file.display).is_none_or(|kept| kept.text != file.text);
        package.files.iter().filter(new).map(|file| file.text.len()).sum()
    };
    let text: usize = packages.iter().map(size).sum();
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(PARSE_THREADS)
        .min(packages.len())
        .min(text / PARSE_SHARE);
    if threads < 2 {
        for package in packages {
            parse_package(package, parses);
        }
        return;
    }
    // The largest package first, so that no thread starts it when the others have finished.
    let mut open: Vec<&mut Package> = packages.iter_mut().collect();
    open.sort_by_key(|package| size(package));
    let open = Mutex::new(open);
    let work = || loop {
        let package = open.lock().unwrap_or_else(PoisonError::into_inner).pop();
        match package {
            Some(package) => parse_package(package, parses),
            None => return,
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..threads {
            std::thread::Builder::new()
                .stack_size(PARSE_STACK)
                .spawn_scoped(scope, work)
                .expect("a thread of the analysis starts");
        }
    });
}

/// Parses the files of a package with one id space, and keeps the syntax errors.
fn parse_package(package: &mut Package, parses: &Parses) {
    let mut next_id = 0u32;
    for file in &package.files {
        let parse = parses.parse(file, next_id);
        next_id = parse.after;
        package.syntax.extend(parse.errors);
        package.asts.push(parse.ast);
    }
    package.node_count = next_id as usize;
}

/// Adds the packages in the subdirectories of `dir` (recursively, sorted, hidden ones skipped). A directory that
/// is only in the overlay counts too.
fn walk(loader: &mut Loader, dir: &Path, rel: &str, root_dir: &Path, root_display: &str) -> io::Result<()> {
    let mut subdirs: BTreeSet<String> = BTreeSet::new();
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir() && !name.starts_with('.') {
                subdirs.insert(name);
            }
        }
    }
    for name in loader.overlay.subdirs_in(dir) {
        if !name.starts_with('.') {
            subdirs.insert(name);
        }
    }
    for sub in subdirs {
        let path = dir.join(&sub);
        let sub_rel = if rel.is_empty() { sub.clone() } else { format!("{rel}/{sub}") };
        loader.add_dir(&path, &sub_rel, root_dir, root_display)?;
        walk(loader, &path, &sub_rel, root_dir, root_display)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loader_with_std_package() -> Loader {
        let mut loader = Loader {
            packages: Vec::new(),
            by_key: HashMap::new(),
            unreadable: Vec::new(),
            overlay: Overlay::default(),
        };
        loader.push(Package {
            name: "std/math".into(),
            std: true,
            root_dir: PathBuf::new(),
            root_display: String::new(),
            files: Vec::new(),
            asts: Vec::new(),
            node_count: 0,
            syntax: Vec::new(),
            edges: Vec::new(),
        });
        loader
    }

    #[test]
    #[should_panic(expected = "std packages may only import")]
    fn std_package_importing_outside_std_is_an_internal_error() {
        let mut loader = loader_with_std_package();
        let _ = loader.resolve(0, "geo/shapes");
    }

    #[test]
    fn std_package_import_of_std_resolves_to_the_embedded_package() {
        let mut loader = loader_with_std_package();
        let target = loader.resolve(0, "std/math").expect("no io error");
        assert!(target.is_some(), "std/math is embedded");
    }

    #[test]
    #[should_panic(expected = "both as an intrinsic and as a Kachel item")]
    fn intrinsic_and_item_with_the_same_name_are_rejected() {
        check_std_names("std/math", &["sqrt".to_string()], &["sqrt"]);
    }

    #[test]
    fn intrinsic_with_a_fresh_name_is_accepted() {
        check_std_names("std/math", &["pi".to_string()], &["sqrt"]);
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    /// A fresh directory under the temporary directory (`dev.sh` points it into the checkout), removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("kachel-overlay-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("temp dir");
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn arg_for(path: &Path) -> Arg {
        Arg { display: path.display().to_string(), path: path.to_path_buf() }
    }

    /// The text the loader holds for the file that is reported as `display`, if any package has it.
    fn text_of(loaded: &Loaded, display: &str) -> Option<String> {
        loaded.packages.iter().flat_map(|p| p.files.iter()).find(|f| f.display == display).map(|f| f.text.clone())
    }

    fn has_file(loaded: &Loaded, display: &str) -> bool {
        text_of(loaded, display).is_some()
    }

    #[test]
    fn replaced_text_is_read_from_the_overlay() {
        let dir = TempDir::new("replaced");
        fs::write(dir.0.join("main.kl"), "let x = 1\n").unwrap();
        let mut overlay = Overlay::default();
        overlay.insert(&dir.0.join("main.kl"), "let x = 2\n".into());
        let loaded = load(&[arg_for(&dir.0)], &[], &overlay, &mut Parses::default()).expect("load");
        let shown = format!("{}/main.kl", dir.0.display());
        assert_eq!(text_of(&loaded, &shown).as_deref(), Some("let x = 2\n"));
        assert_eq!(fs::read_to_string(dir.0.join("main.kl")).unwrap(), "let x = 1\n", "the disk is not changed");
    }

    #[test]
    fn new_file_joins_the_package_of_its_directory() {
        let dir = TempDir::new("new-file");
        fs::write(dir.0.join("main.kl"), "let x = 1\n").unwrap();
        let mut overlay = Overlay::default();
        overlay.insert(&dir.0.join("extra.kl"), "let y = 2\n".into());
        let loaded = load(&[arg_for(&dir.0)], &[], &overlay, &mut Parses::default()).expect("load");
        let root = &loaded.packages[loaded.roots[0]];
        let names: Vec<&str> = root.files.iter().map(|f| f.display.as_str()).collect();
        assert_eq!(names.len(), 2, "the unsaved file is a file of the package: {names:?}");
        assert!(has_file(&loaded, &format!("{}/extra.kl", dir.0.display())));
    }

    #[test]
    fn new_file_in_a_directory_without_kl_files_makes_a_package() {
        let dir = TempDir::new("new-package");
        fs::write(dir.0.join("main.kl"), "let x = 1\n").unwrap();
        let mut overlay = Overlay::default();
        overlay.insert(&dir.0.join("geo").join("shapes.kl"), "let s = 3\n".into());
        let loaded = load(&[arg_for(&dir.0)], &[], &overlay, &mut Parses::default()).expect("load");
        let shown = format!("{}/geo/shapes.kl", dir.0.display());
        assert!(has_file(&loaded, &shown), "a package for the directory `geo` that is only in the overlay");
        let geo = loaded.packages.iter().find(|p| p.name == "geo").expect("package geo");
        assert_eq!(geo.files.len(), 1);
    }

    #[test]
    fn file_argument_that_exists_only_in_the_overlay_is_loaded() {
        let dir = TempDir::new("file-argument");
        let path = dir.0.join("solo.kl");
        let mut overlay = Overlay::default();
        overlay.insert(&path, "let z = 4\n".into());
        let loaded = load(&[arg_for(&path)], &[], &overlay, &mut Parses::default()).expect("load");
        assert_eq!(text_of(&loaded, &path.display().to_string()).as_deref(), Some("let z = 4\n"));
    }

    #[test]
    fn canonical_of_a_missing_file_is_its_directory_plus_its_name() {
        let dir = TempDir::new("canonical");
        let missing = dir.0.join("not-yet.kl");
        let expected = fs::canonicalize(&dir.0).unwrap().join("not-yet.kl");
        assert_eq!(canonical(&missing), Some(expected));
    }

    #[test]
    fn removing_an_overlay_file_gives_the_disk_text_again() {
        let dir = TempDir::new("remove");
        fs::write(dir.0.join("main.kl"), "let x = 1\n").unwrap();
        let mut overlay = Overlay::default();
        overlay.insert(&dir.0.join("main.kl"), "let x = 2\n".into());
        overlay.remove(&dir.0.join("main.kl"));
        assert!(overlay.is_empty());
        let loaded = load(&[arg_for(&dir.0)], &[], &overlay, &mut Parses::default()).expect("load");
        assert_eq!(text_of(&loaded, &format!("{}/main.kl", dir.0.display())).as_deref(), Some("let x = 1\n"));
    }
}
