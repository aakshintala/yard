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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;
    use std::sync::Arc;

    /// Without this alert a role's work can silently disappear from view.
    #[test]
    fn missing_empty_sessions_alert_once_per_role_and_resolve_when_complete() {
        let dir = crate::testing::TempDir::new("store", "missing-session-log");
        let config = crate::config::testing::parse(
            &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
            dir.path(),
        )
        .unwrap();
        let clock = Arc::new(FakeClock::new(Timestamp(100_000_000)));
        let store = Store::open_configured(&config, clock).unwrap();
        for (key, ended) in [
            ("old", 1),
            ("one", 99_000_000),
            ("two", 99_000_000),
            ("recent", 99_100_000),
        ] {
            let id = crate::store::testing::ended_activation(
                &store,
                "yard",
                (ended - 1, ended),
                [None; 5],
                "h",
            );
            store
                .conn
                .execute(
                    "UPDATE activations SET key = ?1 WHERE id = ?2",
                    params![key, id],
                )
                .unwrap();
        }
        store.alert_missing_session_logs().unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].name, "session-log:yard");
        assert!(
            open[0]
                .detail
                .as_ref()
                .unwrap()
                .contains("2 ended sessions")
        );
        assert!(open[0].tickets.is_empty());
        store.alert_missing_session_logs().unwrap();
        let alerts: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM posts WHERE kind = 'alert'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(alerts, 1);
        store.log_append("one", 0, &[]).unwrap();
        assert_eq!(
            store.session_run("one").unwrap().unwrap().started_at,
            Timestamp(98_999_999)
        );
        store.complete_session_log("one").unwrap();
        assert_eq!(
            store.session_run("one").unwrap().unwrap().ended_at,
            Some(Timestamp(99_000_000))
        );
        store.alert_missing_session_logs().unwrap();
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        store.complete_session_log("two").unwrap();
        store.alert_missing_session_logs().unwrap();
        assert!(store.open_conditions().unwrap().is_empty());
        let closed: i64 = store.conn.query_row("SELECT COUNT(*) FROM condition_spans WHERE condition = 'session-log:yard' AND closed_at IS NOT NULL", [], |row| row.get(0)).unwrap();
        assert_eq!(closed, 1);
    }
}
