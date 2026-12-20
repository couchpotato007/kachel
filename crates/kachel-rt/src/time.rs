//! `Time` (ADR 0025): a `Time` is UTC milliseconds since the epoch. It is shown as RFC 3339 in UTC (`show`), and `std/time`
//! formats it in the zone of the runtime's clock: the one of `TZ` or of the `--fake time` file, UTC when neither names a
//! zone. The zone is installed per thread with `install_zone`, as the enums are (ADR 0036, "Services (M3-06)").

use std::cell::Cell;
use std::fmt::Write;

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

/// The milliseconds of an RFC 3339 time, as the `--fake time` file gives them.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text).ok().map(|t| t.timestamp_millis())
}
