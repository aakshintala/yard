//! Runs and the jobs they start.
//!
//! Edit it for: Spend.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;

use super::{Held, Store, StoreError, parsed, text};
use crate::values::ids::{CommitSha, FindingId, JobId, RunId, TicketId, Tier, Timestamp};
use crate::values::runner::{JobKind, JobModel, JobState, Usage};

/// The log of a job ended because its host registered again without it.
pub const LOST_ON_REGISTER: &str = "lost: the host lost the job: it restarted";

/// The log of a job whose dir or `exit` file was missing when yardd read it,
/// with no supervisor running it (D-883-1).
pub const LOST_UNREAD: &str = "lost: its job dir or exit file is missing and no supervisor runs it";

/// One conductor invocation on a ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Run {
    pub(crate) id: RunId,
    pub(crate) ticket: TicketId,
    pub(crate) host: String,
    pub(crate) started_at: Timestamp,
    pub(crate) ended_at: Option<Timestamp>,
    /// How the run ended: `done`, `wait`, `park`, `error`, `claim_lost`, or
    /// `needs_yardd` (a `--direct` run stopped before a job only `yardd` can
    /// read).
    pub outcome: Option<String>,
}

/// One job a run started through the job runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Job {
    pub id: JobId,
    pub(crate) run: RunId,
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
    /// Input plus output tokens.
    pub tokens: Option<i64>,
    /// Every count and the cost the job's record gave; unknown for a job
    /// recorded before they were kept.
    pub usage: Usage,
    /// The model the job ran on and its family, recorded when it starts.
    /// Empty for a check.
    pub model: Option<String>,
    pub family: Option<String>,
    /// The provider the model draws on, recorded with the model.
    pub provider: Option<String>,
    /// The ticket tier whose model list the job's model was picked from,
    /// recorded with the model. Empty for a check, and for a job recorded
    /// before the tier was kept.
    pub(crate) tier: Option<Tier>,
    /// The commit a check or build was started on, recorded before it starts.
    /// Empty for other jobs and older builds.
    pub commit: Option<CommitSha>,
    pub(crate) started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

/// The start of the log of a job ended before the runner started it: a
/// restart while it waited for a slot, the spend brake, or no model to pick.
pub const NOT_STARTED: &str = "not started: ";

impl Job {
    /// Whether the job was ended before the runner started it. It ran
    /// nothing, so it says nothing about the work: a reader that judges a
    /// finished job runs a new one in its place.
    pub fn never_started(&self) -> bool {
        self.log
            .as_deref()
            .is_some_and(|log| log.starts_with(NOT_STARTED))
    }

    /// Whether the job did work: it ended, and the runner started it. A
    /// reservation still open, or ended by `end_unstarted_job` because no
    /// entry passed the pick, is not work started, so the ticket it belongs
    /// to is still launching (`docs/design/models.md` section 3).
    pub(crate) fn started(&self) -> bool {
        self.state.is_some() && !self.never_started()
    }
}

/// What a ticket's jobs used, as the sum of the values they recorded. A
/// figure is partial when fewer than `jobs` gave it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Spent {
    /// The jobs that ran a model, ended or not: every job but a check. A
    /// job still running has given nothing yet, so it makes every figure
    /// partial.
    pub(crate) jobs: usize,
    pub(crate) cost_usd: f64,
    /// How many of `jobs` gave a cost.
    pub(crate) cost_jobs: usize,
    /// How many of `jobs` ran and ended with no cost given. One that still
    /// runs, or never started, is not missing its cost.
    pub(crate) no_cost_jobs: usize,
    /// How much of `cost_usd` is the runner's estimate; a cost whose record
    /// lacks the flag counts as estimated.
    pub(crate) estimated_usd: f64,
    /// Input, output, cache read and cache write, in that order.
    pub(crate) tokens: Vec<TokenSum>,
}

/// One kind of token, summed over the jobs that gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TokenSum {
    /// `input`, `output`, `cache_read` or `cache_write`.
    pub(crate) kind: &'static str,
    pub(crate) total: u64,
    pub(crate) jobs: usize,
}

impl Spent {
    pub(crate) fn of(jobs: &[Job]) -> Spent {
        let ended: Vec<&Usage> = jobs
            .iter()
            .filter(|job| job.kind != JobKind::Check)
            .map(|job| &job.usage)
            .collect();
        let sum = |kind, field: fn(&Usage) -> Option<u64>| {
            let given: Vec<u64> = ended.iter().filter_map(|usage| field(usage)).collect();
            TokenSum {
                kind,
                total: given.iter().fold(0, |sum, n| sum.saturating_add(*n)),
                jobs: given.len(),
            }
        };
        let costs = ended
            .iter()
            .filter_map(|usage| Some((usage.cost_usd?, usage.cost_estimated)));
        Spent {
            jobs: ended.len(),
            cost_usd: costs.clone().fold(0.0, |sum, (cost, _)| sum + cost),
            cost_jobs: costs.clone().count(),
            no_cost_jobs: jobs
                .iter()
                .filter(|job| job.kind != JobKind::Check)
                .filter(|job| job.started() && job.usage.cost_usd.is_none())
                .count(),
            estimated_usd: costs
                .filter(|(_, estimated)| *estimated != Some(false))
                .fold(0.0, |sum, (cost, _)| sum + cost),
            tokens: vec![
                sum("input", |usage| usage.input_tokens),
                sum("output", |usage| usage.output_tokens),
                sum("cache_read", |usage| usage.cache_read_tokens),
                sum("cache_write", |usage| usage.cache_write_tokens),
            ],
        }
    }

    /// One line: the cost, then the tokens by kind, each marked with the job
    /// count behind it when some jobs did not give it.
    pub(crate) fn line(&self) -> String {
        let of = |given: usize| match given == self.jobs {
            true => String::new(),
            false => format!(" ({given} of {} jobs)", self.jobs),
        };
        let mut line = format!("${:.2}{}", self.cost_usd, of(self.cost_jobs));
        if self.estimated_usd > 0.0 {
            line += &format!(", ${:.2} estimated", self.estimated_usd);
        }
        line += "; tokens:";
        for (i, sum) in self.tokens.iter().enumerate() {
            let kind = sum.kind.replace('_', " ");
            let comma = if i == 0 { "" } else { "," };
            line += &format!("{comma} {kind} {}{}", sum.total, of(sum.jobs));
        }
        line
    }
}

/// How a job ended, held until the write that records its outcome.
#[derive(Debug)]
pub(super) struct JobEnd {
    ticket: TicketId,
    job: JobId,
    state: JobState,
    log: String,
    tokens: Option<u64>,
    usage: Usage,
}

/// What waits for the next write fenced by a ticket's claim: a job end, and
/// events that go in the same transaction ahead of that write.
#[derive(Debug, Default)]
pub(super) struct Pending {
    pub(super) end: Option<JobEnd>,
    /// Whether the held write in progress already wrote `end`
    /// ([`Store::write_job_end_now`]).
    pub(super) written: bool,
    events: Vec<(TicketId, String, Value)>,
}

const JOB_COLUMNS: &str = "jobs.id, run_id, kind, key, handle, state, log, tokens,
                           jobs.started_at, jobs.ended_at, model, family, commit_sha,
                           provider, input_tokens, output_tokens, cache_read_tokens,
                           cache_write_tokens, cost_usd, cost_estimated, jobs.tier,
                           session_id, harness, harness_version, model_reported, retries,
                           sends_refused";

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
        usage: Usage {
            input_tokens: count(row, 14)?,
            output_tokens: count(row, 15)?,
            cache_read_tokens: count(row, 16)?,
            cache_write_tokens: count(row, 17)?,
            cost_usd: row.get(18)?,
            cost_estimated: row.get(19)?,
            session_id: row.get(21)?,
            harness: row.get(22)?,
            harness_version: row.get(23)?,
            model_reported: row.get(24)?,
            retries: row.get(25)?,
            sends_refused: row.get(26)?,
            // The jobs table keeps neither: a ticket's spend sums its jobs.
            cost_per_session: None,
            duration_ms: None,
            compactions: None,
            last_context: None,
            owner_unread: None,
            repeated_error_at: None,
            build: Default::default(),
            // Read for the System table alone, by its own query.
            worktree_build_mb: None,
            // What the runner said becomes the row's `reason`, not read here.
            failure: None,
        },
        tier: match row.get::<_, Option<String>>(20)? {
            Some(_) => Some(parsed(row, 20)?),
            None => None,
        },
    })
}

/// A count SQLite holds as a signed integer.
fn count(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<u64>> {
    Ok(row
        .get::<_, Option<i64>>(index)?
        .map(|count| u64::try_from(count).unwrap_or_default()))
}

/// A count as SQLite holds it; one past `i64::MAX` is held at the maximum.
fn stored(count: Option<u64>) -> Option<i64> {
    count.map(|count| i64::try_from(count).unwrap_or(i64::MAX))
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
    pub(crate) fn ran_after(&self, ticket: TicketId, seq: i64) -> Result<bool, StoreError> {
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
    /// A run with no outcome yet, one that lost its claim (`claim_lost`, as
    /// a close request causes), or a `--direct` run that stopped for `yardd`
    /// (`needs_yardd`), neither counts nor breaks the count, and a run
    /// recorded before runs noted their event is taken to precede every event.
    pub(crate) fn errors_in_a_row(&self, ticket: TicketId, seq: i64) -> Result<u32, StoreError> {
        let count = self.conn.query_row(
            "SELECT COUNT(*) FROM runs
             WHERE ticket_id = ?1 AND COALESCE(after_seq, 0) >= ?2 AND outcome = 'error'
               AND id > (SELECT COALESCE(MAX(id), 0) FROM runs
                         WHERE ticket_id = ?1
                           AND outcome NOT IN ('error', 'claim_lost', 'needs_yardd'))",
            params![ticket.0, seq],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// The unfinished job of this kind for the ticket, or a new one, chosen in
    /// one transaction that the caller's live claim fences. `true` means the
    /// job was left behind by an earlier pass. Two conductors can never both
    /// be told to start a job for the same ticket.
    ///
    /// With `blockable`, a ticket an open blocker keeps from starting
    /// anything gets [`StoreError::Blocked`] and nothing reserved, unless its
    /// job of this kind is under way. The blockers are read in the same
    /// transaction, so none can be added between the check and the job.
    pub(crate) fn reserve_job(
        &self,
        held: Held<'_>,
        run: RunId,
        kind: JobKind,
        blockable: bool,
    ) -> Result<(Job, bool), StoreError> {
        self.while_held(held, || {
            self.unfinished_or_new(held.ticket, run, kind, None, blockable)
        })
    }

    /// Reserve only if no placement has arrived since the position was read.
    /// An existing job was recorded before the placement and can be recovered.
    pub(crate) fn reserve_job_at(
        &self,
        held: Held<'_>,
        run: RunId,
        kind: JobKind,
        blockable: bool,
        placements: Option<u32>,
    ) -> Result<Option<(Job, bool)>, StoreError> {
        let Some(read) = placements else {
            return self.reserve_job(held, run, kind, blockable).map(Some);
        };
        self.while_held(held, || {
            if self.placed_since(held.ticket, read)?
                && self.unfinished_job_of(held.ticket, kind, None)?.is_none()
            {
                return Ok(None);
            }
            self.unfinished_or_new(held.ticket, run, kind, None, blockable)
                .map(Some)
        })
    }

    fn unfinished_or_new(
        &self,
        ticket: TicketId,
        run: RunId,
        kind: JobKind,
        node: Option<&str>,
        blockable: bool,
    ) -> Result<(Job, bool), StoreError> {
        let job = self.unfinished_job_of(ticket, kind, node)?;
        // With `node`, only that node's own job counts as under way.
        let under_way = || match (node, &job) {
            (None, _) => self.job_under_way(ticket, Some(kind)),
            (Some(_), Some(job)) => Ok(job.handle.is_some() || self.handoff(job.id)?.is_some()),
            (Some(_), None) => Ok(false),
        };
        if blockable && !self.blocker_allows_pass(ticket)? && !under_way()? {
            let by = self.open_blockers(ticket)?;
            if !by.is_empty() {
                return Err(StoreError::Blocked { ticket, by });
            }
        }
        match job {
            Some(job) => Ok((job, true)),
            None => Ok((self.new_job(run, ticket, kind)?, false)),
        }
    }

    /// [`Store::reserve_job`] for a review whose order was built from a record
    /// holding `placements` `ticket.placed`: `None`, with nothing reserved,
    /// when the ticket has been placed since. So a job newer than a placement
    /// always carries it (t-1773). With `node`, a group's review node, the
    /// job taken up or made is that node's.
    pub(crate) fn reserve_review_job(
        &self,
        held: Held<'_>,
        run: RunId,
        kind: JobKind,
        node: Option<&str>,
        placements: u32,
        blockable: bool,
    ) -> Result<Option<(Job, bool)>, StoreError> {
        self.while_held(held, || {
            if self.placed_since(held.ticket, placements)? {
                return Ok(None);
            }
            let reserved = self.unfinished_or_new(held.ticket, run, kind, node, blockable)?;
            if let Some(node) = node {
                self.set_job_producer(reserved.0.id, node)?;
            }
            Ok(Some(reserved))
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
            usage: Usage::default(),
            model: None,
            family: None,
            provider: None,
            tier: None,
            commit: None,
            started_at,
            ended_at: None,
        })
    }

    /// Record the entry a job is started on: its model, family and
    /// provider, and the tier whose list it was picked from, before the
    /// runner is asked to start it.
    pub fn set_job_model(
        &self,
        job: JobId,
        model: &JobModel,
        tier: Tier,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET model = ?2, family = ?3, provider = ?4, tier = ?5,
                 harness = COALESCE(?6, harness)
             WHERE id = ?1",
            params![
                job.0,
                model.model,
                model.family,
                model.provider,
                tier.to_string(),
                model.harness,
            ],
        )?;
        Ok(())
    }

    /// The family recorded on the ticket's latest build job: a fix job
    /// prefers it.
    pub(crate) fn build_family(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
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
    /// that wrote its change. A job that gave up with nothing changed
    /// (`job.retried`, rule `gave_up`) wrote none. Sorted, each once.
    pub(crate) fn author_families(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT family FROM jobs JOIN runs ON runs.id = jobs.run_id
             WHERE runs.ticket_id = ?1 AND kind IN (?2, ?3) AND family IS NOT NULL
               AND jobs.id NOT IN (
                   SELECT json_extract(payload, '$.job') FROM events
                   WHERE ticket_id = ?1 AND name = 'job.retried'
                     AND json_extract(payload, '$.rule') = 'gave_up')
             ORDER BY family",
        )?;
        let build = text(&JobKind::Build)?;
        let fix = text(&JobKind::Fix)?;
        let families = statement
            .query_map(params![ticket.0, build, fix], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(families)
    }

    /// The families recorded on the ticket's plan jobs: a plan verify may
    /// not run on one of them but at its list's last entry (models.md
    /// section 3). Sorted, each once.
    pub(crate) fn planner_families(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT family FROM jobs JOIN runs ON runs.id = jobs.run_id
             WHERE runs.ticket_id = ?1 AND kind = ?2 AND family IS NOT NULL
             ORDER BY family",
        )?;
        let plan = text(&JobKind::Plan)?;
        let families = statement
            .query_map(params![ticket.0, plan], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(families)
    }

    /// Record the commit a check or build is started on, before the runner
    /// is asked to start it.
    pub fn set_job_commit(&self, job: JobId, commit: &CommitSha) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET commit_sha = ?2 WHERE id = ?1",
            params![job.0, commit.0],
        )?;
        Ok(())
    }

    /// Record the host a job is started on, before the runner is asked to
    /// start it (t-1221).
    pub fn set_job_host(&self, job: JobId, host: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET host = ?2 WHERE id = ?1",
            params![job.0, host],
        )?;
        Ok(())
    }

    /// Record the findings a verify job is started with, before the runner
    /// is asked to start it (t-1529). A retry retains the first input list.
    pub(crate) fn set_job_sent(
        &self,
        job: JobId,
        findings: &[FindingId],
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET sent_findings = ?2 WHERE id = ?1 AND sent_findings IS NULL",
            params![job.0, serde_json::to_string(findings)?],
        )?;
        Ok(())
    }

    /// The findings recorded by [`Store::set_job_sent`]; none for a job that
    /// is no verify, or from before they were recorded.
    pub(crate) fn job_sent(&self, job: JobId) -> Result<Option<Vec<FindingId>>, StoreError> {
        let sent: Option<String> = self.conn.query_row(
            "SELECT sent_findings FROM jobs WHERE id = ?1",
            params![job.0],
            |row| row.get(0),
        )?;
        Ok(sent.map(|ids| serde_json::from_str(&ids)).transpose()?)
    }

    /// Take no verdict from `job` from now on: `Store::end_job_with_form`
    /// refuses one, across a restart too. One it already recorded stands
    /// (t-1537).
    pub(crate) fn close_verdict(&self, job: JobId) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE jobs SET verdict_closed = 1 WHERE id = ?1", [job.0])?;
        Ok(())
    }

    /// Whether [`Store::close_verdict`] was called for `job`.
    pub(super) fn verdict_closed(&self, job: JobId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT verdict_closed FROM jobs WHERE id = ?1",
            [job.0],
            |row| row.get(0),
        )?)
    }

    /// Record the runner's name for a job it has started.
    pub fn set_job_handle(&self, job: JobId, handle: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET handle = ?2 WHERE id = ?1",
            params![job.0, handle],
        )?;
        Ok(())
    }

    /// Record the pipeline node a model job runs, when its kind alone does
    /// not name it: a check repair (`repair`) or a merge repair (`merge`).
    /// `yard job end` checks the job's form against that node's.
    pub fn set_job_node(&self, job: JobId, node: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET node = ?2 WHERE id = ?1",
            params![job.0, node],
        )?;
        Ok(())
    }

    /// The pipeline node recorded for a job by [`Store::set_job_node`].
    pub fn job_node(&self, job: JobId) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT node FROM jobs WHERE id = ?1",
            params![job.0],
            |row| row.get(0),
        )?)
    }

    /// Record the name of the `job` node the conductor sent `job` for, when
    /// it is dispatched. The first name stays: a pass that finds the job
    /// still running after a restart on a changed config is not sending it
    /// again.
    pub fn set_job_producer(&self, job: JobId, node: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE jobs SET producer = COALESCE(producer, ?2) WHERE id = ?1",
            params![job.0, node],
        )?;
        Ok(())
    }

    /// The node recorded by [`Store::set_job_producer`]; none for a job from
    /// before it was recorded.
    pub fn job_producer(&self, job: JobId) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT producer FROM jobs WHERE id = ?1",
            params![job.0],
            |row| row.get(0),
        )?)
    }

    /// The ticket's newest job of `kind` that has not ended, from any run.
    pub fn unfinished_job(
        &self,
        ticket: TicketId,
        kind: JobKind,
    ) -> Result<Option<Job>, StoreError> {
        self.unfinished_job_of(ticket, kind, None)
    }

    /// [`Store::unfinished_job`] without the jobs another `node` produced.
    pub fn unfinished_job_of(
        &self,
        ticket: TicketId,
        kind: JobKind,
        node: Option<&str>,
    ) -> Result<Option<Job>, StoreError> {
        let job = self
            .conn
            .query_row(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM jobs JOIN runs ON runs.id = jobs.run_id
                     WHERE runs.ticket_id = ?1 AND kind = ?2 AND state IS NULL
                       AND (?3 IS NULL OR producer IS NULL OR producer = ?3)
                     ORDER BY jobs.id DESC LIMIT 1"
                ),
                params![ticket.0, text(&kind)?, node],
                job_from,
            )
            .optional()?;
        Ok(job)
    }

    /// Job `id`, its ticket and the host it runs on: the host recorded when
    /// it was started, else its run's (a host check keeps its lane's run).
    pub fn job_placed(&self, id: JobId) -> Result<Option<(Job, TicketId, String)>, StoreError> {
        let placed = self
            .conn
            .query_row(
                &format!(
                    "SELECT {JOB_COLUMNS}, runs.ticket_id, COALESCE(jobs.host, runs.host) FROM jobs
                     JOIN runs ON runs.id = jobs.run_id WHERE jobs.id = ?1"
                ),
                [id.0],
                |row| {
                    let width = row.as_ref().column_count();
                    Ok((
                        job_from(row)?,
                        TicketId(row.get(width - 2)?),
                        row.get::<_, String>(width - 1)?,
                    ))
                },
            )
            .optional()?;
        Ok(placed)
    }

    /// The running job named by `key`, only when it belongs to `ticket`.
    pub(crate) fn running_job_named(
        &self,
        ticket: TicketId,
        key: &str,
    ) -> Result<Option<Job>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM jobs JOIN runs ON runs.id = jobs.run_id
                      WHERE jobs.key = ?1 AND runs.ticket_id = ?2 AND jobs.state IS NULL"
                ),
                params![key, ticket.0],
                job_from,
            )
            .optional()?)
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

    /// How many jobs that have not ended started before `before`.
    pub(crate) fn jobs_running_since(&self, before: Timestamp) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE state IS NULL AND started_at < ?1",
            [before.0],
            |row| row.get(0),
        )?)
    }

    /// How many started jobs a deploy's drain waits for (worker.md section
    /// 9a): the review worker's jobs too, on every host. A row with no handle
    /// is queued, a helper belongs to a role's activation, which goes on, and
    /// a check runs on through the restart; the drain waits for none of them.
    pub(crate) fn jobs_a_drain_waits_for(&self) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM jobs
             WHERE state IS NULL AND handle IS NOT NULL AND kind NOT IN (?1, ?2)",
            [text(&JobKind::Helper)?, text(&JobKind::Check)?],
            |row| row.get(0),
        )?)
    }

    /// Append the event `event` makes for `job` of `ticket` unless the job
    /// ended before `since`: a job still running, or one that ended at or
    /// after `since`, gets it. The read and the write are one transaction, so
    /// no job ends between them (it joins the caller's, when there is one). Returns whether it appended.
    pub(crate) fn append_unless_ended_before(
        &self,
        ticket: TicketId,
        job: JobId,
        since: Timestamp,
        event: impl FnOnce() -> Result<(String, Value), StoreError>,
    ) -> Result<bool, StoreError> {
        let tx = self.join()?;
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
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(append)
    }

    /// Record how a job ended, with no usage beyond `tokens` known.
    pub fn finish_job(
        &self,
        job: JobId,
        state: JobState,
        log: &str,
        tokens: Option<u64>,
    ) -> Result<(), StoreError> {
        self.finish_job_using(job, state, log, tokens, &Usage::default())
    }

    /// Record how a job ended and what it used. The harness is the one
    /// `usage` names, else the one recorded at the pick, else, for a job
    /// with a model, `unknown`: a model job never ends with no harness. A
    /// failed job's `reason` is named by [`Store::failure_reason`]; one that
    /// succeeded has none.
    pub fn finish_job_using(
        &self,
        job: JobId,
        state: JobState,
        log: &str,
        tokens: Option<u64>,
        usage: &Usage,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let reason = match state {
                JobState::Succeeded => None,
                JobState::Failed => Some(self.failure_reason(job, log, usage)?),
            };
            self.conn.execute(
                "UPDATE jobs SET state = ?2, log = ?3, tokens = ?4, ended_at = ?5,
                     input_tokens = ?6, output_tokens = ?7, cache_read_tokens = ?8,
                     cache_write_tokens = ?9, cost_usd = ?10, cost_estimated = ?11,
                     session_id = ?12,
                     harness = COALESCE(?13, harness,
                         CASE WHEN model IS NOT NULL THEN 'unknown' END),
                     harness_version = ?14,
                     model_reported = ?15, retries = ?16, sends_refused = ?17,
                     cost_source = ?18, worktree_build_mb = ?19, reason = ?20
                 WHERE id = ?1",
                params![
                    job.0,
                    text(&state)?,
                    log,
                    stored(tokens),
                    self.now().0,
                    stored(usage.input_tokens),
                    stored(usage.output_tokens),
                    stored(usage.cache_read_tokens),
                    stored(usage.cache_write_tokens),
                    usage.cost_usd,
                    usage.cost_estimated,
                    usage.session_id,
                    usage.harness,
                    usage.harness_version,
                    usage.model_reported,
                    usage.retries,
                    usage.sends_refused,
                    usage.cost_source(),
                    usage.worktree_build_mb,
                    reason,
                ],
            )?;
            // A check's measures go on the build that held its slot, under the
            // job's key (repos.md section 6).
            if usage.build != Default::default() {
                let key: String =
                    self.conn
                        .query_row("SELECT key FROM jobs WHERE id = ?1", [job.0], |row| {
                            row.get(0)
                        })?;
                self.note_build_measure(&key, &usage.build)?;
            }
            // A run stored while the job ran holds what the job row knew then:
            // the session and harness are known only now.
            self.conn.execute(
                "UPDATE session_runs
                 SET session_id = COALESCE(session_id, ?2), harness = COALESCE(harness, ?3)
                 WHERE job = (SELECT key FROM jobs WHERE id = ?1)",
                params![job.0, usage.session_id, usage.harness],
            )?;
            // `job:<id>:ended` and `ticket:<id>:job_ended` fire here
            // (roles.md section 2a).
            self.fire_on_job_end(job)
        })
    }

    /// Why `job`, ending failed with `log` and `usage`, failed: the short
    /// value `jobs.reason` holds (`docs/design/pipeline.md`, "Why a job
    /// failed"). The job-end form decides when the job sent one: its outcome,
    /// or `blocked: <kind>`. Else how the runner says its harness ended
    /// (`timeout`, `exit <n>`, `signal`, `lost`, `cut`, `stopped`, or a
    /// `blocked: <kind>` read from its text), else what yardd's own end of it
    /// says (`lost`, `stopped`, `discarded`, `not started`), else
    /// `no_result`: the harness ended well with no result yard reads.
    pub(crate) fn failure_reason(
        &self,
        job: JobId,
        log: &str,
        usage: &Usage,
    ) -> Result<String, StoreError> {
        if let Some(handoff) = self.handoff(job)? {
            return Ok(match handoff.outcome.as_str() {
                "blocked" => match handoff.form["blocked"]["kind"].as_str() {
                    Some(kind) => format!("blocked: {kind}"),
                    None => "blocked".to_string(),
                },
                outcome => outcome.to_string(),
            });
        }
        if let Some(failure) = &usage.failure {
            return Ok(failure.clone());
        }
        let ended = [
            ("lost", "lost"),
            ("stopped", "stopped"),
            ("discarded", "discarded"),
            (NOT_STARTED.trim_end_matches([':', ' ']), "not started"),
        ];
        let by_yardd = ended.into_iter().find(|(start, _)| log.starts_with(start));
        Ok(by_yardd
            .map_or("no_result", |(_, reason)| reason)
            .to_string())
    }

    /// Record that `job` of `ticket` ended, in the next transaction fenced by
    /// a claim on `ticket`: the one that writes what the job led to, its done
    /// event, review, verify or park. The job's row and that outcome commit
    /// together, so a pass that dies between them leaves the job unfinished
    /// and the next pass adopts it rather than starting another. A later call
    /// replaces an end not yet written.
    pub(crate) fn end_job_with_next_write(
        &self,
        ticket: TicketId,
        job: JobId,
        state: JobState,
        log: &str,
        (tokens, usage): (Option<u64>, Usage),
    ) {
        let log = log.to_string();
        let end = JobEnd {
            ticket,
            job,
            state,
            log,
            tokens,
            usage,
        };
        self.ending.borrow_mut().end = Some(end);
    }

    /// Hold an event for the next write fenced by `ticket`'s claim: it is
    /// appended in that transaction, ahead of that write's own events and
    /// with the job end [`Store::end_job_with_next_write`] left. A job's
    /// outcome and its end then land together whatever else the pass records
    /// about the job.
    pub(crate) fn append_with_next_write(&self, ticket: TicketId, name: &str, payload: &Value) {
        let event = (ticket, name.to_string(), payload.clone());
        self.ending.borrow_mut().events.push(event);
    }

    /// The payload of the first event named `name` held for `ticket` and not
    /// yet written by [`Store::append_with_next_write`].
    pub(crate) fn held_event(&self, ticket: TicketId, name: &str) -> Option<Value> {
        let pending = self.ending.borrow();
        let held = pending.events.iter();
        let mut held = held.filter(|(held, event, _)| *held == ticket && event == name);
        held.next().map(|(_, _, payload)| payload.clone())
    }

    /// Drop a job end, and events held with it, not yet written. The job
    /// stays unfinished, for the next pass to adopt. A pass calls this as it
    /// ends.
    pub(crate) fn forget_job_end(&self) {
        self.ending.take();
    }

    /// Append the events held for `ticket` by [`Store::append_with_next_write`],
    /// inside the caller's transaction. They stay held until
    /// [`Store::drop_held_events`] says the transaction committed.
    pub(super) fn write_held_events(&self, ticket: TicketId) -> Result<(), StoreError> {
        let events: Vec<_> = self
            .ending
            .borrow()
            .events
            .iter()
            .filter(|(held, _, _)| *held == ticket)
            .cloned()
            .collect();
        for (_, name, payload) in events {
            self.append_event(ticket, &name, &payload)?;
        }
        Ok(())
    }

    /// Forget the events held for `ticket`: they were written.
    pub(super) fn drop_held_events(&self, ticket: TicketId) {
        self.ending
            .borrow_mut()
            .events
            .retain(|(held, _, _)| *held != ticket);
    }

    /// Write the job end waiting for `ticket`, if any, inside the caller's
    /// transaction. `true` when one was written.
    pub(super) fn write_job_end(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let mut pending = self.ending.borrow_mut();
        let Some(end) = pending.end.as_ref().filter(|end| end.ticket == ticket) else {
            return Ok(false);
        };
        if !pending.written {
            self.finish_job_using(end.job, end.state, &end.log, end.tokens, &end.usage)?;
            pending.written = true;
        }
        Ok(true)
    }

    /// Write the job end waiting for `ticket` now, inside the held write in
    /// progress, ahead of a write that refuses while the job runs (a move of
    /// its placement). It is still written once, and rolls back with the
    /// write.
    pub(crate) fn write_job_end_now(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.write_job_end(ticket).map(drop)
    }

    /// [`Store::finish_job`] and the append of one event, in one transaction
    /// that the caller's live claim fences: both are written, or neither.
    pub(crate) fn finish_job_held(
        &self,
        held: Held<'_>,
        job: JobId,
        (state, log, tokens, usage): (JobState, &str, Option<u64>, &Usage),
        (name, payload): (&str, &serde_json::Value),
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            self.finish_job_using(job, state, log, tokens, usage)?;
            self.append_event(held.ticket, name, payload)?;
            Ok(())
        })
    }

    /// The ids of `ticket`'s jobs a `job.stopped` names: `yard job stop`
    /// or a close stopped each, whether or not it has ended since.
    pub(crate) fn stopped_job_ids(&self, ticket: TicketId) -> Result<Vec<JobId>, StoreError> {
        Ok(self
            .events_named(ticket, &["job.stopped"])?
            .iter()
            .filter_map(|row| row.payload["job"].as_i64().map(JobId))
            .collect())
    }

    /// The checks a placement ended (`check.superseded`).
    pub fn superseded_checks(&self, ticket: TicketId) -> Result<Vec<JobId>, StoreError> {
        Ok(self
            .events_named(ticket, &["check.superseded"])?
            .iter()
            .filter_map(|row| row.payload["job"].as_i64().map(JobId))
            .collect())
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

    /// `ticket`'s jobs that ran and ended with no session run stored: its
    /// checks, and a model job from before the session log. One that never
    /// started ran nothing and is left out.
    pub(crate) fn jobs_without_session(&self, ticket: TicketId) -> Result<Vec<Job>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT job FROM session_runs WHERE ticket = ?1")?;
        let logged = statement
            .query_map([ticket.0], |row| row.get(0))?
            .collect::<Result<std::collections::HashSet<String>, _>>()?;
        Ok(self
            .jobs(ticket)?
            .into_iter()
            .filter(|job| job.started() && !logged.contains(&job.key))
            .collect())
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

        use crate::values::clock::SystemClock;

        let path = crate::store::testing::temp_path("runs-stop.db");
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
    fn a_drain_waits_for_started_jobs_and_reviews_but_no_check_helper_or_queued_job() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let waits = || store.jobs_a_drain_waits_for().unwrap();
        let mut started = Vec::new();
        for (n, kind) in [JobKind::Build, JobKind::Review].into_iter().enumerate() {
            let job = store.new_job(run, id, kind).unwrap();
            assert_eq!(waits(), n as i64, "a queued {kind} job");
            store.set_job_handle(job.id, &job.key).unwrap();
            assert_eq!(waits(), n as i64 + 1, "a started {kind} job");
            started.push(job.id);
        }
        let helper = store.new_caller_helper("chief", "a-model").unwrap();
        store.set_job_handle(helper.id, "helper-1").unwrap();
        assert_eq!(waits(), 2, "a role's helper");
        let check = store.new_job(run, id, JobKind::Check).unwrap();
        store.set_job_handle(check.id, &check.key).unwrap();
        assert_eq!(waits(), 2, "a check runs on through the deploy");
        for (n, job) in started.into_iter().enumerate() {
            store
                .finish_job(job, JobState::Succeeded, "logs/job.log", None)
                .unwrap();
            assert_eq!(waits(), 1 - n as i64);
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
            .reserve_job(held("lane-a"), run, JobKind::Build, true)
            .unwrap();
        assert!(!left_behind);
        let again = store
            .reserve_job(held("lane-a"), run, JobKind::Build, true)
            .unwrap();
        assert_eq!(again, (first.clone(), true));

        // The lease runs out and another lane takes the ticket: the first lane
        // is refused, and the second is handed the job already there.
        clock.advance(lease * 2);
        store.claim(id, "lane-b", lease).unwrap();
        let lost = store.reserve_job(held("lane-a"), run, JobKind::Build, true);
        assert!(matches!(lost, Err(StoreError::ClaimLost { .. })));
        let taken = store
            .reserve_job(held("lane-b"), run, JobKind::Build, true)
            .unwrap();
        assert_eq!(taken, (first, true));
        assert_eq!(store.jobs(id).unwrap().len(), 1);
    }

    #[test]
    fn placement_and_job_reservation_are_ordered() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let lease = Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        let (job, _) = store
            .reserve_job_at(held, run, JobKind::Build, true, Some(0))
            .unwrap()
            .unwrap();
        store
            .append_event(id, "ticket.placed", &serde_json::json!({"node":"build"}))
            .unwrap();
        let recovered = store
            .reserve_job_at(held, run, JobKind::Build, true, Some(0))
            .unwrap()
            .unwrap();
        assert_eq!(recovered, (job, true));
        assert!(
            store
                .reserve_job_at(held, run, JobKind::Check, true, Some(0))
                .unwrap()
                .is_none()
        );
        assert_eq!(store.jobs(id).unwrap().len(), 1);
    }

    /// t-1094: a failed job keeps why in `jobs.reason`: its form's outcome
    /// or blocked kind when it ended by form, else how the runner says its
    /// harness ended, else what yardd's own end says. One that succeeded
    /// keeps none.
    #[test]
    fn a_failed_job_records_its_reason_and_a_succeeded_one_none() {
        let (store, _) = store();
        let unstarted = format!("{NOT_STARTED}yardd restarted");
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let ended = |state, log: &str, failure: Option<&str>, form: Option<(&str, Value)>| {
            let job = store.new_job(run, id, JobKind::Build).unwrap().id;
            if let Some((outcome, form)) = form {
                store
                    .insert_handoff(job, id, "build", outcome, &form)
                    .unwrap();
            }
            let usage = Usage {
                failure: failure.map(String::from),
                ..Usage::default()
            };
            store
                .finish_job_using(job, state, log, None, &usage)
                .unwrap();
            store
                .conn
                .query_row("SELECT reason FROM jobs WHERE id = ?1", [job.0], |row| {
                    row.get::<_, Option<String>>(0)
                })
                .unwrap()
        };
        let failed = |log, failure, form| ended(JobState::Failed, log, failure, form);
        let blocked = serde_json::json!({"blocked": {"kind": "environment"}});
        // The form decides, over how the harness ended.
        assert_eq!(
            failed("log", Some("timeout"), Some(("blocked", blocked))).as_deref(),
            Some("blocked: environment")
        );
        let asked = serde_json::json!({"question": "which?"});
        assert_eq!(
            failed("log", None, Some(("question", asked))).as_deref(),
            Some("question")
        );
        assert_eq!(
            failed("log", Some("timeout"), None).as_deref(),
            Some("timeout")
        );
        assert_eq!(
            failed("log", Some("exit 1"), None).as_deref(),
            Some("exit 1")
        );
        assert_eq!(failed(LOST_UNREAD, None, None).as_deref(), Some("lost"));
        assert_eq!(
            failed("stopped: by the owner", None, None).as_deref(),
            Some("stopped")
        );
        assert_eq!(
            failed(&unstarted, None, None).as_deref(),
            Some("not started")
        );
        assert_eq!(failed("log", None, None).as_deref(), Some("no_result"));
        assert_eq!(
            ended(JobState::Succeeded, "log", Some("exit 1"), None),
            None
        );
    }

    #[test]
    fn a_job_keeps_every_count_and_the_cost_its_record_gives() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let all = Usage {
            input_tokens: Some(144),
            output_tokens: Some(51_142),
            cache_read_tokens: Some(9_050_561),
            cache_write_tokens: Some(173_988),
            cost_usd: Some(4.23),
            cost_estimated: Some(false),
            session_id: Some("4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647".to_string()),
            harness: Some("claude".to_string()),
            harness_version: Some("2.1.337".to_string()),
            model_reported: Some("claude-haiku-5-5".to_string()),
            retries: Some(1),
            ..Usage::default()
        };
        let some = Usage {
            input_tokens: Some(3),
            output_tokens: Some(4),
            ..Usage::default()
        };
        for usage in [all.clone(), some.clone()] {
            let job = store.new_job(run, id, JobKind::Build).unwrap().id;
            let tokens = Some(usage.input_tokens.unwrap() + usage.output_tokens.unwrap());
            store
                .finish_job_using(job, JobState::Succeeded, "log", tokens, &usage)
                .unwrap();
        }
        let jobs = store.jobs(id).unwrap();
        assert_eq!(jobs[0].usage, all);
        assert_eq!(jobs[0].tokens, Some(51_286));
        // What the record lacked is unknown, not 0.
        assert_eq!(jobs[1].usage, some);
        assert_eq!(jobs[1].usage.cache_read_tokens, None);
        assert_eq!(jobs[1].usage.cost_usd, None);
        assert_eq!(jobs[1].usage.cost_estimated, None);
        assert_eq!(jobs[1].usage.session_id, None);
        assert_eq!(jobs[1].usage.retries, None);
    }

    #[test]
    fn a_tickets_spend_sums_what_its_jobs_gave_and_counts_the_jobs_behind_it() {
        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let full = Usage {
            input_tokens: Some(144),
            output_tokens: Some(51_142),
            cache_read_tokens: Some(9_050_561),
            cache_write_tokens: Some(173_988),
            cost_usd: Some(4.0),
            cost_estimated: Some(true),
            ..Usage::default()
        };
        let bare = Usage {
            input_tokens: Some(6),
            output_tokens: Some(8),
            ..Usage::default()
        };
        for usage in [full, bare] {
            let job = store.new_job(run, id, JobKind::Review).unwrap().id;
            store
                .finish_job_using(job, JobState::Succeeded, "log", Some(1), &usage)
                .unwrap();
        }
        // A check is not counted; a job still running is, and gave nothing yet.
        let check = store.new_job(run, id, JobKind::Check).unwrap().id;
        store
            .finish_job(check, JobState::Failed, "log", None)
            .unwrap();
        store.new_job(run, id, JobKind::Fix).unwrap();

        let spent = Spent::of(&store.jobs(id).unwrap());
        assert_eq!(spent.jobs, 3);
        // The review with no cost is missing it; the running fix is not.
        assert_eq!(spent.no_cost_jobs, 1);
        assert_eq!((spent.cost_usd, spent.cost_jobs), (4.0, 1));
        assert_eq!(spent.estimated_usd, 4.0);
        let sums: Vec<_> = spent
            .tokens
            .iter()
            .map(|t| (t.kind, t.total, t.jobs))
            .collect();
        assert_eq!(
            sums,
            [
                ("input", 150, 2),
                ("output", 51_150, 2),
                ("cache_read", 9_050_561, 1),
                ("cache_write", 173_988, 1)
            ]
        );
        assert_eq!(
            spent.line(),
            "$4.00 (1 of 3 jobs), $4.00 estimated; tokens: input 150 (2 of 3 jobs), \
             output 51150 (2 of 3 jobs), cache read 9050561 (1 of 3 jobs), \
             cache write 173988 (1 of 3 jobs)"
        );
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
                .set_job_model(job, &JobModel::of("some/model", family), Tier::Normal)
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
                usage: Usage::default(),
                model: None,
                provider: None,
                tier: None,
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
