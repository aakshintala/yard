//! Fuel (`docs/design/console-api.md`, System, "Fuel"): each subscription's
//! quota readings over time in `quota_history`, its burn rate, and whether
//! it lasts until its reset. A subscription is one quota of a provider, as
//! the feed lists it (`<provider>#<key>` in `quota_readings`).
//!
//! Edit it for: System's Fuel (`docs/design/console-api.md`, "Fuel").

use rusqlite::{OptionalExtension, params};

use super::{QuotaReading, Store, StoreError};
use crate::values::ids::Timestamp;
use crate::values::runner::QuotaView;

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The least time between two recorded readings of one subscription.
pub(crate) const READING_EVERY_MS: i64 = 15 * MINUTE_MS;
/// How long a recorded reading is kept.
pub(crate) const KEPT_MS: i64 = 30 * DAY_MS;
/// The window the burn rate is read over.
pub(crate) const RATE_WINDOW_MS: i64 = DAY_MS;

/// One subscription's fuel, as `GET /api/system` `quota[]` gives it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fuel {
    pub(crate) provider: String,
    pub(crate) quota_key: String,
    /// The provider's name for a reader: the feed's, else made from its id.
    pub(crate) service: String,
    /// The quota's name for a reader: the feed's label, else made from its
    /// key.
    pub(crate) limit: String,
    /// Percent left, as the latest reading gives it.
    pub(crate) left: i64,
    pub(crate) resets_at: Option<Timestamp>,
    /// Percentage points a day; `None` with fewer than two readings in the
    /// window.
    pub(crate) rate_per_day: Option<f64>,
    /// Projected percent left at the reset, rounded, below zero when it runs
    /// out; `None` with no rate or no reset.
    pub(crate) at_reset: Option<i64>,
    /// When it runs out, only when that is before its reset.
    pub(crate) runs_out_at: Option<Timestamp>,
}

/// The burn rate over `readings` (`(at, percent_left)`, oldest first), in
/// points a day: the sum of each drop from one reading to the next, a rise
/// (a reset) counting zero, over the hours the readings span, times 24.
/// `None` with fewer than two readings or no time between them.
pub(crate) fn burn_rate(readings: &[(Timestamp, i64)]) -> Option<f64> {
    let (first, last) = (readings.first()?, readings.last()?);
    let span = last.0.0 - first.0.0;
    if readings.len() < 2 || span <= 0 {
        return None;
    }
    let dropped: i64 = readings
        .windows(2)
        .map(|pair| (pair[0].1 - pair[1].1).max(0))
        .sum();
    Some(dropped as f64 / (span as f64 / HOUR_MS as f64) * 24.0)
}

/// `(at_reset, runs_out_at)` for `left` percent burning at `rate` points a
/// day from `now` to `resets_at`: projected `left - rate * days`; below
/// zero, it runs out in `left / rate` days. Both `None` with no reset.
pub(crate) fn project(
    left: i64,
    rate: f64,
    now: Timestamp,
    resets_at: Option<Timestamp>,
) -> (Option<i64>, Option<Timestamp>) {
    let Some(reset) = resets_at else {
        return (None, None);
    };
    let days = (reset.0 - now.0).max(0) as f64 / DAY_MS as f64;
    let projected = left as f64 - rate * days;
    let runs_out = (projected < 0.0 && rate > 0.0)
        .then(|| Timestamp(now.0 + (left.max(0) as f64 / rate * DAY_MS as f64) as i64))
        .filter(|at| *at < reset);
    // A projection under zero stays below zero when rounded: -0.4 is -1.
    let at_reset = if projected < 0.0 {
        projected.floor()
    } else {
        projected.round()
    };
    (Some(at_reset as i64), runs_out)
}

/// A name for a reader made from an id or key the feed gave none for: what
/// follows the last ":", split on "-", "_" and spaces, each word capitalised.
/// One with no words there is made from the whole of it.
fn made_name(id: &str) -> String {
    let words = |text: &str| {
        text.split(|c: char| c == '-' || c == '_' || c.is_whitespace())
            .filter_map(|word| {
                let mut letters = word.chars();
                let first = letters.next()?;
                Some(first.to_uppercase().chain(letters).collect::<String>())
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let name = words(after_colon(id));
    if name.is_empty() { words(id) } else { name }
}

/// What follows the last ":" of `key`, all of it with none.
fn after_colon(key: &str) -> &str {
    key.rsplit_once(':').map_or(key, |(_, last)| last)
}

/// Where a quota's length puts it within its service: session, daily,
/// weekly, monthly, then any other.
fn length_rank(quota_key: &str) -> usize {
    const LENGTHS: [&str; 4] = ["session", "daily", "weekly", "monthly"];
    let length = after_colon(quota_key).to_ascii_lowercase();
    LENGTHS
        .iter()
        .position(|known| *known == length)
        .unwrap_or(LENGTHS.len())
}

impl Fuel {
    /// Session limits above the warning threshold are omitted only from the system read.
    pub(crate) fn visible_in_system(&self) -> bool {
        length_rank(&self.quota_key) != 0 || self.left <= 10
    }

    /// The subscription's name on the page: its provider and its quota.
    pub(crate) fn name(&self) -> String {
        format!("{} {}", self.provider, self.quota_key)
    }
}

/// When a subscription resets, in words, at local offset `offset_ms`: "resets
/// in 40 min" within the hour, "resets in 3 h" within the day, "resets Mon
/// 09:00" within the week, else "resets Dec 14"; "reset not known" with none.
pub(crate) fn reset_words(now: Timestamp, resets_at: Option<Timestamp>, offset_ms: i64) -> String {
    let Some(reset) = resets_at else {
        return "reset not known".to_string();
    };
    let ahead = (reset.0 - now.0).max(0);
    if ahead < HOUR_MS {
        return format!("resets in {} min", (ahead + MINUTE_MS - 1) / MINUTE_MS);
    }
    if ahead < DAY_MS {
        return format!("resets in {} h", ahead / HOUR_MS);
    }
    let local = reset.0 + offset_ms;
    let days = local.div_euclid(DAY_MS);
    if ahead < 7 * DAY_MS {
        const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
        let minutes = local.rem_euclid(DAY_MS) / MINUTE_MS;
        return format!(
            "resets {} {:02}:{:02}",
            WEEKDAYS[days.rem_euclid(7) as usize],
            minutes / 60,
            minutes % 60
        );
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, day) = super::commitments::civil_from_days(days);
    format!("resets {} {day}", MONTHS[(month - 1) as usize])
}

impl Store {
    /// Record each subscription's reading from one read of the feed: one
    /// per `<provider>#<key>` with a percent left, unless that subscription
    /// has one less than 15 minutes older; then drop readings over 30 days
    /// old. A provider's own reading (its tightest quota) is not recorded:
    /// which quota it follows can change between reads.
    pub(crate) fn record_quota_history(&self, readings: &[QuotaReading]) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        for reading in readings {
            let (Some((provider, key)), Some(left)) = (
                reading.provider.split_once(QuotaView::KEY_SEP),
                reading.left,
            ) else {
                continue;
            };
            let last: Option<i64> = tx
                .query_row(
                    "SELECT MAX(at) FROM quota_history WHERE provider = ?1 AND quota_key = ?2",
                    params![provider, key],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            if last.is_some_and(|last| reading.at.0 - last < READING_EVERY_MS) {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO quota_history
                    (provider, quota_key, at, percent_left, resets_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    provider,
                    key,
                    reading.at.0,
                    left,
                    reading.resets_at.map(|at| at.0)
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM quota_history WHERE at < ?1",
            [self.now().0 - KEPT_MS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A subscription's recorded readings since `since`, oldest first, as
    /// `(at, percent_left)`.
    pub(crate) fn quota_history(
        &self,
        provider: &str,
        quota_key: &str,
        since: Timestamp,
    ) -> Result<Vec<(Timestamp, i64)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT at, percent_left FROM quota_history
             WHERE provider = ?1 AND quota_key = ?2 AND at >= ?3 ORDER BY at",
        )?;
        let rows = statement
            .query_map(params![provider, quota_key, since.0], |row| {
                Ok((Timestamp(row.get(0)?), row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Each subscription the feed last listed with a percent left, and its
    /// fuel now: ordered by service name, ignoring case, and within a
    /// service session, daily, weekly, monthly, then the others by name.
    pub(crate) fn fuel(&self) -> Result<Vec<Fuel>, StoreError> {
        let now = self.now();
        let mut all = Vec::new();
        for mut reading in self.quota_readings()? {
            if reading.source != "feed" {
                continue;
            }
            let (Some((provider, key)), Some(left)) = (
                reading.provider.split_once(QuotaView::KEY_SEP),
                reading.left,
            ) else {
                continue;
            };
            let history = self.quota_history(provider, key, Timestamp(now.0 - RATE_WINDOW_MS))?;
            let rate_per_day = burn_rate(&history);
            let (at_reset, runs_out_at) = match rate_per_day {
                Some(rate) => project(left, rate, now, reading.resets_at),
                None => (None, None),
            };
            all.push(Fuel {
                provider: provider.to_string(),
                quota_key: key.to_string(),
                service: reading
                    .service
                    .take()
                    .unwrap_or_else(|| made_name(provider)),
                limit: reading.label.take().unwrap_or_else(|| made_name(key)),
                left,
                resets_at: reading.resets_at,
                rate_per_day,
                at_reset,
                runs_out_at,
            });
        }
        all.sort_by_cached_key(|fuel| {
            (
                fuel.service.to_lowercase(),
                // Names that differ only in case are two headings, each whole.
                fuel.service.clone(),
                length_rank(&fuel.quota_key),
                fuel.limit.to_lowercase(),
                fuel.provider.clone(),
                fuel.quota_key.clone(),
            )
        });
        Ok(all)
    }
}

#[cfg(test)]
#[path = "fuel/tests.rs"]
mod tests;
