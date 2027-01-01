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
    instants_in(wall, &host_offset)
}

/// The host zone's offset at `at`, in milliseconds.
fn host_offset(at: i64) -> i64 {
    local(Timestamp(at)).tm_gmtoff * 1000
}

/// [`instants_of`] in a zone given by its offsets, so a test can name one.
fn instants_in(wall: Timestamp, offset: &dyn Fn(i64) -> i64) -> Vec<i64> {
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

/// Splits the seconds off a `YYYY-MM-DDTHH:MM` or `YYYY-MM-DDTHH:MM:SS` body:
/// the minute text and the seconds (0 when none, below 60). None for any
/// other writing.
fn split_seconds(body: &str) -> Option<(&str, i64)> {
    match body.len() {
        16 => Some((body, 0)),
        19 => {
            let minute = body.get(..16)?;
            let seconds = body.get(17..)?;
            if body.get(16..17)? != ":" || !seconds.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let seconds: i64 = seconds.parse().ok().filter(|seconds| *seconds < 60)?;
            Some((minute, seconds))
        }
        _ => None,
    }
}

/// `at` rounded up to the next whole minute, as `in:` rounds, so a reminder
/// never fires before the time it names. A whole minute stays as it is.
fn round_up(at: Timestamp) -> Timestamp {
    let rest = at.0.rem_euclid(MINUTE_MS);
    Timestamp(at.0 + if rest > 0 { MINUTE_MS - rest } else { 0 })
}

/// The wall clock a typed time names, seconds included, and the zone its
/// printed form names: `YYYY-MM-DDTHH:MM[:SS]` (no zone, read in the owner's
/// zone) or `YYYY-MM-DD H:MM[:SS] am|pm ZONE` as `shown_at` prints a time.
/// None for any other writing.
fn wall_of(time: &str) -> Option<(Timestamp, Option<&str>)> {
    if !time.contains(' ') {
        let (minute, seconds) = split_seconds(time)?;
        let wall = parse_at(&format!("{minute}Z"))?;
        return Some((Timestamp(wall.0 + seconds * 1000), None));
    }
    let parts: Vec<&str> = time.split(' ').collect();
    let [date, clock, half, zone] = parts[..] else {
        return None;
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (hour, minute, seconds) = match clock.split(':').collect::<Vec<&str>>()[..] {
        [hour, minute] => (hour, minute, None),
        [hour, minute, seconds] => (hour, minute, Some(seconds)),
        _ => return None,
    };
    if !digits(hour) || minute.len() != 2 || !digits(minute) {
        return None;
    }
    let seconds: i64 = match seconds {
        None => 0,
        Some(seconds) if seconds.len() == 2 && digits(seconds) => {
            seconds.parse().ok().filter(|seconds| *seconds < 60)?
        }
        Some(_) => return None,
    };
    let hour: i64 = hour.parse().ok().filter(|hour| (1..=12).contains(hour))?;
    let hour = hour % 12
        + match half {
            "am" => 0,
            "pm" => 12,
            _ => return None,
        };
    let wall = parse_at(&format!("{date}T{hour:02}:{minute}Z"))?;
    Some((Timestamp(wall.0 + seconds * 1000), Some(zone)))
}

/// An `at:` time in UTC with seconds, `YYYY-MM-DDTHH:MM:SSZ`, as the whole
/// minute it rounds up to, in the same form. None for any other writing; a
/// local time is resolved first and rounded after, in [`typed_at`].
pub(super) fn whole_minute(time: &str) -> Option<String> {
    let (minute, seconds) = split_seconds(time.strip_suffix('Z')?)?;
    let at = parse_at(&format!("{minute}Z"))?;
    Some(format_at(round_up(Timestamp(at.0 + seconds * 1000))))
}

/// `at:YYYY-MM-DDTHH:MM[:SS]`, with no `Z`, or `at:YYYY-MM-DD H:MM[:SS] am|pm
/// ZONE` as text shows it, as the stored `at:...Z` of that time in the zone,
/// rounded up to the minute; none for any other writing. A printed zone must
/// be the zone's name at that time, else the trigger is refused. A time the
/// clocks skip is refused too.
pub(super) fn typed_at(written: &str) -> Option<Result<String, StoreError>> {
    typed_at_in(written, &host_offset, &zone_name)
}

/// [`typed_at`] in a zone given by its offsets and short names.
fn typed_at_in(
    written: &str,
    offset: &dyn Fn(i64) -> i64,
    name: &dyn Fn(i64) -> String,
) -> Option<Result<String, StoreError>> {
    let time = written.strip_prefix("at:")?;
    let (wall, zone) = wall_of(time)?;
    let instants = instants_in(wall, offset);
    if instants.is_empty() {
        return Some(Err(StoreError::SkippedTime(time.to_string())));
    }
    let at = match zone {
        // Of a repeated hour, the pass whose zone name is printed.
        Some(zone) => instants.into_iter().find(|at| name(*at) == zone),
        None => instants.first().copied(),
    };
    Some(match at {
        Some(at) => Ok(format!("at:{}", format_at(round_up(Timestamp(at))))),
        None => Err(StoreError::BadTrigger(written.to_string())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los Angeles in 2027: PDT from 2027-03-14T10:00Z to 2027-11-07T09:00Z, else PST.
    const PDT: std::ops::Range<i64> = 1_805_018_400_000..1_825_578_000_000;

    fn los_angeles(at: i64) -> i64 {
        let hours = if PDT.contains(&at) { -7 } else { -8 };
        hours * 3_600_000
    }

    fn name(at: i64) -> String {
        if PDT.contains(&at) { "PDT" } else { "PST" }.to_string()
    }

    fn typed(written: &str) -> Option<Result<String, StoreError>> {
        typed_at_in(written, &los_angeles, &name)
    }

    #[test]
    fn a_seconds_time_is_resolved_in_its_zone_before_it_rounds() {
        // 02:00 is skipped on 2027-03-14, so 01:59:30 exists and rounds up to 10:00Z,
        // where rounding the wall clock first would land on the skipped 02:00.
        assert_eq!(
            typed("at:2027-03-14T01:59:30").unwrap().unwrap(),
            "at:2027-03-14T10:00Z"
        );
        assert!(matches!(
            typed("at:2027-03-14T02:59:30"),
            Some(Err(StoreError::SkippedTime(_)))
        ));
        // A local time with seconds is read in PST (UTC-8), then rounds up to the minute.
        assert_eq!(
            typed("at:2030-01-02T00:00:30").unwrap().unwrap(),
            "at:2030-01-02T08:01Z"
        );
    }

    #[test]
    fn a_printed_zone_time_with_seconds_is_accepted_and_rounds_up() {
        assert_eq!(
            typed("at:2027-01-07 1:13:30 pm PST").unwrap().unwrap(),
            "at:2027-01-07T21:14Z"
        );
        assert_eq!(
            typed("at:2027-03-14 1:59:30 am PST").unwrap().unwrap(),
            "at:2027-03-14T10:00Z"
        );
        // A zone the time is not in is still refused.
        assert!(matches!(
            typed("at:2027-01-07 1:13:30 pm PDT"),
            Some(Err(StoreError::BadTrigger(_)))
        ));
    }

    #[test]
    fn a_utc_time_with_seconds_rounds_up_to_its_minute() {
        assert_eq!(
            whole_minute("2030-01-02T00:00:30Z").as_deref(),
            Some("2030-01-02T00:01Z")
        );
        assert_eq!(
            whole_minute("2030-01-02T00:01Z").as_deref(),
            Some("2030-01-02T00:01Z")
        );
    }
}
