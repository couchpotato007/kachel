//! The displays of the kernel's backlight (`/sys/class/backlight`, or `KACHEL_BACKLIGHT_DIR` in the tests): each directory is
//! a display with `max_brightness`, `brightness` and `type` (ADR 0114). An entry whose file is unreadable or not a number,
//! or whose maximum is not above zero, is skipped without a warning.

use std::fs;
use std::path::{Path, PathBuf};

/// A display of the backlight: its directory name, its `type`, the level it shows and its maximum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub name: String,
    pub kind: String,
    pub brightness: i64,
    pub max: i64,
}

impl Display {
    /// The value of the display, from 0.0 to 1.0 (a level above the maximum reads as 1.0).
    pub fn value(&self) -> f64 {
        (self.brightness as f64 / self.max as f64).clamp(0.0, 1.0)
    }

    /// The rank of the display in the listing: firmware, platform, raw, then any other type.
    fn rank(&self) -> u8 {
        match self.kind.as_str() {
            "firmware" => 0,
            "platform" => 1,
            "raw" => 2,
            _ => 3,
        }
    }
}

/// The level that a value gives on a display with `max` levels: the nearest one, of 0 to `max`. A value outside 0.0 to 1.0
/// is limited to it.
pub fn level_of(value: f64, max: i64) -> i64 {
    (value.clamp(0.0, 1.0) * max as f64).round() as i64
}

/// The directory of the backlight: `KACHEL_BACKLIGHT_DIR` when it is set (for the tests), else `/sys/class/backlight`.
pub fn backlight_dir() -> PathBuf {
    std::env::var_os("KACHEL_BACKLIGHT_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/sys/class/backlight"))
}

/// Sorts a listing: by the type (firmware, platform, raw, any other), then by the name.
pub fn sort(displays: &mut [Display]) {
    displays.sort_by(|a, b| a.rank().cmp(&b.rank()).then_with(|| a.name.cmp(&b.name)));
}

/// The displays of `dir`, in the order of the listing. An empty list when the directory cannot be read.
pub fn read_displays(dir: &Path) -> Vec<Display> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut displays = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(max) = read_number(&path.join("max_brightness")) else {
            continue;
        };
        let Some(brightness) = read_number(&path.join("brightness")) else {
            continue;
        };
        let Ok(kind) = fs::read_to_string(path.join("type")) else {
            continue;
        };
        if max <= 0 {
            continue;
        }
        displays.push(Display { name, kind: kind.trim().to_string(), brightness, max });
    }
    sort(&mut displays);
    displays
}

/// A number from a file of the backlight, or None when it cannot be read or is not one.
fn read_number(path: &Path) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a display directory with its three files.
    fn display(root: &Path, name: &str, kind: Option<&str>, brightness: &str, max: &str) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).expect("the display directory");
        fs::write(dir.join("brightness"), brightness).expect("brightness");
        fs::write(dir.join("max_brightness"), max).expect("max_brightness");
        if let Some(kind) = kind {
            fs::write(dir.join("type"), format!("{kind}\n")).expect("type");
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-brightness-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    #[test]
    fn displays_are_listed_by_type_then_name() {
        let root = temp("order");
        display(&root, "zeta", Some("raw"), "10", "100");
        display(&root, "other", Some("acpi_video"), "10", "100");
        display(&root, "intel_backlight", Some("raw"), "400", "1000");
        display(&root, "amdgpu_bl1", Some("firmware"), "5", "10");
        display(&root, "thinkpad_screen", Some("platform"), "7", "15");
        let names: Vec<String> = read_displays(&root).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["amdgpu_bl1", "thinkpad_screen", "intel_backlight", "zeta", "other"]);
    }

    #[test]
    fn an_entry_that_cannot_be_read_or_has_no_levels_is_skipped() {
        let root = temp("skipped");
        display(&root, "good", Some("raw"), "400", "1000");
        display(&root, "no_type", None, "400", "1000");
        display(&root, "not_a_number", Some("raw"), "bright", "1000");
        display(&root, "no_levels", Some("raw"), "0", "0");
        display(&root, "negative_levels", Some("raw"), "0", "-5");
        display(&root, "max_is_a_directory", Some("raw"), "1", "1");
        fs::remove_file(root.join("max_is_a_directory").join("max_brightness")).expect("the file goes");
        fs::create_dir_all(root.join("max_is_a_directory").join("max_brightness")).expect("a directory in its place");
        fs::write(root.join("plain_file"), "not a directory").expect("a plain file");
        let names: Vec<String> = read_displays(&root).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["good"]);
    }

    #[test]
    fn a_missing_directory_lists_nothing() {
        assert!(read_displays(&temp("missing").join("absent")).is_empty());
    }

    #[test]
    fn a_value_is_the_level_over_the_maximum() {
        let d = Display { name: "x".into(), kind: "raw".into(), brightness: 400, max: 1000 };
        assert_eq!(d.value(), 0.4);
        let above = Display { brightness: 2000, ..d };
        assert_eq!(above.value(), 1.0);
    }

    #[test]
    fn a_value_rounds_to_the_nearest_level_and_is_clamped() {
        assert_eq!(level_of(0.4554, 1000), 455);
        assert_eq!(level_of(0.4555, 1000), 456);
        assert_eq!(level_of(-0.2, 1000), 0);
        assert_eq!(level_of(1.5, 1000), 1000);
        assert_eq!(level_of(0.5, 7), 4);
    }
}
