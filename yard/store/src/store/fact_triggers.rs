//! Commitment triggers on what `yardd` itself knows, so a role waits on the
//! fact and does not poll the clock with `at:` (`docs/design/roles.md`,
//! section 2a): `live:<ticket>` and `deploy:done` at the start of a `yardd`
//! run, `job:<id>:ended` and `ticket:<id>:job_ended` in the store call that
//! ends a job, `host:<name>:free` on the dispatcher's tick. Each fires once.
//!
//! Holds: the add-time checks of these triggers, the firing of each, and
//! whether a ticket is merged or live in the running build. The commitment
//! on a kept helper job (`yard job run --keep`; section 3, "An activation
//! delegates") starts the role on the subject it holds, and waits for the
//! activations that may still read the job.
//!
//! Edit it for: these triggers (`docs/design/roles.md`, section 2a).

use rusqlite::{OptionalExtension, params};

use super::commitments::{COLUMNS, YARDD, row_commitment, text_of};
use super::helpers::KEPT_NAMED;
use super::lessons::Subject;
use super::{
    ActivationState, Commitment, CommitmentState, Store, StoreError, TicketState, Trigger,
};
use crate::values::ids::{JobId, TicketId};

/// The trigger of a commitment on the end of `job`, as written.
pub(super) fn job_ended(job: JobId) -> String {
    format!("job:{}:ended", job.0)
}

impl Store {
    /// Refuse a trigger of this module's that could never fire or has
    /// already happened: `live:` on a ticket closed unmerged or already live
    /// in the running build, and `job:<id>:ended` on a missing or ended job.
    pub(super) fn check_fact_trigger(&self, trigger: &Trigger) -> Result<(), StoreError> {
        match trigger {
            Trigger::Live(id) => {
                let ticket = self.ticket(*id)?;
                if ticket.state == TicketState::Closed && !self.merged(*id)? {
                    return Err(StoreError::Board(format!(
                        "live:{id} is refused: {id} closed unmerged and will never be live"
                    )));
                }
                if self.live(*id)? {
                    return Err(StoreError::Board(format!(
                        "live:{id} is refused: {id} is live in the running build already, \
                         act on it now"
                    )));
                }
            }
            Trigger::JobEnded(job) => {
                let ended: Option<Option<i64>> = self
                    .conn
                    .query_row("SELECT ended_at FROM jobs WHERE id = ?1", [job], |row| {
                        row.get(0)
                    })
                    .optional()?;
                match ended {
                    None => {
                        return Err(StoreError::Board(format!(
                            "job:{job}:ended is refused: there is no job {job}"
                        )));
                    }
                    Some(Some(_)) => {
                        return Err(StoreError::Board(format!(
                            "job:{job}:ended is refused: job {job} has ended already"
                        )));
                    }
                    Some(None) => {}
                }
            }
            Trigger::CiEnded(id) if self.merged(*id)? => {
                return Err(StoreError::Board(format!(
                    "ticket:{id}:ci_ended is refused: {id} merged, so no CI wait is left"
                )));
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether the ticket has a `merge.done`.
    pub(super) fn merged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = 'merge.done')",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// Whether the ticket's merge is in the running build. For yard's own
    /// repo the service supplies the build's git history before the run's
    /// transaction. Other repos retain the event-order rule.
    pub(super) fn live(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let Some(build) = self.running_build()? else {
            return Ok(false);
        };
        let history: Option<String> = self.conn.query_row(
            "SELECT live_history FROM yardd_runs ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )?;
        if let Some(history) = history {
            let value: serde_json::Value = serde_json::from_str(&history)
                .map_err(|error| StoreError::Board(format!("invalid live history: {error}")))?;
            let repo = value
                .get("repo")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if self.ticket(ticket)?.repo == repo {
                let Some(commits) = value.get("commits").and_then(|value| value.as_array()) else {
                    return Ok(false);
                };
                let mut statement = self.conn.prepare(
                    "SELECT json_extract(payload, '$.commit') FROM events
                     WHERE ticket_id = ?1 AND name = 'merge.done'",
                )?;
                let merges =
                    statement.query_map([ticket.0], |row| row.get::<_, Option<String>>(0))?;
                for merge in merges {
                    if let Some(merge) = merge?
                        && commits
                            .iter()
                            .filter_map(|commit| commit.as_str())
                            .any(|commit| commit.eq_ignore_ascii_case(&merge))
                    {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE e.ticket_id = ?1 AND e.name = 'merge.done'
                   AND e.seq <= (
                       SELECT MAX(b.seq) FROM events b JOIN tickets bt ON bt.id = b.ticket_id
                       WHERE b.name = 'merge.done' AND bt.repo = t.repo
                         AND lower(substr(json_extract(b.payload, '$.commit'), 1, ?3)) = ?2))",
            params![ticket.0, build, build.len() as i64],
            |row| row.get(0),
        )?)
    }

    /// The commit the newest `yardd` run was built from, as its version
    /// names it after `+`, in lower case; `None` when it names none.
    fn running_build(&self) -> Result<Option<String>, StoreError> {
        let version: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT version FROM yardd_runs ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(version
            .flatten()
            .and_then(|version| Some(version.split_once('+')?.1.to_ascii_lowercase()))
            .filter(|hex| hex.len() >= 7 && hex.bytes().all(|b| b.is_ascii_hexdigit())))
    }

    /// Fire, at the start of a `yardd` run, `deploy:done` when the last run
    /// ran another version (`last` is its version, `Some(None)` a run from
    /// before versions were recorded, `None` no run), and every `live:`
    /// whose ticket the new run's build carries. For the caller's
    /// transaction: [`Store::start_yardd_run_of`] calls it after the insert.
    pub(super) fn fire_on_yardd_run(
        &self,
        last: Option<Option<String>>,
        version: &str,
    ) -> Result<(), StoreError> {
        if let Some(last) = last
            && last.as_deref() != Some(version)
        {
            self.meet_until("deploy:done")?;
            let matched = format!(
                "deploy: {} -> {version}",
                last.as_deref().unwrap_or("unknown")
            );
            for commitment in self.open_one_shot("deploy:%")? {
                if Trigger::parse(&commitment.trigger).ok() == Some(Trigger::DeployDone) {
                    self.fire(&commitment, &matched, None)?;
                }
            }
        }
        let build = self.running_build()?;
        for commitment in self.open_one_shot("live:%")? {
            if let Ok(Trigger::Live(ticket)) = Trigger::parse(&commitment.trigger)
                && self.live(ticket)?
            {
                let matched = format!("build: {}", build.as_deref().unwrap_or("unknown"));
                self.fire(&commitment, &matched, None)?;
            }
        }
        Ok(())
    }

    /// Fire `job:<id>:ended` for the job and `ticket:<id>:job_ended` for its
    /// ticket. For the caller's transaction: [`Store::finish_job_using`]
    /// calls it after the job's end is written.
    pub(super) fn fire_on_job_end(&self, job: JobId) -> Result<(), StoreError> {
        let ticket: Option<i64> = self
            .conn
            .query_row(
                "SELECT runs.ticket_id FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE jobs.id = ?1",
                [job.0],
                |row| row.get(0),
            )
            .optional()?;
        let ticket = ticket.map(TicketId);
        let matched = format!("job: {} ended", job.0);
        for commitment in self.open_one_shot("job:%")? {
            if commitment.subject.is_none()
                && Trigger::parse(&commitment.trigger).ok() == Some(Trigger::JobEnded(job.0))
            {
                self.fire(&commitment, &matched, ticket)?;
            }
        }
        if let Some(ticket) = ticket {
            self.meet_job_ended(ticket)?;
            for commitment in self.open_one_shot("ticket:%:job_ended")? {
                if Trigger::parse(&commitment.trigger).ok() == Some(Trigger::TicketJobEnded(ticket))
                {
                    self.fire(&commitment, &matched, None)?;
                }
            }
        }
        self.wake_ended_kept()
    }

    /// Fire the commitment of each kept helper that has ended: an
    /// activation of its role on the subject it holds, or an ordinary `due`
    /// one when that subject can no longer take an activation. One waits,
    /// open, while the activation that started the job runs, while another
    /// of the role runs on the subject, and while a reader holds it
    /// ([`Store::hold_kept`]). An activation is started for at most
    /// [`KEPT_NAMED`] of them, the number its ask names; the rest wait, open,
    /// for the one after it. Called where a job or an activation ends, and
    /// on each tick for a hold that ran out; with none ready it writes
    /// nothing.
    pub fn wake_ended_kept(&self) -> Result<(), StoreError> {
        if self.ended_kept()?.is_empty() {
            return Ok(());
        }
        self.joined(|| {
            for commitment in self.ended_kept()? {
                let (Some(subject), Some(activation)) =
                    (&commitment.subject, commitment.activation)
                else {
                    continue;
                };
                let row = self.activation(activation)?;
                let subject = Subject::parse(subject)?;
                if row.state == ActivationState::Running
                    || self.runs_on(&commitment.role, subject)?
                {
                    continue;
                }
                if self.takes_activation(&row, subject)? {
                    if self.kept_room(&commitment.role, subject)? == 0 {
                        continue;
                    }
                    // Queue first so its timestamp cannot follow this fire's
                    // timestamp when the wall clock advances between writes.
                    self.queue_for_kept(&commitment.role, subject, row.ticket)?;
                    self.conn.execute(
                        "UPDATE commitments SET state = ?2, fired_at = ?3, fires = fires + 1
                         WHERE id = ?1",
                        params![
                            commitment.id,
                            text_of(CommitmentState::Fired)?,
                            self.now().0
                        ],
                    )?;
                } else {
                    let matched = format!("the job ended; A-{activation} started it for {subject}");
                    self.fire(&commitment, &matched, row.ticket)?;
                }
            }
            Ok(())
        })
    }

    /// How many more ended kept helpers the next activation of `role` on
    /// `subject` can be started for: [`KEPT_NAMED`], less the unread ones
    /// whose end already fired into the one queued. A queued restart counts
    /// those of the activation it retries too, which may not have read them.
    fn kept_room(&self, role: &str, subject: Subject) -> Result<usize, StoreError> {
        let taken: i64 = self.conn.query_row(
            "WITH RECURSIVE chain (id, retry_of, queued_at) AS (
                 SELECT id, retry_of, queued_at FROM activations
                 WHERE role = ?1 AND state = 'queued' AND subject_id IS ?3
                   AND (subject_kind = ?2
                        OR (subject_kind IN ('post', 'topic') AND ?2 IN ('post', 'topic')))
                 UNION
                 SELECT earlier.id, earlier.retry_of, earlier.queued_at
                 FROM activations AS earlier JOIN chain ON earlier.id = chain.retry_of)
             SELECT COUNT(*) FROM commitments
             WHERE role = ?1 AND state = ?4 AND subject_id IS ?3
               AND (subject_kind = ?2
                    OR (subject_kind IN ('post', 'topic') AND ?2 IN ('post', 'topic')))
               AND fired_at >= COALESCE((SELECT MIN(queued_at) FROM chain), ?5)",
            params![
                role,
                super::text(&subject.kind)?,
                subject.written_id(),
                text_of(CommitmentState::Fired)?,
                self.now().0
            ],
            |row| row.get(0),
        )?;
        Ok(KEPT_NAMED.saturating_sub(taken as usize))
    }

    /// The open commitments on kept helpers that have ended, but for those
    /// a reader holds.
    fn ended_kept(&self) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE state = ?1 AND subject_kind IS NOT NULL
               AND (held_until IS NULL OR held_until <= ?2)
               AND EXISTS (SELECT 1 FROM jobs
                           WHERE jobs.id = CAST(substr(commitments.trigger, 5) AS INTEGER)
                             AND jobs.keep = 1 AND jobs.ended_at IS NOT NULL
                             AND commitments.trigger = 'job:' || jobs.id || ':ended')
             ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![text_of(CommitmentState::Open)?, self.now().0],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The commitment on the end of `job`, when it is a kept helper.
    pub fn kept_commitment(&self, job: JobId) -> Result<Option<Commitment>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM commitments
                     WHERE subject_kind IS NOT NULL AND trigger = ?1"
                ),
                [job_ended(job)],
                row_commitment,
            )
            .optional()?)
    }

    /// Hold the commitment of kept helper `job` for `ms`: an activation of
    /// its role is reading or stopping the job, so its end wakes nothing
    /// meanwhile. A reader that dies lets the hold run out. Written again
    /// only once half of it has passed.
    pub fn hold_kept(&self, job: JobId, ms: i64) -> Result<(), StoreError> {
        let now = self.now().0;
        self.conn.execute(
            "UPDATE commitments SET held_until = ?2
             WHERE subject_kind IS NOT NULL AND trigger = ?1 AND state = ?3
               AND (held_until IS NULL OR held_until < ?4)",
            params![
                job_ended(job),
                now + ms,
                text_of(CommitmentState::Open)?,
                now + ms / 2
            ],
        )?;
        Ok(())
    }

    /// Close the commitment of kept helper `job` as `state` with `why`: its
    /// role has read or stopped the job, or the job never started. One that
    /// is closed already stays as it is. An activation still queued for that
    /// end alone is withdrawn ([`Store::withdraw_kept`]).
    pub fn settle_kept(
        &self,
        job: JobId,
        state: CommitmentState,
        why: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let Some(commitment) = self.kept_commitment(job)? else {
                return Ok(());
            };
            self.conn.execute(
                "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = role,
                     closed_text = ?4, closed_activation = ?5
                 WHERE id = ?1 AND state IN (?6, ?7)",
                params![
                    commitment.id,
                    text_of(state)?,
                    self.now().0,
                    why,
                    self.activation.as_ref().map(|(id, _)| *id),
                    text_of(CommitmentState::Open)?,
                    text_of(CommitmentState::Fired)?
                ],
            )?;
            match commitment.state {
                CommitmentState::Fired => self.withdraw_kept(&commitment),
                _ => Ok(()),
            }
        })
    }

    /// Drop the queued activation the end of a kept helper started, now that
    /// its `commitment` is closed: the `due` one, or the one on the subject
    /// it holds, unless another event folded into that one or the end of
    /// another helper, still unread, did. A restart stays: the run that
    /// failed started it. Dropped as an attach to a topic drops one, so the
    /// next event on the subject starts one as usual, and an ended helper
    /// that waited for room starts its own on the next tick.
    fn withdraw_kept(&self, commitment: &Commitment) -> Result<(), StoreError> {
        let Some(subject) = &commitment.subject else {
            return Ok(());
        };
        let subject = Subject::parse(subject)?;
        self.conn.execute(
            "DELETE FROM activations
             WHERE role = ?1 AND state = 'queued' AND retry_of IS NULL AND (
                 (subject_kind = 'due' AND subject_id = ?2)
                 OR (for_kept = 1 AND subject_id IS ?4
                     AND (subject_kind = ?3
                          OR (subject_kind IN ('post', 'topic') AND ?3 IN ('post', 'topic')))
                     AND NOT EXISTS (
                         SELECT 1 FROM commitments AS other
                         WHERE other.role = ?1 AND other.state = ?5 AND other.subject_id IS ?4
                           AND (other.subject_kind = ?3
                                OR (other.subject_kind IN ('post', 'topic')
                                    AND ?3 IN ('post', 'topic')))
                           AND other.fired_post IS NULL
                           AND other.fired_at >= activations.queued_at)))",
            params![
                commitment.role,
                commitment.id.to_string(),
                super::text(&subject.kind)?,
                subject.written_id(),
                text_of(CommitmentState::Fired)?
            ],
        )?;
        Ok(())
    }

    /// Drop the open commitments of `activation`'s kept helpers: a stop of
    /// the activation stops them too. For the caller's transaction.
    pub(super) fn drop_kept(&self, activation: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE commitments SET state = ?2, closed_at = ?3, closed_by = ?4,
                 closed_text = 'its activation was stopped'
             WHERE subject_kind IS NOT NULL AND activation = ?1 AND state = ?5
               AND NOT (EXISTS (SELECT 1 FROM role_move_stops WHERE activation = ?1)
                        AND trigger IN (SELECT 'job:' || id || ':ended' FROM jobs
                                        WHERE slot_repo IS NOT NULL OR edit IS NOT NULL))",
            params![
                activation,
                text_of(CommitmentState::Dropped)?,
                self.now().0,
                YARDD,
                text_of(CommitmentState::Open)?
            ],
        )?;
        Ok(())
    }

    /// The kept helpers of `role` for `subject` it has not read: what a
    /// brief on the subject names, from the first. Those whose end started
    /// an activation come first, the latest started leading, then the other
    /// ended ones, whose end still starts one, then the running ones.
    pub fn kept_for(&self, role: &str, subject: Subject) -> Result<Vec<super::Helper>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT jobs.id FROM jobs JOIN commitments
                 ON commitments.trigger = 'job:' || jobs.id || ':ended'
             WHERE jobs.keep = 1 AND commitments.role = ?1 AND commitments.state IN (?4, ?5)
               AND commitments.subject_id IS ?3
               AND (commitments.subject_kind = ?2
                    OR (commitments.subject_kind IN ('post', 'topic') AND ?2 IN ('post', 'topic')))
             ORDER BY commitments.fired_at IS NULL, commitments.fired_at DESC,
                      jobs.ended_at IS NULL, jobs.id",
        )?;
        let ids = statement
            .query_map(
                params![
                    role,
                    super::text(&subject.kind)?,
                    subject.written_id(),
                    text_of(CommitmentState::Open)?,
                    text_of(CommitmentState::Fired)?
                ],
                |row| row.get::<_, i64>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter().map(|id| self.helper(JobId(id))).collect()
    }

    /// Fire every `host:<host>:free`, in one transaction. The dispatcher
    /// calls it on each tick that finds a lane or build slot free on the
    /// connected `host`; a tick with none waiting writes nothing.
    pub fn fire_host_free(&self, host: &str) -> Result<(), StoreError> {
        let waiting: Vec<Commitment> = self
            .open_one_shot("host:%")?
            .into_iter()
            .filter(|commitment| {
                Trigger::parse(&commitment.trigger).ok()
                    == Some(Trigger::HostFree(host.to_string()))
            })
            .collect();
        self.meet_until(&format!("host:{host}:free"))?;
        if waiting.is_empty() {
            return Ok(());
        }
        self.joined(|| {
            for commitment in &waiting {
                self.fire(commitment, &format!("host: {host} free"), None)?;
            }
            Ok(())
        })
    }

    /// The open one-shot commitments whose trigger is `LIKE` `pattern`.
    fn open_one_shot(&self, pattern: &str) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE repeat = 0 AND state = ?1 AND trigger LIKE ?2 ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![text_of(CommitmentState::Open)?, pattern],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::testing::{new_ticket, store, ticket};
    use crate::store::{Post, PostFilter, PostKind};
    use crate::values::runner::{JobKind, JobState};

    const CAP: u32 = 30;

    fn due(store: &Store, role: &str) -> Vec<Post> {
        store
            .read_posts(&PostFilter {
                addressee: role,
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
    }

    fn state(store: &Store, commitment: &Commitment) -> CommitmentState {
        store.commitment(commitment.id).unwrap().state
    }

    fn merge(store: &Store, ticket: TicketId, commit: &str) {
        store
            .append_event(ticket, "merge.done", &json!({"pr": 1, "commit": commit}))
            .unwrap();
    }

    fn job(store: &Store, ticket: TicketId) -> JobId {
        let run = store.start_run(ticket, "a").unwrap();
        store.new_job(run, ticket, JobKind::Build).unwrap().id
    }

    #[test]
    fn a_running_kept_helper_poll_ignores_ended_job_history() {
        fn cost(history: i64) -> ((usize, usize), (usize, usize)) {
            let (mut store, _) = store();
            let t = ticket(&store, "other", &[]).id;
            let unrelated = job(&store, t);
            store
                .conn
                .execute(
                    "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?1)
                 INSERT INTO jobs (kind, key, state, started_at, ended_at, caller, keep)
                 SELECT 'helper', 'old-' || x, 'done', 1, 2, 'flywheel', 1 FROM n",
                    [history],
                )
                .unwrap();
            store.conn.execute("INSERT INTO jobs (kind, key, started_at, caller, keep) VALUES ('helper', 'running', 1, 'flywheel', 1)", []).unwrap();
            let id = store.conn.last_insert_rowid();
            store.conn.execute("INSERT INTO commitments (role, trigger, text, state, created_at, created_by, subject_kind, subject_id) VALUES ('flywheel', ?1, 'wait', 'open', 1, 'flywheel', 'topic', '1')", [format!("job:{id}:ended")]).unwrap();
            let work = crate::store::testing::count_work(&mut store);
            store.wake_ended_kept().unwrap();
            let poll = work.taken();
            store
                .finish_job(unrelated, JobState::Succeeded, "", None)
                .unwrap();
            let total = work.taken();
            (poll, (total.0 - poll.0, total.1 - poll.1))
        }
        let small = cost(1_000);
        let large = cost(10_000);
        eprintln!("helper poll and finish work: {small:?} -> {large:?}");
        assert_eq!(small.0.0, large.0.0);
        assert_eq!(small.1.0, large.1.0);
        assert!(
            large.0.1 <= small.0.1 * 12 / 10 + 1,
            "poll small={small:?}, large={large:?}"
        );
        assert!(
            large.1.1 <= small.1.1 * 12 / 10 + 1,
            "finish small={small:?}, large={large:?}"
        );
    }

    #[test]
    fn the_fact_triggers_parse_and_their_other_forms_are_refused() {
        let t4 = TicketId(4);
        for (written, parsed) in [
            ("live:t-4", Trigger::Live(t4)),
            ("live:4", Trigger::Live(t4)),
            ("job:24909:ended", Trigger::JobEnded(24909)),
            ("ticket:t-4:job_ended", Trigger::TicketJobEnded(t4)),
            ("host:box:free", Trigger::HostFree("box".to_string())),
            ("deploy:done", Trigger::DeployDone),
        ] {
            assert_eq!(Trigger::parse(written).unwrap(), parsed, "{written}");
        }
        for bad in [
            "live",
            "live:x",
            "live:t-4:x",
            "job:x:ended",
            "job:0:ended",
            "job:5",
            "job:5:ended:x",
            "ticket:t-4:job_ended:x",
            "host::free",
            "host:box",
            "host:box:free:x",
            "deploy",
            "deploy:x",
            "deploy:done:x",
        ] {
            assert!(Trigger::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn deploy_done_fires_once_on_a_run_of_a_new_version() {
        let (store, _) = store();
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        let added = store
            .add_commitment("coordinator", "deploy:done", "check the release", CAP)
            .unwrap();
        // A restart onto the same version is no deploy.
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        assert!(due(&store, "coordinator").is_empty());
        assert_eq!(state(&store, &added), CommitmentState::Open);

        store.start_yardd_run_of("1.0.0+bbbbbbbbbbbb").unwrap();
        store.start_yardd_run_of("1.0.0+cccccccccccc").unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with("deploy: 1.0.0+aaaaaaaaaaaa -> 1.0.0+bbbbbbbbbbbb"),
            "{}",
            posts[0].body
        );
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }

    #[test]
    fn live_fires_once_on_the_first_run_whose_build_carries_the_merge() {
        let (store, _) = store();
        let early = ticket(&store, "early", &[]).id;
        let waited = ticket(&store, "waited", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        let mut elsewhere = new_ticket("elsewhere", &[]);
        elsewhere.repo = "example/other".to_string();
        let elsewhere = store.new_ticket(&elsewhere).unwrap().id;
        merge(&store, early, "aaaaaaaaaaaa1111");
        let repo = store.ticket(early).unwrap().repo;
        let a = vec!["aaaaaaaaaaaa1111".to_string()];
        store
            .start_yardd_run_with_history("1.0.0+aaaaaaaaaaaa", Some((&repo, Some(&a))))
            .unwrap();
        let added = store
            .add_commitment(
                "coordinator",
                &format!("live:{waited}"),
                "tell the owner",
                CAP,
            )
            .unwrap();
        // Merged, but the running build is from before its merge.
        merge(&store, waited, "bbbbbbbbbbbb2222");
        store
            .start_yardd_run_with_history("1.0.0+aaaaaaaaaaaa", Some((&repo, Some(&a))))
            .unwrap();
        // Neither of these supplied histories carries this repo's merge.
        merge(&store, elsewhere, "dddddddddddd4444");
        store
            .start_yardd_run_with_history("1.0.0+dddddddddddd", Some((&repo, Some(&[]))))
            .unwrap();
        store
            .start_yardd_run_with_history("1.0.0+eeeeeeeeeeee", Some((&repo, Some(&[]))))
            .unwrap();
        assert!(due(&store, "coordinator").is_empty());
        // Closing it after the merge keeps it waiting.
        store.close_ticket(waited).unwrap();
        assert_eq!(state(&store, &added), CommitmentState::Open);

        // A build of a later merge on the same repo carries it.
        merge(&store, later, "cccccccccccc3333");
        let history = vec![
            "aaaaaaaaaaaa1111".to_string(),
            "bbbbbbbbbbbb2222".to_string(),
            "cccccccccccc3333".to_string(),
        ];
        store
            .start_yardd_run_with_history("1.0.0+CCCCCCCCCCCC", Some((&repo, Some(&history))))
            .unwrap();
        store
            .start_yardd_run_with_history("1.0.0+cccccccccccc", Some((&repo, Some(&history))))
            .unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].ticket, Some(waited));
        assert!(
            posts[0].body.ends_with("build: cccccccccccc"),
            "{}",
            posts[0].body
        );
        assert_eq!(state(&store, &added), CommitmentState::Fired);

        // Live already: act now. Closed unmerged: never live.
        let error = store
            .add_commitment("coordinator", &format!("live:{early}"), "x", CAP)
            .unwrap_err();
        assert!(
            error.to_string().contains("live in the running build"),
            "{error}"
        );
        let unmerged = ticket(&store, "unmerged", &[]).id;
        store.close_ticket(unmerged).unwrap();
        let error = store
            .add_commitment("coordinator", &format!("live:{unmerged}"), "x", CAP)
            .unwrap_err();
        assert!(error.to_string().contains("never be live"), "{error}");
    }

    #[test]
    fn live_fires_when_unrecorded_build_commit_descends_from_merge() {
        let (store, _) = store();
        let waited = ticket(&store, "waited", &[]).id;
        let added = store
            .add_commitment(
                "coordinator",
                &format!("live:{waited}"),
                "tell the owner",
                CAP,
            )
            .unwrap();
        // These are parent and child commits in this repository; only the
        // parent's merge is recorded in the store.
        merge(&store, waited, "1ddf248f2cf312f22c5726ecde6e719c7993733f");
        let history = vec![
            "1ddf248f2cf312f22c5726ecde6e719c7993733f".to_string(),
            "72d5c77b3eed39ab4c68fa78ce417a12265af8d2".to_string(),
        ];
        let repo = store.ticket(waited).unwrap().repo;
        store
            .start_yardd_run_with_history("1.0.0+72d5c77b3eed", Some((&repo, Some(&history))))
            .unwrap();
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }

    #[test]
    fn live_history_refuses_already_live_and_keeps_later_or_unreadable_open() {
        let (store, _) = store();
        let equal = ticket(&store, "equal", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        let mut other = new_ticket("other repo", &[]);
        other.repo = "example/other".to_string();
        let other = store.new_ticket(&other).unwrap().id;
        let other_wait = store
            .add_commitment("coordinator", &format!("live:{other}"), "x", CAP)
            .unwrap();
        let equal_wait = store
            .add_commitment("coordinator", &format!("live:{equal}"), "x", CAP)
            .unwrap();
        let later_wait = store
            .add_commitment("coordinator", &format!("live:{later}"), "x", CAP)
            .unwrap();
        let build = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        merge(&store, equal, build);
        merge(&store, later, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        merge(&store, other, build);
        let repo = store.ticket(equal).unwrap().repo;
        store
            .start_yardd_run_with_history("1.0+aaaaaaaaaaaa", Some((&repo, None)))
            .unwrap();
        assert_eq!(state(&store, &equal_wait), CommitmentState::Open);
        assert_eq!(state(&store, &later_wait), CommitmentState::Open);
        assert_eq!(state(&store, &other_wait), CommitmentState::Fired);
        assert!(
            store
                .add_commitment("coordinator", &format!("live:{other}"), "x", CAP)
                .unwrap_err()
                .to_string()
                .contains("live in the running build")
        );
        let history = vec![build.to_string()];
        store
            .start_yardd_run_with_history("1.0+aaaaaaaaaaaa", Some((&repo, Some(&history))))
            .unwrap();
        assert_eq!(state(&store, &equal_wait), CommitmentState::Fired);
        assert_eq!(state(&store, &later_wait), CommitmentState::Open);
        assert_eq!(state(&store, &other_wait), CommitmentState::Fired);
        assert!(
            store
                .add_commitment("coordinator", &format!("live:{equal}"), "x", CAP)
                .unwrap_err()
                .to_string()
                .contains("live in the running build")
        );

        // Runs without a snapshot keep the legacy event-order rule too.
        let (legacy, _) = crate::store::testing::store();
        let id = ticket(&legacy, "legacy", &[]).id;
        let waiting = legacy
            .add_commitment("coordinator", &format!("live:{id}"), "x", CAP)
            .unwrap();
        merge(&legacy, id, build);
        legacy.start_yardd_run_of("1.0+aaaaaaaaaaaa").unwrap();
        assert_eq!(state(&legacy, &waiting), CommitmentState::Fired);
        assert!(
            legacy
                .add_commitment("coordinator", &format!("live:{id}"), "x", CAP)
                .unwrap_err()
                .to_string()
                .contains("live in the running build")
        );
    }

    #[test]
    fn live_on_a_ticket_that_closes_unmerged_fires_by_the_close_rule() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .add_commitment("coordinator", &format!("live:{id}"), "x", CAP)
            .unwrap();
        store.close_ticket(id).unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with(&format!("ticket closed before live:{id}"))
        );
    }

    #[test]
    fn job_ended_fires_once_on_the_end_of_its_job() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = job(&store, id);
        let waited = job(&store, id);
        let added = store
            .add_commitment(
                "coordinator",
                &format!("job:{}:ended", waited.0),
                "stop it",
                CAP,
            )
            .unwrap();
        store
            .finish_job(other, JobState::Succeeded, "", None)
            .unwrap();
        assert!(due(&store, "coordinator").is_empty());

        store
            .finish_job(waited, JobState::Failed, "", None)
            .unwrap();
        store
            .finish_job(waited, JobState::Failed, "", None)
            .unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].ticket, Some(id));
        assert!(posts[0].body.ends_with(&format!("job: {} ended", waited.0)));
        assert_eq!(state(&store, &added), CommitmentState::Fired);

        // An ended job, or none, would never fire.
        for job in [waited.0, 999] {
            let error = store
                .add_commitment("coordinator", &format!("job:{job}:ended"), "x", CAP)
                .unwrap_err();
            assert!(matches!(error, StoreError::Board(_)), "{error}");
        }
    }

    #[test]
    fn ticket_job_ended_fires_once_on_the_end_of_the_tickets_next_job() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let added = store
            .add_commitment(
                "coordinator",
                &format!("ticket:{id}:job_ended"),
                "look",
                CAP,
            )
            .unwrap();
        let elsewhere = job(&store, other);
        store
            .finish_job(elsewhere, JobState::Succeeded, "", None)
            .unwrap();
        assert!(due(&store, "coordinator").is_empty());

        let first = job(&store, id);
        let second = job(&store, id);
        store
            .finish_job(first, JobState::Succeeded, "", None)
            .unwrap();
        store
            .finish_job(second, JobState::Succeeded, "", None)
            .unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].ticket, Some(id));
        assert!(posts[0].body.ends_with(&format!("job: {} ended", first.0)));
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }

    #[test]
    fn host_free_fires_once_for_its_host() {
        let (store, _) = store();
        let added = store
            .add_commitment("coordinator", "host:box:free", "start t-9 there", CAP)
            .unwrap();
        store.fire_host_free("mac").unwrap();
        assert!(due(&store, "coordinator").is_empty());

        store.fire_host_free("box").unwrap();
        store.fire_host_free("box").unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.ends_with("host: box free"));
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }
}
