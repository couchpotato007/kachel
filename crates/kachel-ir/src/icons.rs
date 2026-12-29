//! The icon lookup of `kachel/icons` (ADR 0106): the file of an icon name by the freedesktop icon theme specification,
//! with the rules that the design of #266 adds. `lookup` reads the directories it is given and nothing else, and counts
//! its calls in a `Probe`. `Icons` keeps the answers and the index files of the themes, and checks the directories
//! for a change at most every `CHECK_EVERY`.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

/// The theme that is searched after the chosen theme and the themes it inherits.
pub const FALLBACK_THEME: &str = "hicolor";

/// The least time between two checks of the directories for a change (`Icons::find`).
pub const CHECK_EVERY: Duration = Duration::from_secs(5);

/// The most answers that `Icons` keeps: at this count the caches are emptied before the next new answer is looked up.
pub const ANSWERS_LIMIT: usize = 4096;

/// The file system calls of the lookup, counted. An answer that is cached makes none. The names of the entries of the
/// directories that are listed are kept here too, each directory read once (`Probe::entries`); `Icons` empties them with
/// its other caches.
#[derive(Debug, Default)]
pub struct Probe {
    pub calls: u64,
    dirs: HashMap<PathBuf, Rc<HashSet<String>>>,
}

impl Probe {
    /// The names of the entries directly in a directory, of any kind. The directory is read with one call, the first time
    /// it is asked; one that cannot be read (missing, or a dangling link) has no entries.
    fn entries(&mut self, dir: &Path) -> Rc<HashSet<String>> {
        if let Some(names) = self.dirs.get(dir) {
            return names.clone();
        }
        self.calls += 1;
        let names: HashSet<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let names = Rc::new(names);
        self.dirs.insert(dir.to_path_buf(), names.clone());
        names
    }

    fn is_file(&mut self, path: &Path) -> bool {
        self.calls += 1;
        path.is_file()
    }

    fn modified(&mut self, path: &Path) -> Option<SystemTime> {
        self.calls += 1;
        std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
    }

    fn read(&mut self, path: &Path) -> Option<String> {
        self.calls += 1;
        std::fs::read_to_string(path).ok()
    }
}

/// How a directory of a theme is chosen: `Fixed` for one size, `Scalable` for a range of sizes, `Threshold` for the
/// sizes within the threshold of its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirType {
    Fixed,
    Scalable,
    Threshold,
}

/// A directory of a theme that exists, with the values of its `index.theme` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subdir {
    pub path: PathBuf,
    pub size: u32,
    pub scale: u32,
    pub kind: DirType,
    pub min: u32,
    pub max: u32,
    pub threshold: u32,
    /// The names of its entries, filled when the directory is first asked (`Probe::entries`).
    files: OnceCell<Rc<HashSet<String>>>,
}

/// The index of one theme: its existing directories in the order of `index.theme`, and the themes it inherits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeIndex {
    pub subdirs: Vec<Subdir>,
    pub inherits: Vec<String>,
}

/// The paths that were looked at, each with the modification time it had then; `None` for a path that is missing.
pub type Stamps = HashMap<PathBuf, Option<SystemTime>>;

/// What a name is: a file given by its path (an absolute path or a `file://` URL), a name in the themes, or nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    Themed,
    Invalid,
}

/// The directories of the base directory specification for the user: the base directories of icon themes, and the
/// pixmap directories. `var` reads a variable (an empty or relative path is no path), `home` is the home directory.
pub fn system_dirs(var: impl Fn(&str) -> Option<String>, home: Option<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (data_home, data_dirs) = data_dirs(&var, home.as_ref());
    let mut bases: Vec<PathBuf> = data_home.iter().map(|d| d.join("icons")).collect();
    bases.extend(home.iter().map(|h| h.join(".icons")));
    bases.extend(data_dirs.iter().map(|d| d.join("icons")));
    let pixmaps = data_dirs.iter().map(|d| d.join("pixmaps")).collect();
    (bases, pixmaps)
}

/// The data directories of the base directory specification (shared with `kachel/apps`, ADR 0112): `$XDG_DATA_HOME`, or
/// `~/.local/share` when it is not an absolute path, and `$XDG_DATA_DIRS` (default `/usr/local/share:/usr/share`) with
/// its relative entries left out. `var` reads a variable, `home` is the home directory.
pub(crate) fn data_dirs(
    var: &impl Fn(&str) -> Option<String>,
    home: Option<&PathBuf>,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let absolute = |name: &str| var(name).filter(|value| value.starts_with('/')).map(PathBuf::from);
    let data_home = absolute("XDG_DATA_HOME").or_else(|| home.map(|h| h.join(".local/share")));
    let data_dirs: Vec<PathBuf> = match var("XDG_DATA_DIRS").filter(|value| !value.is_empty()) {
        Some(value) => value.split(':').filter(|d| d.starts_with('/')).map(PathBuf::from).collect(),
        None => vec![PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")],
    };
    (data_home, data_dirs)
}

/// The directories of `KACHEL_ICON_DIRS`: the list separated by `:`, empty entries left out.
pub fn env_dirs(value: &str) -> Vec<PathBuf> {
    value.split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect()
}

/// What `name` names: a file (an absolute path, or a `file://` URL whose percent escapes are decoded), a name in the
/// themes, or nothing (empty, `.` or `..`, a `/` inside it, a NUL, a malformed escape).
pub fn target(name: &str) -> Target {
    if name.contains('\0') {
        return Target::Invalid;
    }
    if let Some(rest) = name.strip_prefix("file://") {
        return match percent_decode(rest) {
            Some(path) if path.starts_with('/') => Target::File(PathBuf::from(path)),
            _ => Target::Invalid,
        };
    }
    if name.starts_with('/') {
        return Target::File(PathBuf::from(name));
    }
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        Target::Invalid
    } else {
        Target::Themed
    }
}

/// The text with its `%XX` escapes decoded, as UTF-8; `None` for a malformed escape or bytes that are no UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            if !hex.iter().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let value = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Whether a file is one that `Image` reads and that an icon may be: a PNG or an SVG.
fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "png" || ext == "svg")
}

/// The index of the theme `theme` in `bases`: the `index.theme` of the first theme directory that has one, and the
/// directories that exist in every base. Every path that is looked at is noted in `stamps` with its time, so that a
/// change to any of them is seen at the check: a base, the theme directory in it, and the parent of each directory that
/// is asked for below the theme directory (`present_below`).
pub fn read_theme(bases: &[PathBuf], theme: &str, probe: &mut Probe, stamps: &mut Stamps) -> Option<ThemeIndex> {
    // A base that is missing has nothing more asked of it: its creation changes its own time, which is noted.
    let mut theme_dirs = Vec::new();
    for base in bases {
        if note(stamps, probe, base).is_none() {
            continue;
        }
        let theme_dir = base.join(theme);
        if note(stamps, probe, &theme_dir).is_some() {
            theme_dirs.push(theme_dir);
        }
    }
    let text = theme_dirs.iter().find_map(|dir| probe.read(&dir.join("index.theme")))?;
    let (specs, inherits) = parse_index(&text);
    let mut subdirs = Vec::new();
    for spec in specs {
        for theme_dir in &theme_dirs {
            if !present_below(stamps, probe, theme_dir, &spec.name) {
                continue;
            }
            subdirs.push(Subdir {
                path: theme_dir.join(&spec.name),
                size: spec.size,
                scale: spec.scale,
                kind: spec.kind,
                min: spec.min,
                max: spec.max,
                threshold: spec.threshold,
                files: OnceCell::new(),
            });
        }
    }
    Some(ThemeIndex { subdirs, inherits })
}

/// Whether `name` (one or more components, as in `index.theme`) is a directory that exists below a theme directory. Each
/// component is looked up in the listing of its parent, so a missing one costs no call of its own, and a link to a
/// directory is followed while a dangling one is no directory. A parent is noted before it is listed, so a change
/// between the two is seen.
fn present_below(stamps: &mut Stamps, probe: &mut Probe, theme_dir: &Path, name: &str) -> bool {
    let mut current = theme_dir.to_path_buf();
    let mut found_any = false;
    for component in Path::new(name).components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                note(stamps, probe, &current);
                let names = probe.entries(&current);
                let part = part.to_string_lossy();
                if !names.contains(&*part) {
                    return false;
                }
                current.push(&*part);
                found_any = true;
            }
            _ => return false,
        }
    }
    found_any && note(stamps, probe, &current).is_some()
}

/// Notes a path with its modification time, unless it is noted already, and gives the time back (`None` for a path that
/// is missing).
fn note(stamps: &mut Stamps, probe: &mut Probe, path: &Path) -> Option<SystemTime> {
    if let Some(at) = stamps.get(path) {
        return *at;
    }
    let at = probe.modified(path);
    stamps.insert(path.to_path_buf(), at);
    at
}

/// A directory named in `index.theme`, with the values that the specification gives it.
struct Spec {
    name: String,
    size: u32,
    scale: u32,
    kind: DirType,
    min: u32,
    max: u32,
    threshold: u32,
}

/// The directories (`Directories`, then `ScaledDirectories`) and the inherited themes of an `index.theme`. A directory
/// without a `Size` is left out.
fn parse_index(text: &str) -> (Vec<Spec>, Vec<String>) {
    let sections = sections(text);
    let section = |name: &str| {
        sections.iter().find(|(section, _)| section.as_str() == name).map(|(_, keys)| keys.as_slice()).unwrap_or(&[])
    };
    let theme = section("Icon Theme");
    let inherits = list(value(theme, "Inherits"));
    let mut names = list(value(theme, "Directories"));
    names.extend(list(value(theme, "ScaledDirectories")));
    let specs = names
        .into_iter()
        .filter(|name| !name.starts_with('/') && !name.split('/').any(|part| part == ".."))
        .filter_map(|name| {
            let keys = section(&name);
            let number = |key: &str| value(keys, key).and_then(|v| v.parse::<u32>().ok());
            let size = number("Size")?;
            let kind = match value(keys, "Type") {
                Some("Fixed") => DirType::Fixed,
                Some("Scalable") => DirType::Scalable,
                _ => DirType::Threshold,
            };
            Some(Spec {
                scale: number("Scale").filter(|s| *s > 0).unwrap_or(1),
                kind,
                min: number("MinSize").unwrap_or(size),
                max: number("MaxSize").unwrap_or(size),
                threshold: number("Threshold").unwrap_or(2),
                size,
                name,
            })
        })
        .collect();
    (specs, inherits)
}

/// The sections of an `index.theme` text, each with its `key=value` lines in order. Comments and blank lines are left
/// out.
fn sections(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            out.push((name.to_string(), Vec::new()));
        } else if let (Some((key, value)), Some(section)) = (line.split_once('='), out.last_mut()) {
            section.1.push((key.trim().to_string(), value.trim().to_string()));
        }
    }
    out
}

/// The value of `key` in a section.
fn value<'a>(keys: &'a [(String, String)], key: &str) -> Option<&'a str> {
    keys.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// The comma separated names of a value, trimmed, without the empty ones.
fn list(value: Option<&str>) -> Vec<String> {
    value.unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// The file of the icon `name` at `size` logical pixels on an output of scale `scale`: in the theme `theme` and the
/// themes it inherits, then `hicolor`, then the files directly in `bases` and in `pixmaps`. `load` gives the index of
/// a theme, if it is installed, and reads with the probe it is given; `probe` counts the calls of the lookup.
#[allow(clippy::too_many_arguments)]
pub fn lookup(
    bases: &[PathBuf],
    pixmaps: &[PathBuf],
    theme: &str,
    name: &str,
    size: u32,
    scale: f64,
    load: &mut dyn FnMut(&str, &mut Probe) -> Option<Rc<ThemeIndex>>,
    probe: &mut Probe,
) -> Option<PathBuf> {
    match target(name) {
        Target::File(path) => return (is_image(&path) && probe.is_file(&path)).then_some(path),
        Target::Invalid => return None,
        Target::Themed => {}
    }
    let names = FileNames { png: format!("{name}.png"), svg: format!("{name}.svg") };
    let mut seen = Vec::new();
    let mut chain = Vec::new();
    collect(theme, load, probe, &mut seen, &mut chain);
    if !seen.iter().any(|s| s == FALLBACK_THEME) {
        collect(FALLBACK_THEME, load, probe, &mut seen, &mut chain);
    }
    for index in &chain {
        if let Some(path) = exact(index, &names, size, scale, probe) {
            return Some(path);
        }
        if let Some(path) = closest(index, &names, size, scale, probe) {
            return Some(path);
        }
    }
    for dir in bases.iter().chain(pixmaps) {
        if let Some(path) = first_file(dir, name, ["png", "svg"], probe) {
            return Some(path);
        }
    }
    None
}

/// The indexes of the theme `name` and of the themes it inherits, depth first, each theme once: a cycle ends.
fn collect(
    name: &str,
    load: &mut dyn FnMut(&str, &mut Probe) -> Option<Rc<ThemeIndex>>,
    probe: &mut Probe,
    seen: &mut Vec<String>,
    out: &mut Vec<Rc<ThemeIndex>>,
) {
    if seen.iter().any(|s| s == name) {
        return;
    }
    seen.push(name.to_string());
    if let Some(index) = load(name, probe) {
        out.push(index.clone());
        for parent in &index.inherits {
            collect(parent, load, probe, seen, out);
        }
    }
}

/// The first file of `name` in `dir` with one of the extensions, in their order.
fn first_file(dir: &Path, name: &str, order: [&str; 2], probe: &mut Probe) -> Option<PathBuf> {
    // A name the directory does not list is no file, and costs no call: only a listed one is checked.
    let names = probe.entries(dir);
    order
        .iter()
        .map(|ext| format!("{name}.{ext}"))
        .filter(|file| names.contains(file.as_str()))
        .map(|file| dir.join(file))
        .find(|path| probe.is_file(path))
}

/// The file of `name` in a directory of a theme. An SVG comes first when the scale is not 1 or the directory is
/// scalable, else a PNG.
fn icon_in(dir: &Subdir, names: &FileNames, scale: f64, probe: &mut Probe) -> Option<PathBuf> {
    let svg_first = scale != 1.0 || dir.kind == DirType::Scalable;
    let order = if svg_first { [&names.svg, &names.png] } else { [&names.png, &names.svg] };
    let files = dir.files.get_or_init(|| probe.entries(&dir.path));
    // A name the directory does not list is no icon, and costs no call; a listed one is checked once (a broken link is
    // no icon).
    order.into_iter().filter(|file| files.contains(*file)).map(|file| dir.path.join(file)).find(|p| probe.is_file(p))
}

/// The file names that an icon name can have in a directory of a theme, made once for a lookup.
struct FileNames {
    png: String,
    svg: String,
}

/// Whether a directory matches the size exactly (the specification's `DirectoryMatchesSize`), in pixels at the scale.
fn matches(dir: &Subdir, size: u32, scale: f64) -> bool {
    let want = f64::from(size) * scale;
    let s = f64::from(dir.scale);
    match dir.kind {
        DirType::Fixed => f64::from(dir.size) * s == want,
        DirType::Scalable => f64::from(dir.min) * s <= want && want <= f64::from(dir.max) * s,
        DirType::Threshold => {
            (f64::from(dir.size) - f64::from(dir.threshold)) * s <= want
                && want <= (f64::from(dir.size) + f64::from(dir.threshold)) * s
        }
    }
}

/// How far a directory is from the size in pixels (the specification's `DirectorySizeDistance`); 0 inside its range.
fn distance(dir: &Subdir, size: u32, scale: f64) -> f64 {
    let want = f64::from(size) * scale;
    let s = f64::from(dir.scale);
    let (lo, hi) = match dir.kind {
        DirType::Fixed => return (f64::from(dir.size) * s - want).abs(),
        DirType::Scalable => (f64::from(dir.min) * s, f64::from(dir.max) * s),
        DirType::Threshold => {
            ((f64::from(dir.size) - f64::from(dir.threshold)) * s, (f64::from(dir.size) + f64::from(dir.threshold)) * s)
        }
    };
    if want < lo {
        lo - want
    } else if want > hi {
        want - hi
    } else {
        0.0
    }
}

/// Whether a directory matches the size by the specification's own rule (`DirectoryMatchesSize`): the scale of the
/// directory is the scale of the output rounded up, and the logical size is in the range of the directory. Nothing is
/// multiplied.
fn matches_spec(dir: &Subdir, size: u32, scale: f64) -> bool {
    if dir.scale != scale.ceil() as u32 {
        return false;
    }
    match dir.kind {
        DirType::Fixed => dir.size == size,
        DirType::Scalable => dir.min <= size && size <= dir.max,
        DirType::Threshold => dir.size.abs_diff(size) <= dir.threshold,
    }
}

/// The first directory of the theme, in order, that matches the size exactly and has the icon. The directories that
/// match by the specification come first, then those that match the size in pixels.
fn exact(index: &ThemeIndex, names: &FileNames, size: u32, scale: f64, probe: &mut Probe) -> Option<PathBuf> {
    let by_spec = index.subdirs.iter().filter(|dir| matches_spec(dir, size, scale));
    let by_pixels = index.subdirs.iter().filter(|dir| matches(dir, size, scale) && !matches_spec(dir, size, scale));
    for dir in by_spec.chain(by_pixels) {
        if let Some(path) = icon_in(dir, names, scale, probe) {
            return Some(path);
        }
    }
    None
}

/// The icon in the directory of the theme nearest to the size. A raster picture (PNG) that is smaller than the size in
/// pixels comes after the others: a bigger picture looks better scaled down. Among equals the first directory wins.
fn closest(index: &ThemeIndex, names: &FileNames, size: u32, scale: f64, probe: &mut Probe) -> Option<PathBuf> {
    let want = f64::from(size) * scale;
    let mut best: Option<((u8, f64), PathBuf)> = None;
    for dir in &index.subdirs {
        // The key is at least (0, distance) whatever the file is: a directory that cannot beat the best one is not
        // looked at, which saves the disk.
        let far = distance(dir, size, scale);
        if best.as_ref().is_some_and(|(current, _)| (0u8, far) >= *current) {
            continue;
        }
        let Some(path) = icon_in(dir, names, scale, probe) else {
            continue;
        };
        let raster = path.extension().is_some_and(|ext| ext == "png");
        let smaller = f64::from(dir.size) * f64::from(dir.scale) < want;
        let key = (u8::from(raster && smaller), far);
        let better = match &best {
            None => true,
            Some((current, _)) => key < *current,
        };
        if better {
            best = Some((key, path));
        }
    }
    best.map(|(_, path)| path)
}

/// The lookup with its caches: the answers by (directories, theme, name, size, scale), the index of each theme, and the
/// modification times of the directories the answers came from.
#[derive(Debug, Default)]
pub struct Icons {
    pub probe: Probe,
    pixmaps: Vec<PathBuf>,
    themes: HashMap<(Vec<PathBuf>, String), Option<Rc<ThemeIndex>>>,
    answers: HashMap<(Vec<PathBuf>, String, String, u32, u64), Option<PathBuf>>,
    stamps: Stamps,
    checked: Option<Duration>,
}

impl Icons {
    /// Icons whose pixmap directories are `pixmaps`.
    pub fn new(pixmaps: Vec<PathBuf>) -> Icons {
        Icons { pixmaps, ..Icons::default() }
    }

    /// The file of the icon `name`, as `lookup`, with `bases` first. `now` is the time of the lookup: the directories
    /// are checked when `CHECK_EVERY` has passed since the last check, and a change empties the caches.
    pub fn find(
        &mut self,
        now: Duration,
        bases: &[PathBuf],
        theme: &str,
        name: &str,
        size: u32,
        scale: f64,
    ) -> Option<PathBuf> {
        self.check(now);
        let key = (bases.to_vec(), theme.to_string(), name.to_string(), size, scale.to_bits());
        if let Some(answer) = self.answers.get(&key) {
            return answer.clone();
        }
        if self.answers.len() >= ANSWERS_LIMIT {
            self.clear();
        }
        for dir in bases.iter().chain(&self.pixmaps) {
            note(&mut self.stamps, &mut self.probe, dir);
        }
        // A directory that is missing is not read by the lookup: its creation changes its own time, which the check sees.
        let present = |dirs: &[PathBuf], stamps: &Stamps| -> Vec<PathBuf> {
            dirs.iter().filter(|dir| matches!(stamps.get(dir.as_path()), Some(Some(_)))).cloned().collect()
        };
        let lookup_bases = present(bases, &self.stamps);
        let lookup_pixmaps = present(&self.pixmaps, &self.stamps);
        let stamps = &mut self.stamps;
        let themes = &mut self.themes;
        let mut load = |theme_name: &str, probe: &mut Probe| {
            let key = (bases.to_vec(), theme_name.to_string());
            if let Some(index) = themes.get(&key) {
                return index.clone();
            }
            let index = read_theme(bases, theme_name, probe, stamps).map(Rc::new);
            themes.insert(key, index.clone());
            index
        };
        let answer = lookup(&lookup_bases, &lookup_pixmaps, theme, name, size, scale, &mut load, &mut self.probe);
        self.answers.insert(key, answer.clone());
        answer
    }

    /// Looks at the noted directories when `CHECK_EVERY` has passed since the last look; a changed one empties the
    /// caches (`clear`).
    fn check(&mut self, now: Duration) {
        if let Some(last) = self.checked {
            if now.saturating_sub(last) < CHECK_EVERY {
                return;
            }
        }
        self.checked = Some(now);
        let probe = &mut self.probe;
        let changed = self.stamps.iter().any(|(path, at)| probe.modified(path) != *at);
        if changed {
            self.clear();
        }
    }

    /// Empties the caches: the answers, the indexes, the noted directories and the listings of the probe. The next
    /// lookups look again.
    fn clear(&mut self) {
        self.stamps.clear();
        self.themes.clear();
        self.answers.clear();
        self.probe.dirs.clear();
    }
}

/// The variable that replaces the icon directories with a list separated by `:`.
pub const ICON_DIRS_VARIABLE: &str = "KACHEL_ICON_DIRS";

/// Set by the command line for a run that is headless (`render`, a fake clock, a snapshot, a headless run): then the
/// icons come from `KACHEL_ICON_DIRS` only, and the settings of the user are read only when it is set.
static HEADLESS: AtomicBool = AtomicBool::new(false);

/// Marks the run as headless or not (`main.rs`, before anything runs).
pub fn set_headless(headless: bool) {
    HEADLESS.store(headless, Ordering::Relaxed);
}

/// Whether the run is headless: then `kachel/media` loads no picture from the web (#274).
pub fn headless() -> bool {
    HEADLESS.load(Ordering::Relaxed)
}

/// Whether the settings of the user may be read in this run (`kachel/icons`).
pub fn may_read_settings() -> bool {
    !HEADLESS.load(Ordering::Relaxed) || std::env::var_os(ICON_DIRS_VARIABLE).is_some()
}

/// The base directories and pixmap directories of this run: `KACHEL_ICON_DIRS` replaces the base directories, and a
/// headless run has no pixmap directories and, without the variable, no directory at all.
fn run_dirs() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let headless = HEADLESS.load(Ordering::Relaxed);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let (bases, pixmaps) = system_dirs(|name| std::env::var(name).ok(), home);
    match std::env::var(ICON_DIRS_VARIABLE) {
        Ok(value) => (env_dirs(&value), if headless { Vec::new() } else { pixmaps }),
        Err(_) if headless => (Vec::new(), Vec::new()),
        Err(_) => (bases, pixmaps),
    }
}

/// The lookup of this thread, made on first use with the directories of the run.
struct Run {
    icons: Icons,
    bases: Vec<PathBuf>,
}

thread_local! {
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
}

/// The file of the icon `name` for a program: `dir` is searched first when it is not empty, then the directories of the
/// run. The time is that since the first lookup of the process, which is what `Icons::find` counts its checks by.
pub fn find(dir: &str, theme: &str, name: &str, size: u32, scale: f64) -> Option<PathBuf> {
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed();
    RUN.with(|cell| {
        let mut cell = cell.borrow_mut();
        let run = cell.get_or_insert_with(|| {
            let (bases, pixmaps) = run_dirs();
            Run { icons: Icons::new(pixmaps), bases }
        });
        let mut bases = Vec::with_capacity(run.bases.len() + 1);
        if !dir.is_empty() {
            bases.push(PathBuf::from(dir));
        }
        bases.extend(run.bases.iter().cloned());
        run.icons.find(now, &bases, theme, name, size, scale)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A directory under the temporary directory, removed when the test ends.
    struct Tree {
        root: PathBuf,
    }

    impl Tree {
        fn new(test: &str) -> Tree {
            let root = std::env::temp_dir().join(format!("kachel-icons-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Tree { root }
        }

        /// A path under the root.
        fn path(&self, rel: &str) -> PathBuf {
            self.root.join(rel)
        }

        /// A file with some bytes, the parents made.
        fn file(&self, rel: &str) -> PathBuf {
            let path = self.path(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"icon").unwrap();
            path
        }

        /// An `index.theme` with the text, the parents made.
        fn index(&self, rel: &str, text: &str) {
            let path = self.path(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// The loader of the themes of `bases`, as `Icons` makes it.
    fn loader(bases: Vec<PathBuf>) -> impl FnMut(&str, &mut Probe) -> Option<Rc<ThemeIndex>> {
        move |theme: &str, probe: &mut Probe| read_theme(&bases, theme, probe, &mut Stamps::new()).map(Rc::new)
    }

    /// The lookup in `bases` with no pixmaps and a probe of its own.
    fn find(bases: &[PathBuf], theme: &str, name: &str, size: u32, scale: f64) -> Option<PathBuf> {
        lookup(bases, &[], theme, name, size, scale, &mut loader(bases.to_vec()), &mut Probe::default())
    }

    #[test]
    fn an_exact_size_is_taken_before_another_size() {
        let tree = Tree::new("exact");
        tree.index(
            "t/index.theme",
            "[Icon Theme]\nDirectories=16x16/apps,24x24/apps\n\n[16x16/apps]\nSize=16\n\n[24x24/apps]\nSize=24\n",
        );
        tree.file("t/16x16/apps/app.png");
        let want = tree.file("t/24x24/apps/app.png");
        assert_eq!(find(&[tree.path("")], "t", "app", 24, 1.0), Some(want));
    }

    #[test]
    fn without_an_exact_size_the_nearest_one_is_taken() {
        let tree = Tree::new("nearest");
        tree.index(
            "t/index.theme",
            "[Icon Theme]\nDirectories=32x32/apps,48x48/apps\n\n[32x32/apps]\nSize=32\n\n[48x48/apps]\nSize=48\n",
        );
        tree.file("t/32x32/apps/app.png");
        tree.file("t/48x48/apps/app.png");
        // 22 is 8 below the threshold range of 32 (30..34) and 24 below that of 48 (46..50); both are not smaller.
        let found = find(&[tree.path("")], "t", "app", 22, 1.0);
        assert_eq!(found, Some(tree.path("t/32x32/apps/app.png")));
    }

    #[test]
    fn a_raster_picture_that_is_smaller_than_the_size_loses_to_a_bigger_one() {
        let tree = Tree::new("not_smaller");
        tree.index(
            "t/index.theme",
            "[Icon Theme]\nDirectories=16x16/apps,32x32/apps\n\n[16x16/apps]\nSize=16\n\n[32x32/apps]\nSize=32\n",
        );
        // 22 px: 16 is the nearer one (distance 4 against 8), but it is smaller than the 22 px that are asked for.
        tree.file("t/16x16/apps/app.png");
        tree.file("t/32x32/apps/app.png");
        let found = find(&[tree.path("")], "t", "app", 22, 1.0);
        assert_eq!(found, Some(tree.path("t/32x32/apps/app.png")));
    }

    #[test]
    fn at_scale_two_an_svg_is_preferred_in_a_directory_that_has_both() {
        let tree = Tree::new("svg_scale");
        tree.index("t/index.theme", "[Icon Theme]\nScaledDirectories=12x12/apps\n\n[12x12/apps]\nSize=12\nScale=2\n");
        tree.file("t/12x12/apps/app.png");
        let svg = tree.file("t/12x12/apps/app.svg");
        assert_eq!(find(&[tree.path("")], "t", "app", 12, 2.0), Some(svg));
    }

    #[test]
    fn the_scale_of_a_directory_counts_before_the_size_in_pixels() {
        let tree = Tree::new("scale_counts");
        tree.index(
            "t/index.theme",
            "[Icon Theme]\nDirectories=48x48/apps,24x24@2x/apps\n\n[48x48/apps]\nSize=48\nType=Fixed\n\n\
             [24x24@2x/apps]\nSize=24\nScale=2\nType=Fixed\n",
        );
        let big = tree.file("t/48x48/apps/app.png");
        let retina = tree.file("t/24x24@2x/apps/app.png");
        let bases = [tree.path("")];
        // 24 logical pixels at scale 2 are 48 pixels: the 48 directory has those pixels, but the directory of
        // scale 2 and size 24 is the one the specification asks for.
        assert_eq!(find(&bases, "t", "app", 24, 2.0), Some(retina.clone()));
        // The scale 1.5 rounds up to 2 for the directory of the scale.
        assert_eq!(find(&bases, "t", "app", 24, 1.5), Some(retina));
        assert_eq!(find(&bases, "t", "app", 48, 1.0), Some(big));
    }

    #[test]
    fn a_scalable_directory_gives_its_svg_at_any_size() {
        let tree = Tree::new("scalable");
        tree.index(
            "t/index.theme",
            "[Icon Theme]\nDirectories=scalable/apps\n\n[scalable/apps]\nSize=48\nType=Scalable\nMinSize=8\nMaxSize=256\n",
        );
        let svg = tree.file("t/scalable/apps/app.svg");
        assert_eq!(find(&[tree.path("")], "t", "app", 64, 1.0), Some(svg));
    }

    #[test]
    fn an_inherited_theme_is_searched_after_the_theme_itself() {
        let tree = Tree::new("inherits");
        tree.index("t/index.theme", "[Icon Theme]\nDirectories=16x16/apps\nInherits=base\n\n[16x16/apps]\nSize=16\n");
        tree.index("base/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        let want = tree.file("base/16x16/apps/app.png");
        assert_eq!(find(&[tree.path("")], "t", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn a_closest_size_in_a_theme_is_taken_before_an_exact_size_in_an_inherited_theme() {
        let tree = Tree::new("theme_by_theme");
        tree.index("a/index.theme", "[Icon Theme]\nDirectories=48x48/apps\nInherits=b\n\n[48x48/apps]\nSize=48\n");
        tree.index("b/index.theme", "[Icon Theme]\nDirectories=24x24/apps\n\n[24x24/apps]\nSize=24\n");
        let want = tree.file("a/48x48/apps/app.png");
        tree.file("b/24x24/apps/app.png");
        assert_eq!(find(&[tree.path("")], "a", "app", 24, 1.0), Some(want));
    }

    #[test]
    fn a_cycle_of_inherited_themes_ends_and_finds_nothing() {
        let tree = Tree::new("cycle");
        tree.index("a/index.theme", "[Icon Theme]\nDirectories=16x16/apps\nInherits=b\n\n[16x16/apps]\nSize=16\n");
        tree.index("b/index.theme", "[Icon Theme]\nDirectories=16x16/apps\nInherits=a\n\n[16x16/apps]\nSize=16\n");
        fs::create_dir_all(tree.path("a/16x16/apps")).unwrap();
        assert_eq!(find(&[tree.path("")], "a", "missing", 16, 1.0), None);
    }

    #[test]
    fn a_theme_over_two_base_directories_uses_the_index_of_the_first_and_the_directories_of_both() {
        let tree = Tree::new("two_bases");
        tree.index(
            "first/t/index.theme",
            "[Icon Theme]\nDirectories=16x16/apps,48x48/apps\n\n[16x16/apps]\nSize=16\n\n[48x48/apps]\nSize=48\n",
        );
        tree.file("first/t/16x16/apps/other.png");
        let want = tree.file("second/t/48x48/apps/app.png");
        let bases = [tree.path("first"), tree.path("second")];
        assert_eq!(find(&bases, "t", "app", 48, 1.0), Some(want));
    }

    #[test]
    fn hicolor_is_searched_when_the_theme_is_not_installed() {
        let tree = Tree::new("hicolor");
        tree.index("hicolor/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        let want = tree.file("hicolor/16x16/apps/app.png");
        assert_eq!(find(&[tree.path("")], "not-installed", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn a_file_directly_in_a_base_directory_is_found_after_the_themes() {
        let tree = Tree::new("base_file");
        let want = tree.file("base/app.png");
        assert_eq!(find(&[tree.path("base")], "not-installed", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn a_pixmap_is_the_last_place_searched() {
        let tree = Tree::new("pixmap");
        let want = tree.file("pixmaps/app.svg");
        let pixmaps = [tree.path("pixmaps")];
        let found =
            lookup(&[tree.path("base")], &pixmaps, "none", "app", 16, 1.0, &mut loader(vec![]), &mut Probe::default());
        assert_eq!(found, Some(want));
    }

    #[test]
    fn an_absolute_path_is_given_back_when_it_is_an_image_file() {
        let tree = Tree::new("absolute");
        let want = tree.file("x/app.png");
        let text = tree.file("x/app.txt");
        let mut load = loader(vec![]);
        let mut probe = Probe::default();
        let mut ask = |name: &str| lookup(&[], &[], "t", name, 16, 1.0, &mut load, &mut probe);
        assert_eq!(ask(want.to_str().unwrap()), Some(want.clone()));
        assert_eq!(ask(text.to_str().unwrap()), None);
        assert_eq!(ask(tree.path("x/none.png").to_str().unwrap()), None);
    }

    #[test]
    fn a_file_url_has_its_percent_escapes_decoded() {
        let tree = Tree::new("file_url");
        let want = tree.file("with space/app.svg");
        let url = format!("file://{}", tree.path("with%20space/app.svg").display());
        assert_eq!(target(&url), Target::File(tree.path("with space/app.svg")));
        assert_eq!(find(&[], "t", &url, 16, 1.0), Some(want));
    }

    #[test]
    fn names_with_a_slash_dots_or_nothing_are_not_icons() {
        for name in ["../app", "a/../app", "a/app", "", ".", "..", "app\0x", "file://%zz/app.png"] {
            assert_eq!(target(name), Target::Invalid, "name {name:?}");
        }
        assert_eq!(target("app.icon"), Target::Themed);
        let tree = Tree::new("dots");
        tree.file("base/app.png");
        let bases = [tree.path("base")];
        assert_eq!(find(&bases, "t", "../app", 16, 1.0), None);
        assert_eq!(find(&bases, "t", "app", 16, 1.0), Some(tree.path("base/app.png")));
    }

    #[test]
    fn an_unknown_icon_is_none() {
        let tree = Tree::new("unknown");
        assert_eq!(find(&[tree.path("base")], "t", "nothing", 16, 1.0), None);
    }

    #[test]
    fn the_system_directories_follow_the_base_directory_specification() {
        let env = |name: &str| match name {
            "XDG_DATA_HOME" => Some("/data".to_string()),
            "XDG_DATA_DIRS" => Some("/usr/share:/opt/share".to_string()),
            _ => None,
        };
        let (bases, pixmaps) = system_dirs(env, Some(PathBuf::from("/home/u")));
        assert_eq!(
            bases,
            vec![
                PathBuf::from("/data/icons"),
                PathBuf::from("/home/u/.icons"),
                PathBuf::from("/usr/share/icons"),
                PathBuf::from("/opt/share/icons"),
            ]
        );
        assert_eq!(pixmaps, vec![PathBuf::from("/usr/share/pixmaps"), PathBuf::from("/opt/share/pixmaps")]);
        let (bases, pixmaps) = system_dirs(|_| None, Some(PathBuf::from("/home/u")));
        assert_eq!(bases[0], PathBuf::from("/home/u/.local/share/icons"));
        assert_eq!(pixmaps, vec![PathBuf::from("/usr/local/share/pixmaps"), PathBuf::from("/usr/share/pixmaps")]);
    }

    #[test]
    fn the_variable_lists_directories_and_leaves_empty_entries_out() {
        assert_eq!(env_dirs("/a::/b:"), vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(env_dirs("").is_empty());
    }

    #[test]
    fn a_second_lookup_reads_nothing_from_disk() {
        let tree = Tree::new("second");
        tree.index("t/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        tree.file("t/16x16/apps/app.png");
        let bases = [tree.path("")];
        let mut icons = Icons::new(vec![]);
        let first = icons.find(Duration::from_secs(0), &bases, "t", "app", 16, 1.0);
        let calls = icons.probe.calls;
        let second = icons.find(Duration::from_secs(1), &bases, "t", "app", 16, 1.0);
        assert_eq!(first, second);
        assert!(first.is_some());
        assert_eq!(icons.probe.calls, calls, "the second lookup makes no file system call");
    }

    #[test]
    fn a_new_icon_is_found_after_the_check_and_a_missing_one_is_cached_until_then() {
        let tree = Tree::new("new_icon");
        tree.index("t/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        fs::create_dir_all(tree.path("t/16x16/apps")).unwrap();
        let bases = [tree.path("")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "app", 16, 1.0), None);
        let want = tree.file("t/16x16/apps/app.png");
        // The directory gets a time of its own, so that the change is seen whatever the clock's resolution.
        let later = SystemTime::UNIX_EPOCH + Duration::from_secs(4_000_000_000);
        fs::File::open(tree.path("t/16x16/apps")).unwrap().set_modified(later).unwrap();
        assert_eq!(icons.find(Duration::from_secs(1), &bases, "t", "app", 16, 1.0), None, "cached until the check");
        assert_eq!(icons.find(Duration::from_secs(5), &bases, "t", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn a_directory_created_later_inside_an_existing_one_is_noticed_at_the_check() {
        let tree = Tree::new("subdir_later");
        tree.index("t/index.theme", "[Icon Theme]\nDirectories=48x48/apps\n\n[48x48/apps]\nSize=48\n");
        fs::create_dir_all(tree.path("t/48x48")).unwrap();
        let bases = [tree.path("")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "app", 48, 1.0), None);
        let want = tree.file("t/48x48/apps/app.png");
        // The parent gets a time of its own, so that the change is seen whatever the clock's resolution.
        let later = SystemTime::UNIX_EPOCH + Duration::from_secs(4_000_000_000);
        fs::File::open(tree.path("t/48x48")).unwrap().set_modified(later).unwrap();
        assert_eq!(icons.find(Duration::from_secs(1), &bases, "t", "app", 48, 1.0), None, "cached until the check");
        assert_eq!(icons.find(Duration::from_secs(5), &bases, "t", "app", 48, 1.0), Some(want));
    }

    #[test]
    fn a_second_missing_name_in_a_theme_makes_no_probe_of_its_directories() {
        let tree = Tree::new("list_once");
        tree.index(
            "base/t/index.theme",
            "[Icon Theme]\nDirectories=16x16/apps,24x24/apps\n\n[16x16/apps]\nSize=16\n\n[24x24/apps]\nSize=24\n",
        );
        tree.file("base/t/16x16/apps/app.png");
        tree.file("base/t/24x24/apps/other.svg");
        let bases = [tree.path("base")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "gone1", 16, 1.0), None);
        let first = icons.probe.calls;
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "gone2", 16, 1.0), None);
        let second = icons.probe.calls - first;
        // The listings of the directories are kept, so a second missing name makes no call at all.
        assert_eq!(second, 0, "the second missing name made {second} calls");
    }

    #[test]
    fn a_name_that_is_not_found_is_cached_too() {
        let tree = Tree::new("none_cached");
        let bases = [tree.path("base")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "app", 16, 1.0), None);
        let calls = icons.probe.calls;
        assert_eq!(icons.find(Duration::from_secs(2), &bases, "t", "app", 16, 1.0), None);
        assert_eq!(icons.probe.calls, calls);
    }

    /// Writes an `index.theme` of 100 directories (`{n}x{n}/apps` for n from 16) at `rel`, and a picture in the first ten
    /// of them, so that ten of the hundred exist.
    fn theme_of_a_hundred(tree: &Tree, rel: &str) {
        let dirs: Vec<String> = (0..100).map(|i| format!("{0}x{0}/apps", 16 + i)).collect();
        let mut text = format!("[Icon Theme]\nDirectories={}\n\n", dirs.join(","));
        for (i, dir) in dirs.iter().enumerate() {
            text.push_str(&format!("[{dir}]\nSize={}\n\n", 16 + i));
        }
        tree.index(&format!("{rel}/index.theme"), &text);
        for dir in dirs.iter().take(10) {
            tree.file(&format!("{rel}/{dir}/other.png"));
        }
    }

    #[test]
    fn a_base_without_the_theme_costs_a_small_fixed_number_of_calls() {
        let tree = Tree::new("base_cost");
        for base in ["with0", "with1", "with2"] {
            theme_of_a_hundred(&tree, &format!("{base}/t"));
        }
        let three = [tree.path("with0"), tree.path("with1"), tree.path("with2")];
        let calls = |bases: &[PathBuf]| {
            let mut icons = Icons::new(vec![]);
            assert_eq!(icons.find(Duration::from_secs(0), bases, "t", "gone", 16, 1.0), None);
            icons.probe.calls
        };
        let few = calls(&three);
        // Forty bases that exist and have no theme: some before, some between and some after the three.
        let plain: Vec<PathBuf> = (0..40).map(|n| tree.path(&format!("plain{n}"))).collect();
        for path in &plain {
            fs::create_dir_all(path).unwrap();
        }
        let mut mixed = plain[..20].to_vec();
        mixed.push(three[0].clone());
        mixed.extend_from_slice(&plain[20..30]);
        mixed.push(three[1].clone());
        mixed.extend_from_slice(&plain[30..]);
        mixed.push(three[2].clone());
        let many = calls(&mixed);
        assert!(many <= few + 4 * 40, "{} calls more for 40 bases without the theme", many.saturating_sub(few));
        // Forty bases that do not exist at all: one call each.
        let absent: Vec<PathBuf> = (0..40).map(|n| tree.path(&format!("absent{n}"))).collect();
        let mut all = absent[..20].to_vec();
        all.extend(three.iter().cloned());
        all.extend_from_slice(&absent[20..]);
        let with_absent = calls(&all);
        assert!(with_absent <= few + 40, "{} calls more for 40 missing bases", with_absent.saturating_sub(few));
    }

    #[test]
    fn a_theme_is_listed_instead_of_probed() {
        let tree = Tree::new("listed");
        theme_of_a_hundred(&tree, "base/t");
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &[tree.path("base")], "t", "gone", 16, 1.0), None);
        assert!(icons.probe.calls < 50, "{} calls for a theme of 100 directories", icons.probe.calls);
    }

    #[test]
    fn a_theme_installed_later_in_a_base_without_it_is_found_at_the_check() {
        let tree = Tree::new("installed_later");
        fs::create_dir_all(tree.path("base")).unwrap();
        let bases = [tree.path("base")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "app", 16, 1.0), None);
        tree.index("base/t/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        let want = tree.file("base/t/16x16/apps/app.png");
        // The base gets a time of its own, so that the change is seen whatever the clock's resolution.
        let later = SystemTime::UNIX_EPOCH + Duration::from_secs(4_000_000_000);
        fs::File::open(tree.path("base")).unwrap().set_modified(later).unwrap();
        assert_eq!(icons.find(Duration::from_secs(1), &bases, "t", "app", 16, 1.0), None, "cached until the check");
        assert_eq!(icons.find(Duration::from_secs(5), &bases, "t", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn a_base_directory_made_later_is_found_at_the_check() {
        let tree = Tree::new("base_later");
        let bases = [tree.path("base")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "app", 16, 1.0), None);
        let want = tree.file("base/t/16x16/apps/app.png");
        tree.index("base/t/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        assert_eq!(icons.find(Duration::from_secs(5), &bases, "t", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn a_first_level_directory_made_later_is_found_at_the_check() {
        let tree = Tree::new("level1_later");
        tree.index("base/t/index.theme", "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\n");
        let bases = [tree.path("base")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &bases, "t", "app", 16, 1.0), None);
        let want = tree.file("base/t/16x16/apps/app.png");
        // The theme directory is the deepest parent that exists: its time is the one that changes.
        let later = SystemTime::UNIX_EPOCH + Duration::from_secs(4_000_000_000);
        fs::File::open(tree.path("base/t")).unwrap().set_modified(later).unwrap();
        assert_eq!(icons.find(Duration::from_secs(1), &bases, "t", "app", 16, 1.0), None, "cached until the check");
        assert_eq!(icons.find(Duration::from_secs(5), &bases, "t", "app", 16, 1.0), Some(want));
    }

    #[test]
    fn linked_directories_of_a_theme_are_followed() {
        let tree = Tree::new("linked");
        tree.index(
            "t/index.theme",
            "[Icon Theme]\nDirectories=16x16/apps,24x24/apps\n\n[16x16/apps]\nSize=16\n\n[24x24/apps]\nSize=24\n",
        );
        tree.file("elsewhere/16x16/apps/app.png");
        std::os::unix::fs::symlink(tree.path("elsewhere/16x16"), tree.path("t/16x16")).unwrap();
        // A dangling link is no directory of the theme and does no harm.
        std::os::unix::fs::symlink(tree.path("nowhere"), tree.path("t/24x24")).unwrap();
        let want = tree.path("t/16x16/apps/app.png");
        assert_eq!(find(&[tree.path("")], "t", "app", 16, 1.0), Some(want.clone()));
        assert_eq!(find(&[tree.path("")], "t", "app", 24, 1.0), Some(want));
    }

    /// The cost of the lookup (ADR 0106): a theme of 120 directories and 3,000 names, looked up 50 and 200 names at a
    /// time, first with half of them missing and then again. Run with `--ignored --nocapture`; the numbers go to ADR 0106.
    #[test]
    #[ignore]
    fn cost_of_a_theme_of_three_thousand_names() {
        let tree = Tree::new("cost");
        let dirs: Vec<String> = (0..120).map(|i| format!("d{i}/apps")).collect();
        let mut text = format!("[Icon Theme]\nDirectories={}\n\n", dirs.join(","));
        for (i, dir) in dirs.iter().enumerate() {
            text.push_str(&format!("[{dir}]\nSize={}\n\n", 16 + i));
            for k in 0..25 {
                tree.file(&format!("t/{dir}/icon{i}_{k}.png"));
            }
        }
        tree.index("t/index.theme", &text);
        // Half of the names exist (each in the directory of its size), half do not and are searched to the end.
        let names: Vec<(String, u32)> = (0..200)
            .map(|n| {
                if n % 2 == 0 {
                    (format!("icon{}_{}", n % 120, n % 25), 16 + (n % 120) as u32)
                } else {
                    (format!("gone{n}"), 16)
                }
            })
            .collect();
        let bases = [tree.path("")];
        let timed = |icons: &mut Icons, names: &[(String, u32)]| {
            let start = Instant::now();
            for (name, size) in names {
                icons.find(Duration::from_secs(0), &bases, "t", name, *size, 1.0);
            }
            start.elapsed()
        };
        // One name on a cold cache: the first name of the list exists, the second one does not.
        let one_found = timed(&mut Icons::new(vec![]), &names[..1]);
        let one_missing = timed(&mut Icons::new(vec![]), &names[1..2]);
        let first_50 = timed(&mut Icons::new(vec![]), &names[..50]);
        let mut icons = Icons::new(vec![]);
        let first_200 = timed(&mut icons, &names);
        let second_200 = timed(&mut icons, &names);
        println!(
            "icons cost, test profile: one name found first {one_found:?}, one name missing first {one_missing:?}, \
             50 names first {first_50:?}, 200 names first {first_200:?}, 200 again {second_200:?}"
        );
    }

    #[test]
    fn the_answers_are_emptied_at_4096_so_that_a_long_run_stays_small_and_an_icon_is_still_found() {
        let tree = Tree::new("answers-limit");
        let icon = tree.file("found/star.png");
        let found = [tree.path("found")];
        let mut icons = Icons::new(vec![]);
        assert_eq!(icons.find(Duration::from_secs(0), &found, "t", "star", 16, 1.0), Some(icon.clone()));
        // A different directory each time makes a new answer: 5000 of them and the first one again.
        for n in 0..5000 {
            let bases = [tree.path(&format!("dir{n}"))];
            icons.find(Duration::from_secs(0), &bases, "t", "star", 16, 1.0);
            assert!(icons.answers.len() <= ANSWERS_LIMIT, "{} answers after {n} lookups", icons.answers.len());
        }
        assert_eq!(icons.find(Duration::from_secs(0), &found, "t", "star", 16, 1.0), Some(icon));
    }
}
