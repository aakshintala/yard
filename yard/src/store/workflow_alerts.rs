//! The alerts of a repo's listed workflows (order.md, "A failed listed
//! workflow starts the repo's role"): one condition per red run attempt,
//! `workflow:<repo>:<workflow>:<run>.<attempt>`, and the record of what has
//! alerted, which outlives the condition. Edit it for when such an alert is
//! written or closed; what runs count is `dispatcher::workflow_alerts`'s.

use rusqlite::params;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// The repo, workflow and `<run>.<attempt>` of a `workflow:` condition.
pub(super) fn parts(name: &str) -> Option<(&str, &str, &str)> {
    let mut parts = name.strip_prefix("workflow:")?.splitn(3, ':');
    Some((parts.next()?, parts.next()?, parts.next()?))
}

impl Store {
    /// Attempt `attempt` of run `run` of `workflow`, created at `created_at`,
    /// failed: record it, open its condition and alert it with `detail`, in
    /// one transaction. Returns false, writing nothing, when it has alerted
    /// before.
    pub(crate) fn workflow_failed(
        &self,
        repo: &str,
        workflow: &str,
        (run, attempt): (i64, u32),
        created_at: Timestamp,
        detail: &str,
    ) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let new = self.conn.execute(
            "INSERT OR IGNORE INTO workflow_alerts (repo, workflow, run, attempt, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![repo, workflow, run, attempt, created_at.0],
        )? > 0;
        if new {
            let name = format!("workflow:{repo}:{workflow}:{run}.{attempt}");
            self.condition_open(&name, Some(detail))?;
            self.condition_alert(&name, 0, Some(detail))?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(new)
    }

    /// Run `run` of `workflow`, created at `created_at`, passed: close each
    /// open alert of a run of it created no later.
    pub(crate) fn workflow_passed(
        &self,
        repo: &str,
        workflow: &str,
        run: i64,
        created_at: Timestamp,
    ) -> Result<(), StoreError> {
        let open = self
            .conn
            .prepare(
                "SELECT c.key FROM workflow_alerts w JOIN conditions c
                   ON c.key = 'workflow:' || w.repo || ':' || w.workflow || ':'
                              || w.run || '.' || w.attempt
                 WHERE w.repo = ?1 AND w.workflow = ?2 AND (w.created_at, w.run) <= (?3, ?4)",
            )?
            .query_map(params![repo, workflow, created_at.0, run], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        for name in open {
            self.condition_close(&name)?;
        }
        Ok(())
    }

    /// Close each open `workflow:` alert whose workflow the config no longer
    /// lists, as `listed` says: no run of it is read, so none would close it.
    pub(crate) fn close_unlisted_workflow_alerts(
        &self,
        listed: impl Fn(&str, &str) -> bool,
    ) -> Result<(), StoreError> {
        let open = self
            .conn
            .prepare("SELECT key FROM conditions WHERE key LIKE 'workflow:%'")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        for name in open {
            if parts(&name).is_some_and(|(repo, workflow, _)| !listed(repo, workflow)) {
                self.condition_close(&name)?;
            }
        }
        Ok(())
    }
}
