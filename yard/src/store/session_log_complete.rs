//! Durable session-log transport receipts, separate from harness end events,
//! and the per-role alert for ended sessions whose logs are still missing.
//! Edit for: completion of ingestion and the missing-session alert window.

use super::{Store, StoreError};
use rusqlite::params;

impl Store {
    pub(crate) fn session_log_whole(&self, job: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_log_complete WHERE job = ?1)",
            [job],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn complete_session_log(&self, job: &str) -> Result<(), StoreError> {
        if self.session_log_whole(job)? {
            return Ok(());
        }
        self.joined(|| {
            self.conn.execute(
                "INSERT OR IGNORE INTO session_log_complete(job, at) VALUES (?1, ?2)",
                params![job, self.now().0],
            )?;
            // A failed or empty session may emit no end event. Do not show
            // that completed log as a session that is still running.
            self.conn.execute(
                "UPDATE session_runs SET ended_at = COALESCE(ended_at,
                    (SELECT ended_at FROM jobs WHERE key = ?1),
                    (SELECT ended_at FROM activations WHERE key = ?1), ?2)
                 WHERE job = ?1",
                params![job, self.now().0],
            )?;
            Ok(())
        })
    }

    /// An empty log counts too: start from activations, not session_runs.
    pub(crate) fn alert_missing_session_logs(&self) -> Result<(), StoreError> {
        self.joined(|| {
            let now = self.now().0;
            let mut statement = self.conn.prepare(
                "SELECT a.role, COUNT(*) FROM activations a
                 WHERE a.key IS NOT NULL AND a.ended_at >= ?1 AND a.ended_at < ?2
                   AND NOT EXISTS (SELECT 1 FROM session_log_complete c WHERE c.job = a.key)
                 GROUP BY a.role",
            )?;
            let missing = statement.query_map(params![now - 86_400_000, now - 900_000], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?.collect::<Result<std::collections::BTreeMap<_, _>, _>>()?;
            for (role, count) in &missing {
                let name = format!("session-log:{role}");
                let detail = format!("{role}: {count} ended sessions in the last 24 hours still lack a whole stored log after 15 minutes.");
                self.condition_open(&name, Some(&detail))?;
                self.condition_alert(&name, 0, Some(&detail))?;
            }
            for condition in self.open_conditions()? {
                if let Some(role) = condition.name.strip_prefix("session-log:")
                    && !missing.contains_key(role)
                {
                    self.condition_close(&condition.name)?;
                }
            }
            Ok(())
        })
    }
}
