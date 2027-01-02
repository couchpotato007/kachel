//! `Time` (ADR 0025): a `Time` is UTC milliseconds since the epoch. It is shown as RFC 3339 in UTC (`show`), and `std/time`
//! formats it in the zone of the runtime's clock: the one of the `--fake time` file, else `TZ`, else the zone of the system
//! (`/etc/localtime`, ADR 0025 as amended for M17), UTC when none of them names a zone. The zone is installed per thread with
//! `install_zone`, as the enums are (ADR 0036, "Services (M3-06)").

use std::cell::Cell;
use std::fmt::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Tz;

thread_local! {
    static ZONE: Cell<Option<Tz>> = const { Cell::new(None) };
}

/// Installs the zone of `format` for this thread: the zone of the runtime's clock (UTC for `None`).
pub fn install_zone(zone: Option<Tz>) {
    ZONE.with(|z| z.set(zone));
}

/// A `Time` as RFC 3339 in UTC (SPEC 7 and ADR 0025), e.g. `2026-12-19T12:34:00Z`; milliseconds are shown when there are
/// some. A value outside the range of dates is `<time out of range>`.
pub fn show(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(t) => t.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        None => "<time out of range>".to_string(),
    }
}

/// The time `ms` in the installed zone (UTC when none), formatted by strftime. An invalid format gives `<invalid format>`.
/// A time out of range gives `<time out of range>`.
pub fn format(ms: i64, fmt: &str) -> String {
    let Some(utc) = DateTime::<Utc>::from_timestamp_millis(ms) else {
        return "<time out of range>".to_string();
    };
    let mut out = String::new();
    let written = match ZONE.with(|z| z.get()) {
        Some(tz) => write!(out, "{}", utc.with_timezone(&tz).format(fmt)),
        None => write!(out, "{}", utc.format(fmt)),
    };
    match written {
        Ok(()) => out,
        Err(_) => "<invalid format>".to_string(),
    }
}

/// The zone named by an IANA name (a leading `:` from `TZ` is allowed), if there is one.
pub fn parse_zone(name: &str) -> Option<Tz> {
    name.trim_start_matches(':').parse::<Tz>().ok()
}

/// The zone of the environment: `TZ`, if it names a zone (UTC otherwise).
pub fn zone_from_env() -> Option<Tz> {
    std::env::var("TZ").ok().and_then(|name| parse_zone(&name))
}

/// The file that names the zone of the system: `KACHEL_LOCALTIME` when it is set (a stand-in for tests), else
/// `/etc/localtime`. A relative path is relative to the working directory.
pub fn localtime_path() -> PathBuf {
    let path = std::env::var_os("KACHEL_LOCALTIME").map_or_else(|| PathBuf::from("/etc/localtime"), PathBuf::from);
    std::path::absolute(&path).unwrap_or(path)
}

/// The zone of a real clock without a fake (ADR 0025, amended for M17): `TZ` when it is set, else the zone that `localtime`
/// names (`zone_of_link`). None is UTC.
pub fn zone_of_clock(localtime: &Path) -> Option<Tz> {
    if std::env::var_os("TZ").is_some() {
        return zone_from_env();
    }
    zone_of_link(localtime)
}

/// The most links that `zone_of_link` follows, as on Linux.
const MAX_LINKS: usize = 16;

/// The zone that `path` names by its links: each link is followed in turn (a relative target is relative to the directory of
/// its link) up to `MAX_LINKS`, and the first target with a `zoneinfo` part gives the zone: the part after it, without a
/// leading `posix` or `right`, parsed by `parse_zone`. A link whose target names no zone is followed on: the
/// next link is read from that target. None if the path is missing, is not a link, is a loop or a broken link, or if no target names a known zone; the
/// caller then uses UTC (ADR 0025). A plain copy of a zone file is not a link, so it is UTC too.
pub fn zone_of_link(path: &Path) -> Option<Tz> {
    let mut at = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        let to = std::fs::read_link(&at).ok()?;
        let to = if to.is_absolute() { to } else { at.parent().unwrap_or(Path::new("")).join(to) };
        if let Some(name) = zone_name(&to) {
            return parse_zone(&name);
        }
        at = to;
    }
    None
}

/// The zone name that a zoneinfo path gives: what follows its first `zoneinfo` component, without `posix` or `right`.
fn zone_name(target: &Path) -> Option<String> {
    let parts: Vec<&str> = target.iter().filter_map(|part| part.to_str()).collect();
    let at = parts.iter().position(|part| *part == "zoneinfo")?;
    let mut rest = &parts[at + 1..];
    if matches!(rest.first(), Some(&"posix") | Some(&"right")) {
        rest = &rest[1..];
    }
    Some(rest.join("/"))
}

/// The milliseconds of an RFC 3339 time, as the `--fake time` file gives them.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text).ok().map(|t| t.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fresh directory for one test, under the system's temporary directory.
    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-time-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zoneinfo/Europe")).expect("a temporary directory");
        std::fs::write(dir.join("zoneinfo/Europe/Berlin"), b"TZif").expect("a zone file");
        dir
    }

    #[test]
    fn a_link_to_a_zone_file_names_the_zone() {
        let d = dir("link");
        symlink(d.join("zoneinfo/Europe/Berlin"), d.join("localtime")).unwrap();
        assert_eq!(zone_of_link(&d.join("localtime")), parse_zone("Europe/Berlin"));
    }

    #[test]
    fn a_relative_link_is_relative_to_its_directory() {
        let d = dir("relative");
        symlink("zoneinfo/Europe/Berlin", d.join("localtime")).unwrap();
        assert_eq!(zone_of_link(&d.join("localtime")), parse_zone("Europe/Berlin"));
    }

    #[test]
    fn a_chain_of_links_ends_at_the_zone_name() {
        let d = dir("chain");
        symlink("zoneinfo/Europe/Berlin", d.join("first")).unwrap();
        symlink("first", d.join("second")).unwrap();
        assert_eq!(zone_of_link(&d.join("second")), parse_zone("Europe/Berlin"));
    }

    #[test]
    fn the_posix_and_right_prefixes_are_skipped() {
        assert_eq!(zone_name(Path::new("/usr/share/zoneinfo/posix/Europe/Berlin")).as_deref(), Some("Europe/Berlin"));
        assert_eq!(zone_name(Path::new("/usr/share/zoneinfo/right/Europe/Berlin")).as_deref(), Some("Europe/Berlin"));
        assert_eq!(zone_name(Path::new("/etc/localtime")), None);
    }

    #[test]
    fn a_missing_file_is_utc() {
        let d = dir("missing");
        assert_eq!(zone_of_link(&d.join("localtime")), None);
    }

    #[test]
    fn a_broken_link_is_utc() {
        let d = dir("broken");
        symlink(d.join("gone"), d.join("localtime")).unwrap();
        assert_eq!(zone_of_link(&d.join("localtime")), None, "the target names no zone and is missing");
        symlink(d.join("nowhere/zoneinfo/Europe/Berlin"), d.join("dangling")).unwrap();
        assert_eq!(
            zone_of_link(&d.join("dangling")),
            parse_zone("Europe/Berlin"),
            "a dangling link still names its zone"
        );
    }

    #[test]
    fn a_loop_of_links_is_utc() {
        let d = dir("loop");
        symlink("b", d.join("a")).unwrap();
        symlink("a", d.join("b")).unwrap();
        assert_eq!(zone_of_link(&d.join("a")), None);
    }

    #[test]
    fn a_plain_file_is_utc() {
        let d = dir("plain");
        std::fs::write(d.join("localtime"), b"TZif").unwrap();
        assert_eq!(zone_of_link(&d.join("localtime")), None);
    }

    #[test]
    fn an_unknown_zone_name_is_utc() {
        let d = dir("unknown");
        symlink(d.join("zoneinfo/Europe/Atlantis"), d.join("localtime")).unwrap();
        assert_eq!(zone_of_link(&d.join("localtime")), None);
    }
}
