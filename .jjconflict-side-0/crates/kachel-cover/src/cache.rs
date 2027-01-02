//! The cache of the covers: one file per address, named by a 128 bit hash of the address, in a directory of its own
//! (mode 0700). The oldest files go when there are too many or they are too large. Only files of the cache's own name
//! pattern (32 lowercase hex digits, then `.png` or `.jpg`) are ever deleted.

use crate::{picture_ext, Config, CoverError};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const FNV_OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
const FNV_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

/// The name of the cache file of an address: FNV-1a with 128 bits, as 32 hex digits. The hash is not secret; it only
/// names files, and a collision would show a picture of another address, so it is kept wide.
pub(crate) fn name(url: &str) -> String {
    let hash = url.bytes().fold(FNV_OFFSET, |h, b| (h ^ b as u128).wrapping_mul(FNV_PRIME));
    format!("{hash:032x}")
}

/// Whether a file name is one of the cache's own: 32 lowercase hex digits, then `.png` or `.jpg`.
fn is_own(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else { return false };
    (ext == "png" || ext == "jpg") && is_hash(stem)
}

/// Whether a file name is a temporary file of ours: the hash, the process id, then `.part`.
fn is_own_part(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    let [stem, pid, ext] = parts[..] else { return false };
    ext == "part" && is_hash(stem) && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())
}

/// 32 lowercase hex digits: the name of an address.
fn is_hash(stem: &str) -> bool {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    stem.len() == 32 && stem.bytes().all(hex)
}

/// The cached file of `name`, when there is one that decodes. A hit renews its time. A file that does not decode is
/// deleted, and `None` is the answer.
pub(crate) fn hit(dir: &Path, name: &str) -> Result<Option<PathBuf>, CoverError> {
    hit_using(dir, name, renew)
}

/// Sets the time of a file to now.
fn renew(path: &Path) -> io::Result<()> {
    File::open(path)?.set_modified(SystemTime::now())
}

/// `hit`, with the renewal given: a hit counts even when its time cannot be renewed (the file is still the picture of
/// the address; only the order of the eviction is off).
fn hit_using(dir: &Path, name: &str, renew: impl Fn(&Path) -> io::Result<()>) -> Result<Option<PathBuf>, CoverError> {
    for ext in ["png", "jpg"] {
        let path = dir.join(format!("{name}.{ext}"));
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| CoverError::Cache(e.to_string()))?;
        if picture_ext(&bytes).ok() == Some(ext) {
            let _ = renew(&path);
            return Ok(Some(path));
        }
        let _ = fs::remove_file(&path);
    }
    Ok(None)
}

/// Writes the picture of `name` into the cache under its extension, then makes room for it.
pub(crate) fn store(config: &Config, name: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, CoverError> {
    let dir = &config.cache_dir;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| CoverError::Cache(e.to_string()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| CoverError::Cache(e.to_string()))?;
    // The process id is in the name: two programs may load one address at once.
    let temporary = dir.join(format!("{name}.{}.part", std::process::id()));
    let path = dir.join(format!("{name}.{ext}"));
    let written =
        File::create(&temporary).and_then(|mut file| file.write_all(bytes)).and_then(|_| fs::rename(&temporary, &path));
    if let Err(e) = written {
        let _ = fs::remove_file(&temporary);
        return Err(CoverError::Cache(e.to_string()));
    }
    evict(dir, config.max_files, config.max_cache_bytes);
    Ok(path)
}

/// A temporary file of ours that is older than this was left by a program that died: it is deleted.
const STALE_PART: Duration = Duration::from_secs(60 * 60);

/// Deletes the stale temporary files of ours, then the oldest files of the cache's own pattern until there are at most
/// `max_files` and `max_bytes`. Files that cannot be read or deleted are left as they are, and a file that is not of
/// the cache's names is never deleted.
fn evict(dir: &Path, max_files: usize, max_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    let mut own: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some(meta) = entry.metadata().ok().filter(|m| m.is_file()) else { continue };
        let Ok(modified) = meta.modified() else { continue };
        if is_own_part(&file_name) {
            if now.duration_since(modified).is_ok_and(|age| age >= STALE_PART) {
                let _ = fs::remove_file(entry.path());
            }
        } else if is_own(&file_name) {
            own.push((modified, meta.len(), entry.path()));
        }
    }
    own.sort_by_key(|(modified, _, _)| *modified);
    let mut count = own.len();
    let mut total: u64 = own.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in own {
        if count <= max_files && total <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            count -= 1;
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_counts_when_its_time_cannot_be_renewed() {
        // The time cannot be set (here: always refused): the file is still the picture of the address, so it is a hit.
        let dir = std::env::temp_dir().join(format!("kc-cache-{}-renew", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let name = name("https://example.org/renew.png");
        let path = dir.join(format!("{name}.png"));
        fs::write(&path, include_bytes!("../../../examples/bar/pill.png")).unwrap();
        let refused = |_: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(hit_using(&dir, &name, refused).unwrap(), Some(path.clone()));
        assert!(path.exists(), "a hit is not deleted");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_temporary_file_of_ours_goes_and_the_others_stay() {
        // Two programs may load one address at once: a temporary file has the process id in its name. One of ours that
        // is older than an hour is left by a program that died; a fresh one is in use; a foreign one is never ours.
        let dir = std::env::temp_dir().join(format!("kc-part-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let name = name("https://example.org/part.png");
        let stale = dir.join(format!("{name}.4242.part"));
        let fresh = dir.join(format!("{name}.4243.part"));
        let foreign = dir.join("notes.part");
        for (path, minutes) in [(&stale, 61), (&fresh, 5), (&foreign, 600)] {
            fs::write(path, b"partly written").unwrap();
            let when = SystemTime::now() - Duration::from_secs(minutes * 60);
            File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
        }
        evict(&dir, 200, u64::MAX);
        assert!(!stale.exists(), "an own temporary file older than an hour must go");
        assert!(fresh.exists(), "an own temporary file of less than an hour stays");
        assert!(foreign.exists(), "a foreign .part file is never deleted");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_is_32_hex_digits_and_differs_by_address() {
        let a = name("https://example.org/a.png");
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_ne!(a, name("https://example.org/b.png"));
        assert!(is_own(&format!("{a}.png")));
        assert!(is_own_part(&format!("{a}.7.part")) && !is_own_part(&format!("{a}.part")));
        assert!(!is_own_part(&format!("{a}.x.part")) && !is_own_part("notes.7.part"));
        assert!(!is_own("notes.txt") && !is_own(&format!("{a}.part")));
    }
}
