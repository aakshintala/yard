//! A role's helper jobs (`docs/design/harness.md`, section 1, ticket H9):
//! rows of `jobs` with kind `helper`, no run, and the activation that
//! started them as `parent`. Their usage is on their own rows and counts
//! against the role's day; an activation's delegated figures are sums over
//! them. A job the chief or an `owner` token ran outside any activation
//! (t-1211) has no parent and names its caller in `jobs.caller`; it counts
//! against the caller's day the same way.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{Store, StoreError, parsed, text};
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::types::{JobId, Timestamp};

/// A helper job's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Helper {
    pub id: JobId,
    /// The activation that started it; `None` for a job a caller ran
    /// outside any activation.
    pub parent: Option<i64>,
    /// The parent's role, or the caller (`chief`, `owner`) of a job with no
    /// parent: who may wait for it and cancel it, and whose day it counts in.
    pub role: String,
    pub key: String,
    pub handle: Option<String>,
    pub model: Option<String>,
    /// Empty while it runs.
    pub state: Option<JobState>,
    /// Where its final text is, once it ended.
    pub log: Option<String>,
    /// Input plus output tokens; `None` while it runs, or when it reported
    /// no usage.
    pub tokens: Option<i64>,
    /// Why it ended other than done: the failure the runner read, or who
    /// cancelled it.
    pub reason: Option<String>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

impl Helper {
    /// Whether it ended because someone stopped it, not by itself.
    pub fn cancelled(&self) -> bool {
        self.reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with(CANCELLED))
    }
}

/// The start of a cancelled helper's `reason`.
pub const CANCELLED: &str = "cancelled: ";

/// An activation's helper jobs, summed (`activations.delegated_jobs` and
/// `delegated_tokens`). A row with no reported usage adds nothing to
/// `tokens` and is counted in `unknown`, so a total with a row unknown is
/// never read as whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Delegated {
    pub jobs: i64,
    /// The sum of the rows that reported their usage. `None` when no row
    /// did and some did not: unknown, never 0.
    pub tokens: Option<i64>,
    /// The rows that have reported none: still running, or ended with no
    /// usage.
    pub unknown: i64,
}

impl Delegated {
    /// `<n> jobs, <tokens> tokens`, the tokens `unknown` when no row gave
    /// them and marked with how many rows did not when some did.
    pub fn words(&self) -> String {
        let jobs = match self.jobs {
            1 => "1 job".to_string(),
            n => format!("{n} jobs"),
        };
        let tokens = match (self.tokens, self.unknown) {
            (None, _) => "unknown tokens".to_string(),
            (Some(tokens), 0) => format!("{tokens} tokens"),
            (Some(tokens), unknown) => {
                format!("at least {tokens} tokens ({unknown} of them unknown)")
            }
        };
        format!("{jobs}, {tokens}")
    }
}

const COLUMNS: &str = "jobs.id, jobs.parent, COALESCE(activations.role, jobs.caller), jobs.key, jobs.handle, jobs.model, \
     jobs.state, jobs.log, jobs.tokens, jobs.reason, jobs.started_at, jobs.ended_at";

fn helper_from(row: &Row<'_>) -> rusqlite::Result<Helper> {
    Ok(Helper {
        id: JobId(row.get(0)?),
        parent: row.get(1)?,
        role: row.get(2)?,
        key: row.get(3)?,
        handle: row.get(4)?,
        model: row.get(5)?,
        state: match row.get::<_, Option<String>>(6)? {
            Some(_) => Some(parsed(row, 6)?),
            None => None,
        },
        log: row.get(7)?,
        tokens: row.get(8)?,
        reason: row.get(9)?,
        started_at: Timestamp(row.get(10)?),
        ended_at: row.get::<_, Option<i64>>(11)?.map(Timestamp),
    })
}

impl Store {
    /// Record a helper job of the activation whose token this store runs
    /// with, on `model`, before the runner is asked to start it. Refused
    /// outside an activation and for one that is not running.
    pub fn new_helper(&self, model: &str) -> Result<Helper, StoreError> {
        let Some((activation, _)) = self.activation.clone() else {
            return Err(StoreError::Activation(
                "yard job run runs only from an activation, the chief or an owner token"
                    .to_string(),
            ));
        };
        let tx = self.join()?;
        let row = self.activation(activation)?;
        if row.state != super::ActivationState::Running {
            return Err(StoreError::Activation(format!(
                "A-{activation} is not running, so it starts no helper job"
            )));
        }
        let helper = self.insert_helper(Some(activation), None, model)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(helper)
    }

    /// Record a job `caller` (the chief's role name, or `owner`) runs
    /// outside any activation, on `model`, before the runner is asked to
    /// start it (t-1211). Who may be a caller is the service's rule.
    pub fn new_caller_helper(&self, caller: &str, model: &str) -> Result<Helper, StoreError> {
        let tx = self.join()?;
        let helper = self.insert_helper(None, Some(caller), model)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(helper)
    }

    fn insert_helper(
        &self,
        parent: Option<i64>,
        caller: Option<&str>,
        model: &str,
    ) -> Result<Helper, StoreError> {
        let at = self.now();
        let prefix = format!("t-0-{}-{}", text(&JobKind::Helper)?, at.0);
        let id: i64 = self.conn.query_row(
            "INSERT INTO jobs (run_id, parent, caller, kind, key, model, started_at)
             VALUES (NULL, ?1, ?2, ?3, ?4 || '-' || (SELECT COALESCE(MAX(id), 0) + 1 FROM jobs),
                     ?5, ?6)
             RETURNING id",
            params![parent, caller, text(&JobKind::Helper)?, prefix, model, at.0],
            |row| row.get(0),
        )?;
        self.helper(JobId(id))
    }

    /// Helper job `id`; refused for a job that is not a helper.
    pub fn helper(&self, id: JobId) -> Result<Helper, StoreError> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM jobs LEFT JOIN activations ON activations.id = jobs.parent
                     WHERE jobs.id = ?1 AND jobs.kind = ?2"
                ),
                params![id.0, text(&JobKind::Helper)?],
                helper_from,
            )
            .optional()?
            .ok_or_else(|| StoreError::Activation(format!("no helper job {}", id.0)))
    }

    /// The helper jobs of `activation`, oldest first; only those still
    /// running when `running`.
    pub fn helpers(&self, activation: i64, running: bool) -> Result<Vec<Helper>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM jobs JOIN activations ON activations.id = jobs.parent
             WHERE jobs.parent = ?1 AND jobs.kind = ?2 AND (NOT ?3 OR jobs.state IS NULL)
             ORDER BY jobs.id"
        ))?;
        let rows = statement.query_map(
            params![activation, text(&JobKind::Helper)?, running],
            helper_from,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The jobs callers ran outside any activation that are still running,
    /// oldest first: the tick records each as it ends.
    pub fn running_caller_helpers(&self) -> Result<Vec<Helper>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM jobs LEFT JOIN activations ON activations.id = jobs.parent
             WHERE jobs.parent IS NULL AND jobs.caller IS NOT NULL AND jobs.kind = ?1
               AND jobs.state IS NULL
             ORDER BY jobs.id"
        ))?;
        let rows = statement.query_map(params![text(&JobKind::Helper)?], helper_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record how helper `id` ended, what it used and, for one that did not
    /// end done, why. A helper that has already ended keeps its first end,
    /// so the engine and a waiter that both saw it end write it once.
    /// Returns the row as it stands.
    pub fn finish_helper(
        &self,
        id: JobId,
        state: JobState,
        log: &str,
        usage: (Option<u64>, &Usage),
        reason: Option<&str>,
    ) -> Result<Helper, StoreError> {
        let tx = self.join()?;
        let helper = self.helper(id)?;
        if helper.state.is_none() {
            let (tokens, usage) = usage;
            self.finish_job_using(id, state, log, tokens, usage)?;
            self.conn.execute(
                "UPDATE jobs SET reason = COALESCE(?2, reason) WHERE id = ?1",
                params![id.0, reason],
            )?;
        }
        let helper = self.helper(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(helper)
    }

    /// The tokens `role`'s helper jobs that ended this UTC day reported,
    /// those of its activations and those it ran as a caller with none. A
    /// helper that reported none adds 0, as an activation's own unreported
    /// usage does (roles.md section 3).
    pub(super) fn helper_tokens_since(&self, role: &str, day: i64) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(jobs.tokens), 0) FROM jobs
             LEFT JOIN activations ON activations.id = jobs.parent
             WHERE jobs.kind = ?1 AND COALESCE(activations.role, jobs.caller) = ?2
               AND jobs.ended_at >= ?3",
            params![text(&JobKind::Helper)?, role, day],
            |row| row.get(0),
        )?)
    }

    /// Job `id`'s kind, run and parent, as its row holds them.
    #[cfg(test)]
    pub(crate) fn job_row_place(
        &self,
        id: JobId,
    ) -> Result<(String, Option<i64>, Option<i64>), StoreError> {
        Ok(self.conn.query_row(
            "SELECT kind, run_id, parent FROM jobs WHERE id = ?1",
            [id.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?)
    }

    /// Job `id`'s caller, as its row holds it.
    #[cfg(test)]
    pub(crate) fn job_caller(&self, id: JobId) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT caller FROM jobs WHERE id = ?1", [id.0], |row| {
                row.get(0)
            })?)
    }
}
