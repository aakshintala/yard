//! What `yardd` reads to schedule passes: the claims a holder has, what a
//! ticket has spent, and the backup copy.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Held, Store, StoreError};
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::types::{JobId, TicketId, Tier, Timestamp};

/// What a ticket has spent so far: tokens (input plus output) over all its
/// jobs, wall clock over all its finished conductor passes, in milliseconds,
/// and cost.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Spend {
    pub(crate) tokens: i64,
    pub(crate) wall_ms: i64,
    /// The cost of its jobs, estimated or not, in USD. `None` when a model
    /// job (any but a check), ended or not, has no cost, so the sum would
    /// leave it out.
    pub(crate) cost_usd: Option<f64>,
    /// How much of `cost_usd` is the runner's estimate. A cost whose record
    /// lacks the flag counts as estimated: it is not known to be exact.
    pub(crate) estimated_usd: f64,
}

/// The ended jobs of one step and runner that recorded no cost: all of
/// them, and how many of those ended before `cost_source` was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub(crate) struct Costless {
    pub(crate) count: i64,
    pub(crate) before_source: i64,
}

/// [`Costless`] jobs by step, then runner.
pub(crate) type CostlessJobs =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, Costless>>;

/// What a ticket's model jobs cost, as the spend brake counts it
/// (`docs/design/models.md`, section 3): each job's recorded cost, and a
/// started job with none at [`JobCostMedians::of`] its step and tier.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct BrakeSpend {
    /// The tokens the jobs reported, input plus output.
    pub(crate) tokens: i64,
    /// Recorded and estimated cost, in USD.
    pub(crate) cost_usd: f64,
    /// The part of `cost_usd` the runner itself estimated. A cost whose
    /// record lacks the flag counts as estimated: it is not known to be exact.
    pub(crate) runner_estimated_usd: f64,
    /// The jobs with no cost counted at a median.
    pub(crate) estimated_jobs: i64,
    /// The jobs with no cost and no median to take, counted as $0.
    pub(crate) zero_jobs: i64,
}

/// The upper median cost of a repo's jobs that recorded one, by step and the
/// tier recorded on the job, and by step across tiers.
#[derive(Debug, Clone, Default)]
pub(crate) struct JobCostMedians {
    by_tier: HashMap<(String, String), f64>,
    by_step: HashMap<String, f64>,
}

impl JobCostMedians {
    fn from_rows(rows: &CostRows) -> Self {
        let mut by_tier: HashMap<(String, String), Vec<f64>> = HashMap::new();
        let mut by_step: HashMap<String, Vec<f64>> = HashMap::new();
        for row in rows.iter() {
            let Some(cost) = row.cost_usd else { continue };
            by_step.entry(row.kind.clone()).or_default().push(cost);
            if let Some(tier) = &row.tier {
                let key = (row.kind.clone(), tier.clone());
                by_tier.entry(key).or_default().push(cost);
            }
        }
        JobCostMedians {
            by_tier: by_tier
                .into_iter()
                .map(|(k, v)| (k, upper_median(v)))
                .collect(),
            by_step: by_step
                .into_iter()
                .map(|(k, v)| (k, upper_median(v)))
                .collect(),
        }
    }

    /// What a job of `kind` run under `tier` with no cost counts as: the
    /// median of its step and tier, else of its step across tiers, else
    /// `None`, which counts as $0.
    pub(crate) fn of(&self, kind: &str, tier: Option<&str>) -> Option<f64> {
        tier.and_then(|tier| self.by_tier.get(&(kind.to_string(), tier.to_string())))
            .or_else(|| self.by_step.get(kind))
            .copied()
    }
}

/// A repo's job cost medians, and what each of its merged tickets spent.
#[derive(Debug, Clone, Default)]
pub struct RepoSpends {
    pub(crate) medians: JobCostMedians,
    pub(crate) merged: Vec<MergedSpend>,
}

/// What one merged ticket spent, and its effective tier
/// ([`Store::effective_tier`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct MergedSpend {
    pub(crate) tier: Tier,
    pub(crate) spend: BrakeSpend,
}

/// The columns a ticket's effective tier is read from: its set tier and the
/// tier of its latest `tier.raised`, if any.
const TIER_COLUMNS: &str = "tickets.tier, (SELECT json_extract(events.payload, '$.to')
     FROM events WHERE events.ticket_id = tickets.id AND events.name = 'tier.raised'
     ORDER BY events.seq DESC LIMIT 1)";

/// The effective tier from [`TIER_COLUMNS`] at `index`: the set tier, or the
/// raise when that is higher, as [`crate::conductor::Facts::tier`] reads it.
fn effective_tier(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Tier> {
    let set: Tier = super::parsed(row, index)?;
    let raised: Option<String> = row.get(index + 1)?;
    let raised: Option<Tier> = match raised {
        Some(_) => Some(super::parsed(row, index + 1)?),
        None => None,
    };
    Ok(raised.map_or(set, |raised| raised.max(set)))
}

/// One model job as the brake reads it.
struct CostRow {
    ticket: i64,
    kind: String,
    tier: Option<String>,
    tokens: Option<i64>,
    cost_usd: Option<f64>,
    runner_estimated: bool,
    started: bool,
    started_at: i64,
}

fn upper_median(mut values: Vec<f64>) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    values[values.len() / 2]
}

/// A query's cost rows. Read them through [`CostRows::iter`], which tests
/// count, so a scan of all of them for each ticket shows.
struct CostRows(Vec<CostRow>);

impl CostRows {
    fn iter(&self) -> impl Iterator<Item = &CostRow> {
        self.0.iter().inspect(|_| {
            #[cfg(test)]
            ROWS_VISITED.with(|visited| visited.set(visited.get() + 1));
        })
    }
}

#[cfg(test)]
thread_local! {
    /// How many cost rows this thread has visited.
    static ROWS_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Fold a ticket's rows into what it spent. A job never started (no handle)
/// spent nothing.
fn brake_spend<'a>(
    rows: impl Iterator<Item = &'a CostRow>,
    medians: &JobCostMedians,
) -> BrakeSpend {
    let mut spend = BrakeSpend::default();
    for row in rows {
        spend.tokens += row.tokens.unwrap_or(0);
        match row.cost_usd {
            Some(cost) => {
                spend.cost_usd += cost;
                if row.runner_estimated {
                    spend.runner_estimated_usd += cost;
                }
            }
            None if row.started => match medians.of(&row.kind, row.tier.as_deref()) {
                Some(median) => {
                    spend.cost_usd += median;
                    spend.estimated_jobs += 1;
                }
                None => spend.zero_jobs += 1,
            },
            None => {}
        }
    }
    spend
}

/// A repo's main turning red or green, as `yardd` read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MainChange {
    /// `owner/name`.
    pub(crate) repo: String,
    pub(crate) red: bool,
    pub(crate) at: Timestamp,
}

/// A job that has not ended: its key, kind and handle, when one was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnfinishedJob {
    pub(crate) ticket: TicketId,
    pub key: String,
    pub(crate) kind: JobKind,
    pub(crate) handle: Option<String>,
    /// Ordered from the review worker (its row carries the launch's nonce),
    /// which holds the job, not this host. Where the job runs, never a grant.
    pub(crate) to_review_worker: bool,
}

const SPEND: &str = "
    (SELECT COALESCE(SUM(jobs.tokens), 0) FROM jobs
     JOIN runs ON runs.id = jobs.run_id WHERE runs.ticket_id = tickets.id),
    (SELECT COALESCE(SUM(runs.ended_at - runs.started_at), 0) FROM runs
     WHERE runs.ticket_id = tickets.id AND runs.ended_at IS NOT NULL),
    (SELECT COALESCE(SUM(jobs.cost_usd), 0.0) FROM jobs
     JOIN runs ON runs.id = jobs.run_id WHERE runs.ticket_id = tickets.id),
    (SELECT COALESCE(SUM(jobs.cost_usd), 0.0) FROM jobs
     JOIN runs ON runs.id = jobs.run_id
     WHERE runs.ticket_id = tickets.id AND COALESCE(jobs.cost_estimated, 1) = 1),
    (SELECT COUNT(*) FROM jobs JOIN runs ON runs.id = jobs.run_id
     WHERE runs.ticket_id = tickets.id AND jobs.kind != 'check'
       AND jobs.cost_usd IS NULL
       AND NOT (jobs.state IS NULL AND jobs.handle IS NULL))";

fn spend_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<Spend> {
    let uncosted: i64 = row.get(4)?;
    Ok(Spend {
        tokens: row.get(0)?,
        wall_ms: row.get(1)?,
        cost_usd: (uncosted == 0).then(|| row.get(2)).transpose()?,
        estimated_usd: row.get(3)?,
    })
}

impl Store {
    /// The tickets `holder` has a live claim on, oldest first.
    pub fn held_by(&self, holder: &str) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket_id FROM claims WHERE holder = ?1 AND expires_at > ?2
             ORDER BY ticket_id",
        )?;
        let held = statement
            .query_map(params![holder, self.now().0], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(held)
    }

    /// The tickets `holder` has a claim row on, a lapsed lease included: a job
    /// that died leaves its row until the claim is released, which is how the
    /// watch finds a ticket whose job died.
    #[cfg(test)]
    pub(crate) fn claimed_by(&self, holder: &str) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT ticket_id FROM claims WHERE holder = ?1 ORDER BY ticket_id")?;
        let held = statement
            .query_map(params![holder], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<_, _>>()?;
        Ok(held)
    }

    /// What one ticket has spent.
    #[cfg(test)]
    pub(crate) fn spend(&self, ticket: TicketId) -> Result<Spend, StoreError> {
        let spend = self.conn.query_row(
            &format!("SELECT {SPEND} FROM tickets WHERE id = ?1"),
            [ticket.0],
            spend_from,
        );
        match spend {
            Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::NoTicket(ticket)),
            other => Ok(other?),
        }
    }

    /// The model jobs (any but a check) of the tickets `filter` picks, a
    /// clause on `tickets` with one parameter.
    fn cost_rows(&self, filter: &str, value: &dyn rusqlite::ToSql) -> Result<CostRows, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT tickets.id, jobs.kind, jobs.tier, jobs.tokens, jobs.cost_usd,
                    COALESCE(jobs.cost_estimated, 1) = 1, jobs.handle IS NOT NULL,
                    jobs.started_at
             FROM jobs JOIN runs ON runs.id = jobs.run_id
             JOIN tickets ON tickets.id = runs.ticket_id
             WHERE {filter} AND jobs.kind != 'check'"
        ))?;
        let rows = statement
            .query_map(params![value], |row| {
                Ok(CostRow {
                    ticket: row.get(0)?,
                    kind: row.get(1)?,
                    tier: row.get(2)?,
                    tokens: row.get(3)?,
                    cost_usd: row.get(4)?,
                    runner_estimated: row.get(5)?,
                    started: row.get(6)?,
                    started_at: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(CostRows(rows))
    }

    /// The upper median cost of `repo`'s jobs by step and tier, and what
    /// each of its merged tickets spent by [`BrakeSpend`], with its effective
    /// tier ([`Store::effective_tier`]).
    pub(crate) fn repo_spends(&self, repo: &str) -> Result<RepoSpends, StoreError> {
        let rows = self.cost_rows("tickets.repo = ?1", &repo)?;
        let medians = JobCostMedians::from_rows(&rows);
        let mut merged = self.conn.prepare(&format!(
            "SELECT id, {TIER_COLUMNS}
             FROM tickets WHERE repo = ?1 AND EXISTS (
                 SELECT 1 FROM events
                 WHERE events.ticket_id = tickets.id AND events.name = 'merge.done')"
        ))?;
        let merged: Vec<(i64, Tier)> = merged
            .query_map(params![repo], |row| {
                Ok((row.get(0)?, effective_tier(row, 1)?))
            })?
            .collect::<Result<_, _>>()?;
        // Grouped once: a scan of every row for each merged ticket grows with
        // the product of the two.
        let mut of_ticket: std::collections::HashMap<i64, Vec<&CostRow>> = Default::default();
        for row in rows.iter() {
            of_ticket.entry(row.ticket).or_default().push(row);
        }
        let merged = merged
            .into_iter()
            .map(|(id, tier)| {
                let own = of_ticket.get(&id).into_iter().flatten().copied();
                MergedSpend {
                    tier,
                    spend: brake_spend(own, &medians),
                }
            })
            .collect();
        Ok(RepoSpends { medians, merged })
    }

    /// The ticket's effective tier: the tier a role set, or the conductor's
    /// latest raise when that is higher. The spend brake compares a ticket
    /// with the merged tickets of its tier.
    pub fn effective_tier(&self, ticket: TicketId) -> Result<Tier, StoreError> {
        let tier = self.conn.query_row(
            &format!("SELECT {TIER_COLUMNS} FROM tickets WHERE id = ?1"),
            params![ticket.0],
            |row| effective_tier(row, 0),
        )?;
        Ok(tier)
    }

    /// What `ticket` spent by [`BrakeSpend`], its jobs with no cost counted
    /// at `medians`; with `until`, only the jobs started by then (the cost
    /// at a stop that recorded none).
    pub(crate) fn brake_spend(
        &self,
        ticket: TicketId,
        medians: &JobCostMedians,
        until: Option<Timestamp>,
    ) -> Result<BrakeSpend, StoreError> {
        let rows = self.cost_rows("tickets.id = ?1", &ticket.0)?;
        let by = until.map_or(i64::MAX, |at| at.0);
        Ok(brake_spend(
            rows.iter().filter(|row| row.started_at <= by),
            medians,
        ))
    }

    /// How many ended jobs that started recorded no cost, by step (job
    /// kind), then by runner: the harness on the job's row, `unknown` when
    /// it has none. The spend brake counts such a job at a median, and as $0
    /// when its step has no job with a cost, so this is the blind spot made
    /// visible. A job ended before `cost_source` existed is counted too, and
    /// apart in `before_source`. Checks and jobs whose reason or log explicitly
    /// says they never started are excluded. An unknown start is still counted.
    pub(crate) fn jobs_without_cost(&self) -> Result<CostlessJobs, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT jobs.kind, COALESCE(jobs.harness, 'unknown'), COUNT(*),
                    SUM(jobs.cost_source IS NULL)
             FROM jobs
             WHERE jobs.kind != ?1 AND jobs.state IS NOT NULL
               AND jobs.cost_usd IS NULL
               AND jobs.reason IS NOT 'not started'
               AND (jobs.log IS NULL OR substr(jobs.log, 1, length(?2)) != ?2)
             GROUP BY 1, 2",
        )?;
        let check = super::text(&JobKind::Check)?;
        let mut counts = CostlessJobs::new();
        let rows = statement.query_map(rusqlite::params![check, super::NOT_STARTED], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                Costless {
                    count: row.get(2)?,
                    before_source: row.get(3)?,
                },
            ))
        })?;
        for row in rows {
            let (step, runner, costless) = row?;
            counts.entry(step).or_default().insert(runner, costless);
        }
        Ok(counts)
    }

    /// How many started jobs with no cost, ended or running, the brake counts
    /// as $0, by step: those whose repo has no costed job of their step to
    /// take a median from. Unlike [`Store::jobs_without_cost`], a job counted
    /// at a median is left out.
    pub(crate) fn jobs_at_zero(
        &self,
    ) -> Result<std::collections::BTreeMap<String, i64>, StoreError> {
        let check = super::text(&JobKind::Check)?;
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT tickets.repo FROM jobs
             JOIN runs ON runs.id = jobs.run_id
             JOIN tickets ON tickets.id = runs.ticket_id
             WHERE jobs.kind != ?1 AND jobs.handle IS NOT NULL AND jobs.cost_usd IS NULL",
        )?;
        let repos: Vec<String> = statement
            .query_map([check], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut counts = std::collections::BTreeMap::new();
        for repo in repos {
            let rows = self.cost_rows("tickets.repo = ?1", &repo)?;
            let medians = JobCostMedians::from_rows(&rows);
            for row in rows.iter().filter(|r| r.started && r.cost_usd.is_none()) {
                if medians.of(&row.kind, row.tier.as_deref()).is_none() {
                    *counts.entry(row.kind.clone()).or_insert(0) += 1;
                }
            }
        }
        Ok(counts)
    }

    /// What each merged ticket of `repo` spent: every ticket in it whose
    /// record has `merge.done`.
    pub fn merged_spends(&self, repo: &str) -> Result<Vec<Spend>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {SPEND} FROM tickets WHERE repo = ?1 AND EXISTS (
                 SELECT 1 FROM events
                 WHERE events.ticket_id = tickets.id AND events.name = 'merge.done')"
        ))?;
        let spends = statement
            .query_map([repo], spend_from)?
            .collect::<Result<_, _>>()?;
        Ok(spends)
    }

    /// The jobs started by runs on `host` that have not ended, oldest first.
    pub fn unfinished_jobs_on(&self, host: &str) -> Result<Vec<UnfinishedJob>, StoreError> {
        self.unfinished_where("runs.host = ?1", [host])
    }

    /// The jobs placed on `host` that have not ended, oldest first: the host
    /// each job was started on, else its run's (a host check keeps its
    /// lane's run).
    pub(crate) fn unfinished_jobs_placed_on(
        &self,
        host: &str,
    ) -> Result<Vec<UnfinishedJob>, StoreError> {
        self.unfinished_where("1 = 1", [])?
            .into_iter()
            .try_fold(Vec::new(), |mut jobs, job| {
                if self.job_host(&job.key)?.as_deref() == Some(host) {
                    jobs.push(job);
                }
                Ok(jobs)
            })
    }

    /// The jobs sent to the review worker that have not ended, whichever
    /// host's run started them, oldest first.
    pub(crate) fn unfinished_review_jobs(&self) -> Result<Vec<UnfinishedJob>, StoreError> {
        self.unfinished_where("jobs.review_nonce IS NOT NULL", [])
    }

    fn unfinished_where(
        &self,
        filter: &str,
        bound: impl rusqlite::Params,
    ) -> Result<Vec<UnfinishedJob>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT runs.ticket_id, jobs.key, jobs.kind, jobs.handle,
                    jobs.review_nonce IS NOT NULL FROM jobs
             JOIN runs ON runs.id = jobs.run_id
             WHERE {filter} AND jobs.state IS NULL ORDER BY jobs.id"
        ))?;
        let rows: Vec<(i64, String, String, Option<String>, bool)> = statement
            .query_map(bound, |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut jobs = Vec::new();
        for (ticket, key, kind, handle, to_review_worker) in rows {
            let kind = serde_json::from_value(serde_json::Value::String(kind))?;
            jobs.push(UnfinishedJob {
                ticket: TicketId(ticket),
                key,
                kind,
                handle,
                to_review_worker,
            });
        }
        Ok(jobs)
    }

    /// Whether `holder` has a live claim on the ticket.
    pub(crate) fn holds_claim(&self, ticket: TicketId, holder: &str) -> Result<bool, StoreError> {
        let held = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM claims
             WHERE ticket_id = ?1 AND holder = ?2 AND expires_at > ?3)",
            params![ticket.0, holder, self.now().0],
            |row| row.get(0),
        )?;
        Ok(held)
    }

    /// End the unfinished job under `key` as failed with `log`, for a job the
    /// runner was never asked to start. It ends as the conductor ends a job,
    /// through [`Store::finish_job`], fenced by the caller's live claim: with
    /// no live claim this fails with [`StoreError::ClaimLost`] and changes
    /// nothing. A key with no unfinished job is left as it is.
    pub fn end_unstarted_job(
        &self,
        held: Held<'_>,
        key: &str,
        log: &str,
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            self.end_unstarted(key, log, None, &Usage::default())
        })
    }

    /// End the unfinished job under `key` as [`Store::end_unstarted_job`]
    /// does, with no claim to fence it. For yardd only, on a job no pass will
    /// end: at its start, before it serves anything, and on a ticket it has
    /// just stopped, which no pass runs until a release. `tokens` and `usage`
    /// are what the job's record gave before it was stopped.
    pub fn end_job_unfenced(
        &self,
        key: &str,
        log: &str,
        (tokens, usage): (Option<u64>, Usage),
    ) -> Result<(), StoreError> {
        self.end_unstarted(key, log, tokens, &usage)
    }

    fn end_unstarted(
        &self,
        key: &str,
        log: &str,
        tokens: Option<u64>,
        usage: &Usage,
    ) -> Result<(), StoreError> {
        let job = self
            .conn
            .query_row(
                "SELECT id FROM jobs WHERE key = ?1 AND state IS NULL",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(job) = job {
            self.finish_job_using(JobId(job), JobState::Failed, log, tokens, usage)?;
        }
        Ok(())
    }

    /// Write a consistent copy of the database to `path` with `VACUUM INTO`.
    /// A plain copy of a WAL database can be torn. Fails when `path` exists.
    pub(crate) fn backup_into(&self, path: &Path) -> Result<(), StoreError> {
        self.conn
            .execute("VACUUM INTO ?1", [path.to_string_lossy()])?;
        Ok(())
    }

    /// Record that `repo`'s main reads `red` or green now, when that differs
    /// from its last record; a repo with no record counts as green. Returns
    /// whether it wrote one.
    pub fn record_main(&self, repo: &str, red: bool) -> Result<bool, StoreError> {
        let state = if red { "red" } else { "green" };
        let written = self.conn.execute(
            "INSERT INTO main_states (repo, state, at)
             SELECT ?1, ?2, ?3
             WHERE ?2 != COALESCE(
                 (SELECT state FROM main_states WHERE repo = ?1 ORDER BY seq DESC LIMIT 1),
                 'green')",
            params![repo, state, self.now().0],
        )?;
        Ok(written == 1)
    }

    /// Keep what a red main's failed checks read as, or forget it with
    /// `None`, for the brief to name (parks.md section 1).
    pub(crate) fn set_main_failed(
        &self,
        repo: &str,
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        match detail {
            Some(detail) => self.conn.execute(
                "INSERT INTO main_failed (repo, detail) VALUES (?1, ?2)
                 ON CONFLICT (repo) DO UPDATE SET detail = excluded.detail",
                params![repo, detail],
            )?,
            None => self
                .conn
                .execute("DELETE FROM main_failed WHERE repo = ?1", [repo])?,
        };
        Ok(())
    }

    /// The failed checks last read for red main `repo`.
    pub(crate) fn main_failed(&self, repo: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT detail FROM main_failed WHERE repo = ?1",
                [repo],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether main was recorded red at `at`; before its first record it is green.
    pub(crate) fn main_red_at(&self, repo: &str, at: Timestamp) -> Result<bool, StoreError> {
        let state: Option<String> = self.conn.query_row(
            "SELECT state FROM main_states WHERE repo = ?1 AND at <= ?2 ORDER BY at DESC, seq DESC LIMIT 1",
            params![repo, at.0],
            |row| row.get(0),
        ).optional()?;
        Ok(state.as_deref() == Some("red"))
    }

    /// Every change of a main from `since` on, oldest first.
    pub(crate) fn main_changes_since(
        &self,
        since: Timestamp,
    ) -> Result<Vec<MainChange>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT repo, state, at FROM main_states WHERE at >= ?1 ORDER BY seq")?;
        let rows = statement.query_map([since.0], |row| {
            let state: String = row.get(1)?;
            Ok(MainChange {
                repo: row.get(0)?,
                red: state == "red",
                at: Timestamp(row.get(2)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::ports::job_runner::Usage;
    use crate::store::testing::{store, ticket};
    use crate::types::Timestamp;

    const LEASE: Duration = Duration::from_secs(60);

    #[test]
    fn a_claim_is_not_held_once_its_lease_has_expired() {
        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        store.claim(id, "lane-a", LEASE).unwrap();
        clock.advance(LEASE - Duration::from_millis(1));
        assert!(store.holds_claim(id, "lane-a").unwrap());

        // No one else has taken it: the expired row is still there.
        clock.advance(Duration::from_millis(1));
        assert!(!store.holds_claim(id, "lane-a").unwrap());
    }

    #[test]
    fn main_changes_are_recorded_once_each_and_survive_a_reopen() {
        let dir = crate::testing::temp_path("mains");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        assert!(
            !store.record_main("o/a", false).unwrap(),
            "green with no record"
        );
        assert!(store.record_main("o/a", true).unwrap());
        assert!(!store.record_main("o/a", true).unwrap());
        clock.advance(Duration::from_secs(1));
        assert!(store.record_main("o/b", true).unwrap());
        drop(store);

        let store = Store::open(&path, clock.clone()).unwrap();
        assert!(
            !store.record_main("o/a", true).unwrap(),
            "still red after a reopen"
        );
        clock.advance(Duration::from_secs(1));
        assert!(store.record_main("o/a", false).unwrap());
        let change = |repo: &str, red, at| MainChange {
            repo: repo.to_string(),
            red,
            at: Timestamp(at),
        };
        assert_eq!(
            store.main_changes_since(Timestamp(0)).unwrap(),
            [
                change("o/a", true, 1_000),
                change("o/b", true, 2_000),
                change("o/a", false, 3_000)
            ]
        );
        assert_eq!(store.main_changes_since(Timestamp(2_000)).unwrap().len(), 2);
        assert!(store.conn.execute("DELETE FROM main_states", []).is_err());
        assert!(
            store
                .conn
                .execute("UPDATE main_states SET state = 'green'", [])
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn held_by_lists_only_the_holders_live_claims() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let c = ticket(&store, "c", &[]).id;
        store.claim(a, "run@h", LEASE).unwrap();
        store.claim(b, "other", LEASE).unwrap();
        store.claim(c, "run@h", Duration::from_secs(1)).unwrap();
        clock.advance(Duration::from_secs(2));
        assert_eq!(store.held_by("run@h").unwrap(), [a]);
    }

    #[test]
    fn claimed_by_keeps_a_lapsed_lease() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        store.claim(a, "run@h", Duration::from_secs(1)).unwrap();
        clock.advance(Duration::from_secs(2));
        assert_eq!(store.held_by("run@h").unwrap(), []);
        assert_eq!(store.claimed_by("run@h").unwrap(), [a]);
    }

    #[test]
    fn spend_sums_job_tokens_and_finished_pass_time() {
        let (store, clock) = store();
        let t = ticket(&store, "t", &[]).id;
        let merged = ticket(&store, "m", &[]).id;
        for id in [t, merged] {
            let run = store.start_run(id, "h").unwrap();
            let job = store.new_job(run, id, JobKind::Build).unwrap();
            store
                .finish_job(job.id, JobState::Succeeded, "log", Some(100))
                .unwrap();
            clock.advance(Duration::from_secs(3));
            store.end_run(run, "wait").unwrap();
        }
        let open = store.start_run(t, "h").unwrap();
        store.new_job(open, t, JobKind::Check).unwrap();
        store
            .append_event(merged, "merge.done", &json!({"pr": 1, "commit": "m1"}))
            .unwrap();

        // A job with tokens and no cost leaves the cost unknown.
        let want = Spend {
            tokens: 100,
            wall_ms: 3_000,
            cost_usd: None,
            estimated_usd: 0.0,
        };
        assert_eq!(store.spend(t).unwrap(), want);
        assert_eq!(store.merged_spends("example/widgets").unwrap(), [want]);
        assert!(matches!(
            store.spend(TicketId(99)),
            Err(StoreError::NoTicket(_))
        ));
    }

    #[test]
    fn spend_has_a_cost_once_every_job_with_tokens_has_one() {
        let (store, _) = store();
        let t = ticket(&store, "t", &[]).id;
        let run = store.start_run(t, "h").unwrap();
        let end = |cost_usd, cost_estimated| {
            let job = store.new_job(run, t, JobKind::Build).unwrap();
            let usage = Usage {
                cost_usd,
                cost_estimated,
                ..Usage::default()
            };
            store
                .finish_job_using(job.id, JobState::Succeeded, "log", Some(10), &usage)
                .unwrap();
        };
        end(Some(3.0), Some(false));
        end(Some(1.0), Some(true));
        // A check records no tokens and does not stand in the way.
        store.new_job(run, t, JobKind::Check).unwrap();
        let spend = store.spend(t).unwrap();
        assert_eq!(spend.tokens, 20);
        assert_eq!(spend.cost_usd, Some(4.0));
        assert_eq!(spend.estimated_usd, 1.0);

        end(None, None);
        assert_eq!(store.spend(t).unwrap().cost_usd, None);
    }

    /// A check job that ends with the measures its runner read puts them on
    /// the build that held its slot, each run's peak apart (repos.md
    /// section 6).
    #[test]
    fn a_check_that_ends_with_measures_puts_them_on_its_build() {
        let (store, clock) = store();
        let t = ticket(&store, "t", &[]).id;
        let run = store.start_run(t, "h").unwrap();
        let job = store.new_job(run, t, JobKind::Check).unwrap();
        let key: String = store
            .conn
            .query_row("SELECT key FROM jobs WHERE id = ?1", [job.id.0], |row| {
                row.get(0)
            })
            .unwrap();
        store
            .keep_slot_hold(&crate::store::SlotHold {
                key,
                host: "h".to_string(),
                ticket: Some(t.0),
                repo: "example/widgets".to_string(),
                slot: 1,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: None,
                claim_by_ms: None,
                guard_pid: None,
                started_ms: None,
            })
            .unwrap();
        clock.advance(std::time::Duration::from_secs(60));
        let usage = Usage {
            build: crate::ports::job_runner::BuildMeasure {
                peak_mem_mb: Some(1024),
                rerun_peak_mem_mb: Some(2048),
                base_peak_mem_mb: Some(3072),
                run_ms: Some(120_000),
                base_ms: Some(60_000),
                test_peak_mem_mb: Some(5000),
                test_disk_mb: Some(900),
            },
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Failed, "log", None, &usage)
            .unwrap();

        let figures = store.repo_host_builds(&Default::default()).unwrap();
        assert_eq!(
            figures[0].check_ms,
            Some(crate::store::Pair {
                mid: 120_000,
                high: 120_000
            })
        );
        assert_eq!(
            figures[0].base_ms,
            Some(crate::store::Pair {
                mid: 60_000,
                high: 60_000
            })
        );
        // Three runs, three builds: 1, 2 and 3 GB.
        assert_eq!(
            figures[0].peak_mem_mb,
            Some(crate::store::Pair {
                mid: 2048,
                high: 3072
            })
        );
        // The test slot's own peak and checkout size are kept with it.
        assert_eq!(
            figures[0].test_peak_mem_mb,
            Some(crate::store::Pair {
                mid: 5000,
                high: 5000
            })
        );
        assert_eq!(
            figures[0].test_disk_mb,
            Some(crate::store::Pair {
                mid: 900,
                high: 900
            })
        );
    }

    #[test]
    fn a_cost_with_no_estimated_flag_counts_as_estimated() {
        let (store, _) = store();
        let t = ticket(&store, "t", &[]).id;
        let run = store.start_run(t, "h").unwrap();
        let job = store.new_job(run, t, JobKind::Build).unwrap();
        let usage = Usage {
            cost_usd: Some(4.0),
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", None, &usage)
            .unwrap();
        let spend = store.spend(t).unwrap();
        assert_eq!(spend.cost_usd, Some(4.0));
        assert_eq!(spend.estimated_usd, 4.0);
    }

    #[test]
    fn a_model_job_that_ended_with_no_cost_leaves_the_cost_unknown_with_or_without_tokens() {
        let (store, _) = store();
        let t = ticket(&store, "t", &[]).id;
        let run = store.start_run(t, "h").unwrap();
        let job = store.new_job(run, t, JobKind::Build).unwrap();
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", None, &Usage::default())
            .unwrap();
        assert_eq!(store.spend(t).unwrap().cost_usd, None);
    }

    #[test]
    fn merged_spends_leaves_out_a_ticket_that_never_merged() {
        let (store, _) = store();
        let spent = |id: TicketId, tokens: u64| {
            let run = store.start_run(id, "h").unwrap();
            let job = store.new_job(run, id, JobKind::Build).unwrap();
            store
                .finish_job(job.id, JobState::Succeeded, "log", Some(tokens))
                .unwrap();
            store.end_run(run, "wait").unwrap();
        };
        let merged = ticket(&store, "merged", &[]).id;
        spent(merged, 100);
        store
            .append_event(merged, "merge.done", &json!({"pr": 1, "commit": "m1"}))
            .unwrap();
        let open = ticket(&store, "open", &[]).id;
        spent(open, 301);
        store
            .append_event(open, "spend.stopped", &json!({"median_tokens": 100}))
            .unwrap();

        let tokens: Vec<i64> = store
            .merged_spends("example/widgets")
            .unwrap()
            .iter()
            .map(|spend| spend.tokens)
            .collect();
        assert_eq!(tokens, [100]);
    }

    #[test]
    fn a_backup_that_does_not_read_whole_fails_its_check() {
        let dir = crate::testing::TempDir::new("backup", "check");
        let (store, _) = store();
        let copy = dir.join("copy.db");
        store.backup_into(&copy).unwrap();
        assert_eq!(crate::store::check_backup(&copy), Ok(()));
        // Cut short, the copy no longer reads.
        let bytes = std::fs::read(&copy).unwrap();
        std::fs::write(&copy, &bytes[..bytes.len() / 2]).unwrap();
        assert!(crate::store::check_backup(&copy).is_err());
        let garbage = dir.join("garbage.db");
        std::fs::write(&garbage, "not a database at all, padded out to a page").unwrap();
        assert!(crate::store::check_backup(&garbage).is_err());
    }

    #[test]
    fn backup_into_writes_a_database_that_opens() {
        let dir = crate::testing::temp_path("backup");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (store, _) = store();
        ticket(&store, "kept", &[]);
        let copy = dir.join("copy.db");
        store.backup_into(&copy).unwrap();
        assert!(store.backup_into(&copy).is_err());
        let clock = Arc::new(FakeClock::new(Timestamp(0)));
        let opened = Store::open(&copy, clock).unwrap();
        assert_eq!(opened.list_tickets().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repos_spends_visit_each_cost_row_a_fixed_number_of_times() {
        let (store, _) = store();
        for n in 0..5 {
            let id = ticket(&store, &format!("merged {n}"), &[]).id;
            let run = store.start_run(id, "h").unwrap();
            let job = store.new_job(run, id, JobKind::Build).unwrap();
            store
                .finish_job(job.id, JobState::Succeeded, "log", Some(100))
                .unwrap();
            store.end_run(run, "wait").unwrap();
            store
                .append_event(id, "merge.done", &json!({"pr": 1, "commit": "m"}))
                .unwrap();
        }
        ROWS_VISITED.with(|visited| visited.set(0));
        let spends = store.repo_spends("example/widgets").unwrap();
        assert_eq!(spends.merged.len(), 5);
        // Once for the medians and once to group them by ticket.
        assert_eq!(ROWS_VISITED.with(std::cell::Cell::get), 10);
    }
}
