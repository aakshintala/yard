//! The requests that keep a role's fixed part in the prompt cache (roles.md
//! section 1; t-2267). They are no activations.
//!
//! Holds: the `cache_warmups` table, and the role's sessions a warm-up is
//! decided from.
//!
//! Edit for: recording a warm-up, or its line in the cost figures.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// A warm-up with no end recorded yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWarmup {
    pub id: i64,
    pub handle: Option<String>,
    pub key: String,
}

/// What a warm-up's job reported.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WarmupEnd {
    pub failed: bool,
    pub cost_usd: Option<f64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
}

/// One of a role's sessions that runs, or ended lately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentSession {
    pub model: String,
    pub prompt_cache: Option<String>,
    /// Its last model request its log holds; with none, when it ended, or
    /// started while it runs.
    pub used_at: Timestamp,
}

/// A role's warm-ups of one day.
#[derive(Debug, Clone, PartialEq)]
pub struct WarmupDay {
    pub role: String,
    pub day: String,
    pub sent: i64,
    pub failed: i64,
    pub cost_usd: Option<f64>,
}

/// The job runner's key, in an activation's shape (`Activation::job_key`):
/// ticket 0, kind `activation`.
fn key(sent_at: i64, id: i64) -> String {
    format!("t-0-activation-{sent_at}-{id}")
}

impl Store {
    /// The sessions of `role` on a subject brief that run now or ended at or
    /// after `since`: an `improve` or `status` run has another fixed part.
    pub fn recent_role_sessions(
        &self,
        role: &str,
        since: Timestamp,
    ) -> Result<Vec<RecentSession>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT model, prompt_cache, COALESCE(
                 (SELECT MAX(e.at) FROM session_events e
                  JOIN session_runs r ON r.id = e.run
                  WHERE r.job = activations.key AND e.kind IN ('usage', 'call1_usage')),
                 ended_at, started_at, queued_at)
             FROM activations
             WHERE role = ?1 AND model IS NOT NULL
               AND subject_kind NOT IN ('improve', 'status')
               AND (state = 'running' OR (state = 'ended' AND ended_at >= ?2))",
        )?;
        let rows = statement.query_map(params![role, since.0], |row| {
            Ok(RecentSession {
                model: row.get(0)?,
                prompt_cache: row.get(1)?,
                used_at: Timestamp(row.get(2)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether a warm-up of `role` on `model` is still open, or was sent
    /// after `since`.
    pub fn warmed_since(
        &self,
        role: &str,
        model: &str,
        since: Timestamp,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM cache_warmups
             WHERE role = ?1 AND model = ?2 AND (ended_at IS NULL OR sent_at > ?3))",
            params![role, model, since.0],
            |row| row.get(0),
        )?)
    }

    /// Record a warm-up about to be sent: its id and its job's key.
    pub fn new_warmup(&self, role: &str, model: &str) -> Result<(i64, String), StoreError> {
        let now = self.now().0;
        self.conn.execute(
            "INSERT INTO cache_warmups (role, model, sent_at) VALUES (?1, ?2, ?3)",
            params![role, model, now],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok((id, key(now, id)))
    }

    pub fn warmup_started(&self, id: i64, handle: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE cache_warmups SET handle = ?2 WHERE id = ?1",
            params![id, handle],
        )?;
        Ok(())
    }

    pub fn warmup_ended(&self, id: i64, end: WarmupEnd) -> Result<(), StoreError> {
        let count = |figure: Option<u64>| figure.and_then(|n| i64::try_from(n).ok());
        self.conn.execute(
            "UPDATE cache_warmups SET ended_at = ?2, failed = ?3, cost_usd = ?4,
                    cache_read = ?5, cache_write = ?6 WHERE id = ?1",
            params![
                id,
                self.now().0,
                end.failed,
                end.cost_usd,
                count(end.cache_read),
                count(end.cache_write)
            ],
        )?;
        Ok(())
    }

    pub fn open_warmups(&self) -> Result<Vec<OpenWarmup>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, handle, sent_at FROM cache_warmups WHERE ended_at IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            let id = row.get(0)?;
            Ok(OpenWarmup {
                id,
                handle: row.get(1)?,
                key: key(row.get(2)?, id),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The role of the warm-up whose job is keyed `key`.
    pub(super) fn role_of_warmup(&self, job: &str) -> Result<Option<String>, StoreError> {
        let Some((at, id)) = job
            .strip_prefix("t-0-activation-")
            .and_then(|rest| rest.split_once('-'))
        else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT role FROM cache_warmups WHERE sent_at = ?1 AND id = ?2",
                params![at.parse::<i64>().ok(), id.parse::<i64>().ok()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The warm-ups of each of `roles` on each of the last `days` days that
    /// has any, newest day first within each role.
    pub fn warmup_days(&self, roles: &[&str], days: u32) -> Result<Vec<WarmupDay>, StoreError> {
        let Some(first) = self.last_days(days)?.pop() else {
            return Ok(Vec::new());
        };
        let mut statement = self.conn.prepare(
            "SELECT zone_date(sent_at) AS day, count(*), SUM(failed), SUM(cost_usd)
             FROM cache_warmups WHERE role = ?1 AND zone_date(sent_at) >= ?2
             GROUP BY day ORDER BY day DESC",
        )?;
        let mut out = Vec::new();
        for role in roles {
            let rows = statement.query_map(params![role, first], |row| {
                Ok(WarmupDay {
                    role: role.to_string(),
                    day: row.get(0)?,
                    sent: row.get(1)?,
                    failed: row.get(2)?,
                    cost_usd: row.get(3)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }
}
