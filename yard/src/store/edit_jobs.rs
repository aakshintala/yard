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
use crate::values::ids::JobId;

/// What an edit job was asked: the repo and base its worktree was made
/// from, the gate run after it, and where the worktree is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EditJob {
    pub(crate) repo: String,
    pub(crate) base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) gate: Option<String>,
    pub(crate) worktree: String,
    /// Recorded before the worktree is made and not yet after it: the job
    /// never started, and yardd leaves the folder as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) preparing: bool,
}

/// The gate's result: whether it exited 0, and the tail of its output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateResult {
    pub(crate) passed: bool,
    pub(crate) tail: String,
}

/// What yardd did after an edit job ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EditResult {
    /// The branch pushed, `job/<id>`; `None` when nothing was pushed.
    #[serde(default)]
    pub(crate) branch: Option<String>,
    /// The commit pushed.
    #[serde(default)]
    pub(crate) head: Option<String>,
    /// `git diff --shortstat` against the base, or `no change`.
    #[serde(default)]
    pub(crate) diff_stat: String,
    /// The gate's result, when a gate was given and ran.
    #[serde(default)]
    pub(crate) gate: Option<GateResult>,
    /// What went wrong making the push or removing the worktree, if
    /// anything did.
    #[serde(default)]
    pub(crate) error: Option<String>,
    /// The worktree is still there and yardd means to remove it: set when
    /// the result is recorded after a push that went through, cleared when
    /// the removal is done. Yardd takes a result with it set again, so a
    /// restart between the two does not leave the worktree behind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unremoved: bool,
}

impl Store {
    /// Record what edit job `id` was asked, before its worktree is made and
    /// again, no longer [`EditJob::preparing`], before it starts.
    pub(crate) fn set_job_edit(&self, id: JobId, edit: &EditJob) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET edit = ?2 WHERE id = ?1",
            params![id.0, serde_json::to_string(edit)?],
        )?;
        Ok(())
    }

    /// Take in hand the edit jobs that have ended with nothing done after
    /// them yet: those no one has claimed, and those claimed before
    /// `stale_before` (ms), whose claimer went away. Each comes back once
    /// per claim. One still [`EditJob::preparing`] that started at or after
    /// `stale_before` is left: its worktree may be being made now.
    pub(crate) fn claim_ended_edits(
        &self,
        stale_before: i64,
    ) -> Result<Vec<(JobId, EditJob)>, StoreError> {
        let now = self.now().0;
        let mut statement = self.conn.prepare(
            "UPDATE jobs SET edit_claimed_at = ?1
             WHERE edit IS NOT NULL AND edit_result IS NULL AND state IS NOT NULL
               AND (json_extract(edit, '$.preparing') IS NOT 1 OR started_at < ?2)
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

    /// Take in hand the edit jobs whose result is recorded but whose
    /// worktree is still to be removed ([`EditResult::unremoved`]), under
    /// the same claim rule as [`Store::claim_ended_edits`].
    pub(crate) fn claim_unremoved_edits(
        &self,
        stale_before: i64,
    ) -> Result<Vec<(JobId, EditJob)>, StoreError> {
        let now = self.now().0;
        let mut statement = self.conn.prepare(
            "UPDATE jobs SET edit_claimed_at = ?1
             WHERE edit IS NOT NULL AND edit_result IS NOT NULL
               AND CASE WHEN json_valid(edit_result)
                        THEN json_extract(edit_result, '$.unremoved') = 1 ELSE 1 END
               AND json_extract(edit_result, '$.unremoved') = 1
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

    /// Record that edit job `id`'s worktree was removed (`failure` `None`),
    /// or why it was not, in the result's `error`; the removal is then
    /// tried again at the next claim.
    pub(crate) fn set_edit_removal(
        &self,
        id: JobId,
        failure: Option<&str>,
    ) -> Result<(), StoreError> {
        let (_, Some(mut result)) = self.job_edit(id)? else {
            return Ok(());
        };
        match failure {
            None => result.unremoved = false,
            Some(failure) => {
                result.error = Some(format!("the worktree was not removed: {failure}"));
            }
        }
        self.conn.execute(
            "UPDATE jobs SET edit_result = ?2 WHERE id = ?1 AND edit_result IS NOT NULL",
            params![id.0, serde_json::to_string(&result)?],
        )?;
        Ok(())
    }

    /// Record what yardd did after edit job `id` ended. The first record
    /// stands.
    pub(crate) fn finish_edit(&self, id: JobId, result: &EditResult) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET edit_result = ?2 WHERE id = ?1 AND edit_result IS NULL",
            params![id.0, serde_json::to_string(result)?],
        )?;
        Ok(())
    }

    /// Edit job `id`'s ask and result, as its row holds them.
    pub(crate) fn job_edit(
        &self,
        id: JobId,
    ) -> Result<(Option<EditJob>, Option<EditResult>), StoreError> {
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

#[cfg(test)]
mod tests {
    use crate::store::testing::{count_operation, store};

    #[test]
    fn a_malformed_edit_result_is_reported_when_claimed() {
        let (store, _) = store();
        store
            .conn
            .execute(
                "INSERT INTO jobs (kind, key, started_at, caller, edit, edit_result)
             VALUES ('helper', 'bad-edit', 0, 'chief', '{}', 'not json')",
                [],
            )
            .unwrap();
        assert!(store.claim_unremoved_edits(i64::MAX).is_err());
    }

    #[test]
    fn claiming_unremoved_edits_does_not_scan_ended_job_history() {
        let (mut store, _) = store();
        store
            .conn
            .execute(
                "INSERT INTO jobs (kind, key, started_at, caller, edit, edit_result)
             VALUES ('helper', 'edit', 0, 'chief',
                     '{\"repo\":\"repo\",\"base\":\"main\",\"worktree\":\"worktree\"}',
                     '{\"unremoved\":true}')",
                [],
            )
            .unwrap();
        let add_history = |store: &super::Store, from: usize, to: usize| {
            let mut insert = store
                .conn
                .prepare(
                    "INSERT INTO jobs (kind, key, started_at, ended_at, state, caller)
                 VALUES ('check', ?1, 0, 1, 'succeeded', 'chief')",
                )
                .unwrap();
            for n in from..to {
                insert.execute([format!("old-{n}")]).unwrap();
            }
        };
        let claim = |store: &mut super::Store| {
            let work = count_operation(store);
            let claimed = store.claim_unremoved_edits(i64::MAX).unwrap();
            assert_eq!(claimed.len(), 1);
            assert_eq!(claimed[0].1.repo, "repo");
            work.taken().steps
        };
        add_history(&store, 0, 200);
        let small = claim(&mut store);
        add_history(&store, 200, 2_000);
        let large = claim(&mut store);
        assert!(large * 5 <= small * 6, "SQL steps grew: {small} to {large}");
    }
}
