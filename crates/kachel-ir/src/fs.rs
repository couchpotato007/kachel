//! The files of `std/fs` (ADR 0093): the direct read and the write of small text files, and the directories of the user. With
//! `--fake fs=DIR` the files are those of `DIR`, and the writes stay in memory.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

/// The longest text a program reads or writes, in bytes.
pub const LIMIT: usize = 1 << 20;

/// The home directory of the user in a run with a fake.
const FAKE_HOME: &str = "/home/user";

/// The `--fake fs=DIR` of a run: the directory that stands for `/`, the texts written so far by path, and the log. An earlier
/// generation of the run hands them on (ADR 0053, point 1).
#[derive(Debug, Clone, Default)]
pub struct FakeFs {
    pub dir: PathBuf,
    pub log: Option<PathBuf>,
    pub written: BTreeMap<PathBuf, String>,
    /// The writes as the JSON lines of the fake log, for `fake.log` of the inspector (ADR 0031).
    pub recorded: Vec<String>,
}

/// A directory that a program asks for (`fs.state_dir()` and its neighbours); the number is the argument of `dir_raw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserDir {
    State,
    Config,
    Cache,
    Home,
}

impl UserDir {
    /// The directory of `tag`, the argument that `std/fs` gives to `dir_raw`.
    pub fn from_tag(tag: i64) -> UserDir {
        match tag {
            0 => UserDir::State,
            1 => UserDir::Config,
            2 => UserDir::Cache,
            _ => UserDir::Home,
        }
    }

    /// The variable that names the directory, and its place below the home directory without it (XDG base directories).
    fn xdg(self) -> Option<(&'static str, &'static str)> {
        match self {
            UserDir::State => Some(("XDG_STATE_HOME", ".local/state")),
            UserDir::Config => Some(("XDG_CONFIG_HOME", ".config")),
            UserDir::Cache => Some(("XDG_CACHE_HOME", ".cache")),
            UserDir::Home => None,
        }
    }
}

/// The files of a run: the real ones, or a fake.
#[derive(Debug, Default)]
pub struct Files {
    fake: Option<FakeFs>,
}

impl Files {
    pub fn new(fake: Option<FakeFs>) -> Files {
        Files { fake }
    }

    /// The fake as it is now, for the next generation of the run.
    pub fn fake(&self) -> Option<&FakeFs> {
        self.fake.as_ref()
    }

    /// The path of a directory of the user, without a slash at the end.
    pub fn dir(&self, dir: UserDir) -> String {
        let home = match &self.fake {
            Some(_) => PathBuf::from(FAKE_HOME),
            None => std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or("/".into()),
        };
        let path = match dir.xdg() {
            None => home,
            Some((variable, below)) => {
                // The specification says to ignore a path that is not absolute.
                let named = std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
                named.filter(|_| self.fake.is_none()).unwrap_or_else(|| home.join(below))
            }
        };
        path.to_string_lossy().into_owned()
    }

    /// The absolute path that `path` names: it starts with `/`, or with `~/` for the home directory.
    fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let full = match path.strip_prefix("~/") {
            Some(rest) => Path::new(&self.dir(UserDir::Home)).join(rest),
            None if path.starts_with('/') => PathBuf::from(path),
            None => return Err("the path must start with / or ~/".to_string()),
        };
        Ok(full)
    }

    /// The text of the file `path`. The error is a sentence for the user.
    pub fn read(&self, path: &str) -> Result<String, String> {
        self.read_at(path).map_err(|why| format!("cannot read {path}: {why}"))
    }

    fn read_at(&self, path: &str) -> Result<String, String> {
        let full = self.resolve(path)?;
        let Some(fake) = &self.fake else {
            return read_file(&full);
        };
        let full = plain(&full);
        match fake.written.get(&full) {
            Some(text) => Ok(text.clone()),
            None => read_file(&fake.real(&full)),
        }
    }

    /// Writes `text` as the file `path`, with the directories that are missing. Whoever reads the file sees the old or the new
    /// text, never a part of it.
    pub fn write(&mut self, path: &str, text: &str) -> Result<(), String> {
        self.write_at(path, text).map_err(|why| format!("cannot write {path}: {why}"))
    }

    fn write_at(&mut self, path: &str, text: &str) -> Result<(), String> {
        let full = self.resolve(path)?;
        if text.len() > LIMIT {
            return Err(too_long());
        }
        let Some(fake) = &mut self.fake else {
            return write_file(&full, text);
        };
        let full = plain(&full);
        fake.check(&full)?;
        fake.record(json!({"WriteFile": {"path": full.to_string_lossy(), "text": text}}).to_string());
        fake.written.insert(full, text.to_string());
        Ok(())
    }
}

impl FakeFs {
    /// Where the file `path` of the program is on the disk.
    fn real(&self, path: &Path) -> PathBuf {
        self.dir.join(path.strip_prefix("/").unwrap_or(path))
    }

    /// Refuses a write that a real disk refuses as well: to a directory, or below a file.
    fn check(&self, path: &Path) -> Result<(), String> {
        let is_dir = self.real(path).is_dir() || self.written.keys().any(|p| p != path && p.starts_with(path));
        if is_dir {
            return Err("it is a directory".to_string());
        }
        for parent in path.ancestors().skip(1) {
            if self.written.contains_key(parent) || self.real(parent).is_file() {
                return Err(format!("{} is not a directory", parent.display()));
            }
        }
        Ok(())
    }

    fn record(&mut self, line: String) {
        if let Some(log) = &self.log {
            append_log(log, &line);
        }
        self.recorded.push(line);
    }
}

/// Appends a line to the log of the fakes (`--fake-log FILE`).
pub(crate) fn append_log(path: &Path, line: &str) {
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path);
    if let Err(e) = file.and_then(|mut file| writeln!(file, "{line}")) {
        crate::logged_eprintln!("error[E0513]: cannot write the fake log {}: {e}", path.display());
    }
}

/// `path` without `.` and `..`, so that a path of the program stays below the directory of the fake.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

fn too_long() -> String {
    "it is longer than 1 MiB".to_string()
}

/// The reason of a failed file operation, in words that do not depend on the system.
fn reason(e: &std::io::Error) -> String {
    match e.kind() {
        ErrorKind::NotFound => "there is no such file".to_string(),
        ErrorKind::PermissionDenied => "permission denied".to_string(),
        ErrorKind::IsADirectory => "it is a directory".to_string(),
        _ => e.to_string(),
    }
}

fn read_file(path: &Path) -> Result<String, String> {
    // Opening a pipe would wait for its writer, so the kind of the file is asked first.
    let kind = std::fs::metadata(path).map_err(|e| reason(&e))?;
    if kind.is_dir() {
        return Err("it is a directory".to_string());
    }
    if !kind.is_file() {
        return Err("it is not a regular file".to_string());
    }
    let mut bytes = Vec::new();
    // The size in the metadata is 0 for the files of /proc and /sys, so the limit is on what is read.
    let file = std::fs::File::open(path).map_err(|e| reason(&e))?;
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| reason(&e))?;
    if bytes.len() > LIMIT {
        return Err(too_long());
    }
    String::from_utf8(bytes).map_err(|_| "it is not UTF-8".to_string())
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    // A link keeps pointing to its file: the file is replaced, not the link.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if target.is_dir() {
        return Err("it is a directory".to_string());
    }
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return Err("it is a directory".to_string());
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("its directory cannot be made: {}", reason(&e)))?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let beside = dir.join(format!(".{}.{}-{number}.tmp", name.to_string_lossy(), std::process::id()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&beside)?;
        file.write_all(text.as_bytes())?;
        if let Ok(old) = std::fs::metadata(&target) {
            file.set_permissions(old.permissions())?;
        }
        drop(file);
        std::fs::rename(&beside, &target)
    })();
    written.map_err(|e: std::io::Error| {
        let _ = std::fs::remove_file(&beside);
        reason(&e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// An empty directory of this test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-fs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        dir
    }

    fn at(dir: &Path, name: &str) -> String {
        dir.join(name).to_string_lossy().into_owned()
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).expect("the directory is read");
        let mut names: Vec<String> =
            entries.map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_write_makes_the_file_and_its_directories_and_replaces_it() {
        let dir = scratch("write");
        let mut files = Files::default();
        let path = at(&dir, "a/b/choice.json");
        files.write(&path, "one").expect("the file is new");
        assert_eq!(files.read(&path), Ok("one".to_string()));
        files.write(&path, "two").expect("the file is replaced");
        assert_eq!(files.read(&path), Ok("two".to_string()));
        assert_eq!(names(&dir.join("a/b")), ["choice.json"], "nothing is left beside it");
    }

    #[test]
    fn a_replaced_file_keeps_its_permissions_and_its_link() {
        let dir = scratch("link");
        let (file, link) = (dir.join("real"), dir.join("link"));
        std::fs::write(&file, "old").expect("a file");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("permissions");
        std::os::unix::fs::symlink(&file, &link).expect("a link");
        Files::default().write(&at(&dir, "link"), "new").expect("the write goes through the link");
        assert!(std::fs::symlink_metadata(&link).expect("the link").is_symlink());
        assert_eq!(std::fs::read_to_string(&file).expect("the file"), "new");
        assert_eq!(std::fs::metadata(&file).expect("the file").permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_directory_without_permission_refuses_the_write_and_keeps_the_file() {
        let dir = scratch("denied");
        std::fs::write(dir.join("kept"), "old").expect("a file");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).expect("permissions");
        // The superuser may write everywhere.
        let refused = std::fs::write(dir.join("probe"), "").is_err();
        let result = Files::default().write(&at(&dir, "kept"), "new");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("permissions");
        if refused {
            let path = at(&dir, "kept");
            assert_eq!(result, Err(format!("cannot write {path}: permission denied")));
            assert_eq!(std::fs::read_to_string(dir.join("kept")).expect("the file"), "old");
            assert_eq!(names(&dir), ["kept"]);
        }
    }

    #[test]
    fn what_is_no_small_text_file_is_an_error() {
        let dir = scratch("read");
        std::fs::write(dir.join("long"), vec![b'a'; LIMIT + 1]).expect("a file");
        std::fs::write(dir.join("full"), vec![b'a'; LIMIT]).expect("a file");
        std::fs::write(dir.join("bytes"), [0xff, 0xfe]).expect("a file");
        let files = Files::default();
        assert_eq!(files.read(&at(&dir, "full")).map(|text| text.len()), Ok(LIMIT));
        for (path, why) in [
            (at(&dir, "long"), "it is longer than 1 MiB"),
            (at(&dir, "bytes"), "it is not UTF-8"),
            (at(&dir, "none"), "there is no such file"),
            (at(&dir, ""), "it is a directory"),
            ("/dev/null".to_string(), "it is not a regular file"),
            ("choice.json".to_string(), "the path must start with / or ~/"),
        ] {
            assert_eq!(files.read(&path), Err(format!("cannot read {path}: {why}")));
        }
    }

    #[test]
    fn a_fake_reads_its_directory_and_keeps_the_writes_in_memory() {
        let dir = scratch("fake");
        std::fs::create_dir_all(dir.join("home/user")).expect("a directory");
        std::fs::write(dir.join("home/user/a"), "old").expect("a file");
        let mut files = Files::new(Some(FakeFs { dir: dir.clone(), ..FakeFs::default() }));
        assert_eq!(files.dir(UserDir::State), "/home/user/.local/state");
        assert_eq!(files.read("~/a"), Ok("old".to_string()));
        files.write("~/a", "new").expect("the write is kept");
        files.write("/home/user/../b/c", "deep").expect("the directory is made up");
        assert_eq!(files.read("/home/user/a"), Ok("new".to_string()));
        assert_eq!(files.read("/home/b/c"), Ok("deep".to_string()));
        assert_eq!(files.write("/home/b", "x"), Err("cannot write /home/b: it is a directory".to_string()));
        assert_eq!(files.write("~/a/x", "x"), Err("cannot write ~/a/x: /home/user/a is not a directory".to_string()));
        assert_eq!(files.read("/../../etc/passwd"), Err("cannot read /../../etc/passwd: there is no such file".into()));
        assert_eq!(std::fs::read_to_string(dir.join("home/user/a")).expect("the file"), "old");
        assert!(!dir.join("home/b").exists());
        assert_eq!(files.fake().expect("the fake").recorded.len(), 2);
    }
}
