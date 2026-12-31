//! A role's helper jobs (`docs/design/harness.md`, section 1, ticket H9):
//! rows of `jobs` with kind `helper`, no run, and the activation that
//! started them as `parent`. Their usage is on their own rows and counts
//! against the role's day; an activation's delegated figures are sums over
//! them. A job the chief or an `owner` token ran outside any activation
//! (t-1211) has no parent and names its caller in `jobs.caller`; it counts
//! against the caller's day the same way.
//!
//! A kept helper (`yard job run --keep`, roles.md, "An activation
//! delegates") goes on running when its activation ends. The call that
//! records it records the commitment on its end; `fact_triggers` fires that.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::commitments::text_of;
use super::{Commitment, CommitmentState, Store, StoreError, parsed, text};
use crate::values::ids::{JobId, Timestamp};
use crate::values::runner::{JobKind, JobState, Usage};

/// A helper job's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Helper {
    pub(crate) id: JobId,
    /// The activation that started it; `None` for a job a caller ran
    /// outside any activation.
    pub(crate) parent: Option<i64>,
    /// The parent's role, or the caller (`chief`, `owner`) of a job with no
    /// parent: who may wait for it and cancel it, and whose day it counts in.
    pub(crate) role: String,
    pub(crate) key: String,
    pub(crate) handle: Option<String>,
    pub(crate) model: Option<String>,
    /// Empty while it runs.
    pub(crate) state: Option<JobState>,
    /// Where its final text is, once it ended.
    pub(crate) log: Option<String>,
    /// Input plus output tokens; `None` while it runs, or when it reported
    /// no usage.
    pub(crate) tokens: Option<i64>,
    /// Why it ended other than done: the failure the runner read, or who
    /// cancelled it.
    pub(crate) reason: Option<String>,
    pub(crate) started_at: Timestamp,
    pub(crate) ended_at: Option<Timestamp>,
    /// Started with `--keep`: it goes on running when its activation ends.
    pub(crate) keep: bool,
}

impl Helper {
    /// Whether it ended because someone stopped it, not by itself.
    pub(crate) fn cancelled(&self) -> bool {
        self.reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with(CANCELLED))
    }
}

/// A helper job started with `yard job run --slot`: where it runs and what
/// it builds (harness.md section 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SlotHelper {
    pub(crate) id: JobId,
    pub(crate) key: String,
    pub(crate) repo: String,
    pub(crate) host: String,
}

fn slot_helper_from(row: &Row<'_>) -> rusqlite::Result<SlotHelper> {
    Ok(SlotHelper {
        id: JobId(row.get(0)?),
        key: row.get(1)?,
        repo: row.get(2)?,
        host: row.get(3)?,
    })
}

/// The most kept helpers an ask names, so that it stays in its budget. An
/// activation is started for no more ended ones than this at a time
/// ([`Store::wake_ended_kept`]), so its ask names each of them.
pub(crate) const KEPT_NAMED: usize = 4;

/// The start of a cancelled helper's `reason`.
pub(crate) const CANCELLED: &str = "cancelled: ";

/// An activation's helper jobs, summed (`activations.delegated_jobs` and
/// `delegated_tokens`). A row with no reported usage adds nothing to
/// `tokens` and is counted in `unknown`, so a total with a row unknown is
/// never read as whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Delegated {
    pub(crate) jobs: i64,
    /// The sum of the rows that reported their usage. `None` when no row
    /// did and some did not: unknown, never 0.
    pub(crate) tokens: Option<i64>,
    /// The rows that have reported none: still running, or ended with no
    /// usage.
    pub(crate) unknown: i64,
}

impl Delegated {
    /// `<n> jobs, <tokens> tokens`, the tokens `unknown` when no row gave
    /// them and marked with how many rows did not when some did.
    pub(crate) fn words(&self) -> String {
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
     jobs.state, jobs.log, jobs.tokens, jobs.reason, jobs.started_at, jobs.ended_at, \
     jobs.keep";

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
        keep: row.get(12)?,
    })
}

impl Store {
    /// Record a helper job of the activation whose token this store runs
    /// with, on `model`, before the runner is asked to start it. Refused
    /// outside an activation and for one that is not running.
    pub(crate) fn new_helper(&self, model: &str) -> Result<Helper, StoreError> {
        let tx = self.join()?;
        let row = self.helper_parent()?;
        let helper = self.insert_helper(Some(row.id), None, model, false)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(helper)
    }

    /// [`Store::new_helper`] for a kept helper, with the open commitment
    /// `job:<id>:ended` that holds the activation's subject, in one
    /// transaction: the job cannot end before the commitment exists. Refused
    /// when `max_parallel` kept helpers of the role are running.
    pub(crate) fn new_kept_helper(
        &self,
        model: &str,
        max_parallel: u32,
    ) -> Result<(Helper, Commitment), StoreError> {
        let tx = self.join()?;
        let row = self.helper_parent()?;
        let subject = row.subject()?;
        let running = self.running_kept(&row.role)?;
        if running.len() >= max_parallel as usize {
            let jobs: Vec<String> = running.iter().map(|id| format!("job {id}")).collect();
            return Err(StoreError::Activation(format!(
                "{} has {} kept helpers running, its max_parallel: {}. Wait for one, stop one \
                 with `yard job kill <id>`, or run this one without --keep",
                row.role,
                running.len(),
                jobs.join(", ")
            )));
        }
        let helper = self.insert_helper(Some(row.id), None, model, true)?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO commitments
                 (role, trigger, ticket, text, state, created_at, created_by, activation,
                  subject_kind, subject_id)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?1, ?6, ?7, ?8) RETURNING id",
            params![
                row.role,
                super::fact_triggers::job_ended(helper.id),
                format!(
                    "read helper job {0}, kept running for {subject}: `yard job wait {0}`",
                    helper.id.0
                ),
                text_of(CommitmentState::Open)?,
                self.now().0,
                row.id,
                text(&subject.kind)?,
                subject.written_id(),
            ],
            |row| row.get(0),
        )?;
        let commitment = self.commitment(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok((helper, commitment))
    }

    /// The running activation whose token this store runs with.
    fn helper_parent(&self) -> Result<super::Activation, StoreError> {
        let Some((activation, _)) = self.activation.clone() else {
            return Err(StoreError::Activation(
                "yard job run runs only from an activation, the chief or an owner token"
                    .to_string(),
            ));
        };
        let row = self.activation(activation)?;
        if row.state != super::ActivationState::Running {
            return Err(StoreError::Activation(format!(
                "A-{activation} is not running, so it starts no helper job"
            )));
        }
        Ok(row)
    }

    /// The ids of `role`'s kept helpers still running, oldest first.
    fn running_kept(&self, role: &str) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT jobs.id FROM jobs JOIN activations ON activations.id = jobs.parent
             WHERE jobs.keep = 1 AND jobs.state IS NULL AND activations.role = ?1
             ORDER BY jobs.id",
        )?;
        let rows = statement.query_map([role], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record a job `caller` (the chief's role name, or `owner`) runs
    /// outside any activation, on `model`, before the runner is asked to
    /// start it (t-1211). Who may be a caller is the service's rule.
    pub(crate) fn new_caller_helper(
        &self,
        caller: &str,
        model: &str,
    ) -> Result<Helper, StoreError> {
        let tx = self.join()?;
        let helper = self.insert_helper(None, Some(caller), model, false)?;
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
        keep: bool,
    ) -> Result<Helper, StoreError> {
        let at = self.now();
        let prefix = format!("t-0-{}-{}", text(&JobKind::Helper)?, at.0);
        let id: i64 = self.conn.query_row(
            "INSERT INTO jobs (run_id, parent, caller, kind, key, model, started_at, keep)
             VALUES (NULL, ?1, ?2, ?3, ?4 || '-' || (SELECT COALESCE(MAX(id), 0) + 1 FROM jobs),
                     ?5, ?6, ?7)
             RETURNING id",
            params![
                parent,
                caller,
                text(&JobKind::Helper)?,
                prefix,
                model,
                at.0,
                keep
            ],
            |row| row.get(0),
        )?;
        self.helper(JobId(id))
    }

    /// Helper job `id`; refused for a job that is not a helper.
    pub(crate) fn helper(&self, id: JobId) -> Result<Helper, StoreError> {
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

    /// Keys of jobs that ended strictly before the retention cutoff.
    pub(crate) fn jobs_ended_before(&self, before: Timestamp) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT key FROM jobs WHERE ended_at < ?1")?;
        let rows = statement.query_map([before.0], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The helper jobs of `activation`, oldest first; only those still
    /// running when `running`.
    pub(crate) fn helpers(
        &self,
        activation: i64,
        running: bool,
    ) -> Result<Vec<Helper>, StoreError> {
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

    /// The running jobs no running activation stands behind, oldest first:
    /// those callers ran outside any activation, and kept, slot and edit
    /// helpers whose activation has ended. The tick records each as it ends.
    pub(crate) fn running_caller_helpers(&self) -> Result<Vec<Helper>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM jobs LEFT JOIN activations ON activations.id = jobs.parent
             WHERE jobs.kind = ?1 AND jobs.state IS NULL
               AND ((jobs.parent IS NULL AND jobs.caller IS NOT NULL)
                    OR ((jobs.keep = 1 OR jobs.slot_repo IS NOT NULL OR jobs.edit IS NOT NULL)
                        AND activations.state <> 'running'))
             ORDER BY jobs.id"
        ))?;
        let rows = statement.query_map(params![text(&JobKind::Helper)?], helper_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record how helper `id` ended, what it used and, for one that did not
    /// end done, why. A helper that has already ended keeps its first end,
    /// so the engine and a waiter that both saw it end write it once.
    /// Returns the row as it stands.
    pub(crate) fn finish_helper(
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
            // A `--slot` helper's token ends with it.
            self.revoke_helper_tokens(&helper.key)?;
        }
        let helper = self.helper(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(helper)
    }

    /// The tokens `role`'s helper jobs that ended today reported,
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

    /// Place helper `id` on `host` to build `repo` (`yard job run --slot`,
    /// harness.md section 1), before its runner is asked to start it.
    pub(crate) fn place_helper(&self, id: JobId, repo: &str, host: &str) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET slot_repo = ?2, slot_host = ?3
             WHERE id = ?1 AND kind = ?4 AND state IS NULL",
            params![id.0, repo, host, text(&JobKind::Helper)?],
        )?;
        match changed {
            1 => Ok(()),
            _ => Err(StoreError::Activation(format!(
                "helper job {} is not running, so it is not placed",
                id.0
            ))),
        }
    }

    /// The running helper job keyed `key` that was started with `--slot`,
    /// with the repo it builds and the host it runs on; `None` for any other
    /// job, and for one that ended.
    pub(crate) fn running_slot_helper(&self, key: &str) -> Result<Option<SlotHelper>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, key, slot_repo, slot_host FROM jobs
                 WHERE key = ?1 AND kind = ?2 AND state IS NULL
                   AND slot_repo IS NOT NULL AND slot_host IS NOT NULL",
                params![key, text(&JobKind::Helper)?],
                slot_helper_from,
            )
            .optional()?)
    }

    /// Helper job `id` where it was started with `--slot`, running or ended.
    pub(crate) fn slot_helper(&self, id: JobId) -> Result<Option<SlotHelper>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, key, slot_repo, slot_host FROM jobs
                 WHERE id = ?1 AND kind = ?2
                   AND slot_repo IS NOT NULL AND slot_host IS NOT NULL",
                params![id.0, text(&JobKind::Helper)?],
                slot_helper_from,
            )
            .optional()?)
    }

    /// Every running helper job started with `--slot`, oldest first: the
    /// jobs whose runner is their host's, not the control host's.
    pub(crate) fn running_slot_helpers(&self) -> Result<Vec<SlotHelper>, StoreError> {
        self.slot_helpers_where("state IS NULL")
    }

    /// The helper jobs started with `--slot` that ended and whose worktree
    /// is not yet removed, oldest first.
    pub(crate) fn slot_helpers_to_remove(&self) -> Result<Vec<SlotHelper>, StoreError> {
        self.slot_helpers_where("state IS NOT NULL AND slot_removed_at IS NULL")
    }

    fn slot_helpers_where(&self, clause: &str) -> Result<Vec<SlotHelper>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT id, key, slot_repo, slot_host FROM jobs
             WHERE kind = ?1 AND slot_repo IS NOT NULL AND slot_host IS NOT NULL AND {clause}
             ORDER BY id"
        ))?;
        let rows = statement.query_map([text(&JobKind::Helper)?], slot_helper_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The running helper jobs started without `--slot` or `--edit`, kept
    /// ones too, oldest first, each with the role it is of: its
    /// activation's, or its caller. These run in the role's account
    /// (roles.md section 7).
    pub(crate) fn running_plain_helpers(&self) -> Result<Vec<(JobId, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT j.id, COALESCE(a.role, j.caller, '') FROM jobs j
             LEFT JOIN activations a ON a.id = j.parent
             WHERE j.kind = ?1 AND j.state IS NULL AND j.slot_repo IS NULL
               AND j.edit IS NULL
             ORDER BY j.id",
        )?;
        let rows = statement.query_map([text(&JobKind::Helper)?], |row| {
            Ok((JobId(row.get(0)?), row.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The role whose activation or helper the job keyed `key` is, or the
    /// caller of a helper run outside any activation; `None` for a key that
    /// is neither's, and for an edit job, which runs on the service host's
    /// runner whatever its caller's account (harness.md, Edit mode).
    pub(crate) fn role_of_job(&self, key: &str) -> Result<Option<String>, StoreError> {
        let helper: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT CASE WHEN j.edit IS NULL THEN COALESCE(a.role, j.caller) END FROM jobs j
                 LEFT JOIN activations a ON a.id = j.parent
                 WHERE j.key = ?1 AND j.kind = ?2",
                params![key, text(&JobKind::Helper)?],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(role) = helper {
            return Ok(role);
        }
        if let Some(role) = self.role_of_warmup(key)? {
            return Ok(Some(role));
        }
        let Some(id) = key
            .rsplit_once('-')
            .and_then(|(_, id)| id.parse::<i64>().ok())
        else {
            return Ok(None);
        };
        match self.activation(id) {
            Ok(row) if row.job_key() == key => Ok(Some(row.role)),
            Ok(_) | Err(StoreError::NoActivation(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The activation whose role route the job keyed `key` goes by: the
    /// activation itself, or the parent of its plain helper. `None` for a
    /// `--slot` helper and an edit job, which run elsewhere, a helper of no
    /// activation, and a cache warm-up.
    pub(crate) fn routed_activation(
        &self,
        key: &str,
    ) -> Result<Option<super::Activation>, StoreError> {
        let helper: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT CASE WHEN edit IS NULL AND slot_repo IS NULL THEN parent END
                 FROM jobs WHERE key = ?1 AND kind = ?2",
                params![key, text(&JobKind::Helper)?],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(parent) = helper {
            return parent.map(|id| self.activation(id)).transpose();
        }
        let Some(id) = key
            .rsplit_once('-')
            .and_then(|(_, id)| id.parse::<i64>().ok())
        else {
            return Ok(None);
        };
        match self.activation(id) {
            Ok(row) => Ok((row.job_key() == key).then_some(row)),
            Err(StoreError::NoActivation(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Whether `key` is an edit job's.
    pub(crate) fn is_edit_job(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE key = ?1 AND edit IS NOT NULL)",
            params![key],
            |row| row.get(0),
        )?)
    }

    /// Record that the worktree of the `--slot` helper `id` was removed.
    pub(crate) fn slot_helper_removed(&self, id: JobId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET slot_removed_at = ?2 WHERE id = ?1 AND slot_removed_at IS NULL",
            params![id.0, self.now().0],
        )?;
        Ok(())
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

#[cfg(test)]
mod tests {
    use crate::store::testing::{as_running_activation, store};
    use crate::values::ids::Timestamp;
    use crate::values::runner::{JobState, Usage};

    /// A `--slot` helper is placed, found by its key while it runs, its
    /// token ends with it, and its worktree is to be removed once
    /// (harness.md section 1, t-1224).
    #[test]
    fn a_placed_helper_is_found_while_it_runs_and_its_worktree_removed_once_after() {
        let (store, activation) = as_running_activation(store().0, "coordinator");
        let plain = store.new_helper("model-a").unwrap();
        let placed = store.new_helper("model-a").unwrap();
        store
            .place_helper(placed.id, "example/widgets", "box")
            .unwrap();
        // A plain helper is no slot helper.
        assert_eq!(store.running_slot_helper(&plain.key).unwrap(), None);
        assert_eq!(store.job_host(&plain.key).unwrap(), None);
        assert_eq!(store.job_host(&placed.key).unwrap().as_deref(), Some("box"));
        let found = store.running_slot_helper(&placed.key).unwrap().unwrap();
        assert_eq!(
            (
                found.id,
                found.key.as_str(),
                found.repo.as_str(),
                found.host.as_str()
            ),
            (placed.id, placed.key.as_str(), "example/widgets", "box")
        );
        assert_eq!(store.running_slot_helpers().unwrap(), vec![found.clone()]);
        assert!(store.slot_helpers_to_remove().unwrap().is_empty());
        store
            .issue_helper_token(Some(activation), &placed.key, "hash-1", Timestamp(i64::MAX))
            .unwrap();
        assert!(
            store
                .token_by_hash("hash-1")
                .unwrap()
                .unwrap()
                .live(store.now())
        );
        store
            .finish_helper(
                placed.id,
                JobState::Succeeded,
                "",
                (None, &Usage::default()),
                None,
            )
            .unwrap();
        // Ended: no slot helper by its key, its token is revoked, and its
        // worktree is to be removed, once.
        assert_eq!(store.job_host(&placed.key).unwrap().as_deref(), Some("box"));
        assert_eq!(store.running_slot_helper(&placed.key).unwrap(), None);
        assert!(store.running_slot_helpers().unwrap().is_empty());
        assert!(
            !store
                .token_by_hash("hash-1")
                .unwrap()
                .unwrap()
                .live(store.now())
        );
        assert_eq!(store.slot_helpers_to_remove().unwrap(), vec![found]);
        store.slot_helper_removed(placed.id).unwrap();
        assert!(store.slot_helpers_to_remove().unwrap().is_empty());
        // An ended helper is placed no more.
        assert!(
            store
                .place_helper(placed.id, "example/widgets", "box")
                .is_err()
        );
    }

    /// The jobs that hold a role's account: its plain helpers, a kept one
    /// after its activation too, and no `--slot` one.
    #[test]
    fn running_plain_helpers_leave_out_slot_helpers_and_ended_ones() {
        let (store, activation) = as_running_activation(store().0, "coordinator");
        let plain = store.new_helper("model-a").unwrap();
        let (kept, _) = store.new_kept_helper("model-a", 3).unwrap();
        let placed = store.new_helper("model-a").unwrap();
        store
            .place_helper(placed.id, "example/widgets", "box")
            .unwrap();
        let called = store.new_caller_helper("chief", "model-a").unwrap();
        let role = |name: &str| name.to_string();
        assert_eq!(
            store.running_plain_helpers().unwrap(),
            [
                (plain.id, role("coordinator")),
                (kept.id, role("coordinator")),
                (called.id, role("chief")),
            ]
        );
        let ended = (None, &Usage::default());
        store
            .finish_helper(plain.id, JobState::Failed, "", ended, None)
            .unwrap();
        assert_eq!(store.running_plain_helpers().unwrap().len(), 2);

        // The role is known by the key, the ended one's too.
        let of = |key: &str| store.role_of_job(key).unwrap();
        for key in [&plain.key, &kept.key, &placed.key] {
            assert_eq!(of(key).as_deref(), Some("coordinator"));
        }
        assert_eq!(of(&called.key).as_deref(), Some("chief"));
        let session = store.activation(activation).unwrap().job_key();
        assert_eq!(of(&session).as_deref(), Some("coordinator"));
        for key in ["t-0-activation-1-99", "t-5-build-1-0", "none"] {
            assert_eq!(of(key), None, "{key}");
        }
    }

    /// An edit job runs in `yardd`'s own runner, so no role is named for its
    /// key and it holds no account (harness.md, Edit mode).
    #[test]
    fn an_edit_job_of_a_role_is_not_that_roles_to_run() {
        let store = store().0;
        let edit = store.new_caller_helper("chief", "model-a").unwrap();
        store
            .set_job_edit(
                edit.id,
                &crate::store::EditJob {
                    preparing: false,
                    repo: "example/widgets".to_string(),
                    base: "main".to_string(),
                    gate: None,
                    worktree: "/tmp/edit".into(),
                },
            )
            .unwrap();
        assert_eq!(store.running_plain_helpers().unwrap(), []);
        assert_eq!(store.role_of_job(&edit.key).unwrap(), None);
    }
}
