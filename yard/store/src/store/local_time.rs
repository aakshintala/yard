//! Times in the owner's time zone, the zone of this process
//! (`set_process_zone`): how text shows one and how a typed one is read.
//! Stored and machine forms stay UTC (`format_at`, `parse_at`).
//!
//! Edit it for: The form a printed time takes, or how a typed local time is
//! read.

use super::StoreError;
use super::commitments::{format_at, parse_at};
use crate::values::ids::Timestamp;

const DAY_MS: i64 = 86_400_000;
const MINUTE_MS: i64 = 60_000;

use crate::values::text::local;

/// `at` as text shows it, in the zone: `2026-12-24 1:13 pm PST`, seconds
/// dropped. The zone's short name tells the two passes of a repeated hour
/// apart.
pub use crate::values::text::shown_at;

/// A stored trigger as text shows it: `at:` with its time in the zone, any
/// other as stored.
pub fn shown_trigger(stored: &str) -> String {
    match stored.strip_prefix("at:").and_then(parse_at) {
        Some(at) => format!("at:{}", shown_at(at)),
        None => stored.to_string(),
    }
}

/// The instant the zone's clocks read `wall`, given as the instant UTC's
/// clocks read it: the first when they read it twice, none when they skip it
/// going forward.
pub fn instant_of(wall: Timestamp) -> Option<Timestamp> {
    instants_of(wall).first().map(|at| Timestamp(*at))
}

/// Every instant the zone's clocks read `wall` at, earliest first: two in a
/// repeated hour, none in a skipped one.
fn instants_of(wall: Timestamp) -> Vec<i64> {
    let offset = |at: i64| local(Timestamp(at)).tm_gmtoff * 1000;
    // The offsets in force around it: a day either side is past any change.
    let mut ats: Vec<i64> = [offset(wall.0 - DAY_MS), offset(wall.0 + DAY_MS)]
        .into_iter()
        .filter_map(|ahead| {
            let at = wall.0 - ahead;
            (offset(at) == ahead).then_some(at)
        })
        .collect();
    ats.sort_unstable();
    ats.dedup();
    ats
}

/// The zone's short name at `at`, the last word `shown_at` prints.
fn zone_name(at: i64) -> String {
    shown_at(Timestamp(at))
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The wall clock a typed time names, and the zone its printed form names:
/// `YYYY-MM-DDTHH:MM` (no zone, read in the owner's zone) or
/// `YYYY-MM-DD H:MM am|pm ZONE` as `shown_at` prints a time. None for any
/// other writing.
fn wall_of(time: &str) -> Option<(Timestamp, Option<&str>)> {
    if !time.contains(' ') {
        return Some((parse_at(&format!("{time}Z"))?, None));
    }
    let parts: Vec<&str> = time.split(' ').collect();
    let [date, clock, half, zone] = parts[..] else {
        return None;
    };
    let (hour, minute) = clock.split_once(':')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(hour) || minute.len() != 2 || !digits(minute) {
        return None;
    }
    let hour: i64 = hour.parse().ok().filter(|hour| (1..=12).contains(hour))?;
    let hour = hour % 12
        + match half {
            "am" => 0,
            "pm" => 12,
            _ => return None,
        };
    let wall = parse_at(&format!("{date}T{hour:02}:{minute}Z"))?;
    Some((wall, Some(zone)))
}

/// An `at:` time written with seconds, `YYYY-MM-DDTHH:MM:SS` with or without
/// a `Z`, as the same time at whole minutes. Any seconds round up to the next
/// minute, as `in:` does, so a reminder never fires before the time it names.
/// None for any other writing.
pub(super) fn whole_minute(time: &str) -> Option<String> {
    let (body, utc) = match time.strip_suffix('Z') {
        Some(body) => (body, true),
        None => (time, false),
    };
    if body.len() != 19 || body.as_bytes()[16] != b':' {
        return None;
    }
    let seconds = &body[17..];
    if !seconds.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds: i64 = seconds.parse().ok().filter(|seconds| *seconds < 60)?;
    let minute = parse_at(&format!("{}Z", &body[..16]))?;
    let rounded = minute.0 + if seconds > 0 { MINUTE_MS } else { 0 };
    let text = format_at(Timestamp(rounded));
    Some(match utc {
        true => text,
        false => text.trim_end_matches('Z').to_string(),
    })
}

/// `at:YYYY-MM-DDTHH:MM`, with no `Z`, or `at:YYYY-MM-DD H:MM am|pm ZONE` as
/// text shows it, as the stored `at:...Z` of that time in the zone; none for
/// any other writing. A printed zone must be the zone's name at that time,
/// else the trigger is refused. A time the clocks skip is refused too.
pub(super) fn typed_at(written: &str) -> Option<Result<String, StoreError>> {
    let time = written.strip_prefix("at:")?;
    let (wall, zone) = wall_of(time)?;
    let instants = instants_of(wall);
    if instants.is_empty() {
        return Some(Err(StoreError::SkippedTime(time.to_string())));
    }
    let at = match zone {
        // Of a repeated hour, the pass whose zone name is printed.
        Some(zone) => instants.into_iter().find(|at| zone_name(*at) == zone),
        None => instants.first().copied(),
    };
    Some(match at {
        Some(at) => Ok(format!("at:{}", format_at(Timestamp(at)))),
        None => Err(StoreError::BadTrigger(written.to_string())),
    })
}
