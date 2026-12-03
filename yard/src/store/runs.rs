//! Runs and the jobs they start.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;

use super::{Held, Store, StoreError, parsed, text};
use crate::ports::job_runner::{JobKind, JobModel, JobState};
use crate::types::{CommitSha, JobId, RunId, TicketId, Timestamp};

/// One conductor invocation on a ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Run {
    pub id: RunId,
    pub ticket: TicketId,
    pub host: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    /// How the run ended: `done`, `wait`, `park`, `error` or `claim_lost`.
    pub outcome: Option<String>,
}

/// One job a run started through the job runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Job {
    pub id: JobId,
    pub run: RunId,
    pub kind: JobKind,
    /// The name this attempt is started under, so a job whose handle was lost
    /// can be asked for again.
    pub key: String,
    /// The job runner's own name for the job. Empty until the runner returned
    /// it and it was recorded.
    pub handle: Option<String>,
    /// Empty while the job runs.
    pub state: Option<JobState>,
    /// Where the job's log or report is.
    pub log: Option<String>,
    pub tokens: Option<i64>,
    /// The model the job ran on and its family, recorded when it starts.
    /// Empty for a check.
    pub model: Option<String>,
    pub family: Option<String>,
    /// The provider the model draws on, recorded with the model.
    pub provider: Option<String>,
    /// The commit a check was started on, recorded before it starts. Empty
    /// for other jobs.
    pub commit: Option<CommitSha>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

/// How a job ended, held until the write that records its outcome.
#[derive(Debug)]
pub(super) struct JobEnd {
    ticket: TicketId,
    job: JobId,
    state: JobState,
    log: String,
    tokens: Option<u64>,
}

const JOB_COLUMNS: &str = "jobs.id, run_id, kind, key, handle, state, log, tokens,
                           jobs.started_at, jobs.ended_at, model, family, commit_sha,
                           provider";

fn job_from(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: JobId(row.get(0)?),
        run: RunId(row.get(1)?),
        kind: parsed(row, 2)?,
        key: row.get(3)?,
        handle: row.get(4)?,
        state: match row.get::<_, Option<String>>(5)? {
            Some(_) => Some(parsed(row, 5)?),
            None => None,
        },
        log: row.get(6)?,
        tokens: row.get(7)?,
        started_at: Timestamp(row.get(8)?),
        ended_at: row.get::<_, Option<i64>>(9)?.map(Timestamp),
        model: row.get(10)?,
        family: row.get(11)?,
        commit: row.get::<_, Option<String>>(12)?.map(CommitSha),
        provider: row.get(13)?,
    })
}

impl Store {
    pub fn start_run(&self, ticket: TicketId, host: &str) -> Result<RunId, StoreError> {
        self.ticket(ticket)?;
        let id = self.conn.query_row(
            "INSERT INTO runs (ticket_id, host, started_at, after_seq)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(seq), 0) FROM events WHERE ticket_id = ?1))
             RETURNING id",
            params![ticket.0, host, self.now().0],
            |row| row.get(0),
        )?;
        Ok(RunId(id))
    }

    pub fn end_run(&self, run: RunId, outcome: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE runs SET ended_at = ?2, outcome = ?3 WHERE id = ?1",
            params![run.0, self.now().0, outcome],
        )?;
        Ok(())
    }

    /// Whether a run of the ticket started after the event numbered `seq`
    /// was written.
    pub fn ran_after(&self, ticket: TicketId, seq: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE ticket_id = ?1 AND COALESCE(after_seq, 0) >= ?2)",
            params![ticket.0, seq],
            |row| row.get(0),
        )?)
    }

    /// A ticket's runs, oldest first.
    pub fn runs(&self, ticket: TicketId) -> Result<Vec<Run>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, host, started_at, ended_at, outcome FROM runs
             WHERE ticket_id = ?1 ORDER BY id",
        )?;
        let runs = statement
            .query_map([ticket.0], |row| {
                Ok(Run {
                    id: RunId(row.get(0)?),
                    ticket,
                    host: row.get(1)?,
                    started_at: Timestamp(row.get(2)?),
                    ended_at: row.get::<_, Option<i64>>(3)?.map(Timestamp),
                    outcome: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(runs)
    }

    /// How many of the ticket's latest runs started after its event `seq`
    /// ended in `error`, counting back to the latest run with another outcome.
    /// A run with no outcome yet, or one that lost its claim (`claim_lost`, as
    /// a close request causes), neither counts nor breaks the count, and a run
    /// recorded before runs noted their event is taken to precede every event.
    pub fn errors_in_a_row(&self, ticket: TicketId, seq: i64) -> Result<u32, StoreError> {
        let count = self.conn.query_row(
            "SELECT COUNT(*) FROM runs
             WHERE ticket_id = ?1 AND COALESCE(after_seq, 0) >= ?2 AND outcome = 'error'
               AND id > (SELECT COALESCE(MAX(id), 0) FROM runs
                         WHERE ticket_id = ?1 AND outcome NOT IN ('error', 'claim_lost'))",
            params![ticket.0, seq],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// The unfinished job of this kind for the ticket, or a new one, chosen in
    /// one transaction that the caller's live claim fences. `true` means the
    /// job was left behind by an earlier pass. Two conductors can never both
    /// be told to start a job for the same ticket.
    pub fn reserve_job(
        &self,
        held: Held<'_>,
        run: RunId,
        kind: JobKind,
    ) -> Result<(Job, bool), StoreError> {
        self.while_held(held, || match self.unfinished_job(held.ticket, kind)? {
            Some(job) => Ok((job, true)),
            None => Ok((self.new_job(run, held.ticket, kind)?, false)),
        })
    }

    /// Record a job before the runner is asked to start it, and give it the
    /// key it is started under. The key is unique across the store.
    pub fn new_job(&self, run: RunId, ticket: TicketId, kind: JobKind) -> Result<Job, StoreError> {
        let started_at = self.now();
        let prefix = format!("{ticket}-{kind}-{}", started_at.0);
        let (id, key) = self.conn.query_row(
            "INSERT INTO jobs (run_id, kind, key, started_at)
             VALUES (?1, ?2, ?3 || '-' || (SELECT COALESCE(MAX(id), 0) + 1 FROM jobs), ?4)
             RETURNING id, key",
            params![run.0, text(&kind)?, prefix, started_at.0],
            |row| Ok((JobId(row.get(0)?), row.get(1)?)),
        )?;
        Ok(Job {
            id,
            run,
            kind,
            key,
            handle: None,
            state: None,
            log: None,
            tokens: None,
            model: None,
            family: None,
            provider: None,
            commit: None,
            started_at,
            ended_at: None,
        })
    }

    /// Record the entry a job is started on: its model, family, provider
    /// and spend weight, before the runner is asked to start it.
    pub fn set_job_model(&self, job: JobId, model: &JobModel) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET model = ?2, family = ?3, provider = ?4, weight = ?5 WHERE id = ?1",
            params![
                job.0,
                model.model,
                model.family,
                model.provider,
                model.weight
            ],
        )?;
        Ok(())
    }

    /// The family recorded on the ticket's latest build job: a fix job
    /// prefers it.
    pub fn build_family(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let family = self
            .conn
            .query_row(
                "SELECT family FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE runs.ticket_id = ?1 AND kind = ?2 AND family IS NOT NULL
                 ORDER BY jobs.id DESC LIMIT 1",
                params![ticket.0, text(&JobKind::Build)?],
                |row| row.get(0),
            )
            .optional()?;
        Ok(family)
    }

    /// The families recorded on the ticket's build and fix jobs: the models
    /// that wrote its change. Sorted, each once.
    pub fn author_families(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT family FROM jobs JOIN runs ON runs.id = jobs.run_id
             WHERE runs.ticket_id = ?1 AND kind IN (?2, ?3) AND family IS NOT NULL
             ORDER BY family",
        )?;
        let build = text(&JobKind::Build)?;
        let fix = text(&JobKind::Fix)?;
        let families = statement
            .query_map(params![ticket.0, build, fix], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(families)
    }

    /// Record the commit a check is started on, before the runner is asked
    /// to start it.
    pub fn set_job_commit(&self, job: JobId, commit: &CommitSha) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET commit_sha = ?2 WHERE id = ?1",
            params![job.0, commit.0],
        )?;
        Ok(())
    }

    /// Record the runner's name for a job it has started.
    pub fn set_job_handle(&self, job: JobId, handle: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET handle = ?2 WHERE id = ?1",
            params![job.0, handle],
        )?;
        Ok(())
    }

    /// The ticket's newest job of `kind` that has not ended, from any run.
    pub fn unfinished_job(
        &self,
        ticket: TicketId,
        kind: JobKind,
    ) -> Result<Option<Job>, StoreError> {
        let job = self
            .conn
            .query_row(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM jobs JOIN runs ON runs.id = jobs.run_id
                     WHERE runs.ticket_id = ?1 AND kind = ?2 AND state IS NULL
                     ORDER BY jobs.id DESC LIMIT 1"
                ),
                params![ticket.0, text(&kind)?],
                job_from,
            )
            .optional()?;
        Ok(job)
    }

    /// The ticket's jobs that have not ended, of any kind and run, oldest first.
    pub fn unfinished_jobs(&self, ticket: TicketId) -> Result<Vec<Job>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {JOB_COLUMNS} FROM jobs JOIN runs ON runs.id = jobs.run_id
             WHERE runs.ticket_id = ?1 AND state IS NULL ORDER BY jobs.id"
        ))?;
        let jobs = statement
            .query_map([ticket.0], job_from)?
            .collect::<Result<_, _>>()?;
        Ok(jobs)
    }

    /// Append the event `event` makes for `job` of `ticket` unless the job
    /// ended before `since`: a job still running, or one that ended at or
    /// after `since`, gets it. The read and the write are one transaction, so
    /// no job ends between them. Returns whether it appended.
    pub fn append_unless_ended_before(
        &self,
        ticket: TicketId,
        job: JobId,
        since: Timestamp,
        event: impl FnOnce() -> Result<(String, Value), StoreError>,
    ) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        let append: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE id = ?1
                            AND (state IS NULL OR ended_at >= ?2))",
            params![job.0, since.0],
            |row| row.get(0),
        )?;
        if append {
            let (name, payload) = event()?;
            self.append_event(ticket, &name, &payload)?;
        }
        tx.commit()?;
        Ok(append)
    }

    /// Record how a job ended.
    pub fn finish_job(
        &self,
        job: JobId,
        state: JobState,
        log: &str,
        tokens: Option<u64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET state = ?2, log = ?3, tokens = ?4, ended_at = ?5 WHERE id = ?1",
            params![
                job.0,
                text(&state)?,
                log,
                tokens.map(|tokens| i64::try_from(tokens).unwrap_or(i64::MAX)),
                self.now().0
            ],
        )?;
        Ok(())
    }

    /// Record that `job` of `ticket` ended, in the next transaction fenced by
    /// a claim on `ticket`: the one that writes what the job led to, its done
    /// event, review, verify or park. The job's row and that outcome commit
    /// together, so a pass that dies between them leaves the job unfinished
    /// and the next pass adopts it rather than starting another. A later call
    /// replaces an end not yet written.
    pub fn end_job_with_next_write(
        &self,
        ticket: TicketId,
        job: JobId,
        state: JobState,
        log: &str,
        tokens: Option<u64>,
    ) {
        let log = log.to_string();
        let end = JobEnd {
            ticket,
            job,
            state,
            log,
            tokens,
        };
        self.ending.replace(Some(end));
    }

    /// Drop a job end not yet written. The job stays unfinished, for the next
    /// pass to adopt. A pass calls this as it ends.
    pub fn forget_job_end(&self) {
        self.ending.take();
    }

    /// Write the job end waiting for `ticket`, if any, inside the caller's
    /// transaction. `true` when one was written.
    pub(super) fn write_job_end(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let ending = self.ending.borrow();
        let Some(end) = ending.as_ref().filter(|end| end.ticket == ticket) else {
            return Ok(false);
        };
        self.finish_job(end.job, end.state, &end.log, end.tokens)?;
        Ok(true)
    }

    /// [`Store::finish_job`] and the append of one event, in one transaction
    /// that the caller's live claim fences: both are written, or neither.
    pub fn finish_job_held(
        &self,
        held: Held<'_>,
        job: JobId,
        (state, log, tokens): (JobState, &str, Option<u64>),
        (name, payload): (&str, &serde_json::Value),
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            self.finish_job(job, state, log, tokens)?;
            self.append_event(held.ticket, name, payload)?;
            Ok(())
        })
    }

    /// Every job of every run of a ticket, oldest first.
    pub fn jobs(&self, ticket: TicketId) -> Result<Vec<Job>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {JOB_COLUMNS} FROM jobs JOIN runs ON runs.id = jobs.run_id
             WHERE runs.ticket_id = ?1 ORDER BY jobs.id"
        ))?;
        let jobs = statement
            .query_map([ticket.0], job_from)?
            .collect::<Result<_, _>>()?;
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::{store, ticket};

    /// `yard job stop`'s lookup and write: no other connection can end a
    /// job between reading it unfinished and appending its event.
    #[test]
    fn a_jobs_lookup_and_its_event_are_one_transaction() {
        use std::sync::Arc;

        use crate::ports::clock::SystemClock;

        let path = std::env::temp_dir().join(format!("yard-runs-stop-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let conductor = rusqlite::Connection::open(&path).unwrap();
        conductor.busy_timeout(Duration::ZERO).unwrap();
        let end = || {
            conductor.execute(
                "UPDATE jobs SET state = 'succeeded' WHERE id = ?1",
                [job.id.0],
            )
        };

        let appended = store
            .append_unless_ended_before(id, job.id, store.now(), || {
                assert!(end().is_err(), "the job ended between lookup and write");
                Ok(("job.stopped".to_string(), serde_json::json!({})))
            })
            .unwrap();
        assert!(appended);
        assert_eq!(
            store.events(id).unwrap().last().unwrap().name,
            "job.stopped"
        );

        // A job that ended before `since` gets no event.
        end().unwrap();
        let events = store.events(id).unwrap().len();
        let appended = store
            .append_unless_ended_before(id, job.id, Timestamp(i64::MAX), || {
                panic!("no event for a job that ended before the stop")
            })
            .unwrap();
        assert!(!appended);
        assert_eq!(store.events(id).unwrap().len(), events);
        drop((store, conductor));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn a_job_is_reserved_only_under_a_live_claim_and_only_once() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let lease = Duration::from_secs(60);
        let held = |holder| Held {
            ticket: id,
            holder,
            lease,
        };

        store.claim(id, "lane-a", lease).unwrap();
        let (first, left_behind) = store
            .reserve_job(held("lane-a"), run, JobKind::Build)
            .unwrap();
        assert!(!left_behind);
        let again = store
            .reserve_job(held("lane-a"), run, JobKind::Build)
            .unwrap();
        assert_eq!(again, (first.clone(), true));

        // The lease runs out and another lane takes the ticket: the first lane
        // is refused, and the second is handed the job already there.
        clock.advance(lease * 2);
        store.claim(id, "lane-b", lease).unwrap();
        let lost = store.reserve_job(held("lane-a"), run, JobKind::Build);
        assert!(matches!(lost, Err(StoreError::ClaimLost { .. })));
        let taken = store
            .reserve_job(held("lane-b"), run, JobKind::Build)
            .unwrap();
        assert_eq!(taken, (first, true));
        assert_eq!(store.jobs(id).unwrap().len(), 1);
    }

    #[test]
    fn the_author_families_are_those_recorded_on_build_and_fix_jobs() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let other = ticket(&store, "other", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let elsewhere = store.start_run(other, "test-host").unwrap();
        let record = |run, ticket, kind, family: &str| {
            let job = store.new_job(run, ticket, kind).unwrap().id;
            store
                .set_job_model(job, &JobModel::of("some/model", family))
                .unwrap();
        };
        record(run, id, JobKind::Build, "claude");
        record(run, id, JobKind::Fix, "codex");
        record(run, id, JobKind::Fix, "claude");
        record(run, id, JobKind::Review, "gemini");
        record(elsewhere, other, JobKind::Build, "kimi");
        store.new_job(run, id, JobKind::Build).unwrap();

        assert_eq!(store.author_families(id).unwrap(), ["claude", "codex"]);
        let jobs = store.jobs(id).unwrap();
        assert_eq!(jobs[0].model.as_deref(), Some("some/model"));
        assert_eq!(jobs[0].family.as_deref(), Some("claude"));
    }

    #[test]
    fn a_run_and_its_jobs_read_back_with_how_they_ended() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;

        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        assert_eq!(job.key, "t-1-build-1000-1");
        assert_eq!(store.jobs(id).unwrap(), vec![job.clone()]);
        assert_eq!(store.unfinished_job(id, JobKind::Check).unwrap(), None);
        assert_eq!(
            store.unfinished_job(id, JobKind::Build).unwrap(),
            Some(job.clone())
        );
        let job = job.id;
        store.set_job_handle(job, "job-1").unwrap();
        let unfinished = store.unfinished_job(id, JobKind::Build).unwrap().unwrap();
        assert_eq!(unfinished.handle.as_deref(), Some("job-1"));
        // A second job of the kind gets its own key.
        let second = store.new_job(run, id, JobKind::Build).unwrap();
        assert_eq!(second.key, "t-1-build-1000-2");
        store
            .finish_job(second.id, JobState::Succeeded, "logs/job-2.log", None)
            .unwrap();

        clock.advance(Duration::from_millis(250));
        store
            .finish_job(job, JobState::Failed, "logs/job-1.log", Some(1_200))
            .unwrap();
        store.end_run(run, "park").unwrap();

        assert_eq!(store.unfinished_job(id, JobKind::Build).unwrap(), None);
        // A job whose token count is unknown keeps NULL, not zero.
        assert_eq!(store.jobs(id).unwrap()[1].tokens, None);
        assert_eq!(
            store.jobs(id).unwrap()[..1],
            [Job {
                id: job,
                run,
                kind: JobKind::Build,
                key: "t-1-build-1000-1".to_string(),
                handle: Some("job-1".to_string()),
                state: Some(JobState::Failed),
                log: Some("logs/job-1.log".to_string()),
                tokens: Some(1_200),
                model: None,
                provider: None,
                family: None,
                commit: None,
                started_at: Timestamp(1_000),
                ended_at: Some(Timestamp(1_250)),
            }]
        );
        assert_eq!(
            store.runs(id).unwrap(),
            vec![Run {
                id: run,
                ticket: id,
                host: "test-host".to_string(),
                started_at: Timestamp(1_000),
                ended_at: Some(Timestamp(1_250)),
                outcome: Some("park".to_string()),
            }]
        );
    }

    #[test]
    fn errors_in_a_row_count_back_to_another_outcome_and_after_the_event() {
        // The clock never moves: order comes from the record, not from time.
        let (store, _clock) = store();
        let id = ticket(&store, "work", &[]).id;
        let ended = |outcome: Option<&str>| {
            let run = store.start_run(id, "test-host").unwrap();
            if let Some(outcome) = outcome {
                store.end_run(run, outcome).unwrap();
            }
        };

        ended(Some("error"));
        ended(Some("wait"));
        ended(Some("error"));
        // A run still going, or cut off by a crash, is passed over.
        ended(None);
        ended(Some("error"));
        assert_eq!(store.errors_in_a_row(id, 0).unwrap(), 2);

        let seq = store
            .append_event(id, "unparked", &serde_json::json!({ "by": "yard unpark" }))
            .unwrap()
            .seq;
        assert_eq!(store.errors_in_a_row(id, seq).unwrap(), 0);
        ended(Some("error"));
        assert_eq!(store.errors_in_a_row(id, seq).unwrap(), 1);
        assert_eq!(store.errors_in_a_row(id, 0).unwrap(), 3);

        ended(Some("done"));
        assert_eq!(store.errors_in_a_row(id, 0).unwrap(), 0);
    }

    #[test]
    fn a_run_that_lost_its_claim_neither_counts_nor_breaks_the_errors_in_a_row() {
        let (store, _clock) = store();
        let id = ticket(&store, "work", &[]).id;
        for outcome in ["error", "claim_lost", "error"] {
            let run = store.start_run(id, "test-host").unwrap();
            store.end_run(run, outcome).unwrap();
        }
        assert_eq!(store.errors_in_a_row(id, 0).unwrap(), 2);
    }
}
