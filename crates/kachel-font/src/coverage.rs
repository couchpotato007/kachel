//! The characters a face has a glyph for (M7-14, ADR 0079): its character map, as sorted ranges, read from the font
//! data. A face is read once per file version; a changed file is read again.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::Face;

/// The characters a face maps to glyphs, as sorted, disjoint, inclusive ranges of code points.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    ranges: Vec<(u32, u32)>,
}

impl Coverage {
    /// The coverage of the given characters (for tests and for faces made by hand).
    pub fn from_chars(chars: &str) -> Coverage {
        let mut points: Vec<u32> = chars.chars().map(u32::from).collect();
        Coverage::from_points(&mut points)
    }

    /// The ranges of the code points, which are sorted here.
    fn from_points(points: &mut Vec<u32>) -> Coverage {
        points.sort_unstable();
        points.dedup();
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for &point in points.iter() {
            match ranges.last_mut() {
                Some(range) if range.1 + 1 == point => range.1 = point,
                _ => ranges.push((point, point)),
            }
        }
        Coverage { ranges }
    }

    /// Whether the face has a glyph for `c`.
    pub fn contains(&self, c: char) -> bool {
        let point = u32::from(c);
        let index = self.ranges.partition_point(|range| range.1 < point);
        self.ranges.get(index).is_some_and(|range| range.0 <= point)
    }
}

/// The coverage of the face `index` of the font data `data` (a collection has one face per index). `None` when the data
/// is not a font with that face.
pub fn of_bytes(data: &[u8], index: u32) -> Option<Coverage> {
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let cmap = face.tables().cmap?;
    let mut points = Vec::new();
    for subtable in cmap.subtables {
        if subtable.is_unicode() {
            subtable.codepoints(|point| points.push(point));
        }
    }
    Some(Coverage::from_points(&mut points))
}

/// The coverage of `face`, cached by the file's length and modification time. A system face is mapped, a project face
/// is read into memory: a project file may be written over while the program runs, and a mapped file that is written
/// over ends the process (M7-14). `None` when the file cannot be read as a font.
pub fn of_face(face: &Face) -> Option<Arc<Coverage>> {
    let (path, index) = (face.path.as_path(), face.index);
    type Key = (PathBuf, u32);
    type Stamp = (u64, Option<SystemTime>);
    static CACHE: Mutex<BTreeMap<Key, (Stamp, Option<Arc<Coverage>>)>> = Mutex::new(BTreeMap::new());
    let meta = std::fs::metadata(path).ok()?;
    let stamp: Stamp = (meta.len(), meta.modified().ok());
    let key: Key = (path.to_path_buf(), index);
    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((known, coverage)) = cache.get(&key) {
        if *known == stamp {
            return coverage.clone();
        }
    }
    let coverage = if face.mapped {
        crate::map_file(path).ok().and_then(|data| of_bytes(&data, index)).map(Arc::new)
    } else {
        std::fs::read(path).ok().and_then(|data| of_bytes(&data, index)).map(Arc::new)
    };
    cache.insert(key, (stamp, coverage.clone()));
    coverage
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_font(name: &str) -> Vec<u8> {
        let path = format!("{}/../../tests/golden/system-fonts/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(&path).unwrap_or_else(|e| panic!("the test font {path}: {e}"))
    }

    #[test]
    fn a_face_covers_the_characters_it_has_glyphs_for() {
        let sans = of_bytes(&test_font("KachelSans-Regular.ttf"), 0).expect("the Kachel Sans face");
        assert!(sans.contains('A') && sans.contains(' ') && sans.contains('~'), "printable ASCII is covered");
        assert!(!sans.contains('日'), "Kachel Sans has no Japanese");
        assert!(!sans.contains('\u{1F600}'), "nor an emoji");
    }

    #[test]
    fn a_collection_has_one_coverage_per_face() {
        let data = test_font("KachelCJK.ttc");
        for index in 0..2 {
            let face = of_bytes(&data, index).expect("each face of the collection");
            assert!(
                face.contains('日') && face.contains('本') && face.contains('語'),
                "face {index} has the three characters"
            );
            assert!(!face.contains('ー'), "face {index} has no other characters");
        }
        assert!(of_bytes(&data, 2).is_none(), "no third face");
    }

    #[test]
    fn the_coverage_of_a_string_is_its_characters() {
        let cover = Coverage::from_chars("ab\u{301}");
        assert!(cover.contains('a') && cover.contains('b') && cover.contains('\u{301}'));
        assert!(!cover.contains('c'));
    }

    /// A face of the emoji test font at `path`.
    fn emoji_face(path: PathBuf, mapped: bool) -> Face {
        Face {
            family: "Kachel Emoji".into(),
            weight: 400,
            weights: (400, 400),
            italic: false,
            path,
            index: 0,
            mapped,
            color: true,
        }
    }

    fn emoji_font() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts/KachelEmoji.ttf"))
    }

    #[test]
    fn a_file_is_covered_as_its_bytes_are() {
        let path = emoji_font();
        let from_file = of_face(&emoji_face(path.clone(), true)).expect("the emoji font is read");
        assert!(from_file.contains('\u{1F600}') && from_file.contains('\u{1F680}'));
        assert!(!from_file.contains('a'));
        let again = of_face(&emoji_face(path, true)).expect("a second read");
        assert!(Arc::ptr_eq(&from_file, &again), "a file that did not change is read once");
        assert!(of_face(&emoji_face(PathBuf::from("/nonexistent/font.ttf"), true)).is_none());
    }

    /// A project face is read into memory and a system face is mapped (M7-14): the test counts the files the thread
    /// maps.
    #[test]
    fn a_project_face_is_read_and_a_system_face_is_mapped() {
        let dir = std::env::temp_dir().join(format!("kachel-coverage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project_copy = dir.join("project.ttf");
        let system_copy = dir.join("system.ttf");
        std::fs::copy(emoji_font(), &project_copy).unwrap();
        std::fs::copy(emoji_font(), &system_copy).unwrap();
        let mapped_before = crate::MAPPED_FILES.with(|count| count.get());
        let project = of_face(&emoji_face(project_copy, false)).expect("the project face is read");
        assert!(project.contains('\u{1F600}'));
        assert_eq!(crate::MAPPED_FILES.with(|count| count.get()), mapped_before, "a project face is not mapped");
        let system = of_face(&emoji_face(system_copy, true)).expect("the system face is read");
        assert!(system.contains('\u{1F600}'));
        assert_eq!(crate::MAPPED_FILES.with(|count| count.get()), mapped_before + 1, "a system face is mapped");
        let _ = std::fs::remove_dir_all(dir);
    }
}
