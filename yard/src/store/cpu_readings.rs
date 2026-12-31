//! Each host's CPU pressure over time (`docs/design/repos.md`, Amendment
//! 2026-12-12): `GET /api/system` gives its median and 90th percentile over
//! the last 7 days.

use rusqlite::params;

use super::rounds::nearest_rank;
use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// How long a sample is kept, and the window the figures cover.
pub(crate) const CPU_READING_DAYS: i64 = 7;

/// The least time between two samples of one host, in ms.
pub(crate) const CPU_READING_EVERY_MS: i64 = 60_000;

/// A host's CPU pressure over the window: median and 90th percentile, and
/// how many samples they come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuPressure {
    pub median: i64,
    pub(crate) p90: i64,
    pub(crate) samples: usize,
}

impl Store {
    /// Keep `pressure` as `host`'s reading now, unless one was kept less
    /// than [`CPU_READING_EVERY_MS`] ago; samples older than the window are
    /// deleted. Whether it was kept.
    pub(crate) fn note_cpu_pressure(&self, host: &str, pressure: u32) -> Result<bool, StoreError> {
        let now = self.now().0;
        let tx = self.transaction()?;
        let recent: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM cpu_readings WHERE host = ?1 AND at > ?2 AND at <= ?3)",
            params![host, now - CPU_READING_EVERY_MS, now],
            |row| row.get(0),
        )?;
        if recent {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO cpu_readings (host, at, pressure) VALUES (?1, ?2, ?3)",
            params![host, now, pressure],
        )?;
        tx.execute(
            "DELETE FROM cpu_readings WHERE at < ?1",
            params![now - CPU_READING_DAYS * 86_400_000],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// `host`'s CPU pressure since `since`; `None` with no sample.
    pub fn cpu_pressure(
        &self,
        host: &str,
        since: Timestamp,
    ) -> Result<Option<CpuPressure>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT pressure FROM cpu_readings WHERE host = ?1 AND at >= ?2 ORDER BY pressure",
        )?;
        let sorted: Vec<i64> = statement
            .query_map(params![host, since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok((!sorted.is_empty()).then(|| CpuPressure {
            median: nearest_rank(&sorted, 50),
            p90: nearest_rank(&sorted, 90),
            samples: sorted.len(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A sample a minute at most; the figures are the median and the 90th
    /// percentile by nearest rank; a sample past the window goes.
    #[test]
    fn cpu_pressure_is_sampled_once_a_minute_and_read_as_median_and_p90() {
        let (store, clock) = crate::store::testing::store();
        assert_eq!(store.cpu_pressure("h", Timestamp(0)).unwrap(), None);
        assert!(store.note_cpu_pressure("h", 90).unwrap());
        assert!(
            !store.note_cpu_pressure("h", 99).unwrap(),
            "within the minute"
        );
        for pressure in 1..=9 {
            clock.advance(Duration::from_secs(61));
            assert!(store.note_cpu_pressure("h", pressure).unwrap());
        }
        assert!(store.note_cpu_pressure("other", 50).unwrap());
        let read = store.cpu_pressure("h", Timestamp(0)).unwrap().unwrap();
        assert_eq!(
            read,
            CpuPressure {
                median: 5,
                p90: 9,
                samples: 10
            }
        );
        clock.advance(Duration::from_secs(8 * 86_400));
        assert!(store.note_cpu_pressure("h", 7).unwrap());
        let read = store.cpu_pressure("h", Timestamp(0)).unwrap().unwrap();
        assert_eq!((read.median, read.p90, read.samples), (7, 7, 1));
    }
}
