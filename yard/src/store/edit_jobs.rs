//! Edit jobs (`docs/design/harness.md`, Edit mode; t-1211): a caller's
//! helper job run with `yard job run --edit`, which works in a worktree of a
//! repo. `jobs.edit` holds what it was asked, `jobs.edit_result` what yardd
//! did once it ended (the gate, the push of `job/<id>`, the worktree's
//! removal), and `jobs.edit_claimed_at` when yardd took that in hand.
//!
//! Edit it for: what an edit job records, or how its end is claimed.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError};
use crate::types::JobId;

/// What an edit job was asked: the repo and base its worktree was made
/// from, the gate run after it, and where the worktree is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditJob {
    pub repo: String,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<String>,
    pub worktree: String,
}

/// The gate's result: whether it exited 0, and the tail of its output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateResult {
    pub passed: bool,
    pub tail: String,
}

/// What yardd did after an edit job ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditResult {
    /// The branch pushed, `job/<id>`; `None` when nothing was pushed.
    #[serde(default)]
    pub branch: Option<String>,
    /// The commit pushed.
    #[serde(default)]
    pub head: Option<String>,
    /// `git diff --shortstat` against the base, or `no change`.
    #[serde(default)]
    pub diff_stat: String,
    /// The gate's result, when a gate was given and ran.
    #[serde(default)]
    pub gate: Option<GateResult>,
    /// What went wrong making the push or removing the worktree, if
    /// anything did.
    #[serde(default)]
    pub error: Option<String>,
}

impl Store {
    /// Record what edit job `id` was asked, before it starts.
    pub fn set_job_edit(&self, id: JobId, edit: &EditJob) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET edit = ?2 WHERE id = ?1",
            params![id.0, serde_json::to_string(edit)?],
        )?;
        Ok(())
    }

    /// Take in hand the edit jobs that have ended with nothing done after
    /// them yet: those no one has claimed, and those claimed before
    /// `stale_before` (ms), whose claimer went away. Each comes back once
    /// per claim.
    pub fn claim_ended_edits(
        &self,
        stale_before: i64,
    ) -> Result<Vec<(JobId, EditJob)>, StoreError> {
        let now = self.now().0;
        let mut statement = self.conn.prepare(
            "UPDATE jobs SET edit_claimed_at = ?1
             WHERE edit IS NOT NULL AND edit_result IS NULL AND state IS NOT NULL
               AND (edit_claimed_at IS NULL OR edit_claimed_at < ?2)
             RETURNING id, edit",
        )?;
        let rows = statement.query_map(params![now, stale_before], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut claimed = Vec::new();
        for row in rows {
            let (id, edit) = row?;
            claimed.push((JobId(id), serde_json::from_str(&edit)?));
        }
        claimed.sort_by_key(|(id, _)| id.0);
        Ok(claimed)
    }

    /// Record what yardd did after edit job `id` ended. The first record
    /// stands.
    pub fn finish_edit(&self, id: JobId, result: &EditResult) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET edit_result = ?2 WHERE id = ?1 AND edit_result IS NULL",
            params![id.0, serde_json::to_string(result)?],
        )?;
        Ok(())
    }

    /// Edit job `id`'s ask and result, as its row holds them.
    pub fn job_edit(&self, id: JobId) -> Result<(Option<EditJob>, Option<EditResult>), StoreError> {
        let row: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT edit, edit_result FROM jobs WHERE id = ?1",
                [id.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((edit, result)) = row else {
            return Ok((None, None));
        };
        Ok((
            edit.map(|edit| serde_json::from_str(&edit)).transpose()?,
            result
                .map(|result| serde_json::from_str(&result))
                .transpose()?,
        ))
    }
}
