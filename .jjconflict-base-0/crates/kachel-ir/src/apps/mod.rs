//! The installed programs of `kachel/apps` (ADR 0112): the reading of the desktop entries of the data directories, the
//! rules that list them, and the plan of a start. `read_all` reads the directories it is given through a `Disk`, which
//! counts the calls in the tests; the thread that keeps the list up to date is in `thread`.

pub mod desktop;
pub mod thread;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use desktop::{Desktop, Locale, Plan};

/// The variable that names the `applications` directories of a headless run (or of a test): a list separated by `:`,
/// each entry one directory that is read, and it replaces all others.
pub const APP_DIRS_VARIABLE: &str = "KACHEL_APP_DIRS";

/// How deep the subdirectories of an `applications` directory are read.
pub const MAX_DEPTH: usize = 8;

/// The kind of a directory entry, as the directory gives it (no `stat` for a file or a directory).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
    Other,
}

/// The file system, as the reading needs it. A missing directory is `None` from `read_dir`.
pub trait Disk {
    /// The entries of a directory, by name, in any order.
    fn read_dir(&mut self, dir: &Path) -> Option<Vec<(OsString, Kind)>>;
    /// Whether a path, a link followed, is a directory.
    fn is_dir(&mut self, path: &Path) -> bool;
    /// The bytes of a regular file, at most `desktop::MAX_FILE` + 1 of them; `None` for what is not a regular file.
    fn read_file(&mut self, path: &Path) -> Option<Vec<u8>>;
    /// Whether a path is a regular file that can be executed.
    fn is_executable(&mut self, path: &Path) -> bool;
    /// The real path of a directory, with every link followed; `None` when it does not exist.
    fn canonical(&mut self, path: &Path) -> Option<PathBuf>;
}

/// The real file system. A file is opened without blocking, so that a pipe that a link names is not waited for.
pub struct RealDisk;

impl Disk for RealDisk {
    fn read_dir(&mut self, dir: &Path) -> Option<Vec<(OsString, Kind)>> {
        let entries = std::fs::read_dir(dir).ok()?;
        Some(
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| {
                    let kind = entry.file_type().ok()?;
                    let kind = if kind.is_file() {
                        Kind::File
                    } else if kind.is_dir() {
                        Kind::Dir
                    } else if kind.is_symlink() {
                        Kind::Link
                    } else {
                        Kind::Other
                    };
                    Some((entry.file_name(), kind))
                })
                .collect(),
        )
    }

    fn is_dir(&mut self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.is_dir())
    }

    fn read_file(&mut self, path: &Path) -> Option<Vec<u8>> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(desktop::MAX_FILE as u64 + 1).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    fn is_executable(&mut self, path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    fn canonical(&mut self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }
}

/// What a reading uses: the directories (first wins), the search path of `TryExec`, the desktops of the session and
/// the languages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Config {
    pub dirs: Vec<PathBuf>,
    pub path: Vec<PathBuf>,
    pub desktops: Vec<String>,
    pub locale: Locale,
}

impl Config {
    /// The configuration of the variables of the run: `KACHEL_APP_DIRS` replaces the directories of the user and the
    /// system; a headless run has no other directories. `PATH` and `XDG_CURRENT_DESKTOP` are read as they are.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>, home: Option<PathBuf>, headless: bool) -> Config {
        let dirs = match var(APP_DIRS_VARIABLE) {
            Some(value) => value.split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect(),
            None if headless => Vec::new(),
            None => dirs_of(&var, home.as_ref()),
        };
        let path = var("PATH").unwrap_or_default().split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect();
        let desktops = var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .filter(|d| !d.is_empty())
            .map(str::to_string)
            .collect();
        Config { dirs, path, desktops, locale: Locale::from_vars(&var) }
    }
}

/// The `applications` directories of the user and the system: `$XDG_DATA_HOME/applications` (default `~/.local/share`),
/// then each data directory of `$XDG_DATA_DIRS` with `applications`; a repeated one is dropped.
pub fn dirs_of(var: &impl Fn(&str) -> Option<String>, home: Option<&PathBuf>) -> Vec<PathBuf> {
    let (data_home, data_dirs) = crate::icons::data_dirs(var, home);
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in data_home.into_iter().chain(data_dirs).map(|d| d.join("applications")) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// What a reading found: the listed programs (sorted, see `listed`) and the directories that were read, so that their
/// changes can be watched.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reading {
    pub listed: Vec<Desktop>,
    pub dirs: Vec<PathBuf>,
}

/// Reads the directories of `config` and lists the programs.
pub fn read(disk: &mut dyn Disk, config: &Config) -> Reading {
    let mut found = Vec::new();
    let mut ids = HashSet::new();
    let mut dirs = Vec::new();
    let mut chain = Vec::new();
    for dir in &config.dirs {
        walk(disk, dir, "", 0, &mut found, &mut ids, &mut dirs, &mut chain, &config.locale);
    }
    let mut cache = HashMap::new();
    let mut listed: Vec<Desktop> = found
        .into_iter()
        .filter(|d| desktop::visible(d, &config.desktops, &mut |p| try_found(disk, &mut cache, p, &config.path)))
        .collect();
    listed.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    Reading { listed, dirs }
}

/// The desktop entries of the directories, one per id: the first file of an id counts, also when it hides the program.
/// A file that cannot be parsed does not count. Ids are sorted in the order of the directories and their names.
#[cfg(test)]
pub fn winners(disk: &mut dyn Disk, config: &Config) -> Vec<Desktop> {
    let mut found = Vec::new();
    let mut ids = HashSet::new();
    let mut dirs = Vec::new();
    let mut chain = Vec::new();
    for dir in &config.dirs {
        walk(disk, dir, "", 0, &mut found, &mut ids, &mut dirs, &mut chain, &config.locale);
    }
    found
}

#[allow(clippy::too_many_arguments)]
fn walk(
    disk: &mut dyn Disk,
    dir: &Path,
    prefix: &str,
    depth: usize,
    found: &mut Vec<Desktop>,
    ids: &mut HashSet<String>,
    dirs: &mut Vec<PathBuf>,
    chain: &mut Vec<PathBuf>,
    locale: &Locale,
) {
    // A directory is read once per chain of directories: a link to one of its ancestors (a cycle) is not followed.
    let Some(mut entries) = disk.read_dir(dir) else {
        return;
    };
    let Some(real) = disk.canonical(dir) else {
        return;
    };
    if chain.contains(&real) {
        return;
    }
    dirs.push(dir.to_path_buf());
    chain.push(real);
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, kind) in entries {
        let text = name.to_string_lossy().into_owned();
        let path = dir.join(&name);
        if let Some(stem) = text.strip_suffix(".desktop") {
            if !matches!(kind, Kind::File | Kind::Link) {
                continue;
            }
            let id = format!("{prefix}{stem}");
            if ids.contains(&id) {
                continue;
            }
            let Some(bytes) = disk.read_file(&path) else {
                continue;
            };
            if let Some(desktop) = desktop::parse(&bytes, &id, &path.to_string_lossy(), locale) {
                ids.insert(id);
                found.push(desktop);
            }
            continue;
        }
        let is_dir = match kind {
            Kind::Dir => true,
            Kind::Link => disk.is_dir(&path),
            _ => false,
        };
        if is_dir && depth < MAX_DEPTH {
            walk(disk, &path, &format!("{prefix}{text}-"), depth + 1, found, ids, dirs, chain, locale);
        }
    }
    chain.pop();
}

/// Whether a program of the search path or an absolute `TryExec` is found. Each name is looked up once per reading:
/// `cache` keeps the answers.
fn try_found(disk: &mut dyn Disk, cache: &mut HashMap<String, bool>, program: &str, path: &[PathBuf]) -> bool {
    if let Some(found) = cache.get(program) {
        return *found;
    }
    let found = if program.starts_with('/') {
        disk.is_executable(Path::new(program))
    } else {
        path.iter().any(|dir| disk.is_executable(&dir.join(program)))
    };
    cache.insert(program.to_string(), found);
    found
}

/// The programs to show, sorted by lowercase name, then id: the winners that are listed (`desktop::visible`).
#[cfg(test)]
pub fn listed(disk: &mut dyn Disk, config: &Config) -> Vec<Desktop> {
    read(disk, config).listed
}

/// The plan of starting the listed program `id` (or its action `action`, `""` for none). An id that is not listed is
/// an error; `is_dir` tells whether a `Path` exists.
pub fn plan_for(
    shown: &[Desktop],
    id: &str,
    action: &str,
    terminal: &[String],
    is_dir: &dyn Fn(&str) -> bool,
) -> Result<Plan, String> {
    let Some(found) = shown.iter().find(|d| d.id == id) else {
        return Err(format!("no program with the id `{id}` is listed"));
    };
    desktop::plan(found, action, terminal, is_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A file system of maps, counting its calls.
    #[derive(Default)]
    struct FakeDisk {
        dirs: BTreeMap<PathBuf, Vec<(OsString, Kind)>>,
        files: BTreeMap<PathBuf, Vec<u8>>,
        executables: BTreeSet<PathBuf>,
        links_to_dirs: BTreeSet<PathBuf>,
        /// A link (a directory or a file) and its target: every path under the link is read under the target.
        links: BTreeMap<PathBuf, PathBuf>,
        calls: Calls,
    }

    #[derive(Default, Debug, PartialEq, Eq)]
    struct Calls {
        read_dir: usize,
        read_file: usize,
        is_dir: usize,
        executable: usize,
    }

    impl FakeDisk {
        fn dir(&mut self, path: &str, entries: &[(&str, Kind)]) {
            let list = entries.iter().map(|(n, k)| (OsString::from(n), *k)).collect();
            self.dirs.insert(PathBuf::from(path), list);
        }
        fn file(&mut self, path: &str, text: &str) {
            self.files.insert(PathBuf::from(path), text.as_bytes().to_vec());
        }
        /// A directory link: `path` is read as `target`, and it is a directory for `is_dir`.
        fn link(&mut self, path: &str, target: &str) {
            self.links.insert(PathBuf::from(path), PathBuf::from(target));
            self.links_to_dirs.insert(PathBuf::from(path));
        }
        /// The path with every link on it followed (a link to a link too, up to a bound).
        fn resolve(&self, path: &Path) -> PathBuf {
            let mut path = path.to_path_buf();
            for _ in 0..32 {
                let next = self
                    .links
                    .iter()
                    .filter(|(link, _)| path.starts_with(link))
                    .max_by_key(|(link, _)| link.components().count())
                    .map(|(link, target)| target.join(path.strip_prefix(link).unwrap()));
                match next {
                    Some(next) => path = next,
                    None => break,
                }
            }
            path
        }
    }

    impl Disk for FakeDisk {
        fn read_dir(&mut self, dir: &Path) -> Option<Vec<(OsString, Kind)>> {
            self.calls.read_dir += 1;
            self.dirs.get(&self.resolve(dir)).cloned()
        }
        fn is_dir(&mut self, path: &Path) -> bool {
            self.calls.is_dir += 1;
            self.dirs.contains_key(&self.resolve(path)) || self.links_to_dirs.contains(path)
        }
        fn read_file(&mut self, path: &Path) -> Option<Vec<u8>> {
            self.calls.read_file += 1;
            self.files.get(&self.resolve(path)).cloned()
        }
        fn is_executable(&mut self, path: &Path) -> bool {
            self.calls.executable += 1;
            self.executables.contains(path)
        }
        fn canonical(&mut self, path: &Path) -> Option<PathBuf> {
            let real = self.resolve(path);
            self.dirs.contains_key(&real).then_some(real)
        }
    }

    fn app(name: &str, extra: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec=run-{name}\n{extra}")
    }

    fn config(dirs: &[&str]) -> Config {
        Config {
            dirs: dirs.iter().map(PathBuf::from).collect(),
            path: Vec::new(),
            desktops: Vec::new(),
            locale: Locale::default(),
        }
    }

    fn ids(shown: &[Desktop]) -> Vec<&str> {
        shown.iter().map(|d| d.id.as_str()).collect()
    }

    // Rule 1: the directories.
    #[test]
    fn the_variable_replaces_every_directory_and_each_entry_is_a_directory() {
        let var = |name: &str| (name == APP_DIRS_VARIABLE).then(|| "/a:/b::/c".to_string());
        let c = Config::from_vars(var, Some(PathBuf::from("/home/u")), false);
        assert_eq!(c.dirs, [PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/c")]);
    }

    #[test]
    fn an_empty_variable_has_no_directories_and_none_of_the_user_or_system() {
        let var = |name: &str| (name == APP_DIRS_VARIABLE).then(String::new);
        assert!(Config::from_vars(var, Some(PathBuf::from("/home/u")), false).dirs.is_empty());
    }

    #[test]
    fn without_the_variable_the_data_directories_are_read_in_order() {
        let var = |_: &str| None;
        let dirs = dirs_of(&var, Some(&PathBuf::from("/home/u")));
        assert_eq!(
            dirs,
            [
                PathBuf::from("/home/u/.local/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/usr/share/applications"),
            ]
        );
    }

    #[test]
    fn relative_entries_are_ignored_and_repeated_ones_dropped() {
        let var = |name: &str| match name {
            "XDG_DATA_HOME" => Some("relative".to_string()),
            "XDG_DATA_DIRS" => Some("rel:/x:/usr/share:/x:".to_string()),
            _ => None,
        };
        let dirs = dirs_of(&var, Some(&PathBuf::from("/home/u")));
        assert_eq!(
            dirs,
            [
                PathBuf::from("/home/u/.local/share/applications"),
                PathBuf::from("/x/applications"),
                PathBuf::from("/usr/share/applications")
            ]
        );
    }

    // Rule 2 and 3: subdirectories, the first file of an id wins.
    #[test]
    fn subdirectories_give_ids_with_dashes_and_only_desktop_names_are_read() {
        let mut disk = FakeDisk::default();
        disk.dir(
            "/d",
            &[("sub", Kind::Dir), ("top.desktop", Kind::File), ("notes.txt", Kind::File), ("dir.desktop", Kind::Dir)],
        );
        disk.dir("/d/sub", &[("inner.desktop", Kind::File)]);
        disk.file("/d/top.desktop", &app("Top", ""));
        disk.file("/d/sub/inner.desktop", &app("Inner", ""));
        disk.file("/d/notes.txt", &app("Notes", ""));
        let found = winners(&mut disk, &config(&["/d"]));
        let names: Vec<&str> = found.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(names, ["sub-inner", "top"]);
    }

    #[test]
    fn a_file_is_read_only_in_depth_eight_and_not_in_nine() {
        let mut disk = FakeDisk::default();
        let mut path = String::from("/d");
        for level in 1..=9 {
            let next = format!("{path}/l{level}");
            disk.dir(&path, &[(&format!("l{level}"), Kind::Dir)]);
            path = next;
        }
        disk.dir(&path, &[("deep.desktop", Kind::File)]);
        disk.file(&format!("{path}/deep.desktop"), &app("Deep", ""));
        let mut eight = String::from("/e");
        for level in 1..=8 {
            disk.dir(&eight.clone(), &[(&format!("l{level}"), Kind::Dir)]);
            eight = format!("{eight}/l{level}");
        }
        disk.dir(&eight, &[("ok.desktop", Kind::File)]);
        disk.file(&format!("{eight}/ok.desktop"), &app("Ok", ""));
        let found = winners(&mut disk, &config(&["/d", "/e"]));
        let names: Vec<String> = found.iter().map(|d| d.id.clone()).collect();
        assert_eq!(names, ["l1-l2-l3-l4-l5-l6-l7-l8-ok"]);
    }

    #[test]
    fn the_first_file_of_an_id_wins_and_a_hidden_one_hides_the_later_ones() {
        let mut disk = FakeDisk::default();
        disk.dir("/first", &[("app.desktop", Kind::File)]);
        disk.dir("/second", &[("app.desktop", Kind::File)]);
        disk.file("/first/app.desktop", &app("One", "Hidden=true\n"));
        disk.file("/second/app.desktop", &app("Two", ""));
        let found = winners(&mut disk, &config(&["/first", "/second"]));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "One");
        assert!(found[0].hidden);
        assert_eq!(disk.calls.read_file, 1, "the later file is not opened");
    }

    #[test]
    fn a_file_that_cannot_be_parsed_does_not_win_the_id() {
        let mut disk = FakeDisk::default();
        disk.dir("/first", &[("app.desktop", Kind::File)]);
        disk.dir("/second", &[("app.desktop", Kind::File)]);
        disk.file("/first/app.desktop", "[Other]\n");
        disk.file("/second/app.desktop", &app("Two", ""));
        let found = winners(&mut disk, &config(&["/first", "/second"]));
        assert_eq!(found[0].name, "Two");
    }

    #[test]
    fn a_link_to_a_directory_is_followed_and_a_pipe_is_not_opened() {
        let mut disk = FakeDisk::default();
        disk.dir("/d", &[("link", Kind::Link), ("pipe.desktop", Kind::Other)]);
        disk.links_to_dirs.insert(PathBuf::from("/d/link"));
        disk.dir("/d/link", &[("in.desktop", Kind::File)]);
        disk.file("/d/link/in.desktop", &app("In", ""));
        disk.file("/d/pipe.desktop", &app("Pipe", ""));
        let found = winners(&mut disk, &config(&["/d"]));
        assert_eq!(ids(&found), ["link-in"]);
        assert_eq!(disk.calls.read_file, 1, "the pipe is not opened");
    }

    #[test]
    fn a_link_to_a_desktop_file_is_read_as_a_file() {
        let mut disk = FakeDisk::default();
        disk.dir("/d", &[("ln.desktop", Kind::Link)]);
        disk.file("/d/ln.desktop", &app("Linked", ""));
        assert_eq!(ids(&winners(&mut disk, &config(&["/d"]))), ["ln"]);
    }

    #[test]
    fn a_link_to_an_ancestor_is_not_followed_so_each_program_is_listed_once() {
        let mut disk = FakeDisk::default();
        disk.dir("/a", &[("one.desktop", Kind::File), ("self", Kind::Link)]);
        disk.file("/a/one.desktop", &app("One", ""));
        disk.link("/a/self", "/a");
        let shown = listed(&mut disk, &config(&["/a"]));
        assert_eq!(shown.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["One"]);
    }

    #[test]
    fn directories_that_link_to_each_other_end_and_list_each_program_once() {
        let mut disk = FakeDisk::default();
        disk.dir("/a", &[("one.desktop", Kind::File), ("x", Kind::Link)]);
        disk.file("/a/one.desktop", &app("One", ""));
        disk.link("/a/x", "/b");
        disk.dir("/b", &[("two.desktop", Kind::File), ("y", Kind::Link)]);
        disk.file("/b/two.desktop", &app("Two", ""));
        disk.link("/b/y", "/a");
        let shown = listed(&mut disk, &config(&["/a"]));
        let mut names: Vec<&str> = shown.iter().map(|d| d.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["One", "Two"]);
    }

    #[test]
    fn two_links_to_one_directory_side_by_side_are_both_read() {
        let mut disk = FakeDisk::default();
        disk.dir("/a", &[("x", Kind::Link), ("z", Kind::Link)]);
        disk.link("/a/x", "/c");
        disk.link("/a/z", "/c");
        disk.dir("/c", &[("c.desktop", Kind::File)]);
        disk.file("/c/c.desktop", &app("C", ""));
        assert_eq!(ids(&winners(&mut disk, &config(&["/a"]))), ["x-c", "z-c"]);
    }

    // Rule 4: the listing, sorted.
    #[test]
    fn the_listing_is_sorted_by_lowercase_name_then_id_and_hides_what_is_not_listed() {
        let mut disk = FakeDisk::default();
        disk.dir(
            "/d",
            &[
                ("b.desktop", Kind::File),
                ("a.desktop", Kind::File),
                ("c.desktop", Kind::File),
                ("z.desktop", Kind::File),
            ],
        );
        disk.file("/d/a.desktop", &app("beta", ""));
        disk.file("/d/b.desktop", &app("Alpha", ""));
        disk.file("/d/c.desktop", &app("Gamma", "NoDisplay=true\n"));
        disk.file("/d/z.desktop", &app("Beta", ""));
        let shown = listed(&mut disk, &config(&["/d"]));
        assert_eq!(ids(&shown), ["b", "a", "z"]);
    }

    #[test]
    fn try_exec_is_an_absolute_file_or_looked_up_once_in_the_path() {
        let mut disk = FakeDisk::default();
        disk.dir("/d", &[("x.desktop", Kind::File), ("y.desktop", Kind::File), ("z.desktop", Kind::File)]);
        disk.file("/d/x.desktop", &app("X", "TryExec=tool\n"));
        disk.file("/d/y.desktop", &app("Y", "TryExec=/opt/abs\n"));
        disk.file("/d/z.desktop", &app("Z", "TryExec=tool\n"));
        disk.executables.insert(PathBuf::from("/bin2/tool"));
        disk.executables.insert(PathBuf::from("/opt/abs"));
        let mut cfg = config(&["/d"]);
        cfg.path = vec![PathBuf::from("/bin1"), PathBuf::from("/bin2")];
        let shown = listed(&mut disk, &cfg);
        assert_eq!(ids(&shown), ["x", "y", "z"]);
        assert_eq!(disk.calls.executable, 3, "tool is looked up once (two directories), /opt/abs once");
    }

    #[test]
    fn the_desktops_of_the_session_decide_what_is_shown() {
        let mut disk = FakeDisk::default();
        disk.dir("/d", &[("x.desktop", Kind::File)]);
        disk.file("/d/x.desktop", &app("X", "OnlyShowIn=KDE;\n"));
        let mut cfg = config(&["/d"]);
        cfg.desktops = vec!["niri".to_string()];
        assert!(listed(&mut disk, &cfg).is_empty());
        cfg.desktops = vec!["KDE".to_string()];
        assert_eq!(listed(&mut disk, &cfg).len(), 1);
    }

    // Rule 1-3 and the limit of the file system calls (ADR 0106's probe, here in the reading).
    #[test]
    fn many_directories_cost_one_call_each_and_one_per_file() {
        // 40 data directories: 30 without `applications` (one `read_dir` each), 10 with 20 `.desktop` files each (one
        // `read_dir` for the directory itself and one `read_file` for each file: 10 + 200). Every file has a `TryExec`
        // from one of 20 names, and `PATH` has 10 directories. Each name is looked up once per directory of `PATH`:
        // at most 20 * 10 = 200 `is_executable` calls. Bound: 40 + (10 + 200) + 200 = 450 calls in all.
        let mut disk = FakeDisk::default();
        let mut dirs = Vec::new();
        for i in 0..40 {
            let data = format!("/data{i}");
            if i < 10 {
                let apps = format!("{data}/applications");
                let entries: Vec<(String, Kind)> =
                    (0..20).map(|f| (format!("app{i}-{f}.desktop"), Kind::File)).collect();
                let refs: Vec<(&str, Kind)> = entries.iter().map(|(n, k)| (n.as_str(), *k)).collect();
                disk.dir(&apps, &refs);
                for f in 0..20 {
                    disk.file(
                        &format!("{apps}/app{i}-{f}.desktop"),
                        &app(&format!("D{i}F{f}"), &format!("TryExec=tool{f}\n")),
                    );
                }
            } else {
                disk.dirs.remove(&PathBuf::from(format!("{data}/applications")));
            }
            dirs.push(PathBuf::from(format!("{data}/applications")));
        }
        let mut cfg = config(&[]);
        cfg.dirs = dirs;
        cfg.path = (0..10).map(|p| PathBuf::from(format!("/bin{p}"))).collect();
        for f in 0..20 {
            disk.executables.insert(PathBuf::from(format!("/bin9/tool{f}")));
        }
        let shown = listed(&mut disk, &cfg);
        assert_eq!(shown.len(), 200);
        let calls = disk.calls.read_dir + disk.calls.read_file + disk.calls.is_dir + disk.calls.executable;
        assert!(calls <= 450, "{calls} calls: {:?}", disk.calls);
        assert_eq!(disk.calls.read_dir, 40);
        assert_eq!(disk.calls.read_file, 200);
        assert_eq!(disk.calls.executable, 200);
    }

    #[test]
    fn a_shadowed_file_costs_no_read_at_all() {
        let mut disk = FakeDisk::default();
        disk.dir("/one", &[("a.desktop", Kind::File)]);
        disk.dir("/two", &[("a.desktop", Kind::File)]);
        disk.file("/one/a.desktop", &app("A", ""));
        disk.file("/two/a.desktop", &app("A", ""));
        let _ = winners(&mut disk, &config(&["/one", "/two"]));
        assert_eq!(disk.calls.read_file, 1);
    }

    #[test]
    fn a_plan_is_made_only_for_a_listed_id() {
        let mut disk = FakeDisk::default();
        disk.dir("/d", &[("x.desktop", Kind::File), ("h.desktop", Kind::File)]);
        disk.file("/d/x.desktop", &app("X", ""));
        disk.file("/d/h.desktop", &app("H", "Hidden=true\n"));
        let shown = listed(&mut disk, &config(&["/d"]));
        assert!(plan_for(&shown, "x", "", &[], &|_| false).is_ok());
        let err = plan_for(&shown, "h", "", &[], &|_| false).unwrap_err();
        assert!(err.contains("`h`"), "{err}");
    }

    #[test]
    fn the_real_disk_reads_a_directory_of_files() {
        let dir = std::env::temp_dir().join(format!("kachel-apps-{}", std::process::id()));
        let apps = dir.join("sub");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(dir.join("one.desktop"), app("One", "")).unwrap();
        std::fs::write(dir.join("junk.txt"), "x").unwrap();
        std::fs::write(apps.join("two.desktop"), app("Two", "")).unwrap();
        let mut cfg = config(&[]);
        cfg.dirs = vec![dir.clone()];
        let shown = listed(&mut RealDisk, &cfg);
        let mut found: Vec<&str> = shown.iter().map(|d| d.id.as_str()).collect();
        found.sort();
        assert_eq!(found, ["one", "sub-two"]);
        assert!(!RealDisk.is_dir(&dir.join("one.desktop")));
        assert!(RealDisk.is_dir(&apps));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
