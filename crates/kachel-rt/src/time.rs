//! `Time` as text (ADR 0025): the RFC 3339 form that `show` uses. The zone-aware formatting stays in `kachel-ir`.

use chrono::{DateTime, SecondsFormat, Utc};

/// A `Time` as RFC 3339 in UTC (SPEC 7 and ADR 0025), e.g. `2026-12-19T12:34:00Z`; milliseconds are shown when there are
/// some. A value outside the range of dates is `<time out of range>`.
pub fn show(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(t) => t.to_rfc3339_opts(SecondsFormat::AutoSi, true),
        None => "<time out of range>".to_string(),
    }
}
