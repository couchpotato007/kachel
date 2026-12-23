//! The system fonts of a run (M7-14, ADR 0079): the font directories of fontconfig's configuration, read without
//! linking fontconfig, or the directories that `KACHEL_FONT_DIRS` names. A headless run has the second only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use fontconfig_parser::{ConfigPart, DirPrefix};

use crate::coverage::{self, Coverage};
use crate::Catalogue;

/// Whether a run may look at the fonts of the machine it runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// A display run and the checker: the directories of fontconfig, unless `KACHEL_FONT_DIRS` replaces them.
    Machine,
    /// A headless run, `kachel render` and every fake clock: `KACHEL_FONT_DIRS` only, so the pictures do not depend on
    /// the fonts of the machine.
    Headless,
}

/// The variable that replaces the system font directories with a list separated by `:`.
pub const FONT_DIRS_VARIABLE: &str = "KACHEL_FONT_DIRS";

/// The configuration that lists the font directories when `FONTCONFIG_FILE` does not name one.
const DEFAULT_CONFIG: &str = "/etc/fonts/fonts.conf";

/// The directories a machine without a configuration file has (the usual places of fonts).
const USUAL_DIRS: [&str; 3] = ["/usr/share/fonts", "~/.local/share/fonts", "/run/current-system/sw/share/X11/fonts"];

/// The directories of the system fonts for `policy`. `env` reads a variable. With `KACHEL_FONT_DIRS` set, its
/// directories are the only ones under either policy. Otherwise a headless run has none, and a machine run reads the
/// configuration `FONTCONFIG_FILE` names, or `/etc/fonts/fonts.conf`; without that file it uses the usual directories.
pub fn system_dirs(env: impl Fn(&str) -> Option<String>, policy: Policy) -> Vec<PathBuf> {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(value) = env(FONT_DIRS_VARIABLE) {
        return value.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from).collect();
    }
    if policy == Policy::Headless {
        return Vec::new();
    }
    let home = set("HOME").map(PathBuf::from);
    let config = set("FONTCONFIG_FILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG));
    if config.is_file() {
        let mut dirs = Vec::new();
        let Ok(text) = std::fs::read_to_string(&config) else { return dirs };
        let base = config.parent().unwrap_or(Path::new("/")).to_path_buf();
        read_config(&text, &base, &env, &home, &mut dirs, 0);
        return dirs;
    }
    USUAL_DIRS.iter().map(|dir| expand(dir, &home)).collect()
}

/// The directories of one configuration text, in order, with the files it includes (fontconfig's `<dir>`, `<include>`
/// and `<reset-dirs>`). `base` is the directory of the file, which relative paths are taken from. A file that does not
/// parse gives no directories, and a missing include is skipped.
fn read_config(
    text: &str,
    base: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    home: &Option<PathBuf>,
    dirs: &mut Vec<PathBuf>,
    depth: u32,
) {
    // A configuration includes files; a cycle of includes stops at a fixed depth.
    if depth > 16 {
        return;
    }
    let Ok(parts) = fontconfig_parser::parse_config_parts(text) else { return };
    for part in parts {
        match part {
            ConfigPart::Dir(dir) => {
                dirs.push(expand_prefixed(dir.prefix, &dir.path, base, env, home, "XDG_DATA_HOME", ".local/share"))
            }
            ConfigPart::ResetDirs => dirs.clear(),
            ConfigPart::Include(include) => {
                let path =
                    expand_prefixed(include.prefix, &include.path, base, env, home, "XDG_CONFIG_HOME", ".config");
                if path.is_dir() {
                    let mut files: Vec<PathBuf> = match std::fs::read_dir(&path) {
                        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
                        Err(_) => Vec::new(),
                    };
                    // A directory include reads the files whose names start with a digit and end with `.conf`, in
                    // order.
                    files.retain(|file| {
                        file.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                            name.starts_with(|c: char| c.is_ascii_digit()) && name.ends_with(".conf")
                        })
                    });
                    files.sort();
                    for file in files {
                        if let Ok(text) = std::fs::read_to_string(&file) {
                            let base = file.parent().unwrap_or(Path::new("/")).to_path_buf();
                            read_config(&text, &base, env, home, dirs, depth + 1);
                        }
                    }
                } else if let Ok(text) = std::fs::read_to_string(&path) {
                    let base = path.parent().unwrap_or(Path::new("/")).to_path_buf();
                    read_config(&text, &base, env, home, dirs, depth + 1);
                }
            }
            _ => {}
        }
    }
}

/// A path of a configuration with its prefix: `xdg` is the XDG base directory (`variable`, or `fallback` under the home
/// directory), `cwd` the working directory, and a relative path (no prefix) the directory of the file.
fn expand_prefixed(
    prefix: DirPrefix,
    path: &str,
    base: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    home: &Option<PathBuf>,
    variable: &str,
    fallback: &str,
) -> PathBuf {
    let path = expand(path, home);
    match prefix {
        DirPrefix::Xdg if path.is_relative() => {
            let base_dir = env(variable)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| home.as_ref().map(|home| home.join(fallback)))
                .unwrap_or_else(|| PathBuf::from("/"));
            base_dir.join(path)
        }
        DirPrefix::Cwd if path.is_relative() => std::env::current_dir().unwrap_or_default().join(path),
        _ if path.is_relative() => base.join(path),
        _ => path,
    }
}

/// `path` with a leading `~` replaced by the home directory.
fn expand(path: &str, home: &Option<PathBuf>) -> PathBuf {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(path),
    }
}

/// The system fonts of one run: the directories of `system_dirs`. Their catalogue and the coverage of each face are
/// read when a name or a missing character first needs them, and kept for the life of the process: a system with the
/// same directories (a hot reload makes one) shares them, and reads nothing again (M7-14).
#[derive(Debug)]
pub struct System {
    dirs: Vec<PathBuf>,
    shared: Arc<Shared>,
}

/// The catalogue and the coverages of one list of directories.
#[derive(Debug, Default)]
struct Shared {
    catalogue: OnceLock<Catalogue>,
    /// The indices of the upright faces of the catalogue: the faces a fallback may draw, in the catalogue's order.
    fallbacks: OnceLock<Vec<usize>>,
    /// The coverage of each face of the catalogue, read when a fallback first asks for it.
    coverage: OnceLock<Vec<OnceLock<Option<Arc<Coverage>>>>>,
}

/// The shared parts of every list of directories read in this process, by the list.
static SHARED: Mutex<BTreeMap<Vec<PathBuf>, Arc<Shared>>> = Mutex::new(BTreeMap::new());

impl Default for System {
    fn default() -> System {
        System::none()
    }
}

impl System {
    /// The system fonts of `dirs`.
    pub fn new(dirs: Vec<PathBuf>) -> System {
        let mut shared = SHARED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = shared.entry(dirs.clone()).or_default().clone();
        System { dirs, shared: entry }
    }

    /// No system fonts at all.
    pub fn none() -> System {
        System::new(Vec::new())
    }

    /// The directories this run reads.
    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    /// Whether the catalogue has been read: a run that draws only covered characters never reads it (M7-14).
    pub fn is_read(&self) -> bool {
        self.shared.catalogue.get().is_some()
    }

    /// The catalogue of the directories, read on the first call (`Catalogue::from_dirs`).
    pub fn catalogue(&self) -> &Catalogue {
        self.shared.catalogue.get_or_init(|| Catalogue::from_dirs(&self.dirs))
    }

    /// The indices into the catalogue's faces of the faces a fallback may draw: the upright ones, in the catalogue's
    /// order.
    pub fn fallbacks(&self) -> &[usize] {
        self.shared.fallbacks.get_or_init(|| {
            self.catalogue().faces().iter().enumerate().filter(|(_, face)| !face.italic).map(|(i, _)| i).collect()
        })
    }

    /// The coverage of the face `index` of the catalogue, read on the first call; `None` when its file cannot be read.
    pub fn coverage(&self, index: usize) -> Option<Arc<Coverage>> {
        let faces = self.catalogue().faces();
        let slots = self.shared.coverage.get_or_init(|| faces.iter().map(|_| OnceLock::new()).collect());
        slots.get(index)?.get_or_init(|| faces.get(index).and_then(coverage::of_face)).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A directory of this test's own under the temp directory, emptied first.
    fn scratch(test: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("kachel-system-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// An environment of the given variables.
    fn env(vars: &[(&str, String)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        move |name: &str| map.get(name).cloned()
    }

    /// A fontconfig file at `root/fonts.conf` with a `conf.d` directory that it includes; returns the file.
    fn config(root: &std::path::Path) -> PathBuf {
        std::fs::create_dir_all(root.join("conf.d")).unwrap();
        std::fs::write(
            root.join("conf.d/10-extra.conf"),
            "<?xml version=\"1.0\"?>\n<fontconfig><dir>/opt/extra-fonts</dir></fontconfig>\n",
        )
        .unwrap();
        let file = root.join("fonts.conf");
        std::fs::write(
            &file,
            concat!(
                "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n",
                "  <!-- a comment with <dir>not-a-dir</dir> in it -->\n",
                "  <dir>fonts-here</dir>\n",
                "  <dir prefix=\"xdg\">fonts</dir>\n",
                "  <dir>~/home-fonts</dir>\n",
                "  <include ignore_missing=\"yes\">conf.d</include>\n",
                "  <include ignore_missing=\"yes\">missing.conf</include>\n",
                "</fontconfig>\n",
            ),
        )
        .unwrap();
        file
    }

    #[test]
    fn the_directories_of_the_fontconfig_file_are_read_with_their_includes_and_prefixes() {
        let root = scratch("config");
        let file = config(&root);
        let dirs = system_dirs(
            env(&[
                ("FONTCONFIG_FILE", file.display().to_string()),
                ("XDG_DATA_HOME", root.join("data").display().to_string()),
                ("HOME", root.join("home").display().to_string()),
            ]),
            Policy::Machine,
        );
        assert_eq!(
            dirs,
            vec![
                root.join("fonts-here"),
                root.join("data/fonts"),
                root.join("home/home-fonts"),
                PathBuf::from("/opt/extra-fonts"),
            ],
            "in the order of the file; a comment is not a directory, a missing include is skipped"
        );
    }

    #[test]
    fn kachel_font_dirs_replaces_every_other_directory_under_both_policies() {
        let vars = [("KACHEL_FONT_DIRS", "/test/a:/test/b".to_string()), ("FONTCONFIG_FILE", "/nonexistent".into())];
        for policy in [Policy::Machine, Policy::Headless] {
            assert_eq!(
                system_dirs(env(&vars), policy),
                vec![PathBuf::from("/test/a"), PathBuf::from("/test/b")],
                "{policy:?}: the variable's directories, in order"
            );
        }
    }

    #[test]
    fn a_headless_run_reads_no_system_directory_without_the_variable() {
        let root = scratch("headless");
        let file = config(&root);
        let vars = [("FONTCONFIG_FILE", file.display().to_string()), ("HOME", root.display().to_string())];
        assert!(system_dirs(env(&vars), Policy::Headless).is_empty(), "the machine's fonts are not used headless");
        assert!(
            !system_dirs(env(&vars), Policy::Machine).is_empty(),
            "the same machine has directories for a display run"
        );
    }

    #[test]
    fn without_a_configuration_file_the_usual_directories_are_used() {
        let root = scratch("usual");
        let vars = [("FONTCONFIG_FILE", root.join("absent.conf").display().to_string()), ("HOME", "/home/test".into())];
        assert_eq!(
            system_dirs(env(&vars), Policy::Machine),
            vec![
                PathBuf::from("/usr/share/fonts"),
                PathBuf::from("/home/test/.local/share/fonts"),
                PathBuf::from("/run/current-system/sw/share/X11/fonts"),
            ]
        );
    }

    /// Two systems of the same directories share one catalogue and one set of coverages: a hot reload makes a new
    /// system and reads nothing again (M7-14).
    #[test]
    fn two_systems_of_the_same_directories_share_one_catalogue() {
        let dir = scratch("share");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts/KachelSans-Regular.ttf"),
            dir.join("KachelSans-Regular.ttf"),
        )
        .unwrap();
        let first = System::new(vec![dir.clone()]);
        let second = System::new(vec![dir]);
        assert!(!second.is_read());
        first.catalogue();
        assert!(second.is_read(), "the second system finds the catalogue of the first one");
        assert!(std::ptr::eq(first.catalogue(), second.catalogue()), "one catalogue for the directories");
        let other = System::new(vec![scratch("share-other")]);
        assert!(!std::ptr::eq(first.catalogue(), other.catalogue()), "other directories have their own");
    }
}
