//! What `yardd`'s own process holds and uses, sampled over time
//! (`docs/contracts.md`, Service), and the conditions `yardd:memory` and
//! `yardd:cpu` those samples open and close (`docs/design/parks.md`,
//! section 1).
//!
//! Holds: The `yardd_samples` table, its retention, and the counting that
//! opens and closes the two conditions.
//!
//! Edit it for: What is kept of a sample, how long, or when a limit counts as
//! passed or kept again.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::constants::CPU_LIMIT_PERCENT;
use crate::values::constants::NOW_LIMIT_MB;
use crate::values::ids::Timestamp;

/// How long a sample is kept.
pub(crate) const YARDD_SAMPLE_DAYS: i64 = 28;

/// The samples in a row that open a condition, and that close it.
pub(crate) const YARDD_STREAK: usize = 6;

/// A run's memory samples count, to open or to close, from this long after it
/// started:
/// [`NOW_LIMIT_MB`] applies an hour after start.
const SETTLE_MS: i64 = 3_600_000;

/// One sample. A figure is `None` when it could not be read; `cpu_percent`
/// also for a run's first sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct YarddSample {
    pub(crate) at: Timestamp,
    /// When the run of `yardd` that took it started.
    pub(crate) run_started: Timestamp,
    pub(crate) now_bytes: Option<u64>,
    pub(crate) peak_bytes: Option<u64>,
    /// Percent of one core since the run's sample before; may pass 100.
    pub(crate) cpu_percent: Option<f64>,
    pub(crate) allocator: Option<crate::values::allocator::Allocator>,
}

/// One of the two limits and the column it reads.
struct Watched {
    condition: &'static str,
    column: &'static str,
    limit: f64,
    /// How long after its run started a sample counts.
    after_ms: i64,
}

const WATCHED: [Watched; 2] = [
    Watched {
        condition: "yardd:memory",
        column: "now_bytes",
        limit: (NOW_LIMIT_MB << 20) as f64,
        after_ms: SETTLE_MS,
    },
    Watched {
        condition: "yardd:cpu",
        column: "cpu_percent",
        limit: CPU_LIMIT_PERCENT as f64,
        after_ms: 0,
    },
];

impl Store {
    /// Keep `sample`, delete those older than [`YARDD_SAMPLE_DAYS`], and open
    /// or close each condition by the samples now kept, in one transaction.
    pub(crate) fn note_yardd_sample(&self, sample: &YarddSample) -> Result<(), StoreError> {
        let bytes = |figure: Option<u64>| figure.and_then(|n| i64::try_from(n).ok());
        self.joined(|| {
            self.conn.execute(
                "INSERT INTO yardd_samples
                     (at, run_started, now_bytes, peak_bytes, cpu_percent, allocator)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    sample.at.0,
                    sample.run_started.0,
                    bytes(sample.now_bytes),
                    bytes(sample.peak_bytes),
                    sample.cpu_percent,
                    sample
                        .allocator
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                ],
            )?;
            self.conn.execute(
                "DELETE FROM yardd_samples WHERE at < ?1",
                [sample.at.0 - YARDD_SAMPLE_DAYS * 86_400_000],
            )?;
            for watched in &WATCHED {
                self.judge_yardd(watched, sample.run_started)?;
            }
            Ok(())
        })
    }

    /// Open `watched`'s condition, and send its one alert, after
    /// [`YARDD_STREAK`] counted samples of `run` in a row over the limit;
    /// close it, which resolves the alert, after as many at or under it, of
    /// any run. A sample with no figure neither counts nor starts the count
    /// again.
    fn judge_yardd(&self, watched: &Watched, run: Timestamp) -> Result<(), StoreError> {
        let name = watched.condition;
        let open = self.open_conditions()?.iter().any(|c| c.name == name);
        let column = watched.column;
        let mut statement = self.conn.prepare(&format!(
            "SELECT {column} FROM yardd_samples
             WHERE {column} IS NOT NULL AND at >= run_started + ?1
                 AND (?2 IS NULL OR run_started = ?2)
             ORDER BY at DESC, id DESC LIMIT ?3"
        ))?;
        let only = (!open).then_some(run.0);
        let last: Vec<f64> = statement
            .query_map(
                params![watched.after_ms, only, YARDD_STREAK as i64],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        if last.len() < YARDD_STREAK || !last.iter().all(|v| (*v > watched.limit) != open) {
            return Ok(());
        }
        if open {
            self.condition_close(name)?;
            return Ok(());
        }
        let detail = match name {
            "yardd:memory" => format!(
                "Over {NOW_LIMIT_MB} MB of its own; the latest sample is {} MB.",
                last[0] as u64 >> 20
            ),
            _ => format!(
                "Over {CPU_LIMIT_PERCENT}% of one core; the latest sample is {:.0}%.",
                last[0]
            ),
        };
        self.condition_open(name, Some(&detail))?;
        self.condition_alert(name, 0, None)?;
        Ok(())
    }

    /// The samples taken at or after `since`, oldest first.
    pub(crate) fn yardd_samples(&self, since: Timestamp) -> Result<Vec<YarddSample>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT at, run_started, now_bytes, peak_bytes, cpu_percent, allocator FROM yardd_samples
             WHERE at >= ?1 ORDER BY at, id",
        )?;
        let samples = statement
            .query_map([since.0], |row| {
                let bytes = |column: usize| -> rusqlite::Result<Option<u64>> {
                    let figure: Option<i64> = row.get(column)?;
                    Ok(figure.and_then(|n| u64::try_from(n).ok()))
                };
                Ok(YarddSample {
                    at: Timestamp(row.get(0)?),
                    run_started: Timestamp(row.get(1)?),
                    now_bytes: bytes(2)?,
                    peak_bytes: bytes(3)?,
                    cpu_percent: row.get(4)?,
                    allocator: row
                        .get::<_, Option<String>>(5)?
                        .map(|text| {
                            serde_json::from_str(&text).map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    5,
                                    rusqlite::types::Type::Text,
                                    Box::new(error),
                                )
                            })
                        })
                        .transpose()?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(samples)
    }

    /// The CPU share of the newest sample: `None` with no sample, or when it
    /// has none.
    pub(crate) fn latest_yardd_cpu_percent(&self) -> Result<Option<f64>, StoreError> {
        let latest: Option<Option<f64>> = self
            .conn
            .query_row(
                "SELECT cpu_percent FROM yardd_samples ORDER BY at DESC, id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(latest.flatten())
    }
}
