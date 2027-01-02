//! The embedded standard packages as real files (#204, ADR 0086). A definition or a reference that lands in `std/...`
//! opens `$XDG_CACHE_HOME/kachel/std/VERSION-HASH/std/str/str.kl` (else `$HOME/.cache/...`): every editor can open a
//! file. HASH is a hash of all embedded texts, so a file written by another binary is never shown as this one's text.
//! The files are read-only; a file whose text differs from the embedded one is written again.

use kachel_sema::query::{FileRef, Query};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The directory of the embedded files of this binary, or `None` when neither `XDG_CACHE_HOME` nor `HOME` is set.
pub fn root() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base),
        None => PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?).join(".cache"),
    };
    Some(base.join("kachel").join("std").join(version()))
}

/// `VERSION-HASH`: the version of the binary and a hash of every embedded package's path, file names and texts. Every
/// request asks for it, so it is computed once.
fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(hash_version)
}

fn hash_version() -> String {
    let mut hasher = DefaultHasher::new();
    for package in kachel_std::PACKAGES {
        package.path.hash(&mut hasher);
        for (name, text) in package.files {
            name.hash(&mut hasher);
            text.hash(&mut hasher);
        }
    }
    format!("{}-{:016x}", env!("CARGO_PKG_VERSION"), hasher.finish())
}

/// The embedded package of a path inside the directory, such as `std/str` for `.../std/str/str.kl`.
pub fn package_of_path(path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root()?).ok()?;
    Some(rel.parent()?.to_str()?.to_string()).filter(|package| !package.is_empty())
}

/// The file of the analysis at `path`, if `path` is one of the files of the directory.
pub fn locate(q: &Query, path: &Path) -> Option<FileRef> {
    let rel = path.strip_prefix(root()?).ok()?.to_str()?.to_string();
    q.files().into_iter().find(|&at| q.embedded(at) && q.path(at) == rel)
}

/// Writes the files of the embedded package that `file` is in, unless they are there with the same texts. Returns the
/// reason when that fails, for the message of the server.
pub fn write_package(q: &Query, file: FileRef) -> Result<(), String> {
    let root = root().ok_or("neither XDG_CACHE_HOME nor HOME is set")?;
    for at in q.files() {
        if at.package != file.package {
            continue;
        }
        let path = root.join(q.path(at));
        write_file(&path, q.source(at)).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Writes `text` to `path` unless the file has that text already. The text goes to a temporary name first, which is
/// renamed over the file; the file is read-only afterwards.
fn write_file(path: &Path, text: &str) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temporary = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o444))?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}
