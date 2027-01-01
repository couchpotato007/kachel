//! The Caps Lock LEDs of the kernel (ADR 0121, #354): `/sys/class/leds/NAME::capslock/brightness`, which any user may read. A
//! directory of the same shape is named by `KACHEL_LEDS_DIR` (a test's stand-in, like `KACHEL_BACKLIGHT_DIR`).

use std::path::{Path, PathBuf};

/// The directory of the LEDs: `KACHEL_LEDS_DIR`, else `/sys/class/leds`.
pub fn leds_dir() -> PathBuf {
    std::env::var_os("KACHEL_LEDS_DIR").map_or_else(|| PathBuf::from("/sys/class/leds"), PathBuf::from)
}

/// The Caps Lock LEDs in `dir`, sorted by name. A LED is one whose name ends in `::capslock`; a directory that cannot be read has none.
pub fn caps_lock_leds(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut leds: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with("::capslock")))
        .collect();
    leds.sort();
    leds
}

/// Whether the LED is on: `Some(true)` or `Some(false)` when its `brightness` holds a number, None when it cannot be read or holds
/// something else (such a LED is not counted).
pub fn read_light(led: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(led.join("brightness")).ok()?;
    let level: i64 = text.trim().parse().ok()?;
    Some(level > 0)
}

/// The light of the keyboards in `dir`: on when any of them is on, off when some reports and none is on, and None when none reports.
pub fn read_caps_lock(dir: &Path) -> Option<bool> {
    combine(caps_lock_leds(dir).iter().map(|led| read_light(led)))
}

/// The light of a set of LEDs, as `read_caps_lock` gives it.
pub fn combine(lights: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut seen = None;
    for light in lights.flatten() {
        if light {
            return Some(true);
        }
        seen = Some(false);
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of LEDs for a test, removed when it is dropped.
    struct Leds(PathBuf);

    impl Leds {
        fn new(name: &str) -> Leds {
            let dir = std::env::temp_dir().join(format!("kachel-leds-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a test directory");
            Leds(dir)
        }

        fn led(&self, name: &str, brightness: &str) {
            let led = self.0.join(name);
            std::fs::create_dir_all(&led).expect("a LED directory");
            std::fs::write(led.join("brightness"), brightness).expect("a brightness file");
        }

        fn remove(&self, name: &str) {
            std::fs::remove_dir_all(self.0.join(name)).expect("a LED to remove");
        }
    }

    impl Drop for Leds {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn no_directory_and_no_keyboard_give_none() {
        assert_eq!(read_caps_lock(Path::new("/nonexistent/kachel-leds")), None);
        let leds = Leds::new("none");
        leds.led("input0::numlock", "1");
        assert_eq!(read_caps_lock(&leds.0), None, "only Caps Lock LEDs count");
    }

    #[test]
    fn one_keyboard_reads_its_light() {
        let leds = Leds::new("one");
        leds.led("input3::capslock", "0\n");
        assert_eq!(read_caps_lock(&leds.0), Some(false));
        leds.led("input3::capslock", "1\n");
        assert_eq!(read_caps_lock(&leds.0), Some(true));
    }

    #[test]
    fn two_keyboards_are_on_when_any_is_on() {
        let leds = Leds::new("two");
        leds.led("input3::capslock", "0");
        leds.led("input7::capslock", "0");
        assert_eq!(read_caps_lock(&leds.0), Some(false));
        leds.led("input7::capslock", "1");
        assert_eq!(read_caps_lock(&leds.0), Some(true));
    }

    #[test]
    fn a_keyboard_that_appears_or_goes_is_followed_by_a_new_listing() {
        let leds = Leds::new("come_and_go");
        leds.led("input3::capslock", "1");
        assert_eq!(read_caps_lock(&leds.0), Some(true));
        leds.led("input7::capslock", "0");
        assert_eq!(read_caps_lock(&leds.0), Some(true), "the light of the one that is on still counts");
        leds.remove("input3::capslock");
        assert_eq!(read_caps_lock(&leds.0), Some(false), "the one that goes takes its light with it");
    }

    #[test]
    fn broken_content_is_not_counted() {
        let leds = Leds::new("broken");
        leds.led("input3::capslock", "on");
        leds.led("input4::capslock", "");
        assert_eq!(read_caps_lock(&leds.0), None, "a LED that holds no number is not a keyboard");
        leds.led("input5::capslock", "1");
        assert_eq!(read_caps_lock(&leds.0), Some(true));
    }
}
