//! The pace of a limit (`docs/design/models.md`, section 2, "Pace"): the
//! percent left over the percent of its period still to run.
//!
//! Edit it for: how a reading gives a pace, and how long a limit's period is.

use super::QuotaReading;
use crate::values::ids::Timestamp;

const MINUTE_MS: i64 = 60_000;
const DAY_MINUTES: i64 = 24 * 60;

/// The longest period a feed may give, in minutes: a leap year. A longer
/// one is no limit's.
pub(crate) const MAX_PERIOD_MINUTES: i64 = 366 * DAY_MINUTES;

/// The pace of the limit `reading` is of, in hundredths (110 is 1.1), at
/// `now`. `None` when its percent left, its reset or its period's length is
/// not known, or its reset is past.
pub(super) fn pace(reading: &QuotaReading, now: Timestamp) -> Option<i64> {
    let left = match reading.left_hundredths {
        Some(left) => left,
        None => reading.left?.checked_mul(100)?,
    };
    let period = period_minutes(reading)?.checked_mul(MINUTE_MS)?;
    let to_run = reading.resets_at?.0.saturating_sub(now.0).min(period);
    if to_run <= 0 {
        return None;
    }
    // (left / 10000) / (to_run / period) * 100, rounded to the nearest.
    let twice = left.checked_mul(period)?.checked_mul(2)?;
    let whole = to_run.checked_mul(100)?;
    Some(twice.checked_add(whole)? / (2 * whole))
}

/// The length of the limit's period: the feed's, else the one a word of its
/// key, or failing that of its label, names.
fn period_minutes(reading: &QuotaReading) -> Option<i64> {
    reading
        .period_minutes
        .or_else(|| named_period(&reading.provider))
        .or_else(|| named_period(reading.label.as_deref()?))
}

fn named_period(name: &str) -> Option<i64> {
    // A reading's key opens with its provider's id, which names no limit.
    let name = name.split_once('#').map_or(name, |(_, key)| key);
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .find_map(|word| match word.to_ascii_lowercase().as_str() {
            "daily" => Some(DAY_MINUTES),
            "weekly" => Some(7 * DAY_MINUTES),
            "monthly" => Some(30 * DAY_MINUTES),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 60 * MINUTE_MS;

    fn reading(key: &str, left: i64, hours: i64) -> QuotaReading {
        QuotaReading {
            provider: key.to_string(),
            status: "healthy".to_string(),
            left: Some(left),
            resets_at: Some(Timestamp(hours * HOUR_MS)),
            at: Timestamp(0),
            source: "feed".to_string(),
            service: None,
            label: None,
            period_minutes: None,
            left_hundredths: None,
        }
    }

    #[test]
    fn a_pace_is_percent_left_over_percent_of_the_period_to_run() {
        // 69% left with 74% of the week to go.
        let mut limit = reading("p#weekly", 69, 0);
        limit.resets_at = Some(Timestamp(7 * 24 * HOUR_MS * 74 / 100));
        assert_eq!(pace(&limit, Timestamp(0)), Some(93));
        // A reset further off than the period: the whole period is to run.
        assert_eq!(pace(&reading("p#daily", 50, 48), Timestamp(0)), Some(50));
        // Past or present resets have no pace.
        let at = Timestamp(48 * HOUR_MS);
        assert_eq!(pace(&reading("p#daily", 50, 48), at), None);
    }

    #[test]
    fn the_period_is_the_feeds_then_the_keys_word_then_the_labels() {
        let half_day = |limit: &QuotaReading| pace(limit, Timestamp(0));
        let mut limit = reading("weekly-plan#time:Daily", 50, 12);
        assert_eq!(half_day(&limit), Some(100));
        limit.period_minutes = Some(24 * 60 * 2);
        assert_eq!(half_day(&limit), Some(200));
        // The provider's own id is no limit's name.
        let mut limit = reading("weekly-plan#session", 50, 12);
        assert_eq!(half_day(&limit), None);
        limit.label = Some("Daily (all models)".to_string());
        assert_eq!(half_day(&limit), Some(100));
    }
}
