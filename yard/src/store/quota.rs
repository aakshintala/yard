//! Quota readings (`docs/design/models.md`, section 2): one per provider.
//! A job that fails on a provider's limit writes `depleted` until the
//! limit's reset; a pick reads them all.

use rusqlite::params;

use super::{Store, StoreError};
use crate::ports::job_runner::QuotaView;
use crate::types::Timestamp;

/// One provider's reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaReading {
    pub provider: String,
    /// `healthy`, `warning`, `critical`, `depleted` or `unknown`.
    pub status: String,
    /// Percent left on the tightest limit, when known.
    pub left: Option<i64>,
    /// When that limit resets, when known.
    pub resets_at: Option<Timestamp>,
    pub at: Timestamp,
    /// `feed` or `job`.
    pub source: String,
}

impl QuotaReading {
    /// Whether the reading keeps its provider out at `now`: `depleted`
    /// with a reset still to come. A `depleted` reading with no reset holds
    /// until another reading replaces it.
    pub fn out_at(&self, now: Timestamp) -> bool {
        self.status == "depleted" && self.resets_at.is_none_or(|reset| reset > now)
    }

    /// Why the provider is out, as a pick and an alert name it.
    pub fn why(&self) -> String {
        match self.resets_at {
            Some(reset) => format!(
                "{} depleted until {}",
                self.provider,
                super::format_at(reset)
            ),
            None => format!("{} depleted", self.provider),
        }
    }
}

impl Store {
    /// `provider` refused a job on its limit: it is `depleted` until
    /// `until`, read from the job.
    pub fn quota_depleted(&self, provider: &str, until: Timestamp) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO quota_readings (provider, status, left_pct, resets_at, at, source)
             VALUES (?1, 'depleted', 0, ?2, ?3, 'job')
             ON CONFLICT (provider) DO UPDATE SET
                status = 'depleted', left_pct = 0, resets_at = ?2, at = ?3, source = 'job'",
            params![provider, until.0, self.now().0],
        )?;
        Ok(())
    }

    /// Store `reading` as its provider's, replacing what was there.
    pub fn set_quota_reading(&self, reading: &QuotaReading) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO quota_readings
                (provider, status, left_pct, resets_at, at, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                reading.provider,
                reading.status,
                reading.left,
                reading.resets_at.map(|at| at.0),
                reading.at.0,
                reading.source,
            ],
        )?;
        Ok(())
    }

    /// Every stored reading, by provider.
    pub fn quota_readings(&self) -> Result<Vec<QuotaReading>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT provider, status, left_pct, resets_at, at, source FROM quota_readings
             ORDER BY provider",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(QuotaReading {
                    provider: row.get(0)?,
                    status: row.get(1)?,
                    left: row.get(2)?,
                    resets_at: row.get::<_, Option<i64>>(3)?.map(Timestamp),
                    at: Timestamp(row.get(4)?),
                    source: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Set the `[quota]` keys a condition's detail reads readings with.
    pub fn with_quota(mut self, quota: crate::config::Quota) -> Store {
        self.quota = quota;
        self
    }

    /// Replace the feed's readings with `readings`, one successful read of
    /// the feed: a provider it no longer lists has no reading, so is
    /// `unknown`. A `job` reading of `depleted` still to reset is kept
    /// over the feed's: the provider refused a job, whatever the feed says.
    pub fn set_feed_readings(&self, readings: &[QuotaReading]) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        tx.execute("DELETE FROM quota_readings WHERE source = 'feed'", [])?;
        for reading in readings {
            tx.execute(
                "INSERT INTO quota_readings (provider, status, left_pct, resets_at, at, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'feed')
                 ON CONFLICT (provider) DO UPDATE SET
                    status = ?2, left_pct = ?3, resets_at = ?4, at = ?5, source = 'feed'
                 WHERE NOT (quota_readings.source = 'job'
                    AND quota_readings.status = 'depleted'
                    AND (quota_readings.resets_at IS NULL OR quota_readings.resets_at > ?6))",
                params![
                    reading.provider,
                    reading.status,
                    reading.left,
                    reading.resets_at.map(|at| at.0),
                    reading.at.0,
                    self.now().0,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// When the feed says `provider`'s limit resets, for a job that hit it
    /// and whose message gave no reset: the reset of the entry's
    /// `quota_key` when the feed lists it, else of the provider's tightest
    /// limit. `None` with no fresh feed reading, or one whose reset is
    /// past.
    pub fn feed_reset(
        &self,
        provider: &str,
        quota_key: Option<&str>,
        quota: &crate::config::Quota,
    ) -> Result<Option<Timestamp>, StoreError> {
        let now = self.now();
        let readings = self.quota_readings()?;
        let fresh = |key: &str| {
            readings.iter().find(|reading| {
                reading.provider == key && reading.source == "feed" && !stale(reading, now, quota)
            })
        };
        let keyed = quota_key.and_then(|key| fresh(&QuotaView::key(provider, Some(key))));
        Ok(keyed
            .or_else(|| fresh(provider))
            .and_then(|reading| reading.resets_at)
            .filter(|reset| *reset > now))
    }

    /// Whether any ticket is open: the feed is read only then.
    pub fn any_ticket_open(&self) -> Result<bool, StoreError> {
        let open = super::text(&super::TicketState::Open)?;
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets WHERE state = ?1)",
            [open],
            |row| row.get(0),
        )?)
    }

    /// What the readings say now, as a pick reads them
    /// (`docs/design/models.md`, sections 2 and 3): the providers a job
    /// refused, the readings that keep an entry out (`depleted`, or under
    /// the provider's `min_left`), those `critical`, and those known to
    /// have room. A feed reading older than `max_age_minutes` is
    /// `unknown`, as is any status but the four.
    pub fn quota_view(&self, quota: &crate::config::Quota) -> Result<QuotaView, StoreError> {
        let now = self.now();
        let mut view = QuotaView::default();
        for reading in self.quota_readings()? {
            let key = reading.provider.clone();
            if reading.source == "job" {
                if reading.out_at(now) {
                    view.held.insert(key, reading.why());
                }
                continue;
            }
            if stale(&reading, now, quota) {
                continue;
            }
            match reading.status.as_str() {
                "depleted" => {
                    view.out.insert(key.clone(), reading.why());
                }
                "critical" => {
                    let why = format!("{key} critical: kept for tickets in flight");
                    view.critical.insert(key.clone(), why);
                    view.known.insert(key.clone());
                }
                "healthy" | "warning" => {
                    view.known.insert(key.clone());
                }
                _ => continue,
            }
            let provider = key.split(QuotaView::KEY_SEP).next().unwrap_or_default();
            let floor = quota.providers.get(provider).and_then(|p| p.min_left);
            if let (Some(left), Some(floor)) = (reading.left, floor)
                && left < floor
            {
                let why = format!("{key} has {left}% left, under min_left {floor}");
                view.out.entry(key).or_insert(why);
            }
        }
        Ok(view)
    }
}

/// Whether a feed reading is older than `[quota] max_age_minutes`.
fn stale(reading: &QuotaReading, now: Timestamp, quota: &crate::config::Quota) -> bool {
    let max_age = i64::from(quota.max_age_minutes) * 60_000;
    now.0.saturating_sub(reading.at.0) > max_age
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ports::clock::fake::FakeClock;

    /// A provider marked out by a job is out until its reset, then back,
    /// and the reading outlives the connection that wrote it.
    #[test]
    fn a_depleted_reading_holds_until_its_reset_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("yard-quota-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        {
            let store = Store::open(&path, clock.clone()).unwrap();
            store.quota_depleted("p1", Timestamp(61_000)).unwrap();
        }
        let store = Store::open(&path, clock.clone()).unwrap();
        let view = store.quota_view(&Default::default()).unwrap();
        assert_eq!(
            view.held.get("p1").map(String::as_str),
            Some("p1 depleted until 1970-01-01T00:01Z")
        );
        let reading = &store.quota_readings().unwrap()[0];
        assert_eq!(
            (reading.status.as_str(), reading.source.as_str()),
            ("depleted", "job")
        );
        clock.step(Timestamp(61_000));
        assert!(
            store
                .quota_view(&Default::default())
                .unwrap()
                .held
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
