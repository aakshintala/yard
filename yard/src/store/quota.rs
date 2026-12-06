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

/// What a `quota:<step>` condition names, as the sentence its alert carries:
/// every reason a holder is kept waiting, `existing` (what the condition
/// named) less the providers no longer out in `out`, and `add` (the reasons
/// of the holders now judged). A reason that is not a provider's, that a
/// family rule gives, stays while the condition is open. `None` for none.
pub fn quota_detail(
    existing: Option<&str>,
    add: &[String],
    out: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    let before = existing
        .and_then(|detail| detail.strip_prefix("Out: "))
        .and_then(|detail| detail.strip_suffix('.'))
        .into_iter()
        .flat_map(|detail| detail.split("; "))
        .filter(|why| why.ends_with(" wrote the change") || out.values().any(|out| out == why))
        .map(str::to_string);
    let mut reasons: Vec<String> = Vec::new();
    for why in before.chain(add.iter().cloned()) {
        if !reasons.contains(&why) {
            reasons.push(why);
        }
    }
    (!reasons.is_empty()).then(|| format!("Out: {}.", reasons.join("; ")))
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

    /// What the readings say now, as a pick reads them: the providers out
    /// and why, and those known to have room.
    pub fn quota_view(&self) -> Result<QuotaView, StoreError> {
        let now = self.now();
        let mut view = QuotaView::default();
        for reading in self.quota_readings()? {
            if reading.out_at(now) {
                view.out.insert(reading.provider.clone(), reading.why());
            } else if matches!(reading.status.as_str(), "healthy" | "warning") {
                view.known.insert(reading.provider);
            }
        }
        Ok(view)
    }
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
        let view = store.quota_view().unwrap();
        assert_eq!(
            view.out.get("p1").map(String::as_str),
            Some("p1 depleted until 1970-01-01T00:01Z")
        );
        let reading = &store.quota_readings().unwrap()[0];
        assert_eq!(
            (reading.status.as_str(), reading.source.as_str()),
            ("depleted", "job")
        );
        clock.step(Timestamp(61_000));
        assert!(store.quota_view().unwrap().out.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
