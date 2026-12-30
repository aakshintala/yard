//! Times in the owner's time zone, the zone of this process
//! (`set_process_zone`): how text shows one and how a typed one is read.
//! Stored and machine forms stay UTC (`format_at`, `parse_at`).
//!
//! Edit it for: The form a printed time takes, or how a typed local time is
//! read.

use super::commitments::{format_at, parse_at};
use crate::values::ids::Timestamp;

const DAY_MS: i64 = 86_400_000;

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
pub(crate) fn instant_of(wall: Timestamp) -> Option<Timestamp> {
    let offset = |at: i64| local(Timestamp(at)).tm_gmtoff * 1000;
    // The offsets in force around it: a day either side is past any change.
    [offset(wall.0 - DAY_MS), offset(wall.0 + DAY_MS)]
        .into_iter()
        .filter_map(|ahead| {
            let at = wall.0 - ahead;
            (offset(at) == ahead).then_some(at)
        })
        .min()
        .map(Timestamp)
}

/// `at:YYYY-MM-DDTHH:MM`, with no `Z`, as the stored `at:...Z` of that time
/// in the zone; none for any other writing. `Err` for a time the clocks
/// skip.
pub(super) fn typed_at(written: &str) -> Option<Result<String, &str>> {
    let time = written.strip_prefix("at:")?;
    let wall = parse_at(&format!("{time}Z"))?;
    Some(match instant_of(wall) {
        Some(at) => Ok(format!("at:{}", format_at(at))),
        None => Err(time),
    })
}
