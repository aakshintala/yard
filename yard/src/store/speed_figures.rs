//! The daily speed figures and the slowdown post (`docs/contracts.md`,
//! Service).
//!
//! Holds: The `speed_figures` and `request_days` tables, what is computed for
//! a day, their retention, and the comparison that writes the post.
//!
//! Edit it for: A figure, its minimum or floor, how long figures are kept, or
//! when a slowdown is told.

use std::collections::BTreeMap;
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::cards::Card;
use super::posts::{OWNER, PostKind};
use super::{Store, StoreError};
use crate::types::Timestamp;
use crate::values::runner::JobKind;

/// The source of the figures `yardd` computes itself.
const SERVICE: &str = "service";

/// How long a day's figures are kept.
const KEPT_DAYS: i64 = 400;

/// The fewest readings a day's figure needs to be compared: half a day of
/// samples, then requests of a kind, then jobs of a kind.
const MIN_SAMPLES: u64 = 144;
const MIN_REQUESTS: u64 = 20;
const MIN_JOBS: u64 = 5;

/// The days printed by `yard stats speed`.
const SHOWN_DAYS: i64 = 14;

/// The nights compared: the last `RECENT` against the `BASE` before them.
const RECENT: i64 = 3;
const BASE: i64 = 14;

/// How much worse the recent median must be.
const WORSE: f64 = 1.25;

/// Times to answer are counted in buckets, each this much wider than the one
/// before, so a percentile is at most this much over the true one.
const STEP: f64 = 1.05;

/// The requests of one kind over some stretch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RequestTally {
    count: u64,
    /// `None` once any request's processor time could not be read.
    cpu_us: Option<u64>,
    slowest_us: u64,
    /// Requests by the bucket of their time to answer.
    buckets: BTreeMap<u32, u64>,
}

impl RequestTally {
    pub(crate) fn add(&mut self, taken: Duration, cpu: Option<Duration>) {
        let micros = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        let taken = micros(taken);
        let bucket = ((taken.max(1) as f64).ln() / STEP.ln()) as u32;
        self.merge(&RequestTally {
            count: 1,
            cpu_us: cpu.map(micros),
            slowest_us: taken,
            buckets: BTreeMap::from([(bucket, 1)]),
        });
    }

    pub(crate) fn merge(&mut self, other: &RequestTally) {
        self.cpu_us = match self.count {
            0 => other.cpu_us,
            _ => self
                .cpu_us
                .zip(other.cpu_us)
                .map(|(a, b)| a.saturating_add(b)),
        };
        self.count += other.count;
        self.slowest_us = self.slowest_us.max(other.slowest_us);
        for (bucket, n) in &other.buckets {
            *self.buckets.entry(*bucket).or_default() += n;
        }
    }

    /// The time to answer, in ms, that `percent` of the requests kept to.
    fn percentile_ms(&self, percent: u64) -> Option<f64> {
        let rank = (self.count * percent).div_ceil(100);
        let mut seen = 0;
        for (bucket, n) in &self.buckets {
            seen += n;
            if seen >= rank {
                let top = STEP.powf(f64::from(*bucket) + 1.0);
                return Some(top.min(self.slowest_us as f64) / 1000.0);
            }
        }
        None
    }
}

/// Requests not yet written, by the time they completed (ms) and kind.
pub(crate) type RequestTallies = BTreeMap<(i64, String), RequestTally>;

/// One figure of one day.
struct Figure {
    name: String,
    value: Option<f64>,
    samples: u64,
    few: bool,
}

/// One figure over the days shown, oldest first.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Trend {
    pub(crate) source: String,
    pub(crate) device: String,
    pub(crate) name: String,
    pub(crate) days: Vec<TrendDay>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TrendDay {
    pub(crate) day: String,
    pub(crate) value: Option<f64>,
    pub(crate) samples: u64,
    pub(crate) few: bool,
}

/// The mean of the two middle values, or the middle one; `values` is sorted.
fn median(values: &[f64]) -> Option<f64> {
    let n = values.len();
    Some((*values.get(n.checked_sub(1)? / 2)? + *values.get(n / 2)?) / 2.0)
}

/// The nearest-rank 90th percentile; `values` is sorted.
fn p90(values: &[f64]) -> Option<f64> {
    values
        .get((values.len() * 9).div_ceil(10).checked_sub(1)?)
        .copied()
}

/// The figures of `values`, each named `prefix.<suffix>`.
fn spread(
    figures: &mut Vec<Figure>,
    prefix: &str,
    mut values: Vec<f64>,
    min: u64,
    suffixes: &[&str],
) {
    values.sort_by(f64::total_cmp);
    let samples = values.len() as u64;
    for suffix in suffixes {
        let value = match suffix.rsplit('_').next() {
            Some("median") => median(&values),
            Some("p90") => p90(&values),
            Some("count") => Some(samples as f64),
            _ => values.last().copied(),
        };
        figures.push(Figure {
            name: format!("{prefix}.{suffix}"),
            value,
            samples,
            few: samples < min,
        });
    }
}

/// The least a figure's recent median must be for it to be told; `None` for
/// one that is never compared.
fn floor(name: &str) -> Option<f64> {
    let (rest, figure) = name.rsplit_once('.')?;
    if figure == "count" {
        return None;
    }
    if rest.starts_with("service.cpu_percent") {
        return Some(5.0);
    }
    if rest.starts_with("service.memory_bytes") {
        return Some((100 << 20) as f64);
    }
    if rest.starts_with("job.") {
        return Some(60.0);
    }
    rest.strip_prefix("request.")?;
    if figure == "cpu_ms" {
        // Compared as CPU per request, so more requests are no slowdown.
        return Some(10.0);
    }
    Some(50.0)
}

impl Store {
    /// Add `tallies`, each to the day its requests completed in.
    pub(crate) fn add_request_tallies(&self, tallies: &RequestTallies) -> Result<(), StoreError> {
        self.joined(|| {
            for ((at, kind), more) in tallies {
                let day = self.day_of(Timestamp(*at)).date();
                let kept: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT tally FROM request_days WHERE day = ?1 AND kind = ?2",
                        params![day, kind],
                        |row| row.get(0),
                    )
                    .optional()?;
                let mut tally: RequestTally = match kept {
                    Some(text) => serde_json::from_str(&text)?,
                    None => RequestTally::default(),
                };
                tally.merge(more);
                self.conn.execute(
                    "INSERT OR REPLACE INTO request_days (day, kind, tally) VALUES (?1, ?2, ?3)",
                    params![day, kind, serde_json::to_string(&tally)?],
                )?;
            }
            Ok(())
        })
    }

    /// Save the figures of each whole day since the last one saved (when none
    /// ever was, since the oldest sample, request or job still held), drop
    /// what is past keeping, and tell yard's role of a slowdown: in one
    /// transaction, so at most one post a day. The saved rows are what marks a
    /// day done.
    pub(crate) fn save_speed_figures(&self) -> Result<(), StoreError> {
        let today = self.today().number;
        self.joined(|| {
            let day_of = |sql: &str| -> Result<Option<i64>, StoreError> {
                let date: Option<String> = self.conn.query_row(sql, [], |row| row.get(0))?;
                Ok(date.and_then(|d| self.day_named(&d)).map(|d| d.number))
            };
            let saved = day_of("SELECT MAX(day) FROM speed_figures WHERE source = 'service'")?;
            let first = match saved {
                Some(number) => number + 1,
                // Never saved: from the oldest day anything is left of.
                None => {
                    let oldest: Option<i64> = self.conn.query_row(
                        "SELECT MIN(at) FROM (SELECT MIN(at) AS at FROM yardd_samples
                         UNION ALL SELECT MIN(ended_at) FROM jobs)",
                        [],
                        |row| row.get(0),
                    )?;
                    [
                        oldest.map(|at| self.day_of(Timestamp(at)).number),
                        day_of("SELECT MIN(day) FROM request_days")?,
                    ]
                    .into_iter()
                    .flatten()
                    .fold(today - 1, i64::min)
                }
            }
            .max(today - KEPT_DAYS);
            if first >= today {
                return Ok(());
            }
            for number in first..today {
                self.save_day(number)?;
            }
            self.conn.execute(
                "DELETE FROM speed_figures WHERE day < ?1",
                [self.day_numbered(today - KEPT_DAYS).date()],
            )?;
            self.conn.execute(
                "DELETE FROM request_days WHERE day < ?1",
                [self.day_numbered(today - 2).date()],
            )?;
            self.tell_slowdown(today - 1)
        })
    }

    fn save_day(&self, number: i64) -> Result<(), StoreError> {
        let day = self.day_numbered(number);
        let date = day.date();
        let mut figures = Vec::new();
        self.service_figures(day.start.0, day.next.0, &mut figures)?;
        self.request_figures(&date, &mut figures)?;
        self.job_figures(day.start.0, day.next.0, &mut figures)?;
        for f in &figures {
            self.conn.execute(
                "INSERT INTO speed_figures (day, source, name, value, samples, few)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![date, SERVICE, f.name, f.value, f.samples as i64, f.few],
            )?;
        }
        Ok(())
    }

    fn service_figures(
        &self,
        from: i64,
        to: i64,
        figures: &mut Vec<Figure>,
    ) -> Result<(), StoreError> {
        for (column, prefix) in [
            ("cpu_percent", "service.cpu_percent"),
            ("now_bytes", "service.memory_bytes"),
        ] {
            let values = self
                .conn
                .prepare(&format!(
                    "SELECT {column} FROM yardd_samples
                     WHERE at >= ?1 AND at < ?2 AND {column} IS NOT NULL"
                ))?
                .query_map([from, to], |row| row.get(0))?
                .collect::<Result<Vec<f64>, _>>()?;
            spread(
                figures,
                prefix,
                values,
                MIN_SAMPLES,
                &["median", "p90", "max"],
            );
        }
        Ok(())
    }

    fn request_figures(&self, date: &str, figures: &mut Vec<Figure>) -> Result<(), StoreError> {
        let rows = self
            .conn
            .prepare("SELECT kind, tally FROM request_days WHERE day = ?1")?
            .query_map([date], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (kind, text) in rows {
            let tally: RequestTally = serde_json::from_str(&text)?;
            for (suffix, value) in [
                ("count", Some(tally.count as f64)),
                ("cpu_ms", tally.cpu_us.map(|us| us as f64 / 1000.0)),
                ("ms_median", tally.percentile_ms(50)),
                ("ms_p90", tally.percentile_ms(90)),
                ("ms_max", Some(tally.slowest_us as f64 / 1000.0)),
            ] {
                figures.push(Figure {
                    name: format!("request.{kind}.{suffix}"),
                    value,
                    samples: tally.count,
                    few: tally.count < MIN_REQUESTS,
                });
            }
        }
        Ok(())
    }

    fn job_figures(&self, from: i64, to: i64, figures: &mut Vec<Figure>) -> Result<(), StoreError> {
        let rows = self
            .conn
            .prepare(
                "SELECT kind, (ended_at - started_at) / 1000.0 FROM jobs
                 WHERE ended_at >= ?1 AND ended_at < ?2",
            )?
            .query_map([from, to], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut kinds: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for (kind, secs) in rows {
            // Only a kind this build knows: the names stay a fixed set.
            if serde_json::from_value::<JobKind>(kind.as_str().into()).is_ok() {
                kinds.entry(kind).or_default().push(secs);
            }
        }
        for (kind, lengths) in kinds {
            spread(
                figures,
                &format!("job.{kind}"),
                lengths,
                MIN_JOBS,
                &["count", "secs_median", "secs_p90"],
            );
        }
        Ok(())
    }

    /// Post to yard's role every figure whose median over the 3 nights to
    /// `last` is over 25% above its median over the 14 before, once 17 nights
    /// have readings. The owner is never written to.
    fn tell_slowdown(&self, last: i64) -> Result<(), StoreError> {
        let date = |n| self.day_numbered(n).date();
        let nights: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT day) FROM speed_figures WHERE samples > 0 AND source = ?1",
            [SERVICE],
            |row| row.get(0),
        )?;
        let role = self.condition_role("yardd:cpu");
        if nights < RECENT + BASE || role == OWNER {
            return Ok(());
        }
        let recent_from = date(last - RECENT + 1);
        let rows = self
            .conn
            .prepare(
                "SELECT day, name, value, samples FROM speed_figures
                 WHERE source = ?1 AND day >= ?2 AND day <= ?3
                     AND value IS NOT NULL AND few = 0",
            )?
            .query_map(
                params![SERVICE, date(last - RECENT - BASE + 1), date(last)],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, f64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut series: BTreeMap<String, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
        for (day, name, value, samples) in rows {
            let value = match name.ends_with(".cpu_ms") {
                true => value / samples.max(1) as f64,
                false => value,
            };
            let (recent, base) = series.entry(name).or_default();
            match day >= recent_from {
                true => recent.push(value),
                false => base.push(value),
            }
        }
        let mut worse = Vec::new();
        for (name, (mut recent, mut base)) in series {
            let Some(floor) = floor(&name) else { continue };
            // Most of each stretch must have a usable reading.
            if recent.len() < 2 || base.len() < 7 {
                continue;
            }
            recent.sort_by(f64::total_cmp);
            base.sort_by(f64::total_cmp);
            let (Some(now), Some(before)) = (median(&recent), median(&base)) else {
                continue;
            };
            if now > floor && now > before * WORSE {
                let each = match name.ends_with(".cpu_ms") {
                    true => " per request",
                    false => "",
                };
                worse.push(format!("{name}{each}: {before:.0} to {now:.0}"));
            }
        }
        if worse.is_empty() {
            return Ok(());
        }
        let card = Card {
            first: format!("Yard is slower: {} speed figures are worse", worse.len()),
            means: "Each median of 3 nights is over 25% above the 14 before.".to_string(),
            act: vec!["Look into it: `yard stats speed` has the trend.".to_string()],
            controls: Vec::new(),
            evidence: worse,
            detail: None,
            key: None,
        };
        self.write_card(PostKind::Alert, &role, None, None, &card)?;
        Ok(())
    }

    /// Each figure over the last [`SHOWN_DAYS`] days, by source, device and
    /// name.
    pub(crate) fn speed_trends(&self) -> Result<Vec<Trend>, StoreError> {
        let since = self.day_numbered(self.today().number - SHOWN_DAYS).date();
        let mut statement = self.conn.prepare(
            "SELECT source, device, name, day, value, samples, few FROM speed_figures
             WHERE day >= ?1 ORDER BY source, device, name, day",
        )?;
        let mut rows = statement.query([since])?;
        let mut trends: Vec<Trend> = Vec::new();
        while let Some(row) = rows.next()? {
            let (source, device, name): (String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            let day = TrendDay {
                day: row.get(3)?,
                value: row.get(4)?,
                samples: u64::try_from(row.get::<_, i64>(5)?).unwrap_or_default(),
                few: row.get(6)?,
            };
            match trends.last_mut() {
                Some(t) if t.source == source && t.device == device && t.name == name => {
                    t.days.push(day)
                }
                _ => trends.push(Trend {
                    source,
                    device,
                    name,
                    days: vec![day],
                }),
            }
        }
        Ok(trends)
    }

    /// The days that have figures.
    #[cfg(test)]
    pub(crate) fn speed_days(&self) -> Result<std::collections::BTreeSet<String>, StoreError> {
        let mut statement = self.conn.prepare("SELECT day FROM speed_figures")?;
        let days = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(days)
    }
}

#[cfg(test)]
mod tests;
