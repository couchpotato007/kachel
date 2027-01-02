//! `file://` URIs: the path of a URI (percent-decoded) and the URI of a path (percent-encoded outside the unreserved
//! characters and `/`). Other schemes have no path here.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The absolute path a `file://` URI names, or `None` for another scheme or a malformed escape.
pub fn path_of_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(&percent_decode(rest)?)))
}

fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// The `file://` URI of an absolute path.
pub fn uri_of_path(path: &Path) -> String {
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_round_trip() {
        let path = Path::new("/home/a b/ä.kl");
        let uri = uri_of_path(path);
        assert_eq!(uri, "file:///home/a%20b/%C3%A4.kl");
        assert_eq!(path_of_uri(&uri).as_deref(), Some(path));
    }

    #[test]
    fn other_schemes_and_bad_escapes_have_no_path() {
        assert!(path_of_uri("untitled:Untitled-1").is_none());
        assert!(path_of_uri("file:///a%zz").is_none());
        assert!(path_of_uri("file://host/a").is_none());
    }
}
