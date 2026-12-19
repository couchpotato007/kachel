//! Loading packages (ADR 0007): which files a command line names, which directories are packages,
//! and which packages the imports reach. A package is a directory whose `.kl` files share one namespace.
//! A single file given on the command line is a package of its own.

use kachel_diag::{span_of, Diagnostic, Severity};
use kachel_std::PACKAGES as STD;
use kachel_syntax::ast;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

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
    pub asts: Vec<ast::File>,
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

struct Loader {
    packages: Vec<Package>,
    by_key: HashMap<String, usize>,
    unreadable: Vec<Diagnostic>,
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

/// Reads a source file, which must be UTF-8. The error is the reason for E0005.
fn read_source(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "not valid UTF-8".to_string())
}

/// Joins display path pieces with `/`, skipping empty pieces.
fn join_display(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| p.trim_end_matches('/'))
        .collect::<Vec<_>>()
        .join("/")
}

/// The `.kl` files directly in `dir`, sorted by name, with their text.
fn kl_files(dir: &Path) -> io::Result<Vec<(String, Result<String, String>)>> {
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".kl") && entry.file_type()?.is_file() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|n| {
            let text = read_source(&dir.join(&n));
            (n, text)
        })
        .collect())
}

/// Normalises an import path to a relative path with `/` separators, without `.` pieces.
fn normal_path(path: &str) -> String {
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
    fn add_dir(
        &mut self,
        dir: &Path,
        name: &str,
        root_dir: &Path,
        root_display: &str,
    ) -> io::Result<Option<usize>> {
        let canonical = fs::canonicalize(dir)?;
        let key = canonical.to_string_lossy().into_owned();
        if let Some(&i) = self.by_key.get(&key) {
            return Ok(Some(i));
        }
        let texts = kl_files(dir)?;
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
                Ok(text) => files.push(SourceFile {
                    display,
                    path: dir.join(&n),
                    text,
                }),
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
        let key = fs::canonicalize(path)?.to_string_lossy().into_owned();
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
            files: vec![SourceFile {
                display: display.to_string(),
                path: path.to_path_buf(),
                text,
            }],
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
        if !dir.is_dir() {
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
/// records the import edges. Syntax errors are kept in `Package::syntax`; checking is not done here.
pub fn load(args: &[Arg], std_roots: &[&str]) -> io::Result<Loaded> {
    let mut loader = Loader {
        packages: Vec::new(),
        by_key: HashMap::new(),
        unreadable: Vec::new(),
    };
    // The prelude comes first, so that it is checked before every package that uses it (SPEC 8).
    loader.add_std(kachel_std::PRELUDE_PATH);
    let mut roots = Vec::new();
    for path in std_roots {
        roots.extend(loader.add_std(path));
    }
    for arg in args {
        if arg.path.is_dir() {
            let display = arg.display.trim_end_matches('/').to_string();
            let root = loader
                .add_dir(&arg.path, "", &arg.path, &display)?
                .unwrap_or_else(|| {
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
            match read_source(&arg.path) {
                Ok(text) => {
                    let index = loader.add_file(&arg.path, &arg.display, text)?;
                    roots.push(index);
                }
                Err(reason) => loader.unreadable.push(unreadable_diag(&arg.display, &reason)),
            }
        }
    }

    // Parse every package and resolve its imports. Packages found by an import are appended and
    // processed in turn.
    let mut next = 0;
    while next < loader.packages.len() {
        parse_package(&mut loader.packages[next]);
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
            .flat_map(|(f, ast)| {
                ast.imports
                    .iter()
                    .enumerate()
                    .map(move |(d, imp)| (f, d, imp.path.clone()))
            })
            .collect();
        for (file, decl, path) in import_list {
            let target = loader.resolve(next, &path)?;
            let unknown = target.is_none();
            let dir_display = if unknown {
                loader.import_display(next, &path)
            } else {
                String::new()
            };
            loader.packages[next].edges.push(Edge {
                file,
                decl,
                target,
                unknown,
                cyclic: false,
                dir_display,
            });
        }
        next += 1;
    }
    Ok(Loaded {
        packages: loader.packages,
        roots,
        unreadable: loader.unreadable,
    })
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

/// Parses the files of a package with one id space, and keeps the syntax errors.
fn parse_package(package: &mut Package) {
    let mut next_id = 0u32;
    for file in &package.files {
        let (ast, errors, after) = kachel_syntax::parse_from(&file.text, next_id);
        next_id = after;
        for e in errors {
            package.syntax.push(Diagnostic {
                code: e.code.to_string(),
                severity: Severity::Error,
                message: e.message.clone(),
                file: file.display.clone(),
                span: span_of(&file.text, e.span.clone()),
                labels: vec![],
                notes: vec![],
                fixes: vec![],
            });
        }
        package.asts.push(ast);
    }
    package.node_count = next_id as usize;
}

/// Adds the packages in the subdirectories of `dir` (recursively, sorted, hidden ones skipped).
fn walk(loader: &mut Loader, dir: &Path, rel: &str, root_dir: &Path, root_display: &str) -> io::Result<()> {
    let mut subdirs: Vec<String> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type()?.is_dir() && !name.starts_with('.') {
            subdirs.push(name);
        }
    }
    subdirs.sort();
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
