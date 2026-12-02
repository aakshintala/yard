//! Runs and the jobs they start.

use rusqlite::{Row, params};
use serde::Serialize;

use super::{Store, StoreError, parsed, text};
use crate::ports::job_runner::{JobKind, JobState};
use crate::types::{JobId, RunId, TicketId, Timestamp};

/// One conductor invocation on a ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Run {
    pub id: RunId,
    pub ticket: TicketId,
    pub host: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    /// How the run ended: `done`, `wait`, `park` or `error`.
    pub outcome: Option<String>,
}

/// One job a run started through the job runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Job {
    pub id: JobId,
    pub run: RunId,
    pub kind: JobKind,
    /// The job runner's own name for the job.
    pub handle: String,
    /// Empty while the job runs.
    pub state: Option<JobState>,
    /// Where the job's log or report is.
    pub log: Option<String>,
    pub tokens: Option<i64>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

fn job_from(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: JobId(row.get(0)?),
        run: RunId(row.get(1)?),
        kind: parsed(row, 2)?,
        handle: row.get(3)?,
        state: match row.get::<_, Option<String>>(4)? {
            Some(_) => Some(parsed(row, 4)?),
            None => None,
        },
        log: row.get(5)?,
        tokens: row.get(6)?,
        started_at: Timestamp(row.get(7)?),
        ended_at: row.get::<_, Option<i64>>(8)?.map(Timestamp),
    })
}

impl Store {
    pub fn start_run(&self, ticket: TicketId, host: &str) -> Result<RunId, StoreError> {
        self.ticket(ticket)?;
        let id = self.conn.query_row(
            "INSERT INTO runs (ticket_id, host, started_at) VALUES (?1, ?2, ?3) RETURNING id",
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

    /// Record a job the runner has started.
    pub fn start_job(&self, run: RunId, kind: JobKind, handle: &str) -> Result<JobId, StoreError> {
        let id = self.conn.query_row(
            "INSERT INTO jobs (run_id, kind, handle, started_at) VALUES (?1, ?2, ?3, ?4)
             RETURNING id",
            params![run.0, text(&kind)?, handle, self.now().0],
            |row| row.get(0),
        )?;
        Ok(JobId(id))
    }

    /// Record how a job ended.
    pub fn finish_job(
        &self,
        job: JobId,
        state: JobState,
        log: &str,
        tokens: u64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET state = ?2, log = ?3, tokens = ?4, ended_at = ?5 WHERE id = ?1",
            params![
                job.0,
                text(&state)?,
                log,
                i64::try_from(tokens).unwrap_or(i64::MAX),
                self.now().0
            ],
        )?;
        Ok(())
    }

    /// Every job of every run of a ticket, oldest first.
    pub fn jobs(&self, ticket: TicketId) -> Result<Vec<Job>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT jobs.id, run_id, kind, handle, state, log, tokens,
                    jobs.started_at, jobs.ended_at
             FROM jobs JOIN runs ON runs.id = jobs.run_id
             WHERE runs.ticket_id = ?1 ORDER BY jobs.id",
        )?;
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

    #[test]
    fn a_run_and_its_jobs_read_back_with_how_they_ended() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;

        let run = store.start_run(id, "test-host").unwrap();
        let job = store.start_job(run, JobKind::Build, "job-1").unwrap();
        assert_eq!(store.jobs(id).unwrap()[0].state, None);

        clock.advance(Duration::from_millis(250));
        store
            .finish_job(job, JobState::Failed, "logs/job-1.log", 1_200)
            .unwrap();
        store.end_run(run, "park").unwrap();

        assert_eq!(
            store.jobs(id).unwrap(),
            vec![Job {
                id: job,
                run,
                kind: JobKind::Build,
                handle: "job-1".to_string(),
                state: Some(JobState::Failed),
                log: Some("logs/job-1.log".to_string()),
                tokens: Some(1_200),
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
}
