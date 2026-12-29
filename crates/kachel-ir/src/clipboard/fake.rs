//! The fake of `kachel/clipboard` for `--fake clipboard=FILE` (ADR 0115, #292). The file gives the copies that are in the
//! history when the run starts (`entries`, recorded in their order, so the last is on top), and `events`: each
//! `{"after_ms": N, "copy": COPY}` makes a copy when its time comes. A COPY is `{"text": "..."}` or `{"picture": "FILE"}`
//! (a path relative to the file), and `"secret": true` marks a copy that a password manager made: it is not recorded.
//! The file is checked as a whole when it is read (E0513): a copy with neither or both of a text and a picture, a picture
//! file that cannot be read, and a negative `after_ms` are refused, and the message names the place.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use super::history::Content;

/// One copy of the file: what was copied, and whether it is secret (not recorded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeCopy {
    pub content: Content,
    pub secret: bool,
}

/// One scripted event: the copy happens when `after_ms` has passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeEvent {
    pub after_ms: i64,
    pub copy: FakeCopy,
}

/// A checked file: the entries at the start, and the script.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeFile {
    pub entries: Vec<FakeCopy>,
    pub events: Vec<FakeEvent>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    entries: Vec<RawCopy>,
    #[serde(default)]
    events: Vec<RawEvent>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCopy {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    secret: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    after_ms: i64,
    copy: RawCopy,
}

/// Reads the contents of a fake clipboard file; `dir` is the directory of the file, where its pictures are. The error is
/// the message of E0513.
pub fn parse_fake_clipboard(text: &str, dir: &Path) -> Result<FakeFile, String> {
    let raw: RawFile = serde_json::from_str(text).map_err(|e| format!("the fake clipboard file is not valid: {e}"))?;
    let mut file = FakeFile::default();
    for (index, copy) in raw.entries.iter().enumerate() {
        file.entries.push(copy_of(copy, dir, &format!("entries[{index}]"))?);
    }
    for (index, event) in raw.events.iter().enumerate() {
        let place = format!("events[{index}]");
        if event.after_ms < 0 {
            return Err(format!(
                "the fake clipboard file: {place}.after_ms must be zero or more, found {}",
                event.after_ms
            ));
        }
        let copy = copy_of(&event.copy, dir, &format!("{place}.copy"))?;
        file.events.push(FakeEvent { after_ms: event.after_ms, copy });
    }
    Ok(file)
}

/// The copy of one COPY of the file: a text, or the picture in its file.
fn copy_of(raw: &RawCopy, dir: &Path, place: &str) -> Result<FakeCopy, String> {
    let content = match (&raw.text, &raw.picture) {
        (Some(text), None) => Content::Text(Arc::from(text.as_str())),
        (None, Some(path)) => {
            let file: PathBuf = dir.join(path);
            let bytes = std::fs::read(&file).map_err(|e| {
                format!("the fake clipboard file: {place}.picture: cannot read {}: {e}", file.display())
            })?;
            Content::Picture { mime: Arc::from(mime_of(&bytes)), bytes: Arc::from(bytes) }
        }
        _ => {
            return Err(format!("the fake clipboard file: {place} needs exactly one of `text` and `picture`"));
        }
    };
    Ok(FakeCopy { content, secret: raw.secret })
}

/// The mime type of a picture by its first bytes: PNG, JPEG or WebP; anything else has none of these.
fn mime_of(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

/// The state of the fake while the run goes: the entries and the script, which the run takes at its start, the accepted
/// actions as JSON lines (`fake.log service=clipboard`), and the file of `--fake-log`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeClipboard {
    pub entries: Vec<FakeCopy>,
    pub events: Vec<FakeEvent>,
    pub log: Vec<String>,
    pub log_file: Option<PathBuf>,
}

impl FakeClipboard {
    /// The state of a checked file, with its whole script waiting.
    pub fn new(file: FakeFile) -> FakeClipboard {
        FakeClipboard { entries: file.entries, events: file.events, log: Vec::new(), log_file: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A directory of one test with a PNG, a JPEG, a WebP and a text file in it.
    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-clipboard-fake-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the directory");
        fs::write(dir.join("a.png"), [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0]).expect("png");
        fs::write(dir.join("b.jpg"), [0xff, 0xd8, 0xff, 0xe0, 0]).expect("jpeg");
        let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
        webp.extend_from_slice(&[0; 4]);
        fs::write(dir.join("c.webp"), webp).expect("webp");
        fs::write(dir.join("broken.png"), b"not an image").expect("broken");
        dir
    }

    #[test]
    fn entries_and_events_are_read_with_their_secret_flag_and_their_mime_types() {
        let d = dir("read");
        let text = r#"{
            "entries": [{"text": "one"}, {"picture": "a.png"}, {"text": "pw", "secret": true}],
            "events": [{"after_ms": 500, "copy": {"picture": "b.jpg"}}, {"after_ms": 900, "copy": {"picture": "c.webp"}}]
        }"#;
        let file = parse_fake_clipboard(text, &d).expect("a valid file");
        assert_eq!(file.entries.len(), 3);
        assert_eq!(file.entries[0].content, Content::Text(Arc::from("one")));
        assert!(!file.entries[0].secret);
        assert!(file.entries[2].secret);
        match &file.entries[1].content {
            Content::Picture { mime, bytes } => {
                assert_eq!(&**mime, "image/png");
                assert_eq!(bytes.len(), 10);
            }
            other => panic!("a picture, found {other:?}"),
        }
        assert_eq!(file.events[0].after_ms, 500);
        assert!(matches!(&file.events[0].copy.content, Content::Picture { mime, .. } if &**mime == "image/jpeg"));
        assert!(matches!(&file.events[1].copy.content, Content::Picture { mime, .. } if &**mime == "image/webp"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_picture_that_is_not_png_jpeg_or_webp_has_no_known_mime_type() {
        let d = dir("unknown");
        let file = parse_fake_clipboard(r#"{"entries": [{"picture": "broken.png"}]}"#, &d).expect("valid");
        assert!(
            matches!(&file.entries[0].content, Content::Picture { mime, .. } if &**mime == "application/octet-stream")
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_copy_needs_exactly_one_of_text_and_picture() {
        let d = dir("both");
        let neither = parse_fake_clipboard(r#"{"entries": [{}]}"#, &d).unwrap_err();
        assert_eq!(neither, "the fake clipboard file: entries[0] needs exactly one of `text` and `picture`");
        let both =
            parse_fake_clipboard(r#"{"events": [{"after_ms": 1, "copy": {"text": "a", "picture": "a.png"}}]}"#, &d)
                .unwrap_err();
        assert_eq!(both, "the fake clipboard file: events[0].copy needs exactly one of `text` and `picture`");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_picture_file_that_cannot_be_read_and_a_negative_time_are_refused_with_their_place() {
        let d = dir("missing");
        let missing = parse_fake_clipboard(r#"{"entries": [{"picture": "nope.png"}]}"#, &d).unwrap_err();
        assert!(missing.starts_with("the fake clipboard file: entries[0].picture: cannot read "), "{missing}");
        let late = parse_fake_clipboard(r#"{"events": [{"after_ms": -1, "copy": {"text": "a"}}]}"#, &d).unwrap_err();
        assert_eq!(late, "the fake clipboard file: events[0].after_ms must be zero or more, found -1");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unknown_field_is_not_valid() {
        let d = dir("unknown-field");
        let text = parse_fake_clipboard(r#"{"entriez": []}"#, &d).unwrap_err();
        assert!(text.starts_with("the fake clipboard file is not valid"), "{text}");
        let _ = fs::remove_dir_all(&d);
    }
}
