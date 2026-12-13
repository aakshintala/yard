//! The loop that moves one ticket: derive the position, run that step, append
//! what happened, derive again.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::describe;
use super::event::{Event, Listed, Skipped};
use super::evidence;
use super::fix_quotes;
use super::measure::measure;
use super::pipeline::{Node, Pipeline, Session};
use super::position::{
    CheckFailed, Facts, LOST_CHECKS, MergeRepair, MergeResolved, Position, REPAIRED_MERGE_FAILED,
    Repaired, Shape, environment_seen, failed_checks, next_step, place, spec_gap_seen, stuck_seen,
};
use super::review_gate::{self, Act, ReviewGate};
use super::step::{Outcome, ParkReason, ParkReport, Step, Wait};
use crate::config::{Docs, EnvironmentHint, MergeMeasure, touches_deep};
use crate::dispatcher::{PLACED, UNPARKED, placed};
use crate::ports::PortError;
use crate::ports::git::{Git, Located, MergeMain, Resolution, Start, Worktree};
use crate::ports::github::{
    BaseCi, Check, CheckState, FailedLog, GitHub, IssueClose, Mergeable, OpenPr, PrRead,
    PrSnapshot, PrState, PrWait, Rerun, Reruns, ReviewStatus, Squash,
};
use crate::ports::job_runner::live::unusable as no_entry;
use crate::ports::job_runner::{
    Blocked, BlockedKind, CheckEnd, CheckFailure, Description, Diagnosis, JobHandle, JobKind,
    JobOutput, JobResult, JobRunner, JobSpec, JobState, LaneJob, MergeConflict, QuotaView, Usage,
};
use crate::store::LaneSession;
use crate::store::reviewer_forms;
use crate::store::{
    Causes, DecisionKind, EventRow, FLAKY_TITLE, Finding, Held, Job, NewPost, NewTicket, OWNER,
    PostKind, ReceiptKey, ReviewKind, Store, StoreError, Ticket, TicketKind, Verdict, WIP_FAILED,
    WIP_SAVED, command_hash,
};
use crate::types::{
    CommitSha, FindingId, JobId, LockWatch, PrNumber, RunId, TicketId, Tier, Timestamp,
};
use serde_json::json;

mod merge_readback;
mod strays;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The name this conductor claims tickets under. One per lane.
    pub holder: String,
    /// The host this conductor runs on.
    pub host: String,
    /// How long a claim lasts without renewal. Renewed at every step.
    pub lease: Duration,
    /// Where the per-ticket pass locks are kept on this host.
    pub passes: PathBuf,
    /// The repo's deep path prefixes. A diff under one raises the review tier.
    pub deep_paths: Vec<String>,
    /// How long a PR at the pushed head may wait with no check started on it
    /// before the ticket parks as `ci_missing`.
    pub ci_start: Duration,
    /// The checks every head gets: one GitHub lists no check for is pending.
    pub required_checks: Vec<String>,
    /// The repo's `main_checks`: the failed checks on a red main that a
    /// head may wait out (order.md section 4). Empty: all of them.
    pub main_checks: Vec<String>,
    /// When a wait that lasts reaches the role that can act.
    pub waits: crate::config::Waits,
    /// The repo's `environment_hints`, added to the `seen` of a park whose
    /// text they match.
    pub environment_hints: Vec<EnvironmentHint>,
    /// The repo's docs, named in each job's brief.
    pub docs: Docs,
    /// The repo's measure of a merge resolution: past it the reviews run
    /// again in full.
    pub merge: MergeMeasure,
    /// The limit messages a failed job is matched against, and how long a
    /// provider that refused one stays out.
    pub quota: crate::config::Quota,
    /// How many days a passed check's receipt answers a check of the same
    /// tree on this host; 0 uses none (pipeline.md section 5).
    pub receipt_days: u32,
    /// The repo's `merge_check`: a command the merge step runs on the
    /// pushed head merged with main before it merges. `None`: none runs.
    pub merge_check: Option<String>,
    /// The repo's `migrations`: set, a merge of main renumbers the
    /// branch's migrations that collide with main's. `None`: none is.
    pub migrations: Option<crate::ports::git::Migrations>,
    /// How long the repo's merge lock lasts without renewal; renewed at a
    /// third of it. Taken only when `merge_check` is set (t-473).
    pub merge_lock_lease: Duration,
    /// The repo's `[pull_requests]`: whether PRs open as drafts, with which
    /// labels, and the checks a draft's head is judged against (move.md,
    /// Amendment 2026-12-12, F9).
    pub pull_requests: crate::config::PullRequests,
    /// The repo's `check_timeout_secs`, named in a park on a check killed
    /// at it.
    pub check_timeout: Duration,
    /// The repo's pipelines, one per ticket kind (`[repos.<name>]
    /// pipeline`). Default: the built-in `default` for every kind.
    pub pipelines: super::pipeline_load::RepoPipelines,
    /// The repo's `pr.md` (descriptions.md, section 7): the PR body's shape.
    pub pr_template: crate::templates::PrTemplate,
    /// The briefs this repo's jobs read (repos.md, "A repo's own briefs"),
    /// for the job-facing text the conductor adds to a brief.
    pub briefs: crate::briefs::Briefs,
    /// `[tickets] title_max`: the longest title yardd files, and past which
    /// the question pass's note names a ticket's title as too long.
    pub title_max: usize,
    /// `dispatch_stop_after`: jobs of one step in a row that fail on this
    /// host before any model turn, with the same error, before the step
    /// stops dispatching here (models.md, amendment 2026-12-11).
    pub dispatch_stop_after: u32,
    /// The repo's `failed_test_pattern`, with which main's failed CI logs
    /// are read for the known failing tests a brief names. `None`: the
    /// libtest line.
    pub failed_test_pattern: Option<crate::ports::github::TestPatterns>,
    /// The repo's `second_review`, as the merge step reads it: `None` when
    /// it sets none (move.md, "A second review for named paths").
    pub second_review: Option<crate::config::SecondReviewGate>,
}

pub struct Conductor<'a> {
    pub store: &'a Store,
    pub github: &'a dyn GitHub,
    pub jobs: &'a dyn JobRunner,
    pub git: &'a dyn Git,
    /// What the pass began with.
    pub config: Config,
    /// The conductor's settings as they are in force now, when a reload can
    /// change them during the pass; `None` where `config` is all there is.
    #[allow(clippy::type_complexity)]
    pub fresh: Option<&'a dyn Fn() -> std::rc::Rc<Config>>,
}

impl Conductor<'_> {
    /// The ticket's shape, on its repo's pipeline for its kind.
    fn shape(&self, ticket: &Ticket) -> Shape {
        Shape::from(ticket).on(self.config.pipelines.for_kind(ticket.kind))
    }
}

/// How one pass of the conductor over a ticket ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    /// The rounds that started in this pass and must be reported to the
    /// roles: every round from round 4 on.
    pub alerts: Vec<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConductorError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
    #[error("event {seq} ({name}) cannot be read: {source}")]
    BadEvent {
        seq: i64,
        name: String,
        source: serde_json::Error,
    },
    #[error("the record puts the ticket at a step that needs {0}, and has none")]
    Missing(&'static str),
    #[error("a pass over ticket {0} is already running on this host")]
    PassRunning(TicketId),
    #[error("pass lock {path}: {source}")]
    PassLock {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the pass panicked: {0}")]
    Panicked(String),
    #[error("the output of a failed job at {path} cannot be read: {source}")]
    JobOutput {
        path: String,
        source: std::io::Error,
    },
    #[error("the report at {path} cannot be read: {source}")]
    Report {
        path: String,
        source: std::io::Error,
    },
    #[error("ticket {ticket} is placed on {placed}, not {host}: a lapsed claim does not move it")]
    PlacedElsewhere {
        ticket: TicketId,
        placed: String,
        host: String,
    },
    /// The next job's result comes only through `yard job end`, which this
    /// runner's jobs cannot run: no job was started and nothing recorded,
    /// so `yardd` goes on from this step (D-474-1).
    #[error("{ticket} is at {step}, which needs yardd: start yardd and it goes on from here")]
    NeedsYardd { ticket: TicketId, step: Step },
}

impl ConductorError {
    /// The pass lost its claim on the ticket: a close request drops it, or
    /// another holder took it. Reported by the store, or by the build gate
    /// before a queued start.
    pub fn claim_lost(&self) -> bool {
        matches!(
            self,
            ConductorError::Store(StoreError::ClaimLost { .. })
                | ConductorError::Port(PortError::ClaimLost { .. })
        )
    }
}

/// The outcome a pass's run is stored with: the report's, `claim_lost` when
/// the pass lost its claim, which is not the pass failing and counts toward
/// no error streak, else `error`.
pub fn run_outcome(result: &Result<Report, ConductorError>) -> &'static str {
    match result {
        Ok(report) => report.outcome.name(),
        Err(error) if error.claim_lost() => "claim_lost",
        Err(ConductorError::NeedsYardd { .. }) => "needs_yardd",
        Err(_) => "error",
    }
}

/// The reason a close's own stop of a job records.
pub const CLOSE_STOP: &str = "ticket closed";

/// The whole of what yard posts to GitHub for a ticket closed with no merge:
/// the PR-close comment and the resolution note (descriptions.md, amendment 2).
pub const CLOSED_WITHOUT_MERGE: &str = "Closed without a merge.";

/// Why a step did not finish: a park or a wait is an outcome, an error is not.
enum Halt {
    Park(ParkReport),
    /// Park, with the park already recorded by the step.
    Parked(ParkReport),
    /// Wait at this step on this.
    Wait(Step, Wait),
    Error(ConductorError),
}

impl<E: Into<ConductorError>> From<E> for Halt {
    fn from(error: E) -> Halt {
        Halt::Error(error.into())
    }
}

/// How long a merge lock is kept when the merge's outcome is unknown and
/// no park recorded it.
const KEPT_UNKNOWN: Duration = Duration::from_secs(24 * 60 * 60);

/// A repo's merge lock, held by this pass from before the merge check until
/// the merge call returns or fails (contracts.md, the merge step; t-473).
/// Its keeper renews the lease from the take until the drop, whatever the
/// pass is doing, so a slow git, job or GitHub call never lets it run out
/// under a live holder. Dropping it releases the lock, on every way out of
/// the step; a pass that dies leaves it to its lease.
struct MergeLock<'a> {
    store: &'a Store,
    repo: &'a str,
    ticket: TicketId,
    holder: &'a str,
    lease: Duration,
    keeper: Option<crate::store::MergeLockKeeper>,
    /// Set when the merge's outcome is unknown and could not be recorded:
    /// the drop leaves the lock to its lease, so no other ticket merges first.
    keep_to_lease: std::cell::Cell<bool>,
}

impl MergeLock<'_> {
    /// Leave the lock to its lease when dropped (t-565).
    fn keep_to_lease(&self) {
        self.keep_to_lease.set(true);
    }

    /// Renew the lease. False when it ran out, another ticket took it, or
    /// the keeper could not renew it for a lease (then the lock may run out
    /// during the merge call, so the pass does not make it).
    fn renew(&self) -> Result<bool, StoreError> {
        if self.keeper.as_ref().is_some_and(|keeper| keeper.lost()) {
            return Ok(false);
        }
        let now = self.store.now();
        let renewed =
            self.store
                .renew_merge_lock(self.repo, self.ticket, self.holder, self.lease)?;
        if renewed && let Some(keeper) = &self.keeper {
            keeper.watch().extend(now.plus(self.lease));
        }
        Ok(renewed)
    }
}

impl MergeLock<'_> {
    /// The keeper's watch: lost once it cannot keep the lock, with the end
    /// of the lease last written. A lock with no keeper (a store in memory)
    /// is never lost and its lease never ends.
    fn watch(&self) -> Arc<LockWatch> {
        self.keeper
            .as_ref()
            .map(|keeper| keeper.watch())
            .unwrap_or_else(LockWatch::unbounded)
    }
}

impl Drop for MergeLock<'_> {
    fn drop(&mut self) {
        // The keeper stops first, so no renewal follows the release.
        drop(self.keeper.take());
        if self.keep_to_lease.get() {
            // The outcome is unknown and unrecorded: the lock is not
            // released but kept for a day, for a role to look at (t-565).
            match self
                .store
                .renew_merge_lock(self.repo, self.ticket, self.holder, KEPT_UNKNOWN)
            {
                Ok(true) => {}
                other => eprintln!(
                    "yardd: keeping {}'s merge lock on {}: {other:?}",
                    self.ticket, self.repo
                ),
            }
            return;
        }
        if let Err(error) = self
            .store
            .release_merge_lock(self.repo, self.ticket, self.holder)
        {
            eprintln!(
                "yardd: releasing {}'s merge lock on {}: {error}; its lease ends it",
                self.ticket, self.repo
            );
        }
    }
}

/// The wait for a repo's merge lock that `holder` holds: a hold, retried at
/// a third of the lease, never a refusal.
/// The files whose part of a `git diff` differs between `before` and
/// `after`, by the `diff --git` header of each part.
fn diff_files_changed(before: &str, after: &str) -> Vec<String> {
    fn parts(diff: &str) -> std::collections::BTreeMap<String, String> {
        let mut parts: std::collections::BTreeMap<String, String> = Default::default();
        let mut at: Option<String> = None;
        for line in diff.lines() {
            if let Some(header) = line.strip_prefix("diff --git ") {
                let path = header.rsplit_once(" b/").map_or(header, |(_, path)| path);
                at = Some(path.to_string());
            }
            if let Some(path) = &at {
                let part = parts.entry(path.clone()).or_default();
                part.push_str(line);
                part.push('\n');
            }
        }
        parts
    }
    let (before, after) = (parts(before), parts(after));
    let mut files: Vec<String> = after
        .iter()
        .filter(|(path, part)| before.get(*path) != Some(*part))
        .map(|(path, _)| path.clone())
        .collect();
    files.extend(
        before
            .keys()
            .filter(|path| !after.contains_key(*path))
            .cloned(),
    );
    files.sort();
    files
}

fn merge_lock_wait(repo: &str, holder: TicketId, lease: Duration) -> Halt {
    let held_by = crate::ports::HeldBy::MergeLock {
        repo: repo.to_string(),
        holder,
    };
    Halt::Wait(Step::Merge, Wait::Held(lease / 3, held_by))
}

/// The wait a rate limit from `port` is: GitHub's, which can be an outage,
/// or `yardd`'s own hold of the call.
fn limited(port: &str, wait: Duration, held_by: crate::ports::HeldBy) -> Wait {
    match port {
        "github" => Wait::RateLimited(wait),
        _ => Wait::Held(wait, held_by),
    }
}

/// The sighting of a required check queued on `head` that times the wait on
/// it now, as [`Conductor`]'s queue clock reads `rows`: the last
/// `ci.queued_seen` for that head with no `ci.queued_gone` for it after,
/// recorded since the last record that began a wait on checks. A step of the
/// ticket's own after the sighting (a review, a rerun, a merge of main) ends
/// the stretch even where no pass saw the check leave the queue: a check
/// queued after it is a new wait, timed from its own first sighting.
pub fn queue_sighting<'a>(rows: &'a [EventRow], head: &str) -> Option<&'a EventRow> {
    let begun = rows
        .iter()
        .rev()
        .find(|row| begins_checks_wait(&row.name))
        .map_or(0, |row| row.seq);
    rows.iter()
        .rev()
        .find(|row| {
            matches!(row.name.as_str(), QUEUED_SEEN | QUEUED_GONE)
                && row.payload["head"].as_str() == Some(head)
        })
        .filter(|row| row.name == QUEUED_SEEN && row.seq > begun)
}

/// Whether the wait on the checks of the ticket's pushed head is a check
/// queued, by the sighting [`queue_sighting`] gives: `ci_queued`, not `ci`
/// (`docs/design/worker.md`, section 6b).
pub fn checks_queued(rows: &[EventRow]) -> bool {
    let events: Vec<Event> = rows
        .iter()
        .filter_map(|row| Event::from_row(row).ok())
        .collect();
    Facts::fold(&events)
        .pushed
        .is_some_and(|head| queue_sighting(rows, &head.0).is_some())
}

/// The records that begin a wait on a head's checks: a push, an adopted
/// head, the PR opening or being marked ready, a rerun, a merge of main, a finished review, fix
/// or verify, a settle, a repaired check or an unpark. The checks of the
/// head start or start again at each; a note, a tier, a mark, a queue
/// sighting or a spend stop starts nothing.
fn begins_checks_wait(name: &str) -> bool {
    matches!(
        name,
        "push.done"
            | "head.adopted"
            | "open_pr.done"
            | "pr.ready"
            | "wait_ci.rerun"
            | "wait_ci.merged_main"
            | "wait_ci.merged_main_before_rerun"
            | "merge.repaired"
            | "merge.resolved"
            | "check.repaired"
            | "review.done"
            | "fix.done"
            | "verify.done"
            | "findings.settled"
            | "unparked"
    )
}

/// Since when a ticket has waited on its head's checks: the time of its last
/// record that [`begins_checks_wait`]. A pass that waits writes nothing, so
/// the clock runs from the step that began the wait, not from the push: a
/// head that waited on reviews is not late on its checks. `None` with no
/// such record.
fn wait_since(rows: &[crate::store::EventRow]) -> Option<Timestamp> {
    rows.iter()
        .rev()
        .find(|row| begins_checks_wait(&row.name))
        .map(|row| row.at)
}

/// Whether the PR body's Decisions lists `decision`: a role's or the owner's.
fn pr_lists(decision: &crate::store::Decision) -> bool {
    matches!(decision.kind, DecisionKind::Role | DecisionKind::Owner)
}

fn need<'a, T>(fact: &'a Option<T>, name: &'static str) -> Result<&'a T, Halt> {
    fact.as_ref()
        .ok_or(Halt::Error(ConductorError::Missing(name)))
}

/// A held pass lock, released when dropped.
///
/// It is unlocked explicitly, not left to closing the file. A process
/// spawned on another thread holds a copy of every open file until its exec
/// closes them, and a lock stays held until the last copy closes; an unlock
/// releases it at once whatever copies remain.
struct PassLock(File);

/// The pipeline node of the second review for named paths.
const SECOND_REVIEW: &str = "second_review";

/// One call of [`Conductor::step`]: its arguments and the families that
/// wrote the change, which the arms split out of it, and the jobs they
/// launch, read. The arms live in their own functions so `step`'s frame
/// stays small in a debug build (t-470).
#[derive(Clone, Copy)]
struct StepRun<'a> {
    step: Step,
    ticket: &'a Ticket,
    run: RunId,
    facts: &'a Facts,
    pr: Option<&'a PrRead>,
    authors: &'a [String],
}

impl Drop for PassLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Take the ticket's pass lock in `dir` without blocking: `None` while
/// another pass holds it.
fn lock_pass(dir: &Path, id: TicketId) -> Result<Option<PassLock>, ConductorError> {
    let path = dir.join(format!("{id}.lock"));
    let error = |source| ConductorError::PassLock {
        path: path.clone(),
        source,
    };
    std::fs::create_dir_all(dir).map_err(error)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(error)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(PassLock(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(source)) => Err(error(source)),
    }
}

impl Conductor<'_> {
    /// The settings in force now: after a reload, the new file's.
    fn config(&self) -> std::rc::Rc<Config> {
        match self.fresh {
            Some(fresh) => fresh(),
            None => std::rc::Rc::new(self.config.clone()),
        }
    }

    /// Run the ticket as far along the common path as it will go now. Safe to
    /// call again at any time: the position is derived afresh on every pass.
    ///
    /// One pass per ticket per host: the holder is the host, so a second pass
    /// here would renew the first's claim and work in the same worktree. The
    /// pass holds an exclusive lock on the ticket's lock file until it ends;
    /// the OS drops it if the process dies. A second pass ends at once with
    /// nothing recorded: as an error, or as a wait when the ticket is being
    /// closed, so the close runs once the first pass has stopped.
    pub fn run(&self, id: TicketId) -> Result<Report, ConductorError> {
        let ticket = self.store.ticket(id)?;
        let Some(_pass) = lock_pass(&self.config().passes, id)? else {
            let facts = Facts::fold(&self.events(id)?);
            if facts.close_reason.is_none() {
                return Err(ConductorError::PassRunning(id));
            }
            // A requested close runs the after-merge step next.
            let step = Step::AfterMerge;
            let on = Wait::PassRunning;
            return Ok(Report {
                outcome: Outcome::Wait { step, on },
                alerts: Vec::new(),
            });
        };
        let run = self.store.start_run(id, &self.config().host)?;
        let result = self.drive(&ticket, run);
        // A failure to keep the conditions is not the pass failing: the next
        // pass keeps them again.
        if let Ok(report) = &result
            && let Err(error) = self.track_conditions(&ticket, &report.outcome)
        {
            eprintln!("yardd: conditions of {id}: {error}");
        }
        // A job whose outcome was never written stays unfinished: the next
        // pass adopts it.
        self.store.forget_job_end();
        self.store.end_run(run, run_outcome(&result))?;
        result
    }

    fn drive(&self, ticket: &Ticket, run: RunId) -> Result<Report, ConductorError> {
        let mut alerts = Vec::new();
        // Whether this pass has found the worktree where the record has it.
        let mut located = false;
        loop {
            // The counter is read before the events, so a `trust-on` between
            // the two leaves this pass with the older value, and fenced.
            let epoch = self.store.review_epoch()?;
            let mut facts = Facts::fold(&self.events(ticket.id)?);
            facts.review_epoch = epoch;
            // The worktree is read before the PR: a failed or limited read
            // of the old head must not hold back the new one. A requested
            // close reads no PR and holds its own claim below.
            if facts.unparked && !facts.finished && facts.close_reason.is_none() {
                self.hold_claim(ticket.id, false)?;
                if self.unparked_head(ticket, &facts)? {
                    continue;
                }
            }
            let pr = match self.read_pr(ticket, &facts) {
                Ok(pr) => pr,
                Err(PortError::RateLimited {
                    port,
                    wait,
                    held_by,
                    ..
                }) => {
                    let step = next_step(self.shape(ticket), &facts);
                    let outcome = Outcome::Wait {
                        step,
                        on: limited(port, wait, held_by),
                    };
                    return Ok(Report { outcome, alerts });
                }
                Err(error) => return Err(error.into()),
            };
            // A stale head is judged against the worktree's history, which
            // may not be where the record has it: find it, or re-root it
            // from the pushed branch, before git is asked anything there.
            let pr = match (pr, &facts.worktree) {
                (Some(read), Some(worktree)) if Self::stale_needs_worktree(&facts, &read) => {
                    let step = next_step(self.shape(ticket), &facts);
                    // Before the claim or any relocation writes the record.
                    self.needs_yardd(step, ticket)?;
                    // The record is written below: hold the claim first.
                    self.hold_claim(ticket.id, false)?;
                    match self.relocate(&mut located, step, ticket, &facts) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(Halt::Park(mut report)) => {
                            if !self.append_park(ticket, &mut report, &facts, None)? {
                                continue;
                            }
                            return Ok(Report {
                                outcome: Outcome::Park(report),
                                alerts,
                            });
                        }
                        Err(Halt::Parked(report)) => {
                            return Ok(Report {
                                outcome: Outcome::Park(report),
                                alerts,
                            });
                        }
                        Err(Halt::Wait(step, on)) => {
                            return Ok(Report {
                                outcome: Outcome::Wait { step, on },
                                alerts,
                            });
                        }
                        Err(Halt::Error(error)) => return Err(error),
                    }
                    Some(self.judge_stale(&facts, worktree, read)?)
                }
                (pr, _) => pr,
            };
            let derived = place(self.shape(ticket), &facts, pr.as_ref());
            if derived.rounds.alert {
                alerts.push(derived.rounds.round);
            }
            if derived.position != Position::Finished {
                // A requested close claims without regard to blockers.
                let closing = derived.position == Position::Run(Step::AfterMerge)
                    && facts.close_reason.is_some();
                self.hold_claim(ticket.id, closing)?;
                if facts.close_reason.is_some() && self.unparked_head(ticket, &facts)? {
                    continue;
                }
            }
            // Position is pure, so the window is judged here, against the
            // record the park is written to: a PR with no check is a wait until
            // the window since the push has run out.
            let position = match derived.position {
                Position::Wait {
                    step: Step::WaitCi,
                    on: Wait::Pr(PrWait::NoChecks { mergeable }),
                } => match self.park_ci_missing(ticket.id, &facts, mergeable)? {
                    Some(report) => {
                        return Ok(Report {
                            outcome: Outcome::Park(report),
                            alerts,
                        });
                    }
                    None => derived.position,
                },
                position => position,
            };
            // The merge hold wins over every other wait at merge (D-252-1):
            // a pending check, a PR read that is stale or has no checks, or
            // an exhausted run of refusals shows the hold, not itself. Work that is not the merge (a rerun, a merge of
            // main) goes on.
            let at_merge = match &position {
                Position::Run(Step::Merge) => true,
                Position::Wait {
                    step: Step::Merge,
                    on:
                        Wait::ChecksPending
                        | Wait::Rerun
                        | Wait::FailedRunNotDone
                        | Wait::Pr(_)
                        | Wait::PrNotRead,
                } => true,
                Position::Park(report) => {
                    report.step == Step::Merge && report.reason == ParkReason::MergeRefused
                }
                _ => false,
            };
            let position = match self.store.merge_hold(ticket.id)? {
                Some(hold) if at_merge => Position::Wait {
                    step: Step::Merge,
                    on: merge_held(&hold),
                },
                _ => position,
            };
            let outcome = match position {
                Position::Finished => Outcome::Done,
                Position::Wait { step, on } => Outcome::Wait { step, on },
                Position::Park(report) if report.reason == ParkReason::FindingStuck => {
                    Outcome::Park(ParkReport {
                        seen: self.stuck_seen(ticket, &facts)?,
                        ..report
                    })
                }
                Position::Park(report) if report.reason == ParkReason::SpecGap => {
                    Outcome::Park(ParkReport {
                        seen: self.spec_gap_seen(ticket, &facts)?,
                        ..report
                    })
                }
                // The position parks `environment` only on a verify's
                // findings; a blocked job's park comes from its step.
                Position::Park(report) if report.reason == ParkReason::Environment => {
                    let (seen, log) = self.environment_seen(ticket, &facts)?;
                    Outcome::Park(ParkReport {
                        seen,
                        logs: log.into_iter().collect(),
                        ..report
                    })
                }
                Position::Park(report) => Outcome::Park(report),
                Position::Run(step) => match self
                    // Before a relocation, a tier raise or a PR body write
                    // changes the record the stop must leave as it is.
                    .needs_yardd(step, ticket)
                    .map_err(Halt::Error)
                    .and_then(|()| self.relocate(&mut located, step, ticket, &facts))
                    .and_then(|moved| match moved {
                        true => Ok(()),
                        false => self.step(step, ticket, run, &facts, pr.as_ref()),
                    }) {
                    Ok(()) => continue,
                    Err(Halt::Park(report)) => Outcome::Park(report),
                    Err(Halt::Parked(report)) => {
                        return Ok(Report {
                            outcome: Outcome::Park(report),
                            alerts,
                        });
                    }
                    Err(Halt::Wait(step, on)) => Outcome::Wait { step, on },
                    // A wait is not an error: the ticket is fine and the pass
                    // is tried again after the time GitHub gave.
                    Err(Halt::Error(ConductorError::Port(PortError::RateLimited {
                        port,
                        wait,
                        held_by,
                        ..
                    }))) => Outcome::Wait {
                        step,
                        on: limited(port, wait, held_by),
                    },
                    // As a rate limit: the worker is away, the ticket is fine.
                    Err(Halt::Error(ConductorError::Port(PortError::HostDown { host }))) => {
                        Outcome::Wait {
                            step,
                            on: Wait::HostDown(host),
                        }
                    }
                    Err(Halt::Error(ConductorError::Port(PortError::NoTools { host }))) => {
                        Outcome::Wait {
                            step,
                            on: Wait::NoTools(host),
                        }
                    }
                    Err(Halt::Error(error)) => return Err(error),
                },
            };
            let mut outcome = outcome;
            // When a settle landed since the record was read, place again.
            // The owner's alert goes in with the park, in one transaction.
            if let Outcome::Park(report) = &mut outcome
                && !self.append_park(ticket, report, &facts, pr.as_ref())?
            {
                continue;
            }
            return Ok(Report { outcome, alerts });
        }
    }

    /// Keep the wait conditions a pass sees (`docs/design/parks.md`, section
    /// 1; D-148-1). A ticket whose GitHub calls wait on an outage holds
    /// `github` (switchyard's) and `github:<repo>` (the owner's), each
    /// alerted once it has been open `[waits] alert_after_minutes`. One that
    /// has waited on one head's checks for `[waits] ci_minutes` holds
    /// `ci:<repo>` (switchyard's), alerted when it opens; one with a
    /// required check queued on its head holds `ci-queued:<repo>` (the
    /// owner's) from the pass that first saw it queued, once it has been
    /// queued `ci_minutes`. A pass past a condition releases it; the last
    /// release closes it, with a note when it had alerted. A wait on what
    /// fails on a red main holds `main:<repo>`. A host that is down and a
    /// red main are read by the dispatcher, not here.
    fn track_conditions(&self, ticket: &Ticket, outcome: &Outcome) -> Result<(), ConductorError> {
        let repo = &ticket.repo;
        let outages = ["github".to_string(), format!("github:{repo}")];
        let (checks, queued) = (format!("ci:{repo}"), format!("ci-queued:{repo}"));
        let waits = self.config().waits;
        let now = self.store.now();
        let minutes = |since: Timestamp| u64::try_from(now.0 - since.0).unwrap_or(0) / 60_000;
        // A head that waits on what fails on main holds `main:<repo>`, as a
        // held merge does; the dispatcher closes it when main is green.
        if let Outcome::Wait {
            on: Wait::MainRed(_),
            ..
        } = outcome
        {
            self.store
                .condition_hold(&format!("main:{repo}"), ticket.id)?;
        }
        self.track_quota(ticket.id, outcome)?;
        match outcome {
            Outcome::Wait {
                on: Wait::RateLimited(_),
                ..
            } => {
                for name in &outages {
                    self.store.condition_hold(name, ticket.id)?;
                    self.store
                        .condition_alert(name, waits.alert_after_minutes, None)?;
                }
            }
            // A pass that did not reach GitHub says nothing of an outage.
            Outcome::Wait {
                on: Wait::HostDown(_) | Wait::NoTools(_) | Wait::PassRunning | Wait::Held(..),
                ..
            } => {}
            // A pass that waited on an outage and gets past it saw GitHub
            // answer: the outage is over for every ticket it held.
            _ => {
                for name in &outages {
                    self.store.condition_clear(name, ticket.id)?;
                }
            }
        }
        // A hold opened on an earlier head is not the new head's: the ticket's
        // record shows the push, so a pass that cannot read the PR (GitHub
        // still shows the old head) lets it go too.
        if let Some(seen) = self.queue_stretch_head(ticket.id)? {
            let pushed = Facts::fold(&self.events(ticket.id)?).pushed;
            if pushed.is_none_or(|pushed| pushed.0 != seen) {
                self.store.condition_release(&queued, ticket.id)?;
            }
        }
        // A pass that could not read the checks does not show they cleared.
        if matches!(
            outcome,
            Outcome::Wait {
                on: Wait::RateLimited(_)
                    | Wait::HostDown(_)
                    | Wait::NoTools(_)
                    | Wait::PassRunning
                    | Wait::PrNotRead
                    | Wait::Pr(_),
                ..
            }
        ) {
            return Ok(());
        }
        // A pass that goes on, or waits on anything but a merge held by the
        // release run, no longer waits on it (order.md, Amendment
        // 2026-12-09). The condition stays open while the run is red.
        if !matches!(
            outcome,
            Outcome::Wait {
                on: Wait::Held(_, crate::ports::HeldBy::ReleaseRed),
                ..
            }
        ) {
            self.store
                .condition_release(&crate::store::release_condition(repo), ticket.id)?;
        }
        // A pass that goes on, or waits on anything but main, no longer waits
        // on it. A held merge is a wait on a rate limit, which returned above.
        if !matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_) | Wait::Held(..),
                ..
            }
        ) {
            self.store
                .condition_release(&format!("main:{repo}"), ticket.id)?;
        }
        let on_checks = matches!(
            outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending | Wait::Rerun | Wait::FailedRunNotDone,
            }
        );
        // The checks still to finish on the head, read once for both
        // conditions; `None` when the read does not show them.
        let pending = match on_checks {
            true => self.pending_checks(ticket)?,
            false => Some((Vec::new(), false)),
        };
        let Some((pending, is_draft)) = pending else {
            return Ok(());
        };
        // `ci:<repo>`: the ticket's own clock on the head's checks, from the
        // step that began the wait, not from the push: a head that waited on
        // reviews is not late on its checks.
        let waiting = wait_since(&self.store.events(ticket.id)?).filter(|_| on_checks);
        match waiting {
            Some(since) if minutes(since) >= u64::from(waits.ci_minutes) => {
                self.store.condition_hold(&checks, ticket.id)?;
                let alerted = self
                    .store
                    .open_conditions()?
                    .iter()
                    .any(|open| open.name == checks && open.alerted);
                // A failed read of the runs is tried again next pass: the
                // one alert is not posted without them.
                let runs = match alerted {
                    true => None,
                    false => match self.with_runs(ticket, pending.clone()) {
                        Ok(runs) => Some(runs),
                        Err(error) => {
                            eprintln!("yardd: reading the runs of {}: {error}", ticket.id);
                            None
                        }
                    },
                };
                if let Some(runs) = runs {
                    let runs: Vec<String> = runs.iter().map(Check::named).collect();
                    let detail = format!(
                        "{} has waited {} minutes on its head's checks; still to finish: {}.",
                        ticket.id,
                        minutes(since),
                        match runs.is_empty() {
                            true => "none listed".to_string(),
                            false => runs.join(", "),
                        }
                    );
                    self.store.condition_alert(&checks, 0, Some(&detail))?;
                }
            }
            _ => {
                self.store.condition_release(&checks, ticket.id)?;
            }
        }
        // The clock is the ticket's own, per head: it starts when a pass first
        // sees a required check queued on that head (`ci.queued_seen`). A check
        // that starts running ends the stretch (`ci.queued_gone`); a new head
        // has no sighting. The ticket holds `ci-queued:<repo>` only once its
        // own clock has run `ci_minutes`. A PR GitHub shows as a draft
        // counts its `draft_checks`.
        let config = self.config();
        let required = config
            .pull_requests
            .expected(&config.required_checks, is_draft);
        let queued_now = matches!(
            outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending,
            }
        ) && pending
            .iter()
            .any(|check| check.queued && (required.is_empty() || required.contains(&check.name)));
        // A park or a close is the record's last word: nothing is written after
        // it, so a stretch it interrupts ends at the next wait.
        let since = self.queue_clock(
            ticket.id,
            queued_now,
            matches!(outcome, Outcome::Wait { .. }),
        )?;
        match since {
            Some(since) if minutes(since) >= u64::from(waits.ci_minutes) => {
                self.store.condition_hold(&queued, ticket.id)?;
                let detail = format!(
                    "{} has waited {} minutes on CI for one head; a job is queued.",
                    ticket.id,
                    minutes(since)
                );
                self.store
                    .condition_alert_since(&queued, 0, Some(&detail), Some(since))?;
            }
            _ => {
                self.store.condition_release(&queued, ticket.id)?;
            }
        }
        Ok(())
    }

    /// Keep `quota:<step>` (`docs/design/models.md`, section 4): a pass that
    /// found no entry of a step's list may run on quota holds it, naming the
    /// providers out; a pass that ends any other way, past the point where
    /// it would have started a job, lets go of every `quota:` it held. The
    /// last to let go closes it, with the clearing note when it alerted.
    fn track_quota(&self, ticket: TicketId, outcome: &Outcome) -> Result<(), ConductorError> {
        let waiting = match outcome {
            Outcome::Wait {
                on: Wait::Quota(kind, out),
                ..
            } => {
                let name = format!("quota:{kind}");
                // The condition names every holder's reasons, not the last
                // writer's: this pass's replace its own and no one else's.
                self.store
                    .quota_keep(&name, &[(ticket, out.clone())], |_| true)?;
                Some(name)
            }
            // A pass that never reached a job says nothing of quota.
            Outcome::Wait {
                on: Wait::HostDown(_) | Wait::PassRunning | Wait::Held(..) | Wait::RateLimited(_),
                ..
            } => return Ok(()),
            _ => None,
        };
        for name in self.store.conditions_held(ticket)? {
            if name.starts_with("quota:") && Some(&name) != waiting.as_ref() {
                self.store.condition_release(&name, ticket)?;
            }
        }
        Ok(())
    }

    /// The checks on the ticket's head not yet finished, read now, with
    /// whether GitHub shows the PR as a draft; `None` when the read does not
    /// show them.
    fn pending_checks(
        &self,
        ticket: &Ticket,
    ) -> Result<Option<(Vec<Check>, bool)>, ConductorError> {
        let facts = Facts::fold(&self.events(ticket.id)?);
        Ok(match self.read_pr(ticket, &facts)? {
            Some(PrRead::Ready(snapshot)) => Some((
                snapshot
                    .checks
                    .into_iter()
                    .filter(|check| check.state == CheckState::Pending)
                    .collect(),
                snapshot.draft,
            )),
            _ => None,
        })
    }

    /// `pending`, each Actions check with its run and platform where the
    /// adapter can say; the names alone where it cannot. An error is the
    /// caller's: a read that failed says nothing of the runs.
    fn with_runs(
        &self,
        ticket: &Ticket,
        mut pending: Vec<Check>,
    ) -> Result<Vec<Check>, ConductorError> {
        let Some(head) = Facts::fold(&self.events(ticket.id)?).pushed else {
            return Ok(pending);
        };
        let known = self
            .github
            .for_ticket(ticket.id)
            .pending_runs(&ticket.repo, &head.0)?;
        for check in &mut pending {
            if let Some(known) = known.iter().find(|known| known.name == check.name) {
                check.run = known.run;
                check.platform.clone_from(&known.platform);
            }
        }
        Ok(pending)
    }

    /// The head of the ticket's open queue stretch: the head of its last
    /// `ci.queued_seen`, when no `ci.queued_gone` for that head followed it.
    fn queue_stretch_head(&self, ticket: TicketId) -> Result<Option<String>, ConductorError> {
        Ok(self
            .store
            .events(ticket)?
            .into_iter()
            .rev()
            .find(|row| matches!(row.name.as_str(), QUEUED_SEEN | QUEUED_GONE))
            .filter(|row| row.name == QUEUED_SEEN)
            .and_then(|row| row.payload["head"].as_str().map(str::to_string)))
    }

    /// When the pass first saw a required check queued on the ticket's pushed
    /// head, in the stretch it is queued now; `None` when it is not queued.
    /// The first sighting is recorded as `ci.queued_seen {head}`, once while
    /// the stretch lasts; a pass that finds the check no longer queued
    /// records `ci.queued_gone {head}`, so a rerun on the same head starts a
    /// new clock. A new head has no sighting, so it starts again too.
    fn queue_clock(
        &self,
        ticket: TicketId,
        queued: bool,
        may_write: bool,
    ) -> Result<Option<Timestamp>, ConductorError> {
        let Some(head) = Facts::fold(&self.events(ticket)?).pushed else {
            return Ok(None);
        };
        let rows = self.store.events(ticket)?;
        let last = queue_sighting(&rows, &head.0).cloned();
        let payload = serde_json::json!({ "head": head.0 });
        Ok(match (queued, last) {
            (true, Some(seen)) => Some(seen.at),
            (true, None) => Some(self.store.append_event(ticket, QUEUED_SEEN, &payload)?.at),
            (false, Some(_)) => {
                if may_write {
                    self.store.append_event(ticket, QUEUED_GONE, &payload)?;
                }
                None
            }
            (false, None) => None,
        })
    }

    /// The `seen` of a `finding_stuck` park: each stuck finding's id and the
    /// first line of its stored text, so every pass writes the same `seen`.
    fn stuck_seen(&self, ticket: &Ticket, facts: &Facts) -> Result<String, ConductorError> {
        let findings = self.store.findings_named(ticket.id, &facts.stuck())?;
        Ok(stuck_seen(self.shape(ticket), facts, |id| {
            findings
                .iter()
                .find(|finding| finding.id == id)
                .map(|finding| finding.body.lines().next().unwrap_or("").to_string())
        }))
    }

    /// The `seen` of a `spec_gap` park: the role asked, and each unanswered
    /// `spec_gap` finding's id and first stored line.
    fn spec_gap_seen(&self, ticket: &Ticket, facts: &Facts) -> Result<String, ConductorError> {
        let role = self.store.park_taker("spec_gap", ticket.id)?;
        let findings = self.store.findings_named(ticket.id, &facts.spec_gaps())?;
        Ok(spec_gap_seen(facts, Some(&role), |id| {
            findings
                .iter()
                .find(|finding| finding.id == id)
                .map(|finding| finding.body.lines().next().unwrap_or("").to_string())
        }))
    }

    /// The `seen` of an `environment` park a verify's findings raise, and
    /// the verify's log: each finding's line, then what yard knows of the
    /// verify, as a blocked job's park gives it (parks.md, section 2), so
    /// the taker need not search the store for the machine or the log.
    fn environment_seen(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<(String, Option<String>), ConductorError> {
        let role = self.store.park_taker("environment", ticket.id)?;
        let findings = self
            .store
            .findings_named(ticket.id, &facts.environment_findings())?;
        let mut seen = environment_seen(facts, Some(&role), |id| {
            findings
                .iter()
                .find(|finding| finding.id == id)
                .map(|finding| finding.body.lines().next().unwrap_or("").to_string())
        });
        let row = match facts.verify_job {
            Some(job) => self
                .store
                .jobs(ticket.id)?
                .into_iter()
                .find(|row| row.id == job),
            None => None,
        };
        let log = row.as_ref().and_then(|row| row.log.clone());
        let about = Evidence {
            host: &self.config().host,
            job: facts.verify_job,
            model: job_model(row.as_ref()),
            head: facts
                .head
                .as_ref()
                .map_or_else(|| "unknown".to_string(), |head| head.0.clone()),
        };
        let worktree = facts
            .worktree
            .as_ref()
            .map_or_else(|| "unknown".to_string(), |w| w.path.display().to_string());
        let reading = facts
            .verify_reading
            .as_deref()
            .unwrap_or("not read: the host that ran the verify gave none");
        seen.push_str(&format!(
            "\nthe verify job says the host or a tool failed, not the change\n{}\nhost reading: {reading}",
            about.lines(&worktree, log.as_deref().unwrap_or("not recorded"))
        ));
        Ok((seen, log))
    }

    /// Until activations exist (roles.md R5), a `spec_gap` park reaches the
    /// role asked to rule as an alert from `yardd`: the ticket and `seen`.
    fn spec_gap_alert(&self, ticket: &Ticket, report: &ParkReport) -> Result<(), StoreError> {
        if report.reason != ParkReason::SpecGap {
            return Ok(());
        }
        let role = self.store.park_taker("spec_gap", ticket.id)?;
        self.store.new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(role),
            kind: PostKind::Alert,
            ticket: Some(ticket.id),
            reply_to: None,
            body: format!(
                "{} waits on your ruling before any fix: `yard unpark {} --ruling <text>` \
                 decides every gap below, and the fix goes on; no `yard settle` after it\n{}",
                ticket.id, ticket.id, report.seen
            ),
        })?;
        Ok(())
    }

    /// Append the park. A `round_limit`, `surveyor`, `finding_stuck` or `spec_gap` park comes from the
    /// open findings, which a role settles without the claim: the record is
    /// read again inside the write transaction, and the park is written only
    /// when it is still what the record places. Returns whether it was
    /// written; when not, the caller places the ticket again. A `ci_failed`
    /// park sends the owner nothing: it goes to the role that takes it, and
    /// only that role may ask the owner to merge past the failing check
    /// (console-api.md, the cards table).
    fn append_park(
        &self,
        ticket: &Ticket,
        report: &mut ParkReport,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<bool, ConductorError> {
        let (name, payload) = self.parked_row(report)?;
        // An `environment` park comes from the findings only when it is
        // not a blocked job's: a fix waits on no job while such a finding is
        // open, and a blocked verify parks at `verify`.
        let from_findings = matches!(
            report.reason,
            ParkReason::RoundLimit
                | ParkReason::Surveyor
                | ParkReason::FindingStuck
                | ParkReason::SpecGap
        ) || (report.reason == ParkReason::Environment
            && report.step == Step::Fix
            && !facts.environment_findings().is_empty());
        let mut written = true;
        let mut failure = None;
        self.store.append_held_if(self.held(ticket.id), |rows| {
            if from_findings {
                let mut events = Vec::with_capacity(rows.len());
                for row in rows {
                    match Event::from_row(row) {
                        Ok(event) => events.push(event),
                        Err(source) => {
                            failure = Some(ConductorError::BadEvent {
                                seq: row.seq,
                                name: row.name.clone(),
                                source,
                            });
                            return Ok(None);
                        }
                    }
                }
                let placed = place(self.shape(ticket), &Facts::fold(&events), pr).position;
                // A stuck park also names its findings: one settled since the
                // read makes the `seen` stale, so the pass places again.
                // So does a spec gap park.
                let still = matches!(
                    placed,
                    Position::Park(ref now) if now.reason == report.reason
                        && match report.reason {
                            ParkReason::FindingStuck => {
                                now.seen == stuck_seen(self.shape(ticket), facts, |_| None)
                            }
                            ParkReason::SpecGap => now.seen == spec_gap_seen(facts, None, |_| None),
                            ParkReason::Environment => {
                                now.seen == environment_seen(facts, None, |_| None)
                            }
                            _ => true,
                        }
                );
                if !still {
                    written = false;
                    return Ok(None);
                }
            }
            self.spec_gap_alert(ticket, report)?;
            Ok(Some((name, payload)))
        })?;
        failure.map_or(Ok(written), Err)
    }

    /// The `parked` row for `report`, after the repo's `environment_hints`
    /// that match its `seen` are added to it. Every park the conductor writes
    /// is built here, so every park reason gets the hints.
    fn parked_row(
        &self,
        report: &mut ParkReport,
    ) -> Result<(String, serde_json::Value), StoreError> {
        *report = report.clone().with_hints(&self.config().environment_hints);
        row(&Event::Parked(report.clone()))
    }

    /// Park the ticket as `ci_missing` when no check started on `pushed` within
    /// the window, and return the park. The clock is read first; the record is
    /// read and the park written in one transaction under the claim, so an
    /// unpark either is in that read or lands after the park.
    /// `seen` starts with why no check exists, read from the workflows before
    /// the transaction, once the window has run out. A PR whose mergeable
    /// state GitHub has still not worked out says so at the end (D-596-1): a
    /// conflict would have gone to a merge of main instead.
    fn park_ci_missing(
        &self,
        ticket: TicketId,
        facts: &Facts,
        mergeable: Mergeable,
    ) -> Result<Option<ParkReport>, ConductorError> {
        let Some(commit) = facts.pushed.as_ref() else {
            return Ok(None);
        };
        let now = self.store.now();
        let window = self.config().ci_start;
        if ci_missing_report(&self.store.events(ticket)?, now, commit, window).is_none() {
            return Ok(None);
        }
        let workflows = match &facts.worktree {
            Some(worktree) => self.git.workflows(worktree).map_err(|e| e.to_string()),
            None => Err("the ticket has no worktree recorded".to_string()),
        };
        let changed = match &facts.worktree {
            Some(worktree) => self.git.changed_paths(worktree).map_err(|e| e.to_string()),
            None => Err("the ticket has no worktree recorded".to_string()),
        };
        let cause = ci_missing_cause(commit, workflows, changed);
        let mut parked = None;
        self.store.append_held_if(self.held(ticket), |rows| {
            let Some(mut report) = ci_missing_report(rows, now, commit, window) else {
                return Ok(None);
            };
            report.seen = format!("{cause}; {}", report.seen);
            if mergeable == Mergeable::Unknown {
                report.seen = format!("{}; mergeable state: {}", report.seen, mergeable.word());
            }
            let (name, payload) = self.parked_row(&mut report)?;
            parked = Some(report);
            Ok(Some((name, payload)))
        })?;
        Ok(parked)
    }

    /// Renew this conductor's claim, or take the ticket when nobody holds it.
    /// Fails when another holder has a live claim. A ticket being closed on
    /// request is taken even while it has open blockers.
    fn hold_claim(&self, ticket: TicketId, closing: bool) -> Result<(), StoreError> {
        let config = self.config();
        let Config { holder, lease, .. } = &*config;
        let renewed = match closing {
            true => self.store.renew_claim(ticket, holder, *lease)?,
            false => self.store.renew_claim_for_work(ticket, holder, *lease)?,
        };
        if !renewed {
            match closing {
                true => self.store.claim_for_close(ticket, holder, *lease)?,
                false => self.store.claim(ticket, holder, *lease)?,
            };
        }
        Ok(())
    }

    /// Start `act` under the review gate (identities.md, the amendment of
    /// 2026-12-06): read the review trust counter again, and when it is not
    /// the one this pass read with its events, record
    /// [`crate::store::REVIEW_PASS_FENCED`] and give `None`, so the pass does
    /// neither the post nor the merge and ends. The gate is held until the
    /// returned guard drops, at the end of the act's call to GitHub.
    fn gated<'g>(
        &self,
        gate: &'g ReviewGate,
        act: Act,
        ticket: TicketId,
        facts: &Facts,
    ) -> Result<Option<review_gate::Shared<'g>>, ConductorError> {
        gate.before_check(act);
        let held = gate.shared();
        let now = self.store.review_epoch()?;
        if now != facts.review_epoch {
            drop(held);
            let payload = json!({
                "ticket": ticket.to_string(),
                "about": act.word(),
                "read": facts.review_epoch,
                "now": now,
            });
            self.store
                .append_event(ticket, crate::store::REVIEW_PASS_FENCED, &payload)?;
            return Ok(None);
        }
        gate.after_check(act);
        Ok(Some(held))
    }

    /// With review trust on, whether `head`'s newest `yard/review` was
    /// posted under a lower counter than this pass read, or has none recorded
    /// (`recorded`: it was posted by this pass, which records before it
    /// posts; or the record held the head before `trust-on` and shows a
    /// merge tried on it or no review of it since): then the reviews and verifies on it are asked for
    /// again ([`crate::store::REVIEW_ASKED_AGAIN`]), once per counter, and
    /// the head is not merged on that status.
    fn asked_again(
        &self,
        ticket: TicketId,
        head: &CommitSha,
        facts: &Facts,
        recorded: bool,
    ) -> Result<bool, ConductorError> {
        if facts.review_epoch == 0 {
            return Ok(false);
        }
        let rows = self.store.events(ticket)?;
        let already = rows.iter().any(|row| {
            row.name == crate::store::REVIEW_ASKED_AGAIN
                && row.payload["commit"] == head.0
                && row.payload["epoch"] == facts.review_epoch
        });
        if already {
            return Ok(false);
        }
        let stale = match self.store.review_post_epoch(ticket, head)? {
            Some(posted) => posted < facts.review_epoch,
            // No counter recorded: the status may be one posted before the
            // upgrade, which wrote none. A head the record held before
            // `trust-on` (an event on it, or a merge refused on it) may carry
            // such a status; a head first seen after it cannot.
            None => {
                // `recorded`: the post was recorded before it went out, so
                // none now means the record of its counter was lost.
                recorded
                    || self.store.head_older_than_trust(ticket, head)?
                    || rows.iter().any(|row| {
                        matches!(
                            Event::from_row(row),
                            Ok(Event::MergeRefused { commit, .. }) if commit == *head
                        )
                    })
            }
        };
        if stale {
            let payload = json!({"commit": head.0, "epoch": facts.review_epoch});
            self.store
                .append_event(ticket, crate::store::REVIEW_ASKED_AGAIN, &payload)?;
        }
        Ok(stale)
    }

    /// The actor a `kind` job's record carries: the review worker's, for a
    /// job that was sent to it. A job that ran where it ran before trust,
    /// and so is not the review worker's, carries none and does not count.
    fn recorded_by(&self, job: JobId, kind: JobKind) -> Result<Option<String>, StoreError> {
        match self.jobs.recorded_by(kind) {
            Some(by) if self.store.job_to_review_worker(job)? => Ok(Some(by)),
            _ => Ok(None),
        }
    }

    /// The ticket's record as the conductor reads it: with review trust on,
    /// without the review and verify records the review worker did not
    /// write, so the head they judged is reviewed again (identities.md
    /// ticket 6).
    /// The newest diagnosis's handoff, as the build reads it, when the
    /// diagnosis ended through `yard job end`.
    fn diagnosis_report(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .store
            .newest_done(ticket, "diagnose")?
            .map(|handoff| diagnosis_report(&handoff.form)))
    }

    /// A diagnose brief after a capture or a reopen: what the earlier
    /// diagnoses ruled out, and each capture ticket with its PR, whose
    /// output the job reads (`docs/design/move.md`, section 4a).
    fn with_earlier(&self, brief: String, facts: &Facts) -> Result<String, ConductorError> {
        if facts.captures.is_empty() && !facts.reopened {
            return Ok(brief);
        }
        let mut section = String::from("\n\n## Earlier diagnoses\n\n");
        section.push_str(
            "Earlier diagnoses of this ticket found no cause. Do not check again what they \
             ruled out unless the new evidence points there.\n",
        );
        if facts.ruled_out.is_empty() {
            section.push_str("\nRuled out: nothing recorded.\n");
        } else {
            section.push_str("\nRuled out:\n");
            for cause in &facts.ruled_out {
                section.push_str(&format!("- {cause}\n"));
            }
        }
        if !facts.captures.is_empty() {
            section.push_str(
                "\nThese tickets added code to capture more evidence when the failure is \
                 next seen. Read what they capture, and read that output in the new sighting \
                 on the issue and in its CI logs:\n",
            );
            for capture in &facts.captures {
                let pr = Facts::fold(&self.events(*capture)?).pr;
                let pr = pr.map_or_else(|| "no PR yet".to_string(), |pr| format!("PR #{pr}"));
                section.push_str(&format!("- {capture} ({pr})\n"));
            }
        }
        Ok(format!("{brief}{section}"))
    }

    /// The latest verify quote, with its verify job, for each of `open`
    /// that a verify of the ticket kept open with one (t-292).
    fn verify_quotes(
        &self,
        ticket: TicketId,
        open: &[FindingId],
    ) -> Result<Vec<(FindingId, JobId, crate::ports::job_runner::Quote)>, ConductorError> {
        let mut verifies = Vec::new();
        for event in self.events(ticket)? {
            if let Event::Verified { job, open, .. } = event {
                let form = self.store.handoff(job)?.map(|handoff| handoff.form);
                verifies.push((job, open, form));
            }
        }
        Ok(fix_quotes::latest_quotes(&verifies, open))
    }

    fn events(&self, ticket: TicketId) -> Result<Vec<Event>, ConductorError> {
        let rows = self.store.counting(self.store.events(ticket)?)?;
        let read = |row| {
            Event::from_row(&row).map_err(|source| ConductorError::BadEvent {
                seq: row.seq,
                name: row.name,
                source,
            })
        };
        rows.into_iter().map(read).collect()
    }

    /// Save the worktree to `refs/yard/wip/<branch>` after a job and record
    /// `wip.saved` or `wip.failed` (parks.md section 3). A failed save fails
    /// no job: only a lost claim ends the pass. The record goes in with the
    /// write that records the job's outcome and its end, in one transaction
    /// (contracts.md, Conductor rule 11): a pass that dies, or a write that
    /// fails, between the job's end and its outcome leaves the job
    /// unfinished for the next pass to adopt.
    fn save_wip(&self, ticket: TicketId, job: JobId) -> Result<(), ConductorError> {
        let (name, payload) = self.wip_event(ticket, job)?;
        self.store.append_with_next_write(ticket, name, &payload);
        Ok(())
    }

    /// [`Conductor::save_wip`] for a pass that is ending in an error: the job
    /// stays unfinished, so the record is written at once and no job end goes
    /// with it.
    fn save_wip_now(&self, ticket: TicketId, job: JobId) -> Result<(), ConductorError> {
        self.store.forget_job_end();
        let (name, payload) = self.wip_event(ticket, job)?;
        self.store.append_held(self.held(ticket), name, &payload)?;
        Ok(())
    }

    /// Commit what a job that succeeded left in its worktree. A commit that
    /// fails (a hook refuses it, the disk is full) still saves the dirty
    /// worktree, so the work is on another host's reach, and then fails the
    /// pass: the job stays unfinished and the next pass commits again.
    fn commit_job_work(
        &self,
        ticket: TicketId,
        job: JobId,
        worktree: &Worktree,
        message: &str,
    ) -> Result<CommitSha, Halt> {
        match self.git.commit(worktree, message) {
            Ok(commit) => Ok(commit),
            Err(error) => {
                self.save_wip_now(ticket, job)?;
                Err(error.into())
            }
        }
    }

    fn wip_event(
        &self,
        ticket: TicketId,
        job: JobId,
    ) -> Result<(&'static str, serde_json::Value), ConductorError> {
        let worktree = Facts::fold(&self.events(ticket)?).worktree;
        Ok(
            match worktree.map(|worktree| self.git.save_wip(&worktree)) {
                Some(Ok(commit)) => (
                    WIP_SAVED,
                    serde_json::json!({"commit": commit.0, "after_job": job.0}),
                ),
                Some(Err(error)) => {
                    let error = error.to_string();
                    (
                        WIP_FAILED,
                        serde_json::json!({"error": error, "after_job": job.0}),
                    )
                }
                None => {
                    let error = "the ticket has no worktree recorded";
                    (
                        WIP_FAILED,
                        serde_json::json!({"error": error, "after_job": job.0}),
                    )
                }
            },
        )
    }

    /// Take the repo's merge lock for this pass, or the wait on the ticket
    /// that holds it.
    fn merge_lock<'a>(&'a self, ticket: &'a Ticket) -> Result<MergeLock<'a>, Halt> {
        let lease = self.config().merge_lock_lease;
        let holder = &self.config.holder;
        if let Some(other) = self
            .store
            .take_merge_lock(&ticket.repo, ticket.id, holder, lease)?
        {
            return Err(merge_lock_wait(&ticket.repo, other, lease));
        }
        let keeper = self
            .store
            .keep_merge_lock(&ticket.repo, ticket.id, holder, lease);
        Ok(MergeLock {
            keep_to_lease: std::cell::Cell::new(false),
            store: self.store,
            repo: &ticket.repo,
            ticket: ticket.id,
            holder,
            lease,
            keeper,
        })
    }

    fn held(&self, ticket: TicketId) -> Held<'_> {
        Held {
            ticket,
            holder: &self.config.holder,
            lease: self.config().lease,
        }
    }

    /// Append under the claim. When the claim is lost (a step outlasted its
    /// lease and another lane took the ticket) this fails with
    /// [`StoreError::ClaimLost`], nothing is appended and the pass ends.
    fn append(&self, ticket: TicketId, event: &Event) -> Result<(), ConductorError> {
        let (name, payload) = event.to_record().map_err(StoreError::Json)?;
        self.store.append_held(self.held(ticket), &name, &payload)?;
        Ok(())
    }

    /// Append `event`, which makes `commit`, a merge of main, the head. When
    /// git's own merge of its parents conflicts or gives another tree,
    /// `merge.resolved` goes in with it, in one transaction, so the head is
    /// never recorded without the review its resolution needs.
    fn append_merge(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        event: Event,
        commit: &CommitSha,
    ) -> Result<(), ConductorError> {
        let resolved = self.merge_resolved(worktree, commit)?;
        self.append_merge_resolved(ticket, event, resolved, Vec::new(), None)
    }

    /// Record `merged`, a merge of main this pass just made at the
    /// worktree's head, as `event` of the head from here on: `merged`, or
    /// `merged` amended with the branch's migrations renumbered after
    /// main's, each renumber recorded as `migration.renumbered` in the same
    /// transaction (t-542). Its `merge.resolved` is measured on `merged`:
    /// the renumber changes only versions, so the reviews it keeps or
    /// clears are the merge's.
    fn append_new_merge(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        merged: &CommitSha,
        event: impl FnOnce(CommitSha) -> Event,
    ) -> Result<CommitSha, ConductorError> {
        let (head, renumbered) = self.renumber(worktree, merged)?;
        let resolved = self
            .merge_resolved(worktree, merged)?
            .map(|resolved| resolved_at(resolved, &head));
        self.append_merge_resolved(ticket, event(head.clone()), resolved, renumbered, None)?;
        Ok(head)
    }

    /// Renumber the branch's migrations in `merged`, the merge of main at
    /// the worktree's head, when the repo names its `migrations`: the head
    /// from here on and a `migration.renumbered` per migration renamed. With
    /// no renumber needed, or none that can be done mechanically, the head
    /// stays `merged` and a clash fails the check as before.
    fn renumber(
        &self,
        worktree: &Worktree,
        merged: &CommitSha,
    ) -> Result<(CommitSha, Vec<Event>), ConductorError> {
        let Some(migrations) = &self.config.migrations else {
            return Ok((merged.clone(), Vec::new()));
        };
        let Some(done) = self.git.renumber_migrations(worktree, migrations)? else {
            return Ok((merged.clone(), Vec::new()));
        };
        let events = done
            .renumbers
            .into_iter()
            .map(|renumber| Event::MigrationRenumbered {
                commit: done.commit.clone(),
                from: renumber.from,
                to: renumber.to,
                files: renumber.files,
            })
            .collect();
        Ok((done.commit, events))
    }

    /// Merge main into the worktree before a check runs again: a clean
    /// merge is recorded as [`Event::MainMergedBeforeRerun`], and a conflict
    /// goes to the merge repair, the merge left in progress for its job.
    /// `false` when the branch already holds main's head.
    fn merge_main_before_rerun(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
    ) -> Result<bool, ConductorError> {
        match self.git.merge_main(worktree)? {
            MergeMain::Merged(commit) => {
                self.append_new_merge(ticket, worktree, &commit, |commit| {
                    Event::MainMergedBeforeRerun { commit }
                })?;
                Ok(true)
            }
            MergeMain::Conflict { main, paths } => {
                self.start_merge_repair(ticket, main, paths)?;
                Ok(true)
            }
            MergeMain::UpToDate => Ok(false),
        }
    }

    /// Run the repo's `merge_check` on the pushed head merged with main as
    /// fetched now, before the merge call. `true` when it passed: the
    /// worktree is back at the pushed head and the merge goes on.
    ///
    /// A failure is a failed check on the merge with main (contracts.md):
    /// a merge it made is recorded as `wait_ci.merged_main_before_rerun`,
    /// then `merge_check.failed`, then `check.failed`, so the lane's last
    /// build or fix job is sent back with the command's output, once for
    /// this merge; with that repair spent, or no job's head, it parks
    /// `job_failed`. A merge that conflicts goes to the merge repair. `false`
    /// when an event was appended and the pass ends.
    fn merge_check(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        pushed: &CommitSha,
        command: &str,
    ) -> Result<bool, Halt> {
        let worktree = need(&facts.worktree, "a worktree")?;
        // A merge of main a pass made for an earlier merge check and died
        // before dropping is dropped: main is merged again as it stands now.
        // Any other commit is someone's, which the reviews must see.
        let current = self.git.current_head(worktree)?;
        if &current != pushed {
            if !self.git.is_main_merge(worktree, &current, pushed)? {
                self.append(ticket.id, &Event::WorktreeMoved { commit: current })?;
                return Ok(false);
            }
            self.git.reset(worktree, pushed)?;
        }
        let (commit, base) = match self.git.merge_main(worktree)? {
            MergeMain::UpToDate => (pushed.clone(), None),
            MergeMain::Merged(commit) => {
                // A merge that renumbers the branch's migrations is a head
                // GitHub's merge of the pushed one would not give: it is
                // recorded, and checked, pushed and merged in its turn.
                let (head, renumbered) = self.renumber(worktree, &commit)?;
                if !renumbered.is_empty() {
                    let resolved = self
                        .merge_resolved(worktree, &commit)?
                        .map(|resolved| resolved_at(resolved, &head));
                    let event = Event::MainMerged { commit: head };
                    self.append_merge_resolved(ticket.id, event, resolved, renumbered, None)?;
                    return Ok(false);
                }
                let parents = self.git.parents(worktree, &commit)?;
                let base = parents.get(1).cloned().unwrap_or_else(|| commit.clone());
                (commit, Some(base))
            }
            MergeMain::Conflict { main, paths } => {
                self.start_merge_repair(ticket.id, main, paths)?;
                return Ok(false);
            }
        };
        // A merge with main whose tree passed the merge check on this host
        // before, as a retry after the base moved or the lock ran out, is
        // answered by its receipt (pipeline.md section 5) and not run again.
        // The script's result depends on the head and main it merged, not
        // on the tree alone (it runs clippy only when main is not in the
        // head, and passes a clippy failure main has too): a merge is keyed
        // by both parents as well.
        let merged_of = match &base {
            Some(main) => vec![format!("head {}", pushed.0), format!("main {}", main.0)],
            None => Vec::new(),
        };
        let receipt = match self.git.changed(worktree)? {
            true => None,
            false => self.receipt_key(ticket, worktree, &commit, Some((command, &merged_of)))?,
        };
        if let Some(key) = &receipt
            && self.store.receipt(key, self.receipt_window())?.is_some()
        {
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            return Ok(true);
        }
        let spec = JobSpec {
            models: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: self.tier(ticket.id, Step::Merge)?,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            builds: None,
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand::new(command)),
            lane: Default::default(),
            token_limit: None,
        };
        let (job, state, result, _) =
            self.run_job(Step::Merge, run, &spec, Some(&commit), false)?;
        if state != JobState::Failed {
            // A merge check that changed a file passed some other tree.
            if let Some(key) = receipt
                && !self.git.changed(worktree)?
            {
                self.store.write_receipt(&key, job)?;
            }
            // Passed: the merge is GitHub's to make, of the pushed head.
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            return Ok(true);
        }
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.as_str(),
            _ => "",
        };
        let short = &commit.0[..commit.0.len().min(7)];
        if !matches!(
            CheckEnd::of(exit),
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut
        ) {
            if base.is_some() {
                self.git.reset(worktree, pushed)?;
            }
            let exit = match exit {
                "" => "no exit recorded",
                exit => exit,
            };
            return Err(Halt::Park(ParkReport {
                step: Step::Merge,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the merge check on {short} did not run to a result: {exit}; no repair job started"
                ),
                logs: vec![result.log],
            }));
        }
        let output = last_lines(&read_report(&result.log), MERGE_CHECK_LINES);
        let mut rows = Vec::new();
        if base.is_some() {
            rows.push(row(&Event::MainMergedBeforeRerun {
                commit: commit.clone(),
            })?);
            if let Some(resolved) = self.merge_resolved(worktree, &commit)? {
                rows.push(row(&resolved)?);
            }
        }
        rows.push(row(&Event::MergeCheckFailed {
            commit: commit.clone(),
            base: base.clone(),
            output: output.clone(),
        })?);
        // A merge of main is the lane's last build or fix job's to answer
        // for, with one repair of its own; on the pushed head as it is, the
        // round's repair, when the head is a job's and that is not spent.
        let repairable = base.is_some() || (facts.head_job.is_some() && !facts.repaired);
        if repairable {
            // A check killed at its timeout keeps the tests still running.
            let (tests, running) = failure_of(&result.output);
            rows.push(row(&Event::CheckFailed {
                job,
                commit,
                tests,
                running,
                log: result.log,
            })?);
            self.store.append_held_all(self.held(ticket.id), &rows)?;
            return Ok(false);
        }
        self.store.append_held_all(self.held(ticket.id), &rows)?;
        Err(Halt::Park(ParkReport {
            step: Step::Merge,
            reason: ParkReason::JobFailed,
            seen: format!(
                "the merge check failed on {short}, with its one repair spent or no build or fix \
                 job's head to send back:\n{}",
                last_lines(&output, MERGE_CHECK_SEEN_LINES)
            ),
            logs: vec![result.log],
        }))
    }

    /// Record that merging `main` conflicted in `files`, with the ticket's
    /// newest job, so the repair adopts only a job started after it.
    fn start_merge_repair(
        &self,
        ticket: TicketId,
        main: CommitSha,
        files: Vec<String>,
    ) -> Result<(), ConductorError> {
        let after_job = self.store.jobs(ticket)?.last().map(|job| job.id);
        self.append(
            ticket,
            &Event::MergeRepairStarted {
                main,
                files,
                after_job,
            },
        )?;
        Ok(())
    }

    /// [`Conductor::append_merge`] with the `merge.resolved` already worked
    /// out by [`Conductor::merge_resolved`].
    fn append_merge_resolved(
        &self,
        ticket: TicketId,
        event: Event,
        resolved: Option<Event>,
        renumbered: Vec<Event>,
        report: Option<NewPost>,
    ) -> Result<(), ConductorError> {
        let mut rows = vec![row(&event)?];
        if let Some(resolved) = resolved {
            rows.push(row(&resolved)?);
        }
        for renumber in &renumbered {
            rows.push(row(renumber)?);
        }
        match report {
            Some(post) => self
                .store
                .append_held_all_posting(self.held(ticket), &rows, &post)?,
            None => self.store.append_held_all(self.held(ticket), &rows)?,
        }
        Ok(())
    }

    /// The `merge.resolved` of `commit`, a merge of main, with the measures
    /// of section 4 against the repo's limits; `None` for a merge git makes
    /// clean.
    fn merge_resolved(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<Event>, ConductorError> {
        let Some(resolution) = self.git.resolution(worktree, commit)? else {
            return Ok(None);
        };
        let measured = measure(&resolution, &self.config().merge);
        Ok(Some(Event::MergeResolved {
            commit: commit.clone(),
            conflicted: resolution.conflicted,
            differs: resolution.differs,
            added: measured.added,
            dropped: measured.dropped,
            full: measured.full,
        }))
    }

    /// Read the PR once it is open and until the record shows it merged.
    ///
    /// A head the record never pushed is `Moved` when git says it is not in
    /// the history of the pushed commit. GitHub can lag on a push, so the
    /// head it shows may be an earlier pushed commit or the branch's base;
    /// both are ancestors and keep waiting.
    fn read_pr(&self, ticket: &Ticket, facts: &Facts) -> Result<Option<PrRead>, PortError> {
        match (
            facts.pr,
            &facts.pushed,
            &facts.worktree,
            facts.merged || facts.finished || facts.close_reason.is_some(),
        ) {
            (Some(pr), Some(pushed), Some(_), false) => {
                let mut read =
                    self.github
                        .for_ticket(ticket.id)
                        .read_pr(&ticket.repo, pr, pushed)?;
                // A conflicting PR gets no checks, so it waits on none.
                if let PrRead::Ready(snapshot) = &mut read
                    && snapshot.state == PrState::Open
                    && !snapshot.conflicting()
                {
                    let config = self.config();
                    snapshot.expect(
                        config
                            .pull_requests
                            .expected(&config.required_checks, snapshot.draft),
                    );
                }
                Ok(Some(read))
            }
            _ => Ok(None),
        }
    }

    /// Whether `read`, a `StaleHead` wait, needs the worktree to be judged:
    /// the head GitHub shows is one the record never pushed.
    fn stale_needs_worktree(facts: &Facts, read: &PrRead) -> bool {
        matches!(read, PrRead::Wait(PrWait::StaleHead { seen, .. }) if !facts.pushed_all.contains(seen))
    }

    /// A `StaleHead` wait whose head the record never pushed is `Moved` when
    /// git says it is not in the history of the pushed commit. That asks the
    /// recorded worktree, so the caller has located it first.
    fn judge_stale(
        &self,
        facts: &Facts,
        worktree: &Worktree,
        read: PrRead,
    ) -> Result<PrRead, PortError> {
        let PrRead::Wait(PrWait::StaleHead { seen, pushed }) = &read else {
            return Ok(read);
        };
        if facts.pushed_all.contains(seen) || self.git.is_ancestor(worktree, seen, pushed)? {
            return Ok(read);
        }
        Ok(PrRead::Moved {
            seen: seen.clone(),
            pushed: pushed.clone(),
        })
    }

    fn step(
        &self,
        step: Step,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<(), Halt> {
        // The families that wrote the change: a review or verify may not run
        // on one of them.
        let authors = self.store.author_families(ticket.id)?;
        // Each job reads the tier when it launches: a role may have changed it
        // since this pass started, and a step may launch more than one job.
        let at = StepRun {
            step,
            ticket,
            run,
            facts,
            pr,
            authors: &authors,
        };
        let job_on = |kind, worktree: &Worktree, brief, findings, on: Option<&CommitSha>| {
            self.step_job(at, kind, worktree, brief, findings, on)
        };
        let job = |kind, worktree: &Worktree, brief, findings| {
            job_on(kind, worktree, brief, findings, None)
        };
        // Only the jobs that write to the branch are told of the work on it:
        // build, diagnose and fix, the repairs of a failed check and of a
        // conflicting merge of main included, which run as a build or fix job.
        // They are also the jobs that run the tests, and are told main's
        // known failing tests (order.md section 4).
        let writes = match step {
            Step::Diagnose | Step::Build | Step::Fix => true,
            Step::Check => facts.check_failed.is_some(),
            Step::MergeMain => facts.merge_repair.is_some(),
            _ => false,
        };
        let existing = match writes {
            true => self.existing_work(ticket)?,
            false => None,
        };
        let mut brief = self.brief(ticket, existing.as_deref())?;
        if writes {
            brief.push_str(&known_failures_note(&self.known_failures(ticket)?));
        }
        let event = match step {
            Step::Claim => {
                // The host goes in the record before anything touches its
                // disk, so a pass that dies here runs again on this host
                // and finds the worktree it made.
                let host = &self.config().host;
                let events = self.store.events(ticket.id)?;
                match placed(&events) {
                    Some(placed) if placed != host => {
                        return Err(Halt::Error(ConductorError::PlacedElsewhere {
                            ticket: ticket.id,
                            placed: placed.to_string(),
                            host: host.clone(),
                        }));
                    }
                    Some(_) => {}
                    None => {
                        let payload = serde_json::json!({ "host": host });
                        self.store
                            .append_held(self.held(ticket.id), PLACED, &payload)?;
                    }
                }
                let worktree = match &ticket.branch {
                    None => self.git.worktree(&ticket.repo, ticket.id)?,
                    Some(branch) => match self.git.worktree_on(&ticket.repo, ticket.id, branch)? {
                        Some(worktree) => worktree,
                        None => return Err(branch_missing(step, branch)),
                    },
                };
                if let MergeMain::Conflict { paths, .. } = self.git.merge_main(&worktree)? {
                    self.git.abort_merge(&worktree)?;
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::MergeConflict,
                        seen: format!("merging main conflicts in {}", paths.join(", ")),
                        logs: Vec::new(),
                    }));
                }
                Event::Claimed {
                    holder: self.config().holder.clone(),
                    worktree,
                }
            }
            Step::Questions => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let (job, result) = job(JobKind::Questions, worktree, brief, Vec::new())?;
                let JobOutput::Questions {
                    questions,
                    description,
                    warning,
                } = result.output
                else {
                    return Err(unusable(step, JobKind::Questions, result));
                };
                let note = missing_parts_note(ticket, description, self.config().title_max);
                let asked = Event::QuestionsAsked {
                    job,
                    questions,
                    description,
                    warning,
                };
                // Questions park the ticket. `questions.done` and the park go
                // in together, so an answer cannot land between them and be
                // parked over. A missing part of the body parks nothing: the
                // filer's note goes in with them.
                let mut events = self.events(ticket.id)?;
                events.push(asked.clone());
                let mut rows = vec![asked.to_record().map_err(StoreError::Json)?];
                let parked = match place(self.shape(ticket), &Facts::fold(&events), None).position {
                    Position::Park(mut report) => {
                        rows.push(self.parked_row(&mut report)?);
                        Some(report)
                    }
                    _ => None,
                };
                self.store
                    .append_held_noting(self.held(ticket.id), &rows, note.as_deref())?;
                return match parked {
                    Some(report) => Err(Halt::Parked(report)),
                    None => Ok(()),
                };
            }
            Step::Diagnose => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let brief = self.with_earlier(brief, facts)?;
                let (job, result) = job(JobKind::Diagnose, worktree, brief, Vec::new())?;
                let JobOutput::Diagnosis(mut verdict) = result.output else {
                    return Err(unusable(step, JobKind::Diagnose, result));
                };
                // A test the diagnosis wrote is read from the worktree, so a
                // build on another host has it (review-rounds.md, 2e).
                if let Diagnosis::Confirmed {
                    written: true,
                    test_patch,
                    ..
                } = &mut verdict
                {
                    let diff = self.git.worktree_diff(worktree)?;
                    let lines = diff.lines().count();
                    let fault = match lines {
                        0 => Some(
                            "said it wrote a test, and the worktree's diff is empty".to_string(),
                        ),
                        n if n > TEST_PATCH_LINES => Some(format!(
                            "said it wrote one test, and the worktree's diff is {n} lines, \
                             more than {TEST_PATCH_LINES}"
                        )),
                        _ => None,
                    };
                    if let Some(fault) = fault {
                        return Err(Halt::Park(ParkReport {
                            step,
                            reason: ParkReason::JobFailed,
                            seen: format!("the diagnose job {fault}"),
                            logs: vec![result.log],
                        }));
                    }
                    // The test must reach the wip ref, or a build on another
                    // host starts without it.
                    if let Some(failed) = self.store.held_event(ticket.id, WIP_FAILED) {
                        let error = failed["error"].as_str().unwrap_or_default();
                        return Err(Halt::Park(ParkReport {
                            step,
                            reason: ParkReason::JobFailed,
                            seen: format!(
                                "the diagnose job wrote a test, and saving the worktree failed: {error}"
                            ),
                            logs: vec![result.log],
                        }));
                    }
                    *test_patch = Some(diff);
                }
                Event::Diagnosed {
                    job,
                    report: result.log,
                    verdict: Some(verdict),
                }
            }
            Step::Build => return self.build_step(at, brief),
            Step::Check => return self.check_step(at, brief),
            Step::Command => return self.command(ticket, run, facts, brief),
            // The position parks at a `park` node before any pass runs it.
            Step::Park => {
                return Err(Halt::Error(ConductorError::Missing("a park node's reason")));
            }
            Step::Push => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let head = need(&facts.head, "a commit")?;
                if self.worktree_moved(ticket.id, worktree, head)? {
                    return Ok(());
                }
                // No lane or conductor token may push a workflow edit: the
                // push is held for a role with the `workflows` grant, and a
                // `permissions:` change asks the owner too.
                let read = self.git.workflow_files(worktree)?;
                let remote = read.remote.as_ref();
                let edits = super::workflow_edits(&read.files);
                if !edits.paths.is_empty() {
                    let branch = pr_branch(ticket, worktree);
                    let question = self.store.hold_push(
                        self.held(ticket.id),
                        head,
                        &branch,
                        remote,
                        &edits,
                    )?;
                    return Err(Halt::Park(workflow_edit(step, head, &edits, question)));
                }
                // An open PR's body is written again at every push: the
                // latest fix's blocks and the role decisions recorded since
                // it was last set. It is set before the push: a body that
                // fails to set then leaves nothing pushed, so the PR read
                // does not find a head the record lacks. Idempotent, so a
                // pass that dies before the event sets it again.
                self.set_pr_body(ticket, facts)?;
                // The branch was on the remote when the worktree was made. The
                // push itself refuses to make it again if it was deleted since.
                let pushed = self.git.push(worktree);
                // A branch that put a workflow back to the base branch's
                // content passes the blob compare and may still be refused
                // for want of `workflows`: it parks all the same, with no
                // question, since the content is the base branch's.
                if let Err(PortError::Failed { message, .. }) = &pushed
                    && let Some(paths) = super::refused_for_workflows(message)
                {
                    let edits = super::WorkflowEdits {
                        paths,
                        ..Default::default()
                    };
                    let branch = pr_branch(ticket, worktree);
                    self.store
                        .hold_push(self.held(ticket.id), head, &branch, remote, &edits)?;
                    return Err(Halt::Park(workflow_edit(step, head, &edits, None)));
                }
                let commit = match (pushed, &ticket.branch) {
                    (Err(PortError::BranchMissing { .. }), Some(branch)) => {
                        return Err(branch_missing(step, branch));
                    }
                    (pushed, _) => pushed?,
                };
                // The push holds no workflow change, so none of
                // `permissions:`: a question a held push asked the owner is
                // closed as withdrawn (parks.md section 3b).
                self.store.withdraw_permissions(ticket.id)?;
                Event::Pushed { commit }
            }
            Step::OpenPr => {
                let github = self.github.for_ticket(ticket.id);
                // The ticket as it is now: the pass's copy may be an edit
                // behind.
                let current = self.store.ticket(ticket.id)?;
                let pr = github.open_pr(&OpenPr {
                    repo: ticket.repo.clone(),
                    branch: pr_branch(ticket, need(&facts.worktree, "a worktree")?),
                    head: need(&facts.pushed, "a pushed commit")?.clone(),
                    title: current.title.clone(),
                    body: self.pr_body(&current, None)?,
                    draft: self.config().pull_requests.draft,
                    labels: self.config().pull_requests.labels.clone(),
                })?;
                // `open_pr` sets the body on a PR already open for the branch,
                // opened before `pr.opened` was recorded or by hand. A role
                // decision recorded while it ran is not in that body, so the
                // body is built again and set. Idempotent.
                // An edit made while it ran is in neither the title nor the
                // body.
                let edited = self.store.ticket(ticket.id)?;
                if edited.revision != current.revision {
                    github.set_pr_title(&ticket.repo, pr, &edited.title)?;
                }
                if self.has_role_decisions(ticket.id)? || edited.revision != current.revision {
                    let body = self.pr_body(ticket, None)?;
                    github.set_pr_body(&ticket.repo, pr, &body)?;
                }
                Event::PrOpened { pr }
            }
            // The position is "run wait-CI" only once the PR read shows every
            // check green on the pushed commit, so all that is left is to say so.
            Step::WaitCi => {
                // A merge of main that a pass made and died before recording
                // is not in the commit CI ran on: it is recorded first, and
                // the check, push and CI wait run on it.
                let worktree = need(&facts.worktree, "a worktree")?;
                if self.unrecorded_head(ticket.id, worktree, need(&facts.head, "a commit")?)? {
                    return Ok(());
                }
                let commit = need(&facts.pushed, "a pushed commit")?.clone();
                // A pass that died after GitHub accepted a rerun and before
                // `wait_ci.rerun` left green checks and no rerun in the
                // record. `GitHub::past_reruns` only reads: any run already past
                // its first attempt is the rerun of a pass that died, so it
                // is recorded now and the pass after it takes the
                // passed-on-rerun path. A failed run nobody reran is not one.
                if facts.rerun.as_ref() != Some(&commit) {
                    let github = self.github.for_ticket(ticket.id);
                    let Reruns { runs, tests } = github.past_reruns(&ticket.repo, &commit)?;
                    if !runs.is_empty() {
                        let event = Event::RerunRequested {
                            commit,
                            tests,
                            runs,
                        };
                        self.append(ticket.id, &event)?;
                        return Ok(());
                    }
                }
                if facts.rerun.as_ref() == Some(&commit) && !facts.rerun_tests.is_empty() {
                    let passed = Event::CiPassed {
                        commit: commit.clone(),
                    };
                    let tests = &facts.rerun_tests;
                    self.flakes_seen(ticket, &commit, tests, Seen::Ci, Some(passed))?;
                    return Ok(());
                }
                Event::CiPassed { commit }
            }
            // CI builds the merge with main. When main moved, a rerun cannot
            // help: merge main and let the check, push and CI wait run on the
            // merged head, with its own check repair. Only a branch that has
            // main's head already asks for a rerun.
            Step::RerunCi => return self.rerun_ci_step(at),
            // The check, push and CI wait then run on the new head as after
            // a fix; a clean merge of main asks for no new review or verify,
            // so a ticket at the merge step goes back to it. A conflict is
            // left in progress and sent to a fix job, every time. Neither is
            // counted: a failed repair parks, and `no_progress` and the
            // spend brake stop a loop.
            Step::MergeMain => return self.merge_main_step(at, brief),
            Step::Review => return self.review_step(at, brief),
            Step::Fix => return self.fix_step(at, brief),
            Step::Verify => return self.verify_step(at, brief),
            Step::Merge => {
                // A merge hold wins over every other rule at merge, the
                // `fixes_main` pass through a red main included (move.md,
                // section 3): the ticket keeps its place and waits.
                self.check_merge_hold(ticket.id)?;
                // A head that touches the second review's paths waits for
                // that review or the role's approval; its first sight is
                // recorded, and the walk then runs the review.
                if self.check_second_review(ticket.id, facts)? {
                    return Ok(());
                }
                let pr = *need(&facts.pr, "a pull request")?;
                let head = need(&facts.pushed, "a pushed commit")?;
                let github = self.github.for_ticket(ticket.id);
                // A draft PR reaches merge once its last review round ends
                // with no open finding, its head green on `draft_checks`.
                // Yard marks it ready with its own credentials; the next pass
                // expects `required_checks`, so the merge waits on them
                // (move.md, "Draft pull requests").
                if self.config().pull_requests.draft && !facts.marked_ready {
                    return self.mark_ready(ticket.id, &ticket.repo, pr, facts);
                }
                // One merge at a time per repo that sets `merge_check`: the
                // check and the merge call run under the repo's merge lock,
                // so no other yard merge lands between them (t-473). A
                // ticket that finds it held waits, and its next pass reads
                // main and checks again.
                let lock = match &self.config().merge_check {
                    Some(_) => Some(self.merge_lock(ticket)?),
                    None => None,
                };
                // The PR's title and body are written, and the commit read,
                // before the base is read for the check: the two writes can
                // wait on GitHub, and the base must not move after the read
                // that the check and the merge are guarded by. Read before
                // the merge record is begun, so a failed read leaves no
                // record open.
                let squash = self.squash(ticket, pr, facts)?;
                let mut checked_base = None;
                if let Some(command) = &self.config().merge_check {
                    // The merge call guards the PR head only, not the base the
                    // check read. The base is read before the check and again
                    // right before the merge call (below); a move in between
                    // is a wait, and the next pass checks the merge with the
                    // new base. The sliver after the second read is GitHub's.
                    let before = github.base_head(&ticket.repo)?;
                    if !self.merge_check(ticket, run, facts, head, command)? {
                        return Ok(());
                    }
                    checked_base = Some(before);
                }
                let gate = ReviewGate::of(self.store);
                {
                    let Some(_act) = self.gated(&gate, Act::Post, ticket.id, facts)? else {
                        return Err(Halt::Wait(Step::Merge, Wait::Fenced));
                    };
                    if self.asked_again(ticket.id, head, facts, false)? {
                        return Ok(());
                    }
                    self.store.record_review_post(
                        ticket.id,
                        &ticket.repo,
                        head,
                        facts.review_epoch,
                    )?;
                    github.post_status(&ticket.repo, head, ReviewStatus::Approved)?;
                }
                // A 405 clears on its own often enough (a check still due, main
                // merged at the same moment, a branch behind under a strict
                // ruleset) that it is a wait, not a pass error (#172).
                if let Some(before) = checked_base {
                    let after = github.base_head(&ticket.repo)?;
                    if before != after {
                        let message = "the base branch moved after the merge check; \
                                       the merge is checked again against it"
                            .to_string();
                        let event = Event::MergeRefused {
                            commit: head.clone(),
                            message: message.clone(),
                            count: facts.merge_refusals + 1,
                        };
                        self.append(ticket.id, &event)?;
                        return Err(Halt::Wait(Step::Merge, Wait::MergeRefused(message)));
                    }
                }
                let Some(_act) = self.gated(&gate, Act::Merge, ticket.id, facts)? else {
                    return Err(Halt::Wait(Step::Merge, Wait::Fenced));
                };
                // The status on the head must be the one posted under this
                // counter; one posted under a lower one, or with none recorded,
                // is not merged on.
                if self.asked_again(ticket.id, head, facts, true)? {
                    return Ok(());
                }
                // A lock whose lease ran out may be another's by now: this
                // pass does not merge, and takes its turn again.
                if let Some(lock) = &lock
                    && !lock.renew()?
                {
                    let lease = self.config().merge_lock_lease;
                    // Nobody else took it: the wait names this ticket, and
                    // the next pass takes it again.
                    let holder = self.store.merge_lock_holder(&ticket.repo)?;
                    return Err(merge_lock_wait(
                        &ticket.repo,
                        holder.unwrap_or(ticket.id),
                        lease,
                    ));
                }
                // The merge check can run for minutes: a hold set while it
                // ran is read again here. The read and a record that the call
                // is under way are one transaction, and a hold set after it
                // is refused until the call ends (however long it takes), so
                // no hold that was set is passed by the merge.
                if let Some(hold) = self.store.begin_merge(self.held(ticket.id))? {
                    return Err(Halt::Wait(Step::Merge, merge_held(&hold)));
                }
                // The keeper marks the lock lost when it cannot keep it, and
                // the call, which can sleep and retry, does not send then,
                // nor with no more than a request's timeout left on the lease:
                // the lock is dropped while it is still this ticket's, and
                // the pass takes its turn again (D-473-3).
                let merged = match &lock {
                    Some(lock) => {
                        github.merge_unless_lost(&ticket.repo, pr, head, &squash, &lock.watch())
                    }
                    None => github.merge(&ticket.repo, pr, head, &squash),
                };
                if let Err(error) = self.store.end_merge(ticket.id) {
                    // The record is cleared by the ticket's next claim.
                    eprintln!("yardd: ending {}'s merge record: {error}", ticket.id);
                }
                let commit = self.merge_result(ticket, pr, head, facts, lock.as_ref(), merged)?;
                // Recorded before the lock goes (t-565).
                self.append(ticket.id, &Event::Merged { pr, commit })?;
                drop(lock);
                return Ok(());
            }
            Step::AfterMerge => return self.after_merge(ticket, facts),
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// Launch a job of `kind` for [`Self::step`] and wait for it: each job
    /// reads the tier when it launches, since a role may have changed it
    /// since this pass started and a step may launch more than one job.
    fn step_job(
        &self,
        at: StepRun<'_>,
        kind: JobKind,
        worktree: &Worktree,
        brief: String,
        findings: Vec<Finding>,
        on: Option<&CommitSha>,
    ) -> Result<(JobId, JobResult), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            authors,
            ..
        } = at;
        let spec = JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings,
            authors: authors.to_vec(),
            builder: None,
            // A diagnosis a role ran again walks the `deep` list
            // (review-rounds.md, section 2b; D-155-1); one after a
            // capture or a reopen walks the ordinary one (move.md, 4a).
            tier: match (kind, facts.diagnose_deep) {
                (JobKind::Diagnose, true) => Tier::Deep,
                _ => self.tier(ticket.id, step)?,
            },
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        };
        self.job(step, run, &spec, on)
    }

    /// [`Self::step`]'s `Build` arm, in its own frame (t-470).
    fn build_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let brief = with_diagnosis(brief, facts, self.diagnosis_report(ticket.id)?);
        // A build job that succeeded after every job the record names
        // is this build's job, its `build.done` lost: a record from
        // before a job ended with its event. Its work is taken, not
        // done again.
        let events = self.store.events(ticket.id)?;
        let last = events
            .iter()
            .filter_map(|row| row.payload["job"].as_i64())
            .max();
        // A job a `nothing_built` park named built nothing, and
        // unparking asks for a build that can act on the guidance:
        // that job is not taken again.
        let spent: Vec<&str> = events
            .iter()
            .filter(|row| row.name == "parked" && row.payload["reason"] == "nothing_built")
            .flat_map(|row| row.payload["logs"].as_array().into_iter().flatten())
            .filter_map(|log| log.as_str())
            .collect();
        let done = self
            .store
            .jobs(ticket.id)?
            .into_iter()
            .rev()
            .find(|job| job.kind == JobKind::Build)
            .filter(|job| job.state == Some(JobState::Succeeded))
            .filter(|job| !self.asked_question(job.id))
            .filter(|job| Some(job.id.0) > last)
            .filter(|job| !spent.contains(&job.log.as_deref().unwrap_or_default()));
        let (job, log) = match done {
            Some(done) => (done.id, done.log.unwrap_or_default()),
            None => {
                let (job, result) =
                    self.step_job(at, JobKind::Build, worktree, brief, Vec::new(), None)?;
                (job, result.log)
            }
        };
        // As in a fix: a pass that died after the commit leaves
        // nothing to commit, and the head is where the worktree is.
        // A branch with no commit main lacks has nothing to push or
        // review: the job built nothing.
        let commit = match self.git.changed(worktree)? {
            true => {
                let message = format!("{}: {}", ticket.id, ticket.title);
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false if !self.git.ahead_of_main(worktree)? => {
                self.save_wip(ticket.id, job)?;
                return Err(Halt::Park(ParkReport {
                    step,
                    reason: ParkReason::NothingBuilt,
                    seen: last_lines(&read_report(&log), NOTHING_BUILT_LINES),
                    logs: vec![log],
                }));
            }
            false => self.git.current_head(worktree)?,
        };
        self.save_wip(ticket.id, job)?;
        Ok(self.append(ticket.id, &Event::Built { job, commit })?)
    }

    /// [`Self::step`]'s `Check` arm, in its own frame (t-470).
    fn check_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?;
        // The head's job is sent back to repair a failed check.
        if let Some(failure) = facts.check_failed.as_ref() {
            let authors = authors.to_vec();
            return self.repair(
                ticket,
                run,
                facts,
                worktree,
                failure,
                brief,
                authors.to_vec(),
            );
        }
        // The repair ended blocked on a red main: wait for main, then
        // merge it in, which the check runs on.
        if facts.check_main_red.as_ref() == Some(commit) {
            // Only a main that is not red ends the wait: one still
            // running its checks has not shown the failure gone, and
            // one whose failed checks are all outside `main_checks`
            // is not red (repos.md section 4).
            let (red, running) = self.main_read(ticket)?;
            if running || red.is_some() {
                let what = red.map_or_else(
                    || "the checks still running on main".to_string(),
                    |red| red.what(),
                );
                return Err(Halt::Wait(step, Wait::MainRed(what)));
            }
            if self.merge_main_before_rerun(ticket.id, worktree)? {
                return Ok(());
            }
        }
        // A merge of main a pass made and died before recording is
        // recorded as such, so it keeps its repair grant.
        if self.unrecorded_head(ticket.id, worktree, commit)? {
            return Ok(());
        }
        let commit = commit.clone();
        // A check job a dead pass left running is reattached to, not
        // answered by a receipt: it may be running yet. Its command
        // and `check_env` are the ones it started under, which this
        // pass cannot read back, so its pass is never receipted. A
        // worktree with uncommitted changes is not the tree the
        // receipt names: it is checked as it is, and receipts nothing.
        let receipt = match self.store.unfinished_job(ticket.id, JobKind::Check)? {
            Some(_) => None,
            // A check after an unchanged repair or `--recheck` is
            // asked for fresh: no receipt answers it.
            None if facts.repair_unchanged.is_some() || facts.recheck => None,
            // The check that lost its lane token is run again as a new job
            // (D-497-1): a receipt another ticket wrote meanwhile would
            // answer it with no job, no token and no base run.
            None if facts.token_lost.contains(&commit) => None,
            None => self.receipt_key(ticket, worktree, &commit, None)?,
        };
        let receipt = match receipt {
            Some(_) if self.git.changed(worktree)? => None,
            receipt => receipt,
        };
        if let Some(key) = &receipt
            && let Some(job) = self.store.receipt(key, self.receipt_window())?
        {
            let receipt = Some(job);
            let event = Event::Checked {
                job,
                commit,
                receipt,
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        let spec = JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: self.tier(ticket.id, step)?,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        };
        let (job, state, result, _) = self.run_job(step, run, &spec, Some(&commit), false)?;
        // A commit made while the check ran was not checked.
        if self.worktree_moved(ticket.id, worktree, &commit)? {
            return Ok(());
        }
        if state == JobState::Failed {
            return self.check_ended(ticket, facts, job, commit, result);
        }
        // A check that changes a file, as one that rewrites a lock
        // file, leaves no receipt: what it passed is not the tree.
        let receipt = match receipt {
            Some(key) if !self.git.changed(worktree)? => Some(key),
            _ => None,
        };
        // A check that failed and passed its rerun passed: what
        // failed is recorded as flaky with it (contracts.md). Its
        // receipt follows the record, never comes before it: a pass
        // that died between the two would find the receipt, and
        // pass the check with its sightings lost.
        let flakes = Self::local_flakes(ticket, state, &result);
        let event = Event::Checked {
            job,
            commit: commit.clone(),
            receipt: None,
        };
        if !flakes.is_empty() {
            self.flakes_seen(ticket, &commit, &flakes, Seen::Local(job), Some(event))?;
            if let Some(key) = receipt {
                self.store.write_receipt(&key, job)?;
            }
            return Ok(());
        }
        if let Some(key) = receipt {
            self.store.write_receipt(&key, job)?;
        }
        Ok(self.append(ticket.id, &event)?)
    }

    /// [`Self::step`]'s `RerunCi` arm, in its own frame (t-470).
    fn rerun_ci_step(&self, at: StepRun<'_>) -> Result<(), Halt> {
        let StepRun {
            ticket, facts, pr, ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        // A head the record does not give comes first: a merge a pass
        // made and died before recording, or a commit by hand.
        if self.unrecorded_head(ticket.id, worktree, need(&facts.head, "a commit")?)? {
            return Ok(());
        }
        // On a red main, a head that fails only what fails on main
        // waits for main, with no rerun, fix or park: once main is
        // green the merge below takes its fix in and CI runs again.
        // The ticket marked to fix main is not held by its own red.
        if !ticket.fixes_main
            && let Some(PrRead::Ready(snapshot)) = pr
        {
            let failed: Vec<&str> = snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Failed)
                .map(|check| check.name.as_str())
                .collect();
            if !failed.is_empty()
                && let Some(red) = self.red_main(ticket)?
                && red.covers(&failed)
            {
                let step = next_step(self.shape(ticket), facts);
                return Err(Halt::Wait(step, Wait::MainRed(red.what())));
            }
        }
        if self.merge_main_before_rerun(ticket.id, worktree)? {
            return Ok(());
        }
        // Main is in the branch: a check no rerun can help parks now.
        if let Some(PrRead::Ready(snapshot)) = pr
            && let (Some(seen), _, _) = failed_checks(facts, &snapshot.checks)
        {
            return Err(Halt::Park(ParkReport {
                step: next_step(self.shape(ticket), facts),
                reason: ParkReason::CiFailed,
                seen,
                logs: Vec::new(),
            }));
        }
        let commit = need(&facts.pushed, "a pushed commit")?.clone();
        let github = self.github.for_ticket(ticket.id);
        match github.rerun_failed(&ticket.repo, &commit)? {
            Rerun::Requested { runs, tests } => {
                let event = Event::RerunRequested {
                    commit,
                    tests,
                    runs,
                };
                self.append(ticket.id, &event)?;
                // GitHub can show the old failed checks just after a
                // rerun is asked for, so read the PR again later.
                Err(Halt::Wait(Step::WaitCi, Wait::Rerun))
            }
            Rerun::NotYet => Err(Halt::Wait(Step::WaitCi, Wait::FailedRunNotDone)),
            Rerun::Refused(reason) => {
                let failed: Vec<&str> = match pr {
                    Some(PrRead::Ready(snapshot)) => snapshot
                        .checks
                        .iter()
                        .filter(|check| check.state == CheckState::Failed)
                        .map(|check| check.name.as_str())
                        .collect(),
                    _ => Vec::new(),
                };
                Err(Halt::Park(ParkReport {
                    step: next_step(self.shape(ticket), facts),
                    reason: ParkReason::CiFailed,
                    seen: format!(
                        "CI failed on {}; {RERUN_REFUSED}: {reason}",
                        failed.join(", ")
                    ),
                    logs: Vec::new(),
                }))
            }
        }
    }

    /// [`Self::step`]'s `MergeMain` arm, in its own frame (t-470).
    fn merge_main_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            ticket,
            run,
            facts,
            pr,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        if let Some(pending) = &facts.merge_repair {
            return self.repair_merge(
                ticket,
                run,
                facts,
                worktree,
                pending,
                brief,
                authors.to_vec(),
            );
        }
        // A pass that died after the merge commit and before its
        // event, or a role that resolved a conflict by hand, left the
        // worktree ahead of the record: a merge of main is recorded
        // now and the pass goes on. Any other new head is a commit by
        // hand, which the reviews must see. Main is merged only onto
        // the recorded head, so no merge hides such a commit.
        let head = self.git.current_head(worktree)?;
        let recorded = need(&facts.head, "a commit")?;
        if recorded != &head {
            match self.git.is_main_merge(worktree, &head, recorded)? {
                true => {
                    let event = Event::MainMerged {
                        commit: head.clone(),
                    };
                    self.append_merge(ticket.id, worktree, event, &head)?;
                }
                false => self.append(ticket.id, &Event::WorktreeMoved { commit: head })?,
            }
            return Ok(());
        }
        // A branch behind main after a refused merge, not a conflict:
        // GitHub's refusals bound these merges, and a read of
        // `behind` that is stale is a refused merge to try again, not
        // a conflict (#172).
        let behind = matches!(pr, Some(PrRead::Ready(read)) if read.behind && !read.conflicting());
        let seen = match self.git.merge_main(worktree)? {
            MergeMain::Merged(commit) => {
                self.append_new_merge(ticket.id, worktree, &commit, |commit| Event::MainMerged {
                    commit,
                })?;
                return Ok(());
            }
            MergeMain::Conflict { main, paths } => {
                self.start_merge_repair(ticket.id, main, paths)?;
                return Ok(());
            }
            // The ruling's merge of main found main already in the
            // branch: nothing to merge or repair there. A check that
            // failed on this head goes to its repair, with the ruling
            // in its brief; any other head, one the check passed on
            // included, runs the check first, and a failure then goes
            // to the repair. The ruling never parks again here
            // (D-239-2, D-239-4, D-244-1).
            MergeMain::UpToDate if facts.merge_owed => {
                if let Some(failure) = &facts.owed_failure {
                    let authors = authors.to_vec();
                    return self.repair(
                        ticket,
                        run,
                        facts,
                        worktree,
                        failure,
                        brief,
                        authors.to_vec(),
                    );
                }
                return self.step(Step::Check, ticket, run, facts, pr);
            }
            MergeMain::UpToDate if behind => {
                return self.step(Step::Merge, ticket, run, facts, pr);
            }
            // The ruling's check passed on this head: its answer is
            // given, and GitHub's conflict read is waited on, not
            // parked on a second time (D-244-1).
            MergeMain::UpToDate if facts.ruled_check.as_ref() == Some(recorded) => {
                return Err(Halt::Wait(
                    next_step(self.shape(ticket), facts),
                    Wait::StaleConflict,
                ));
            }
            MergeMain::UpToDate => {
                // GitHub's view of main is ahead of the fetch, or its
                // answer is stale: merging again would loop in this pass.
                "GitHub reports the pull request conflicts with main, and main is \
                 already merged into the branch"
                    .to_string()
            }
        };
        // The step that read the conflict: the CI wait or the merge.
        Err(Halt::Park(ParkReport {
            step: next_step(self.shape(ticket), facts),
            reason: ParkReason::MergeConflict,
            seen,
            logs: Vec::new(),
        }))
    }

    /// [`Self::step`]'s `Review` arm, in its own frame (t-470).
    fn review_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let mut brief = format!("{brief}\n\n{}", self.author_claims(ticket)?);
        // A review of a red main's fix is told so, with main's failing
        // checks, and marks what says the change leaves main red (order.md,
        // Amendment 2026-12-12).
        let asked = match self.fixing_red_main(ticket)? {
            Some(red) => {
                brief.push_str(&format!("\n\n{}", red_main_review(&ticket.repo, &red)));
                true
            }
            None => false,
        };
        // The code review, then the behaviour review: one per pass
        // of the loop, each recorded with its findings.
        // Then the review of a merge of main's resolution, when one
        // is due.
        let due = {
            let shape = self.shape(ticket);
            shape.pipeline.review_due(shape, facts).map(|node| {
                let kind = match node.kind {
                    crate::conductor::pipeline::NodeType::Review(kind) => kind,
                    _ => ReviewKind::Code,
                };
                (kind, node.name.clone())
            })
        };
        let (kind, review_node) = match due {
            Some((kind, name)) => (kind, name),
            None if !facts.resolution.is_empty() => (
                ReviewKind::Merge,
                self.shape(ticket)
                    .pipeline
                    .review_node(ReviewKind::Merge)
                    .to_string(),
            ),
            None if facts.second_review_runs()
                && !facts
                    .reviewed_nodes
                    .iter()
                    .any(|node| node == SECOND_REVIEW) =>
            {
                return self.second_review_step(at, brief, asked);
            }
            None => return Err(Halt::Error(ConductorError::Missing("a review to run"))),
        };
        let job_kind = match kind {
            ReviewKind::Behaviour => JobKind::Behaviour,
            _ => JobKind::Review,
        };
        // A review left behind by a pass that died is the review of
        // the commit it started on: on another head it is discarded,
        // so a head adopted since is never merged on an old review.
        let (job, result) = match &facts.resolution[..] {
            resolutions if !resolutions.is_empty() && kind == ReviewKind::Merge => {
                // Every merge of main still unread goes in: a second
                // merge never hides the resolution of the first.
                let mut sections = Vec::new();
                for resolved in resolutions {
                    let resolution = self
                        .git
                        .resolution(worktree, &resolved.commit)?
                        .unwrap_or_default();
                    sections.push(resolution_section(ticket, resolved, &resolution));
                }
                let spec = JobSpec {
                    models: None,
                    command: None,
                    quota: Default::default(),
                    not_harness: Vec::new(),
                    head: None,
                    builds: None,
                    token: None,
                    ticket: ticket.id,
                    ticket_kind: ticket.kind,
                    kind: JobKind::Review,
                    worktree: worktree.path.clone(),
                    brief,
                    revision: ticket.revision,
                    findings: Vec::new(),
                    authors: authors.to_vec(),
                    builder: None,
                    tier: self.tier(ticket.id, step)?,
                    repair: None,
                    conflict: None,
                    merge_review: Some(sections.join("\n\n")),
                    activation: None,
                    docs: String::new(),
                    lane: Default::default(),
                    token_limit: None,
                    slot: None,
                };
                self.job(step, run, &spec, Some(&commit))?
            }
            _ => self.step_job(at, job_kind, worktree, brief, Vec::new(), Some(&commit))?,
        };
        let JobOutput::Review {
            findings,
            blocks_main,
        } = result.output
        else {
            return Err(unusable(step, job_kind, result));
        };
        // The findings and `review.done` go in together, so the record
        // never shows a review without the findings that block it.
        let causes = findings.iter().map(|(_, cause)| *cause).collect();
        let event = |review, findings: &[FindingId]| {
            let (commit, findings) = (commit.clone(), findings.to_vec());
            Event::Reviewed {
                job,
                review,
                commit,
                findings,
                kind,
                causes,
                node: Some(review_node.clone()),
            }
            .to_record()
        };
        let by = self.recorded_by(job, job_kind)?;
        let event = |review, findings: &[FindingId]| {
            event(review, findings).map(|record| recorded_by(record, by.as_deref()))
        };
        let held = self.held(ticket.id);
        self.store.record_review_marked(
            held,
            kind,
            &commit,
            job,
            &findings,
            &blocks_main,
            !asked,
            event,
        )?;
        self.defer_for_red_main(ticket)?;
        Ok(())
    }

    /// Main of `ticket`'s repo when the ticket carries the `fixes_main`
    /// mark and main is red; `None` otherwise, and then the normal rounds
    /// apply.
    fn fixing_red_main(&self, ticket: &Ticket) -> Result<Option<RedMain>, PortError> {
        if !ticket.fixes_main {
            return Ok(None);
        }
        self.red_main(ticket)
    }

    /// While `ticket` fixes a red main, settle each open finding the
    /// reviewer did not mark `blocks_main` as a follow-up ticket, so only
    /// those go back to a fix (order.md, Amendment 2026-12-12). A `spec_gap`
    /// finding is deferred the same way; one marked `blocks_main` parks as
    /// any. Nothing is deferred while an open finding has the cause
    /// `environment`: that verify ran on a broken host and runs again. A
    /// finding of a review whose brief did not ask about red main (`unasked`)
    /// is not deferred: the reviewer never assessed `blocks_main`.
    /// How many findings it deferred.
    fn defer_for_red_main(&self, ticket: &Ticket) -> Result<usize, Halt> {
        let open = self.store.open_findings(ticket.id)?;
        if open.is_empty() || self.fixing_red_main(ticket)?.is_none() {
            return Ok(0);
        }
        if open
            .iter()
            .any(|finding| finding.cause == crate::store::Cause::Environment)
        {
            return Ok(0);
        }
        let max = self.config().title_max;
        let deferred: Vec<(FindingId, NewTicket)> = open
            .iter()
            .filter(|finding| !finding.blocks_main && !finding.unasked)
            .map(|finding| (finding.id, follow_up_ticket(ticket, finding, max)))
            .collect();
        if !deferred.is_empty() {
            self.store.defer_findings(
                self.held(ticket.id),
                &deferred,
                ticket.milestone.as_deref(),
            )?;
        }
        Ok(deferred.len())
    }

    /// The `second_review` node's review: a code review by a model family
    /// none of the ticket's build, fix and first review jobs used, of a head
    /// that touches the repo's `second_review` paths. With no family left
    /// it waits as a second review does, until `role` approves.
    fn second_review_step(&self, at: StepRun<'_>, brief: String, asked: bool) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let paths = facts
            .second_review
            .as_ref()
            .map(|due| due.paths.join(", "))
            .unwrap_or_default();
        let brief = format!(
            "{brief}\n\n## Second review\n\nThe diff touches paths this repo names for a \
             second review: {paths}. Read the whole change, those paths most closely.\n\n{}",
            self.author_claims(ticket)?
        );
        // The first reviews' families, besides the authors': every review
        // job started up to the last first review the record names, a
        // failed attempt on a family included. Jobs after it are this
        // round's second review's own attempts.
        let events = self.events(ticket.id)?;
        let reviews = |second: bool| {
            events.iter().filter_map(move |event| match event {
                Event::Reviewed {
                    job, node, kind, ..
                } if (node
                    .as_deref()
                    .unwrap_or(crate::conductor::event::default_review_node(*kind))
                    == SECOND_REVIEW)
                    == second =>
                {
                    Some(*job)
                }
                _ => None,
            })
        };
        let last_first = reviews(false).max();
        let earlier_seconds: Vec<JobId> = reviews(true).collect();
        let mut families = authors.to_vec();
        for job in self.store.jobs(ticket.id)? {
            if let Some(family) = job.family
                && matches!(job.kind, JobKind::Review | JobKind::Behaviour)
                && Some(job.id) <= last_first
                && !earlier_seconds.contains(&job.id)
                && !families.contains(&family)
            {
                families.push(family);
            }
        }
        let role = self
            .config()
            .second_review
            .as_ref()
            .map_or_else(String::new, |gate| gate.role.clone());
        let none_left = |step| {
            Halt::Wait(
                step,
                Wait::SecondReview(format!(
                    "no third model family is configured in the review list (used: {}): \
                     the merge waits for {role}'s approval of {commit} (`yard approve`)",
                    families.join(", ")
                )),
            )
        };
        let third = StepRun {
            authors: &families,
            ..at
        };
        let (job, result) = match self.step_job(
            third,
            JobKind::Review,
            worktree,
            brief,
            Vec::new(),
            Some(&commit),
        ) {
            Ok(done) => done,
            Err(Halt::Wait(step, Wait::NoModel(_))) => return Err(none_left(step)),
            Err(Halt::Wait(step, Wait::Quota(_, out)))
                if out.iter().all(|why| {
                    families
                        .iter()
                        .any(|family| *why == crate::ports::job_runner::live::family_why(family))
                }) =>
            {
                return Err(none_left(step));
            }
            Err(halt) => return Err(halt),
        };
        let JobOutput::Review {
            findings,
            blocks_main,
        } = result.output
        else {
            return Err(unusable(step, JobKind::Review, result));
        };
        let kind = ReviewKind::Code;
        let causes = findings.iter().map(|(_, cause)| *cause).collect();
        let event = |review, findings: &[FindingId]| {
            let (commit, findings) = (commit.clone(), findings.to_vec());
            Event::Reviewed {
                job,
                review,
                commit,
                findings,
                kind,
                causes,
                node: Some(SECOND_REVIEW.to_string()),
            }
            .to_record()
        };
        let by = self.recorded_by(job, JobKind::Review)?;
        let event = |review, findings: &[FindingId]| {
            event(review, findings).map(|record| recorded_by(record, by.as_deref()))
        };
        let held = self.held(ticket.id);
        self.store.record_review_marked(
            held,
            kind,
            &commit,
            job,
            &findings,
            &blocks_main,
            !asked,
            event,
        )?;
        self.defer_for_red_main(ticket)?;
        Ok(())
    }

    /// [`Self::step`]'s `Fix` arm, in its own frame (t-470).
    fn fix_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun { ticket, facts, .. } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        // A red main's fix sends only what leaves main red to a fix: a
        // pass that stopped after a review, or a mark set since, defers the
        // rest here. With nothing left, the next pass moves on.
        if facts.fix_owed.is_none()
            && self.defer_for_red_main(ticket)? > 0
            && self.store.open_findings(ticket.id)?.is_empty()
        {
            return Ok(());
        }
        // Findings held for surveyor wait on it, not on a fix.
        let mut findings = self.store.open_findings(ticket.id)?;
        findings.retain(|finding| !facts.surveyor.contains(&finding.id));
        // A ruling on a `ci_failed` park: the fix is for CI, with the
        // ruling in the amendments, and is sent no finding.
        let brief = match facts.fix_owed {
            Some(ParkReason::CiFailed) => {
                findings.clear();
                let commit = need(&facts.pushed, "a pushed commit")?;
                let github = self.github.for_ticket(ticket.id);
                let logs = github.failed_logs(&ticket.repo, commit)?;
                format!("{brief}\n\n{}", ci_failure(commit, &logs))
            }
            // A ruling sent a held workflow change back: the fix
            // acts on the ruling, on the paths the park named, and
            // is sent no finding (parks.md section 3b).
            Some(ParkReason::WorkflowEdit) => {
                findings.clear();
                let paths = self.held_paths(ticket.id)?;
                format!("{brief}\n\n{}", workflow_sent_back(&paths))
            }
            _ => brief,
        };
        // A ruling on a `surveyor` park: the fix acts on it.
        let brief = self.with_answered_park(ticket.id, facts, brief)?;
        let round = facts.fixes + 1;
        let sent: Vec<FindingId> = findings.iter().map(|finding| finding.id).collect();
        let workflow = facts.fix_owed == Some(ParkReason::WorkflowEdit);
        // Under each finding a verify kept open, that verify's file,
        // line and `why`, as it wrote them (t-292).
        let quotes = self.verify_quotes(ticket.id, &sent)?;
        let findings = fix_quotes::with_quotes(findings, &quotes);
        let (job, result) = self.step_job(at, JobKind::Fix, worktree, brief, findings, None)?;
        // The head is where the worktree is, not what the record says:
        // a crash after the commit leaves nothing to commit on the
        // resumed pass, and the record still holds the old head. A
        // fix that refuted every finding changed no file, so the head
        // stays and the verify judges the refutations on the report.
        let commit = match self.git.changed(worktree)? {
            true => {
                let message = match workflow {
                    true => format!("{}: the workflow change, as ruled", ticket.id),
                    false => format!("{}: fix review findings, round {round}", ticket.id),
                };
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false => self.git.current_head(worktree)?,
        };
        self.save_wip(ticket.id, job)?;
        // The fix's claims and evidence are its form's: a finding it
        // gave no `fixed` claim for is unclaimed, and shown to the
        // verify first. A fix that recorded no form claims nothing.
        let form = self
            .store
            .handoff(job)?
            .map(|handoff| handoff.form)
            .unwrap_or_default();
        let claims: Vec<(FindingId, String)> = form_claims(&form)
            .into_iter()
            .map(|(id, word, line)| (id, format!("{word}: {line}")))
            .collect();
        let unclaimed: Vec<FindingId> = sent
            .iter()
            .copied()
            .filter(|id| {
                !form_claims(&form)
                    .iter()
                    .any(|(of, word, _)| of == id && word == "fixed")
            })
            .collect();
        // Each finding's evidence goes in with `fix.done`, commit or
        // none: a fix that only measured still reaches the verify
        // and the PR body. Evidence for a finding it was not sent is
        // noted and left out.
        let mut evidence_notes = Vec::new();
        let mut events = Vec::new();
        // A claim that answers a verify's reason as not fixed or
        // already fixed and quotes none of it is a smell (D-292-1).
        for (finding, line, why) in fix_quotes::unquoted_answers(&form_claims(&form), &quotes) {
            events.push(Event::PipelineSmell {
                job,
                finding,
                smell: fix_quotes::WHY_NOT_QUOTED.to_string(),
                line,
                why,
            });
        }
        for (finding, text) in form_evidence(&form) {
            match sent.contains(&finding) {
                true => events.push(Event::FindingEvidence { job, finding, text }),
                false => evidence_notes.push(evidence::Note {
                    finding,
                    case: evidence::Case::NotSent,
                }),
            }
        }
        events.push(Event::Fixed {
            job,
            commit,
            round,
            report: Some(result.log),
            findings: sent,
            unclaimed,
            evidence_notes,
            claims,
        });
        let rows = events
            .iter()
            .map(Event::to_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::Json)?;
        self.store.append_held_all(self.held(ticket.id), &rows)?;
        Ok(())
    }

    /// [`Self::step`]'s `Verify` arm, in its own frame (t-470).
    fn verify_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let base = need(&facts.fix_base, "the commit before the fix")?;
        // A fix that changed no file is not pushed, so its evidence
        // reaches the PR body here. Idempotent, as at a push.
        if base == &commit {
            self.set_pr_body(ticket, facts)?;
        }
        let diff = match base == &commit {
            true => format!(
                "The fix changed no file: the head is still {commit} and the diff is \
                 empty. Judge each refutation on the evidence in the fix report."
            ),
            false => format!(
                "`git diff {base}..{commit}`: judge the findings against it, and add \
                 only a new P1 on a line this diff added or changed."
            ),
        };
        // The fix's claims, from its form.
        let report = match &facts.fix_claims[..] {
            [] => "(the fix recorded no claims)".to_string(),
            claims => claims
                .iter()
                .map(|(id, line)| format!("- F-{}: {line}", id.0))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let findings = self.store.open_findings(ticket.id)?;
        let claims = self.author_claims(ticket)?;
        let brief = format!(
            "{brief}\n\n{claims}\n## Fix diff\n\n{diff}\n\n## Fix report\n\nThe fix job's \
             claims, one per finding it named (`fixed`, `not_a_defect` or `cannot`, \
             with its line), to check, not facts:\n\n{report}{}{}\n\n## Title limit\n\n\
             Each title in `titles` is at most {} characters.",
            unmatched_notes(&findings, facts),
            unquoted_note(&facts.unquoted, &facts.open_findings, &commit),
            self.config().title_max,
        );
        // A verify left behind by a pass that died judged the fix on
        // the commit it started on: on another head, such as one
        // adopted since, it is discarded and a fresh one runs.
        let (job, result) = self.step_job(
            at,
            JobKind::Verify,
            worktree,
            brief,
            claimed(findings.clone(), facts),
            Some(&commit),
        )?;
        let JobOutput::Verify {
            open,
            new,
            surveyor,
            preexisting,
            mut causes,
            elsewhere,
            reading,
            quotes,
            titles,
        } = result.output
        else {
            return Err(unusable(step, JobKind::Verify, result));
        };
        // An open finding needs a line, quoted from the verified
        // commit, that still shows it, and why the fix's test does
        // not cover it; without both it is unverified (D-203-1). A
        // finding held for surveyor, or whose cause is `environment`,
        // is not a defect on a line.
        let mut unquoted = Vec::new();
        for id in &open {
            let environment = causes
                .iter()
                .chain(&facts.causes)
                .find(|(known, _)| known == id)
                .is_some_and(|(_, cause)| *cause == crate::store::Cause::Environment);
            if surveyor.contains(id) || environment {
                continue;
            }
            let quoted = match quotes.iter().find(|(known, _)| known == id) {
                Some((_, quote)) if !quote.why.trim().is_empty() => {
                    self.git
                        .has_line(worktree, &commit, &quote.file, &quote.line)?
                }
                _ => false,
            };
            if !quoted {
                unquoted.push(*id);
            }
        }
        let sent: Vec<FindingId> = findings.iter().map(|finding| finding.id).collect();
        // A title key that names no pre-existing finding and no
        // `elsewhere` string is ignored, and the verify's event
        // records it (descriptions.md, section 7).
        let max = self.config().title_max;
        let stray: Vec<&str> = titles
            .keys()
            .filter(|key| match title_key(key) {
                Some(TitleKey::Finding(id)) => !preexisting.contains(&id),
                Some(TitleKey::Elsewhere(n)) => n >= elsewhere.len(),
                None => true,
            })
            .map(String::as_str)
            .collect();
        let mut warnings: Vec<String> = Vec::new();
        if !stray.is_empty() {
            warnings.push(format!(
                "`titles` names no pre-existing finding or `elsewhere` string: {}; ignored",
                stray.join(", ")
            ));
        }
        // A pre-existing finding or an `elsewhere` string is filed as a
        // ticket only when the code it cites is on main as it says: a
        // branch behind main can make main's later changes read as the
        // branch's (D-506-1). One that fails stays on this ticket, closed,
        // and the verify's event says it was not found on main.
        let mut filed_preexisting = Vec::new();
        for finding in findings
            .iter()
            .filter(|finding| preexisting.contains(&finding.id))
        {
            if self.holds_on_main(worktree, &finding.body)? {
                let title = given_title(&titles, TitleKey::Finding(finding.id));
                filed_preexisting
                    .push((finding.id, preexisting_ticket(ticket, finding, title, max)));
            } else {
                // Listed as pre-existing, so `older` whether or not a ticket
                // is filed (review-rounds.md, sections 1a-1b).
                causes.retain(|(id, _)| *id != finding.id);
                causes.push((finding.id, crate::store::Cause::Older));
                warnings.push(format!(
                    "finding {} not found on main as cited; no ticket filed",
                    finding.id.0
                ));
            }
        }
        let preexisting = filed_preexisting;
        let mut filed_elsewhere = Vec::new();
        for (n, text) in elsewhere.into_iter().enumerate() {
            if self.holds_on_main(worktree, &text)? {
                let title = given_title(&titles, TitleKey::Elsewhere(n));
                let new = sighting_ticket(ticket, &text, title, max);
                filed_elsewhere.push((text, new));
            } else {
                warnings.push(format!(
                    "elsewhere:{n} not found on main as cited; no ticket filed: {text}"
                ));
            }
        }
        let elsewhere = filed_elsewhere;
        let warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
        // Closing, filing, the new findings and `verify.done` go in
        // together, so the record never shows a verify without what it
        // closed, filed and added.
        let event = |open: &[FindingId], surveyor: &[FindingId], causes: &Causes| {
            let (open, surveyor) = (open.to_vec(), surveyor.to_vec());
            let commit = commit.clone();
            Event::Verified {
                reading: reading.clone(),
                job,
                commit,
                unquoted: unquoted
                    .iter()
                    .copied()
                    .filter(|id| open.contains(id))
                    .collect(),
                open,
                surveyor,
                causes: causes.clone(),
                node: Some(self.shape(ticket).pipeline.verify_node(facts).to_string()),
                warning: warning.clone(),
            }
            .to_record()
        };
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &sent,
            open: &open,
            surveyor: &surveyor,
            new: &new,
            preexisting: &preexisting,
            causes: &causes,
            elsewhere: &elsewhere,
        };
        let by = self.recorded_by(job, JobKind::Verify)?;
        let event = |open: &[FindingId], surveyor: &[FindingId], causes: &Causes| {
            event(open, surveyor, causes).map(|record| recorded_by(record, by.as_deref()))
        };
        self.store
            .record_verify(self.held(ticket.id), verdict, event)?;
        self.defer_for_red_main(ticket)?;
        Ok(())
    }

    /// Whether the code `text` cites is on main as it says: every file it
    /// cites is at `origin/<main>` as it is now, and the code it quotes is in
    /// one of them. A text that cites no file cannot be shown to hold: it
    /// does not.
    fn holds_on_main(&self, worktree: &Worktree, text: &str) -> Result<bool, ConductorError> {
        let (paths, quotes) = citation(text);
        if paths.is_empty() {
            return Ok(false);
        }
        for path in &paths {
            if !self.git.main_holds(worktree, path, &[])? {
                return Ok(false);
            }
        }
        if quotes.is_empty() {
            return Ok(true);
        }
        for path in &paths {
            if self.git.main_holds(worktree, path, &quotes)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Mark the draft PR `pr` ready and record it. An error that may clear
    /// (a 5xx, a timeout, a rate limit) is recorded and waited out once, as
    /// any GitHub call's is; a refusal, or a second such error, parks
    /// `ready_failed` with GitHub's status and message (D-631-1).
    fn mark_ready(
        &self,
        ticket: TicketId,
        repo: &str,
        pr: PrNumber,
        facts: &Facts,
    ) -> Result<(), Halt> {
        let error = match self.github.for_ticket(ticket).mark_ready(repo, pr) {
            Ok(()) => {
                self.append(ticket, &Event::PrMarkedReady { pr })?;
                return Ok(());
            }
            Err(error) => error,
        };
        if matches!(error, PortError::RateLimited { .. }) && !facts.ready_retried {
            let message = error.to_string();
            self.append(ticket, &Event::PrReadyRetry { pr, message })?;
            return Err(error.into());
        }
        // A lost claim is no answer from GitHub: the pass stops.
        if matches!(error, PortError::ClaimLost { .. }) {
            return Err(error.into());
        }
        Err(Halt::Park(ParkReport {
            step: Step::Merge,
            reason: ParkReason::ReadyFailed,
            seen: format!("yard could not mark PR #{pr} ready: {error}"),
            logs: Vec::new(),
        }))
    }

    /// A wait at merge if the ticket carries a merge hold.
    fn check_merge_hold(&self, ticket: TicketId) -> Result<(), Halt> {
        match self.store.merge_hold(ticket)? {
            Some(hold) => Err(Halt::Wait(Step::Merge, merge_held(&hold))),
            None => Ok(()),
        }
    }

    /// The merge's second review rule (move.md, "A second review for named
    /// paths"). A pushed head whose diff touches the repo's `second_review`
    /// paths merges once a third model family's review of it ended with no
    /// open finding, or `role` approved it; one whose diff changes what a
    /// required check does merges only on `role`'s approval. The first
    /// sight of what a head touches is recorded as `second_review.due`, and
    /// `true` says so: the walk runs again and finds the review due.
    fn check_second_review(&self, ticket: TicketId, facts: &Facts) -> Result<bool, Halt> {
        let config = self.config();
        let Some(gate) = &config.second_review else {
            return Ok(false);
        };
        let worktree = need(&facts.worktree, "a worktree")?;
        let head = need(&facts.pushed, "a pushed commit")?;
        let changed = self.git.changed_paths(worktree)?;
        let paths = crate::config::paths_under(&gate.paths, &changed);
        let check = crate::config::paths_under(&gate.check_paths, &changed);
        if paths.is_empty() && check.is_empty() {
            return Ok(false);
        }
        if facts
            .approvals
            .iter()
            .any(|(role, approved)| *role == gate.role && approved == head)
        {
            return Ok(false);
        }
        let due = crate::conductor::position::SecondReviewDue {
            head: head.clone(),
            paths,
            check,
            role: gate.role.clone(),
        };
        if facts.second_review.as_ref() != Some(&due) {
            self.append(
                ticket,
                &Event::SecondReviewDue {
                    head: due.head,
                    paths: due.paths,
                    check: due.check,
                    role: due.role,
                },
            )?;
            return Ok(true);
        }
        let approve = format!("{}'s approval of {head} (`yard approve`)", gate.role);
        if !due.check.is_empty() {
            return Err(Halt::Wait(
                Step::Merge,
                Wait::SecondReview(format!(
                    "{approve}: the diff changes what a required check does: {}",
                    due.check.join(", ")
                )),
            ));
        }
        if facts
            .reviewed_nodes
            .iter()
            .any(|node| node == SECOND_REVIEW)
        {
            // A fix after the second review's findings may have run on the
            // reviewer's own family: the review then no longer stands.
            let events = self.events(ticket)?;
            let reviewer = events.iter().rev().find_map(|event| match event {
                Event::Reviewed {
                    job, node, kind, ..
                } if node
                    .as_deref()
                    .unwrap_or(crate::conductor::event::default_review_node(*kind))
                    == SECOND_REVIEW =>
                {
                    Some(*job)
                }
                _ => None,
            });
            let family = match reviewer {
                Some(job) => self
                    .store
                    .jobs(ticket)?
                    .into_iter()
                    .find(|j| j.id == job)
                    .and_then(|j| j.family),
                None => None,
            };
            if let Some(family) = family
                && self.store.author_families(ticket)?.contains(&family)
            {
                return Err(Halt::Wait(
                    Step::Merge,
                    Wait::SecondReview(format!(
                        "{approve}: the second review ran on {family}, which also wrote a fix \
                         of this ticket"
                    )),
                ));
            }
            return Ok(false);
        }
        Err(Halt::Wait(
            Step::Merge,
            Wait::SecondReview(format!(
                "a review by a third model family or {approve}: the diff touches {}",
                due.paths.join(", ")
            )),
        ))
    }

    /// The effective review tier of a job the step launches. The first time the
    /// branch's diff touches a deep path, the conductor records a raise to deep,
    /// which holds for the rest of the ticket. Other steps launch no job and
    /// read the tier as it stands.
    ///
    /// Reads the record and the set tier afresh on every call, so a raise or a
    /// role's change made during this pass is seen by the next job.
    fn tier(&self, ticket: TicketId, step: Step) -> Result<Tier, Halt> {
        let facts = Facts::fold(&self.events(ticket)?);
        let set = self.store.ticket(ticket)?.tier;
        let launches = matches!(
            step,
            Step::Questions
                | Step::Diagnose
                | Step::Build
                | Step::Check
                | Step::Review
                | Step::Fix
                | Step::Verify
        );
        if let (Some(worktree), true, None) = (&facts.worktree, launches, facts.raised) {
            let paths = self.git.changed_paths(worktree)?;
            if touches_deep(&self.config().deep_paths, &paths) {
                let to = Tier::Deep;
                self.append(ticket, &Event::TierRaised { to, paths })?;
                return Ok(to);
            }
        }
        Ok(facts.tier(set))
    }

    /// What every model job is started with: the ticket, then its settled
    /// decisions and amendments, which override the ticket text.
    fn brief(&self, ticket: &Ticket, existing: Option<&str>) -> Result<String, StoreError> {
        let mut brief = ticket_text(&ticket.title, &ticket.body);
        if let Some(existing) = existing {
            brief.push_str(&format!("\n\n{existing}"));
        }
        brief.push_str("\n\n## Amendments\n\n");
        brief.push_str(&amendments(self.store, ticket.id)?);
        brief.push_str("\n## Messages from yard\n\n");
        brief.push_str(crate::sends::HOW_IT_ARRIVES);
        brief.push('\n');
        // A job whose start is recorded but whose process never ran (the
        // conductor died between) is started again with this brief.
        let handed: Vec<i64> = self
            .store
            .jobs(ticket.id)?
            .iter()
            .filter(|job| job.handle.is_some())
            .map(|job| job.id.0)
            .collect();
        if let Some(found) = crate::store::pending_override(&self.store.events(ticket.id)?, &handed)
        {
            brief.push_str(&override_section(found));
        }
        Ok(brief)
    }

    /// Main's known failing tests (order.md section 4, DECISION-trial-1),
    /// read fresh for each brief, each by exact name once with the ticket
    /// that owns it: first each test an open host ticket of the repo names
    /// (the check's base run filed it, `host.filed`), with that ticket;
    /// then, while main is red, each test main's head's failed CI logs name,
    /// read with the repo's `failed_test_pattern`, with the ticket marked
    /// `fixes_main` (`None`: no fix ticket yet). Empty with neither: a test
    /// whose host ticket closed, or that main's CI no longer fails, is not
    /// listed.
    fn known_failures(
        &self,
        ticket: &Ticket,
    ) -> Result<Vec<(String, Option<TicketId>)>, ConductorError> {
        let mut known: Vec<(String, Option<TicketId>)> = self
            .store
            .open_host_failures(&ticket.repo)?
            .into_iter()
            .map(|(test, host)| (test, Some(host)))
            .collect();
        let Some(commit) = self.red_main(ticket)?.and_then(|red| red.commit) else {
            return Ok(known);
        };
        let pattern = self
            .config()
            .failed_test_pattern
            .as_ref()
            .and_then(|patterns| patterns.compile().ok());
        let fix = self.store.red_main_fix(&ticket.repo)?;
        let github = self.github.for_ticket(ticket.id);
        for FailedLog { log, .. } in github.failed_logs(&ticket.repo, &commit)? {
            for test in crate::ports::github::log_failed_tests(pattern.as_ref(), &log) {
                if !known.iter().any(|(listed, _)| *listed == test) {
                    known.push((test, fix));
                }
            }
        }
        Ok(known)
    }

    /// For a ticket whose work exists on its `branch`, the paragraph that
    /// says so (move.md section 4). The PR is read live; with no open PR the
    /// paragraph names none.
    fn existing_work(&self, ticket: &Ticket) -> Result<Option<String>, ConductorError> {
        let Some(branch) = &ticket.branch else {
            return Ok(None);
        };
        let github = self.github.for_ticket(ticket.id);
        let open = match github.find_pr(&ticket.repo, branch)? {
            Some(pr) if github.fetch_pr(&ticket.repo, pr)?.state == PrState::Open => Some(pr),
            _ => None,
        };
        let pr = open
            .map(|pr| format!(" (PR #{})", pr.0))
            .unwrap_or_default();
        let text = self
            .config()
            .briefs
            .fill(EXISTING_WORK_BRIEF, &[("pr", &pr)])
            .map_err(|message| PortError::Failed {
                port: "briefs",
                message,
            })?;
        Ok(Some(text.trim_end().to_string()))
    }

    /// The PR body (descriptions.md, section 4): the link line, the
    /// ticket's problem and outcome, the latest `CHANGED:` and `CHECK:`
    /// blocks a build or fix job gave, the ticket's Done when, its role and
    /// owner decisions, each with its id and who made it, each finding's
    /// latest evidence from a fix job, then `note`.
    fn pr_body(&self, ticket: &Ticket, repairs: Option<&str>) -> Result<String, ConductorError> {
        self.with_pr_parts(ticket, repairs, |_, parts| {
            describe::render(&self.config.pr_template, parts)
        })
    }

    /// The squash commit's title, `<PR title> (#N)`, and message, from the
    /// parts the PR is written from now (descriptions.md, section 4a): a
    /// branch commit's message never reaches main's log. The PR's title and
    /// body are written from the same parts first, so the commit is what the
    /// PR shows, whatever the ticket's title or issue was when the PR opened.
    fn squash(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        facts: &Facts,
    ) -> Result<Squash, ConductorError> {
        let repairs = (!facts.repairs.is_empty()).then(|| merge_note(&facts.repairs));
        let (title, body, message) =
            self.with_pr_parts(ticket, repairs.as_deref(), |ticket, parts| {
                (
                    ticket.title.clone(),
                    describe::render(&self.config.pr_template, parts),
                    describe::squash_message(&self.config.pr_template, parts),
                )
            })?;
        let github = self.github.for_ticket(ticket.id);
        github.set_pr_title(&ticket.repo, pr, &title)?;
        github.set_pr_body(&ticket.repo, pr, &body)?;
        Ok(Squash {
            title: format!("{} (#{pr})", describe::unlink_closing(&title)),
            message,
        })
    }

    /// `make` given the ticket as stored now and the parts of its PR body.
    fn with_pr_parts<T>(
        &self,
        ticket: &Ticket,
        repairs: Option<&str>,
        make: impl FnOnce(&Ticket, &describe::Parts<'_>) -> T,
    ) -> Result<T, ConductorError> {
        // The ticket read at the pass's start may be an edit behind.
        let ticket = &self.store.ticket(ticket.id)?;
        // The newest author handoff's four fields. A ticket whose jobs
        // ended before handoffs has none, and its description none of them.
        let newest = self.store.newest_author_handoff(ticket.id)?;
        // A handoff of a configured form gives the PR only the fields that
        // form marks for `pr`.
        let for_pr = newest
            .as_ref()
            .and_then(|handoff| self.store.configured_fields(handoff, "pr"));
        let lines = |field: &str| {
            if for_pr
                .as_ref()
                .is_some_and(|fields| !fields.iter().any(|name| name == field))
            {
                return None;
            }
            let text: &str = newest.as_ref().map_or("", |handoff| handoff.text(field));
            let lines: Vec<String> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_string)
                .collect();
            (!lines.is_empty()).then_some(lines)
        };
        let weakened = lines("weakened")
            .filter(|lines| !(lines.len() == 1 && lines[0].trim().eq_ignore_ascii_case("none")));
        let (changed, check, left_out) = (lines("changed"), lines("check"), lines("left_out"));
        let decisions = self.store.decisions(ticket.id)?;
        let decisions = decisions
            .iter()
            .filter(|decision| pr_lists(decision))
            .map(|decision| {
                let by = match decision.kind {
                    DecisionKind::Owner => OWNER,
                    _ => decision.decided_by.as_deref().unwrap_or("a role"),
                };
                format!("- {} ({by}): {}", decision.name(), decision.text)
            })
            .collect();
        // A capture ticket's PR names its parent's issue and closes nothing:
        // the parent waits on the next sighting (move.md, section 4a).
        let link = match ticket.github_issue.filter(|_| !ticket.internal) {
            Some(issue) => Some(format!("Closes #{issue}")),
            None => match self.store.capture_parent(ticket.id)? {
                Some(parent) => self
                    .store
                    .ticket(parent)?
                    .github_issue
                    .map(|issue| format!("Refs #{issue}")),
                None => None,
            },
        };
        let evidence = Facts::fold(&self.events(ticket.id)?).evidence;
        Ok(make(
            ticket,
            &describe::Parts {
                link,
                ticket_body: &ticket.body,
                changed,
                check,
                left_out,
                weakened,
                decisions,
                evidence,
                repairs,
                note: None,
            },
        ))
    }

    /// Write an open PR's body again, with the repaired merges of main
    /// when there are any. Nothing when no PR is open.
    fn set_pr_body(&self, ticket: &Ticket, facts: &Facts) -> Result<(), ConductorError> {
        let Some(pr) = facts.pr else {
            return Ok(());
        };
        let repairs = (!facts.repairs.is_empty()).then(|| merge_note(&facts.repairs));
        let body = self.pr_body(ticket, repairs.as_deref())?;
        self.github
            .for_ticket(ticket.id)
            .set_pr_body(&ticket.repo, pr, &body)?;
        Ok(())
    }

    /// Whether the ticket has a role or owner decision, which its PR body
    /// lists.
    fn has_role_decisions(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let decisions = self.store.decisions(ticket)?;
        Ok(decisions.iter().any(pr_lists))
    }

    /// Whether the worktree's head is a commit other than `head`, the one
    /// the record gives. When it is, append `worktree.moved` with it: the
    /// record takes it as the head, not yet checked.
    fn worktree_moved(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<bool, ConductorError> {
        let commit = self.git.current_head(worktree)?;
        if &commit == head {
            return Ok(false);
        }
        self.append(ticket, &Event::WorktreeMoved { commit })?;
        Ok(true)
    }

    /// [`Git::locate`] for the ticket: from its saved work unless its newest
    /// move gave work up ([`crate::dispatcher::saved_given_up`]).
    ///
    /// After a move, before the new host has made its worktree: one this
    /// host holds from an earlier stay is removed first, so it is not taken
    /// for the ticket's current one. A move with `--from-branch` that named a
    /// start of its own (`after_job` in `placement.moved`) starts there, and
    /// the host's local branch is reset to it: the commits it holds are the
    /// work given up (D-396-1). A ticket that moved with `saved: "none"`
    /// has no work to restore, and when nothing is pushed either it gets a
    /// fresh worktree from the branch's initial base, not a park.
    fn locate(&self, ticket: &Ticket, recorded: &Worktree) -> Result<Located, ConductorError> {
        let events = self.store.events(ticket.id)?;
        let moved = crate::dispatcher::unrooted_move(&events);
        if moved.is_some() {
            self.git.remove_worktree(&ticket.repo, ticket.id)?;
        }
        let gave_up = moved.filter(|event| event.payload["after_job"].is_i64());
        let start = match gave_up.map(|event| event.payload["saved"].as_str()) {
            Some(Some("none")) => Start::Base,
            Some(Some(commit)) if commit != "branch" => Start::Commit(CommitSha(commit.into())),
            _ if crate::dispatcher::saved_given_up(&events) => Start::Branch,
            _ => Start::Wip,
        };
        let branch = ticket.branch.as_deref();
        let located = self
            .git
            .locate(&ticket.repo, ticket.id, recorded, branch, &start)?;
        let nothing_saved = moved.is_some_and(|event| event.payload["saved"] == "none");
        if located == Located::Missing && nothing_saved && ticket.branch.is_none() {
            // Never from the wip ref: a save that failed or went unrecorded
            // may have moved it, and that work was given up.
            let worktree = self.git.fresh_worktree(&ticket.repo, ticket.id)?;
            let commit = self.git.current_head(&worktree)?;
            return Ok(Located::Rerooted { worktree, commit });
        }
        Ok(located)
    }

    /// Once a pass, before the first step that uses the worktree: when the
    /// recorded one is not on its host under the roots, as after the ticket
    /// moved hosts or the roots changed, the runner makes one from the
    /// ticket's pushed branch or saved head and this appends
    /// `worktree.rerooted`, and `worktree.moved` when its head is not the
    /// recorded one. Whether it moved: the pass folds the record again. With
    /// nothing pushed to start from, the ticket parks `job_failed`.
    fn relocate(
        &self,
        located: &mut bool,
        step: Step,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<bool, Halt> {
        let Some(recorded) = &facts.worktree else {
            return Ok(false);
        };
        if *located || facts.worktree_removed || matches!(step, Step::Claim | Step::AfterMerge) {
            return Ok(false);
        }
        match self.locate(ticket, recorded)? {
            Located::Here => {
                *located = true;
                Ok(false)
            }
            Located::Rerooted { worktree, commit } => {
                let mut events = vec![Event::WorktreeRerooted {
                    from: recorded.path.clone(),
                    worktree,
                    commit: commit.clone(),
                }];
                if facts.head.as_ref().is_some_and(|head| *head != commit) {
                    events.push(Event::WorktreeMoved { commit });
                }
                // One transaction: a pass cut between the two would find the
                // new worktree located and never record its head.
                let rows = events.iter().map(row).collect::<Result<Vec<_>, _>>()?;
                self.store.append_held_all(self.held(ticket.id), &rows)?;
                *located = true;
                Ok(true)
            }
            Located::Missing => Err(Halt::Park(ParkReport {
                step,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "no worktree at {} and no pushed branch",
                    recorded.path.display()
                ),
                logs: Vec::new(),
            })),
        }
    }

    /// The first step after an unpark: whether the worktree, clean, is at a
    /// head other than the one the record gives, as a role that committed a
    /// repair there leaves it. When it is, that head is recorded before any
    /// step judges the old one (a CI failure on it included): a merge of main
    /// onto the recorded head as `wait_ci.merged_main`, which keeps the
    /// reviews (with `merge.resolved` when git's own merge does not give its
    /// tree), and any other commit as `worktree.moved`, which both reviews
    /// read again. A dirty worktree is
    /// left to the step, which parks as before.
    fn unparked_head(&self, ticket: &Ticket, facts: &Facts) -> Result<bool, ConductorError> {
        let (true, false, Some(worktree), Some(recorded)) = (
            facts.unparked,
            facts.worktree_removed,
            &facts.worktree,
            &facts.head,
        ) else {
            return Ok(false);
        };
        // A ticket just moved here has its worktree made by the step.
        if crate::dispatcher::unrooted_move(&self.store.events(ticket.id)?).is_some() {
            return Ok(false);
        }
        // A worktree not where the record has it is re-rooted by the step.
        if self.locate(ticket, worktree)? != Located::Here {
            return Ok(false);
        }
        let ticket = ticket.id;
        let commit = self.git.current_head(worktree)?;
        if &commit == recorded || self.git.changed(worktree)? {
            return Ok(false);
        }
        match self.git.is_main_merge(worktree, &commit, recorded)? {
            true => {
                let event = Event::MainMerged {
                    commit: commit.clone(),
                };
                self.append_merge(ticket, worktree, event, &commit)?;
            }
            false => self.append(ticket, &Event::WorktreeMoved { commit })?,
        }
        Ok(true)
    }

    /// Whether the worktree's head is a commit other than `head`, the one the
    /// record gives, made while CI was failing or waiting, or before the
    /// local check. A merge of main
    /// onto `head` is the merge a pass made and died before recording: it is
    /// recorded as
    /// [`Event::MainMergedBeforeRerun`]. Any other commit, a merge of another
    /// branch included, is someone's by hand: `worktree.moved`, checked with
    /// no repair.
    fn unrecorded_head(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<bool, ConductorError> {
        let commit = self.git.current_head(worktree)?;
        if &commit == head {
            return Ok(false);
        }
        match self.git.is_main_merge(worktree, &commit, head)? {
            true => {
                let event = Event::MainMergedBeforeRerun {
                    commit: commit.clone(),
                };
                self.append_merge(ticket, worktree, event, &commit)?;
            }
            false => self.append(ticket, &Event::WorktreeMoved { commit })?,
        }
        Ok(true)
    }

    /// `tests` failed on `commit` and passed when rerun, in CI or in the
    /// local check (`seen`). Record each one's sighting, file a flake ticket
    /// for each one seen before, open again one closed quiet, and append
    /// `then`: one transaction, so a pass that dies writes none of it and
    /// the next pass counts no sighting twice. The earlier sightings are read
    /// in that transaction too, so of two tickets' first sightings the later
    /// one files.
    fn flakes_seen(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        tests: &[String],
        seen: Seen,
        then_event: Option<Event>,
    ) -> Result<(), ConductorError> {
        let (host, source, place, job) = match seen {
            Seen::Ci => ("ci".to_string(), "ci", "in CI", None),
            Seen::Local(job) => (
                self.config().host.clone(),
                "local",
                "in the local check",
                Some(job),
            ),
        };
        let mut file = Vec::new();
        let mut then = Vec::new();
        for test in tests {
            let body = format!(
                "`{test}` failed {place} on {commit} for {} and passed when rerun. \
                 It had done the same before, so it is flaky.",
                ticket.id
            );
            file.push((
                test.clone(),
                filed(ticket, format!("{FLAKY_TITLE}{test}"), body),
            ));
            then.push(row(&Event::FlakeSeen {
                test: test.clone(),
                commit: commit.clone(),
                host: host.clone(),
                source: source.to_string(),
                job,
            })?);
        }
        if let Some(event) = then_event {
            then.push(row(&event)?);
        }
        let held = self.held(ticket.id);
        self.store
            .file_seen_before(held, "flake.seen", "flake.filed", &file, &then)?;
        Ok(())
    }

    /// What the repair brief says of each failed test with an open flake
    /// ticket: the ticket and how often the test was seen flaky. It failed
    /// its rerun too, so it is this change's to fix all the same.
    fn known_flakes_note(&self, tests: &[String]) -> Result<String, ConductorError> {
        let mut note = String::new();
        for test in tests {
            if let Some(open) = self.store.open_flake_ticket(test)? {
                let seen = self.store.flake_sightings(test)?;
                note.push_str(&format!(
                    "\n`{test}` has an open flake ticket, {open}, seen flaky {seen} times. \
                     It failed its rerun on this head too, so treat the failure as real.\n"
                ));
            }
        }
        Ok(note)
    }

    /// The flakes a local check's rerun showed: the tests that failed the
    /// first run and passed the rerun, or, when a check whose failed tests
    /// were not read passed its whole rerun, the check itself as
    /// `check:<repo>`. Empty when the first run did not fail.
    fn local_flakes(ticket: &Ticket, state: JobState, result: &JobResult) -> Vec<String> {
        let JobOutput::Check { exit, flaky, .. } = &result.output else {
            return Vec::new();
        };
        if CheckEnd::of(exit) != CheckEnd::Failed {
            return Vec::new();
        }
        match (state, flaky.is_empty()) {
            (_, false) => flaky.clone(),
            (JobState::Succeeded, true) => vec![format!("check:{}", ticket.repo)],
            _ => Vec::new(),
        }
    }

    /// What a receipt for the check of `commit` on this host is keyed by:
    /// `None` when receipts are off for the repo or the runner cannot say
    /// what its check runs. With `merge_check`, the receipt of the repo's
    /// merge check in place of its check: that command under the same
    /// `check_env`, marked so it never answers the check itself, and the
    /// commits the merge was made of (`merged_of`), which its result depends
    /// on as well as the tree.
    fn receipt_key(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        commit: &CommitSha,
        merge_check: Option<(&str, &[String])>,
    ) -> Result<Option<ReceiptKey>, ConductorError> {
        self.receipt_key_of(ticket, worktree, commit, None, merge_check)
    }

    /// [`Conductor::receipt_key`] for a `command` node's `run` in place of
    /// the check's command line, with the check's environment.
    fn receipt_key_of(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        commit: &CommitSha,
        run: Option<&str>,
        merge_check: Option<(&str, &[String])>,
    ) -> Result<Option<ReceiptKey>, ConductorError> {
        let command = match self.config().receipt_days {
            0 => None,
            _ => self.jobs.check_command(),
        };
        let Some(mut command) = command else {
            return Ok(None);
        };
        if let (Some(run), Some(line)) = (run, command.first_mut()) {
            *line = run.to_string();
        }
        if let Some((merge_check, merged_of)) = merge_check
            && let Some(first) = command.first_mut()
        {
            *first = merge_check.to_string();
            command.insert(0, "merge_check".to_string());
            command.extend(merged_of.iter().cloned());
        }
        Ok(Some(ReceiptKey {
            repo: ticket.repo.clone(),
            tree: self.git.tree(worktree, commit)?,
            command_hash: command_hash(&command),
            // debt: no host reports a tools version yet (worker.md section
            // 9, W8). Every receipt holds the empty one until a worker does;
            // record the version here when it is reported.
            tools: String::new(),
            host: self.config().host.clone(),
        }))
    }

    /// A `command` node's run on the head (`docs/design/pipeline.md`,
    /// section 1): as the check, through the build slot with the check's
    /// environment, its own timeout if it sets one. A run that exits other
    /// than 0, or changes or adds a file, is `command.failed`, naming the
    /// files, and the node's `fail` edge sends the head's job back to repair
    /// it, as a failed check does. With `receipt = true` a pass leaves a
    /// receipt and a receipt answers a run on the same tree; without it,
    /// every new head runs the command again.
    fn command(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        brief: String,
    ) -> Result<(), Halt> {
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let shape = self.shape(ticket);
        let node = shape
            .pipeline
            .command_due(shape, facts)
            .ok_or(Halt::Error(ConductorError::Missing("a command node")))?;
        let command = node
            .command
            .clone()
            .ok_or(Halt::Error(ConductorError::Missing("a command node's run")))?;
        if self.unrecorded_head(ticket.id, worktree, &commit)? {
            return Ok(());
        }
        // A run a dead pass left is reattached to and receipts nothing, as
        // a check's; so is one on a worktree with uncommitted changes.
        let receipt = match (
            command.receipt,
            self.store.unfinished_job(ticket.id, JobKind::Check)?,
        ) {
            (true, None) => {
                self.receipt_key_of(ticket, worktree, &commit, Some(&command.run), None)?
            }
            _ => None,
        };
        let receipt = match receipt {
            Some(_) if self.git.changed(worktree)? => None,
            receipt => receipt,
        };
        if let Some(key) = &receipt
            && let Some(job) = self.store.receipt(key, self.receipt_window())?
        {
            let event = Event::CommandPassed {
                job,
                commit,
                node: node.name.clone(),
                receipt: Some(job),
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        let before = self.uncommitted(ticket)?;
        // The tree's content, not only its dirty paths: a file already dirty
        // that the command rewrites is a change too.
        let before_diff = self.git.worktree_diff(worktree)?;
        let spec = JobSpec {
            models: None,
            lane: Default::default(),
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand {
                run: command.run.clone(),
                timeout: command.timeout_secs.map(Duration::from_secs),
            }),
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: self.tier(ticket.id, Step::Command)?,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            token_limit: None,
        };
        let (job, state, result, _) =
            self.run_job(Step::Command, run, &spec, Some(&commit), false)?;
        if self.worktree_moved(ticket.id, worktree, &commit)? {
            return Ok(());
        }
        // What it changed or added: the paths uncommitted now that were not
        // before it ran. A command must leave the worktree as it found it.
        let files: Vec<String> = match self.git.changed(worktree)? {
            false => Vec::new(),
            true => {
                let after = self.uncommitted(ticket)?;
                let mut new: Vec<String> = after
                    .into_iter()
                    .filter(|path| !before.contains(path))
                    .collect();
                if new.is_empty() && before.is_empty() {
                    new.push("(the worktree)".to_string());
                }
                new
            }
        };
        let mut files = files;
        if files.is_empty() {
            let after_diff = self.git.worktree_diff(worktree)?;
            if after_diff != before_diff {
                // The files whose part of the diff is not what it was; a
                // diff that does not split by file is named as a whole.
                files = diff_files_changed(&before_diff, &after_diff);
                if files.is_empty() {
                    files.push("(the worktree)".to_string());
                }
            }
        }
        let node = node.name.clone();
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.clone(),
            _ => String::new(),
        };
        let end = CheckEnd::of(&exit);
        if state != JobState::Failed && files.is_empty() {
            let event = Event::CommandPassed {
                job,
                commit,
                node,
                receipt: None,
            };
            self.append(ticket.id, &event)?;
            if let Some(key) = receipt {
                self.store.write_receipt(&key, job)?;
            }
            return Ok(());
        }
        let short = commit.0[..commit.0.len().min(7)].to_string();
        let seen = match end {
            _ if state != JobState::Failed => None,
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut => None,
            CheckEnd::Lost if facts.lost.iter().filter(|c| **c == commit).count() < LOST_CHECKS => {
                return Ok(self.append(
                    ticket.id,
                    &Event::CheckLost {
                        job,
                        commit,
                        token_lost: false,
                    },
                )?);
            }
            CheckEnd::Lost => {
                let event = Event::CheckLost {
                    job,
                    commit: commit.clone(),
                    token_lost: false,
                };
                self.append(ticket.id, &event)?;
                return Err(Halt::Park(ParkReport {
                    step: Step::Command,
                    reason: ParkReason::Environment,
                    seen: format!(
                        "the command node {node} on {short} was lost {} times in a row, the                          last as `{exit}`: the host stopped it, or its wait for a build slot                          ran out (exit 75); no repair job started",
                        LOST_CHECKS + 1
                    ),
                    logs: vec![result.log],
                }));
            }
            CheckEnd::NotRun(exit) => Some(format!(
                "the command node {node} on {short} did not run to a result: {exit}"
            )),
        };
        // The head's job repairs it once, as a failed check; a head no job
        // made, or one whose repair is spent, parks.
        let seen = seen.or_else(|| {
            match (
                facts.head_job,
                facts.repaired || facts.repair_unchanged.is_some(),
            ) {
                (None, _) => Some(format!(
                    "the command node {node} failed on {short}, a head no build or fix job made: \
                 there is no job to send back to repair it"
                )),
                (Some(kind), true) => Some(format!(
                    "the command node {node} failed on {short} after the {kind} job's repair"
                )),
                (Some(_), false) => None,
            }
        });
        if let Some(seen) = seen {
            let seen = match files.is_empty() {
                true => seen,
                false => format!("{seen}; it changed {}", files.join(", ")),
            };
            return Err(Halt::Park(ParkReport {
                step: Step::Command,
                reason: ParkReason::JobFailed,
                seen,
                logs: vec![result.log],
            }));
        }
        let event = Event::CommandFailed {
            job,
            commit,
            node,
            files,
            log: result.log,
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// The paths uncommitted in the ticket's worktree.
    fn uncommitted(&self, ticket: &Ticket) -> Result<Vec<String>, ConductorError> {
        Ok(self
            .git
            .state(&ticket.repo, ticket.id)?
            .map(|state| state.uncommitted)
            .unwrap_or_default())
    }

    /// How old a receipt may be and still answer a check.
    fn receipt_window(&self) -> Duration {
        Duration::from_secs(u64::from(self.config().receipt_days) * 24 * 60 * 60)
    }

    /// The local check on `commit` ended with no pass. Only a check whose
    /// command ran and failed goes on to [`Conductor::check_failed`]. A lost
    /// check (exit 75, a signal, no exit) is recorded as `check.lost` and
    /// runs again with no repair, up to [`LOST_CHECKS`] times on the head;
    /// the next loss parks `environment`, as the host is at fault. A check
    /// killed at `check_timeout_secs` is a failed check and goes on as one
    /// (contracts.md). A check that never ran parks at once: no model can
    /// repair it, nor a failure whose exit is unknown.
    fn check_ended(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: CommitSha,
        result: JobResult,
    ) -> Result<(), Halt> {
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.as_str(),
            _ => "",
        };
        // The tests that passed their rerun are flaky, whatever the ones
        // that failed again lead to. A pass that died after recording them
        // reads the same result again: a sighting this check job already
        // has on the record is not counted twice, though the same test on
        // the same head seen by another check job's rerun is a sighting of
        // its own.
        let flakes = Self::local_flakes(ticket, JobState::Failed, &result);
        let recorded = self.events(ticket.id)?;
        let flakes: Vec<String> = flakes
            .into_iter()
            .filter(|test| {
                !recorded.iter().any(|event| {
                    matches!(event, Event::FlakeSeen { test: seen, job: by, .. }
                        if seen == test && *by == Some(job))
                })
            })
            .collect();
        if !flakes.is_empty() {
            self.flakes_seen(ticket, &commit, &flakes, Seen::Local(job), None)?;
        }
        let short = &commit.0[..commit.0.len().min(7)];
        // The check ran with a lane token its runner lost in yard's own
        // restart, so it had no base run: it runs again once as a new job
        // with a fresh token, and a second loss parks (D-497-1).
        if matches!(
            &result.output,
            JobOutput::Check {
                token_lost: true,
                ..
            }
        ) {
            if !facts.token_lost.contains(&commit) {
                let event = Event::CheckLost {
                    job,
                    commit,
                    token_lost: true,
                };
                return Ok(self.append(ticket.id, &event)?);
            }
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the local check on {short} failed, and lost its lane token in a restart of \
                     yard twice in a row, so no base run could check its failed tests"
                ),
                logs: vec![result.log],
            }));
        }
        let mut reason = ParkReason::JobFailed;
        let seen = match CheckEnd::of(exit) {
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut => {
                return self.check_failed(ticket, facts, job, commit, result);
            }
            CheckEnd::Lost if facts.lost.iter().filter(|c| **c == commit).count() < LOST_CHECKS => {
                let event = Event::CheckLost {
                    job,
                    commit,
                    token_lost: false,
                };
                return Ok(self.append(ticket.id, &event)?);
            }
            CheckEnd::Lost => {
                // Every lost check is on the record, the one that parks too.
                let event = Event::CheckLost {
                    job,
                    commit: commit.clone(),
                    token_lost: false,
                };
                self.append(ticket.id, &event)?;
                reason = ParkReason::Environment;
                format!(
                    "the local check on {short} was lost {} times in a row, the last as \
                     `{exit}`: the host stopped it, or its wait for a build slot ran out \
                     (exit 75); no repair job started",
                    LOST_CHECKS + 1
                )
            }
            CheckEnd::NotRun(exit) if exit.is_empty() => {
                format!("the local check on {short} failed with no exit recorded")
            }
            CheckEnd::NotRun(exit) => {
                format!("the local check on {short} did not run to a result: {exit}")
            }
        };
        Err(Halt::Park(ParkReport {
            step: Step::Check,
            reason,
            seen,
            logs: vec![result.log],
        }))
    }

    /// The local check on `commit` failed. A branch that lacks main's head
    /// is stale: whatever failed, main is merged in and the check runs again
    /// before any repair or base verdict (D-241-1). When the lane can repair
    /// it (a failed test the base does not share, or no test named), the head
    /// was made by a build or fix job, and that round has not used its
    /// repair, record `check.failed`: the next position sends the job back.
    /// Otherwise as [`Conductor::host_failure`].
    fn check_failed(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: CommitSha,
        result: JobResult,
    ) -> Result<(), Halt> {
        let worktree = need(&facts.worktree, "a worktree")?;
        if self.merge_main_before_rerun(ticket.id, worktree)? {
            return Ok(());
        }
        // A merge of main (clean or repaired) that fails the check sends the
        // lane's last build or fix back once, whatever the failed tests do on the
        // base: the merge's own grant (D-241-1). With that spent it is the
        // repair failing: no second repair and no host ticket.
        if facts.merge_grant && facts.head_job.is_some() && !facts.repaired {
            let (tests, running) = failure_of(&result.output);
            let log = result.log;
            let event = Event::CheckFailed {
                job,
                commit,
                tests,
                running,
                log,
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        // The check run again after a repair that changed nothing parks
        // when it fails: the repair said there was nothing to change, so
        // there is no second repair, and no host ticket. The park names the
        // failure the repair was sent, so a ruling can start the repair.
        if let Some(kind) = facts.repair_unchanged {
            let timed_out_again = matches!(&result.output,
                JobOutput::Check { exit, .. } if CheckEnd::of(exit) == CheckEnd::TimedOut);
            let earlier = facts
                .rerun_failure
                .iter()
                .map(|failure| failure.log.clone());
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: match timed_out_again {
                    true => format!(
                        "the {kind} job sent back to repair the failed local check changed \
                         nothing, and {}",
                        self.check_failed_seen(&result.output, true)
                    ),
                    false => format!(
                        "the {kind} job sent back to repair the failed local check changed \
                         nothing, and the check run again failed"
                    ),
                },
                logs: std::iter::once(result.log).chain(earlier).collect(),
            }));
        }
        // A check a ruling asked for (`answering`) is the one failure that
        // goes to the repair, on a repaired merge or a rerun too (D-239-2).
        // So is one `yard unpark --recheck` asked for on a head a build or
        // fix made: the host, not the change, failed the check before it.
        let ruled = facts.answering.is_some() || (facts.recheck && facts.head_job.is_some());
        if let Some(repair) = facts.repaired_merge.as_ref().filter(|_| !ruled) {
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::MergeConflict,
                seen: format!(
                    "merging main {} conflicts in {}, and {REPAIRED_MERGE_FAILED}",
                    repair.main,
                    repair.files.join(", ")
                ),
                logs: vec![result.log],
            }));
        }
        // The rerun after an unpark of a repair that changed nothing parks
        // when it fails: no second repair, and no host ticket. The park
        // names the failure it reran, so a ruling can start the repair.
        if facts.rerun_unchanged && !ruled {
            let earlier = facts
                .rerun_failure
                .iter()
                .map(|failure| failure.log.clone());
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: self.check_failed_seen(&result.output, true),
                logs: std::iter::once(result.log).chain(earlier).collect(),
            }));
        }
        // The suspects are the failed tests and, for a check killed at its
        // timeout, the ones still running then. One the base does not fail
        // (or no test named) is the lane's to repair; a base run killed at
        // its own timeout is main hanging, whatever it names.
        let tests = match &result.output {
            JobOutput::Check {
                failed_on_base,
                base_timed_out,
                ..
            } => {
                let suspects = suspects(&result.output);
                let main_hangs = *base_timed_out;
                let ours = suspects.is_empty()
                    || suspects.iter().any(|test| !failed_on_base.contains(test));
                // A `--recheck` run that fails goes to the repair, whatever
                // the base says.
                let rechecked = facts.recheck && facts.head_job.is_some();
                ((ours && !main_hangs) || rechecked).then(|| failure_of(&result.output))
            }
            _ => None,
        };
        // Every failed test fails on the base too, and a check of main's
        // `main_checks` is red: the failure is main's. No fix round or park: the ticket waits for
        // main, then merges it in and the check runs again (order.md,
        // section 4). The ticket marked to fix main is not held by its red.
        if tests.is_none()
            && !ticket.fixes_main
            && !suspects(&result.output).is_empty()
            && let Some(red) = self.red_main(ticket)?.filter(|red| !red.failed.is_empty())
        {
            let event = Event::CheckMainRed {
                job,
                commit,
                what: red.what(),
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        match tests {
            Some((tests, running)) if ruled || (facts.head_job.is_some() && !facts.repaired) => {
                let log = result.log;
                let event = Event::CheckFailed {
                    job,
                    commit,
                    tests,
                    running,
                    log,
                };
                Ok(self.append(ticket.id, &event)?)
            }
            // A head no build or fix made (a merge of main, at the CI wait
            // too) has no job to send back unasked: the failure is recorded,
            // so a ruling on the park starts a fix job carrying it, and the
            // ticket parks (t-711).
            Some((tests, running)) if facts.head_job.is_none() && !facts.repaired => {
                let seen = self.check_failed_seen(&result.output, false);
                let log = result.log;
                let event = Event::CheckFailed {
                    job,
                    commit,
                    tests,
                    running,
                    log: log.clone(),
                };
                self.append(ticket.id, &event)?;
                Err(Halt::Park(ParkReport {
                    step: Step::Check,
                    reason: ParkReason::JobFailed,
                    seen,
                    logs: vec![log],
                }))
            }
            _ => self.host_failure(ticket, job, commit, result, facts.repaired),
        }
    }

    /// Start the job that made the head again, with its brief and the failed
    /// check, and record its commit as `check.repaired`. A repair that leaves
    /// the head where it was is recorded as `check.unchanged`: the check runs
    /// again on it, a pass goes on, and a failure parks with no repair. A pass that died while the job ran waits on that job, and one
    /// that died after it finished takes its commit. A head that no build or
    /// fix job made, with no repair job started, is not sent back: it is
    /// recorded as moved and the check runs on it.
    #[allow(clippy::too_many_arguments)]
    fn repair(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        worktree: &Worktree,
        failure: &CheckFailed,
        brief: String,
        authors: Vec<String>,
    ) -> Result<(), Halt> {
        // A head no build or fix made (a merge) goes back to a fix job, when
        // a ruling asked for the repair.
        let kind = match (facts.head_job, &facts.answering) {
            (Some(kind), _) => kind,
            (None, Some(_)) => JobKind::Fix,
            // Its failure recorded, with no ruling yet (the park after it
            // was not recorded): park on it, so a ruling can start the fix.
            (None, None) => {
                return Err(Halt::Park(ParkReport {
                    step: Step::Check,
                    reason: ParkReason::JobFailed,
                    seen: format!("the {} job failed", JobKind::Check),
                    logs: vec![failure.log.clone()],
                }));
            }
        };
        // A repair job of an earlier pass: still running, or finished with its
        // event not yet recorded. Either way it is this failure's one repair,
        // and the head may already be its commit. Only a fresh repair needs the
        // head to be the one the record gives. The failure's check is the
        // newest check job: one a park named by its log has no id of its own.
        let jobs = self.store.jobs(ticket.id)?;
        let checked = jobs
            .iter()
            .filter(|job| job.kind == JobKind::Check)
            .map(|job| job.id);
        let after = checked.fold(failure.job, JobId::max);
        let recovered = jobs
            .into_iter()
            .rev()
            .find(|job| job.kind == kind && job.id > after);
        let running = recovered.as_ref().is_some_and(|job| job.state.is_none());
        let recovered = recovered
            .filter(|job| job.state == Some(JobState::Succeeded))
            .filter(|job| !self.asked_question(job.id));
        if !running
            && recovered.is_none()
            && self.worktree_moved(ticket.id, worktree, &failure.commit)?
        {
            return Ok(());
        }
        let (brief, findings) = match kind {
            // The findings the fix was sent, though a verify may have closed
            // them since: a failed check on a merge of main comes after it.
            JobKind::Fix if !facts.fix_findings.is_empty() => {
                let findings = self.store.findings_named(ticket.id, &facts.fix_findings)?;
                (brief, findings)
            }
            JobKind::Fix => {
                let mut findings = self.store.open_findings(ticket.id)?;
                findings.retain(|finding| !facts.surveyor.contains(&finding.id));
                (brief, findings)
            }
            _ => (
                with_diagnosis(brief, facts, self.diagnosis_report(ticket.id)?),
                Vec::new(),
            ),
        };
        // On a red main the job is told what fails there, and may end
        // blocked on it rather than fix what is main's. The ticket marked to
        // fix main is not.
        let red = match recovered.is_none() && !ticket.fixes_main {
            true => self.red_main(ticket)?,
            false => None,
        };
        let brief = match &red {
            Some(red) => format!("{brief}{}", main_red_note(&ticket.repo, red)),
            None => brief,
        };
        let brief = self.with_answered_park(ticket.id, facts, brief)?;
        let brief = format!("{brief}{}", self.known_flakes_note(&failure.tests)?);
        let spec = JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings,
            authors,
            builder: None,
            tier: self.tier(ticket.id, Step::Check)?,
            repair: Some(CheckFailure {
                tests: failure.tests.clone(),
                running: failure.running.clone(),
                log: failure.log.clone(),
            }),
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        };
        let job = match recovered {
            Some(done) => done.id,
            // A retry (the first job never reached a model) is judged as the
            // first job is.
            None => loop {
                let (job, state, result, retried) =
                    self.run_job(Step::Check, run, &spec, None, true)?;
                if retried {
                    continue;
                }
                // Blocked on main: no round is spent, and the check runs
                // again once main is green and merged in.
                if let (JobState::Failed, Some(_), JobOutput::MainRed { what }) =
                    (state, &red, &result.output)
                {
                    let event = Event::CheckMainRed {
                        job,
                        commit: failure.commit.clone(),
                        what: what.clone(),
                    };
                    return Ok(self.append(ticket.id, &event)?);
                }
                match state {
                    JobState::Succeeded => break job,
                    _ => return Err(self.job_failed(Step::Check, &spec, result)?),
                }
            },
        };
        let commit = match self.git.changed(worktree)? {
            true => {
                let message = format!("{}: repair the local check", ticket.id);
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false => self.git.current_head(worktree)?,
        };
        self.save_wip(ticket.id, job)?;
        // A repair that left the head as it was says the check passes as it
        // stands: the check runs again on it before anything parks, since
        // the failure may have been the host's. A pass goes on; a failure
        // parks with no second repair (parks.md section 3a).
        let event = match commit == failure.commit {
            true => Event::CheckUnchanged { job, commit },
            false => Event::CheckRepaired { job, commit },
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// Send the merge of main left in progress to a fix job with the merge
    /// brief, and judge the worktree it leaves: a clean tree whose head is a
    /// merge commit of the head before and `main` or a later main, with no
    /// conflict marker in the conflicted files, is recorded as
    /// `merge.repaired` with the main it merged. Anything else
    /// puts the worktree back at the head before and parks with
    /// `merge_conflict`. A pass that died while the job ran waits on that job,
    /// and one that died after it finished judges what it left: the job is
    /// found by `main`, recorded as its commit.
    #[allow(clippy::too_many_arguments)]
    fn repair_merge(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        worktree: &Worktree,
        pending: &MergeRepair,
        brief: String,
        authors: Vec<String>,
    ) -> Result<(), Halt> {
        let head = need(&facts.head, "a commit")?;
        let main = &pending.main;
        // The newest fix job started on `main`: running, it is waited on;
        // finished, it is judged, unless its failure was a refusal whose retry
        // is recorded and has not started yet: that retry is still to run.
        // A job ended before the runner started it (a restart while it waited
        // for a slot) ran nothing: a new job runs in its place.
        let newest = self
            .store
            .jobs(ticket.id)?
            .into_iter()
            .rev()
            .take_while(|job| pending.after_job.is_none_or(|after| job.id > after))
            .find(|job| job.kind == JobKind::Fix && job.commit.as_ref() == Some(main));
        let finished = match newest {
            Some(job)
                if job.state.is_some() && !job.never_started() && !self.asked_question(job.id) =>
            {
                let events = self.events(ticket.id)?;
                let retry_pending = events.iter().any(
                    |event| matches!(event, Event::JobRetried { job: id, .. } if *id == job.id),
                );
                (!retry_pending).then_some(job)
            }
            _ => None,
        };
        let (job, state, log) = match finished {
            Some(done) => (done.id, done.state, done.log.unwrap_or_default()),
            None => {
                let brief = self.with_answered_park(ticket.id, facts, brief)?;
                let spec = JobSpec {
                    models: None,
                    command: None,
                    quota: Default::default(),
                    not_harness: Vec::new(),
                    head: None,
                    builds: None,
                    token: None,
                    ticket: ticket.id,
                    ticket_kind: ticket.kind,
                    kind: JobKind::Fix,
                    worktree: worktree.path.clone(),
                    brief,
                    revision: ticket.revision,
                    findings: Vec::new(),
                    authors,
                    builder: None,
                    tier: self.tier(ticket.id, Step::MergeMain)?,
                    repair: None,
                    conflict: Some(MergeConflict {
                        main: main.clone(),
                        files: pending.files.clone(),
                    }),
                    merge_review: None,
                    activation: None,
                    docs: String::new(),
                    lane: Default::default(),
                    token_limit: None,
                    slot: None,
                };
                let (job, state, result) = loop {
                    let ran = self.run_job(Step::MergeMain, run, &spec, Some(main), true);
                    let (job, state, result, retried) = match ran {
                        // A job the host or a guard stopped judged nothing
                        // about the merge: the worktree goes back to the head
                        // before and the park ends this repair, so the unpark
                        // merges main again and sends a new job (parks.md
                        // section 2).
                        Err(Halt::Park(report))
                            if matches!(
                                report.reason,
                                ParkReason::Environment | ParkReason::Denied
                            ) =>
                        {
                            self.reset_when_saved(worktree, head)?;
                            return Err(Halt::Park(report));
                        }
                        ran => ran?,
                    };
                    if !retried {
                        break (job, state, result);
                    }
                };
                (job, Some(state), result.log)
            }
        };
        let failed = if state != Some(JobState::Succeeded) {
            Some("the repair job failed".to_string())
        } else if self.git.changed(worktree)? {
            Some("the repair left uncommitted changes".to_string())
        } else {
            let commit = self.git.current_head(worktree)?;
            let parents = self.git.parents(worktree, &commit)?;
            let markers = self.git.conflict_markers(worktree, &pending.files)?;
            // The job may merge a newer main than the one asked for: a second
            // parent whose history holds `main` is accepted, whether or not
            // it is still in main's history (main may have been force-pushed
            // meanwhile), and it is the main recorded, since it is what the
            // head contains (D-399-1).
            let merged = match &parents[..] {
                [first, second] if first == head => (second == main
                    || self.git.is_ancestor(worktree, main, second)?)
                .then(|| second.clone()),
                _ => None,
            };
            match merged {
                None => Some(format!(
                    "the repair made no merge commit: the head {commit} is not a merge commit \
                     of {head} and {main} or a later main"
                )),
                Some(_) if !markers.is_empty() => Some(format!(
                    "the repair left conflict markers in {}",
                    markers.join(", ")
                )),
                Some(merged) => {
                    // Measured on the job's merge, before yard's renumber of
                    // the branch's migrations amends it (t-542).
                    let (head, renumbered) = self.renumber(worktree, &commit)?;
                    let resolved = self
                        .merge_resolved(worktree, &commit)?
                        .map(|resolved| resolved_at(resolved, &head));
                    let commit = head;
                    let full = match &resolved {
                        Some(Event::MergeResolved { full, .. }) => *full,
                        _ => None,
                    };
                    let mut repairs = facts.repairs.clone();
                    repairs.push(Repaired {
                        main: merged.clone(),
                        files: pending.files.clone(),
                        commit: commit.clone(),
                        full,
                    });
                    // The PR opened with the ticket's body: say which review rule
                    // applied to each repaired merge. Idempotent, so a pass that
                    // dies before the event repeats it.
                    if let Some(pr) = facts.pr {
                        let note = merge_note(&repairs);
                        let body = self.pr_body(ticket, Some(&note))?;
                        self.github
                            .for_ticket(ticket.id)
                            .set_pr_body(&ticket.repo, pr, &body)?;
                    }
                    let event = Event::MergeRepaired {
                        job,
                        commit: commit.clone(),
                        main: merged,
                        files: pending.files.clone(),
                    };
                    // The report lands in the transaction that records the repair,
                    // so a failure before it leaves the repair to judge again.
                    let report = match repairs.len().is_multiple_of(REPAIRS_REPORTED) {
                        true => Some(self.repairs_report(ticket, worktree, &repairs)?),
                        false => None,
                    };
                    self.append_merge_resolved(ticket.id, event, resolved, renumbered, report)?;
                    return Ok(());
                }
            }
        };
        let why = failed.unwrap_or_default();
        self.reset_when_saved(worktree, head)?;
        Err(Halt::Park(ParkReport {
            step: next_step(self.shape(ticket), facts),
            reason: ParkReason::MergeConflict,
            seen: format!(
                "merging main {main} conflicts in {}, and {why}",
                pending.files.join(", ")
            ),
            logs: vec![log],
        }))
    }

    /// The workflow paths the ticket's last held push changes.
    fn held_paths(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let rows = self.store.events(ticket)?;
        let held = rows
            .iter()
            .rev()
            .find(|row| row.name == crate::store::PUSH_HELD);
        Ok(held
            .and_then(|row| row.payload["paths"].as_array())
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(|path| path.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `brief` with, for a repair a ruling started (`facts.answering`), the
    /// park that ruling released, by its `seq`, and the ruling's text.
    fn with_answered_park(
        &self,
        ticket: TicketId,
        facts: &Facts,
        brief: String,
    ) -> Result<String, StoreError> {
        match &facts.answering {
            Some(ruling) => answered_park(self.store, ticket, ruling, brief),
            None => Ok(brief),
        }
    }

    /// Put the worktree back at `head`, but only once what the job left in it
    /// is on `refs/yard/wip/`: the job's own save may have failed (a push the
    /// remote refused), and `reset --hard` would then discard the repair's
    /// tracked work with no copy. The save is tried again here; when it fails
    /// again the worktree stays as the job left it, and the `wip.failed` the
    /// job's save recorded tells the taker so.
    fn reset_when_saved(&self, worktree: &Worktree, head: &CommitSha) -> Result<(), PortError> {
        match self.git.save_wip(worktree) {
            Ok(_) => self.git.reset(worktree, head),
            Err(_) => Ok(()),
        }
    }

    /// A ticket's every [`REPAIRS_REPORTED`]th repaired merge: the `report` to
    /// the role that takes `merge_conflict` parks, with the count, the size
    /// of the branch's diff against main and the files each repair met. It
    /// stops nothing: whether to split the branch is that role's call.
    fn repairs_report(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        repairs: &[Repaired],
    ) -> Result<NewPost, ConductorError> {
        let stat = self.git.diff_stat(worktree)?;
        let mut body = format!(
            "{} has had {} conflicts with main repaired. Its diff against main: {stat}. The \
             files that conflicted, per repair:\n",
            ticket.id,
            repairs.len()
        );
        for (n, repair) in repairs.iter().enumerate() {
            body.push_str(&format!(
                "\n{}. main {}: {}",
                n + 1,
                repair.main,
                repair.files.join(", ")
            ));
        }
        body.push_str(
            "\n\nNothing is stopped. A wide branch that keeps conflicting may be one to split.",
        );
        Ok(NewPost {
            sender: REPORT_SENDER.to_string(),
            addressee: Some(self.store.park_taker("merge_conflict", ticket.id)?),
            kind: PostKind::Report,
            ticket: Some(ticket.id),
            reply_to: None,
            body,
        })
    }

    /// Main of the ticket's repo when it is red: its head and the names of
    /// its failed checks among the repo's `main_checks`, which default to
    /// its `required_checks` (all checks when both are empty;
    /// `docs/design/repos.md`, section 4), each once. `None` while main is
    /// green. While GitHub reports it pending, a counted check that has
    /// failed already makes it red here, as it does for the dispatcher;
    /// with none, `None`.
    fn red_main(&self, ticket: &Ticket) -> Result<Option<RedMain>, PortError> {
        Ok(self.main_read(ticket)?.0)
    }

    /// [`Self::red_main`], and whether main is still running checks with no
    /// failed check read on it: only then has a pending main not shown the
    /// failure gone. With a failed check read and none counted, a running
    /// check outside or not yet failed does not hold a wait (repos.md
    /// section 4: a check still running is not red, and nor is one outside
    /// the list).
    fn main_read(&self, ticket: &Ticket) -> Result<(Option<RedMain>, bool), PortError> {
        let github = self.github.for_ticket(ticket.id);
        let ci = github.base_ci(&ticket.repo)?;
        if ci == BaseCi::Green {
            return Ok((None, false));
        }
        let config = self.config();
        let named =
            crate::ports::github::main_counted(&config.main_checks, &config.required_checks);
        let all = github.base_failed(&ticket.repo)?;
        let mut failed: Vec<String> = Vec::new();
        for check in &all {
            let counted = named.is_empty() || named.contains(&check.name);
            if counted && !failed.contains(&check.name) {
                failed.push(check.name.clone());
            }
        }
        // Red only by a counted check: one failed outside the list does not
        // make main red. An adapter that lists no failed check cannot say,
        // so a red read stands, unless GitHub says checks are still running.
        let outside_only = !named.is_empty() && !all.is_empty();
        if failed.is_empty() && (ci == BaseCi::Pending || outside_only) {
            let running = ci == BaseCi::Pending && all.is_empty();
            return Ok((None, running));
        }
        let commit = github.base_head(&ticket.repo)?;
        Ok((Some(RedMain { commit, failed }), false))
    }

    /// The `seen` of a park on a failed check. A check killed at its
    /// timeout says so, with the seconds and the tests still running then,
    /// so the reader knows it is a hang and not a test failing; `repaired`:
    /// it came after the check's repair.
    fn check_failed_seen(&self, output: &JobOutput, repaired: bool) -> String {
        let JobOutput::Check { exit, running, .. } = output else {
            return format!("the {} job failed", JobKind::Check);
        };
        if CheckEnd::of(exit) != CheckEnd::TimedOut {
            return format!("the {} job failed", JobKind::Check);
        }
        let (again, after) = match repaired {
            true => (" again", " after the repair"),
            false => ("", ""),
        };
        let running = match running.is_empty() {
            true => "no test named as still running".to_string(),
            false => {
                let names: Vec<_> = running.iter().map(|test| format!("`{test}`")).collect();
                format!("still running: {}", names.join(", "))
            }
        };
        format!(
            "the local check timed out{again} at {} s (check_timeout_secs){after}; {running}",
            self.config().check_timeout.as_secs()
        )
    }

    /// The local check failed. When every test it names fails on the base
    /// too and CI on the base is green, the host is at fault: file a host
    /// ticket per test and record the check as done in one transaction, and
    /// go on, since CI is the merge gate. Otherwise park.
    fn host_failure(
        &self,
        ticket: &Ticket,
        job: JobId,
        commit: CommitSha,
        result: JobResult,
        repaired: bool,
    ) -> Result<(), Halt> {
        // Every suspect fails on the base too, or the base run was killed at
        // its own timeout: the failure is the base's, and its own named tests
        // (none: the check timing out) are the ones filed.
        let suspects = suspects(&result.output);
        let host = match &result.output {
            JobOutput::Check {
                failed_on_base,
                base_timed_out,
                ..
            } if !suspects.is_empty()
                && (suspects.iter().all(|test| failed_on_base.contains(test))
                    || *base_timed_out) =>
            {
                let github = self.github.for_ticket(ticket.id);
                (github.base_ci(&ticket.repo)? == BaseCi::Green).then_some(failed_on_base)
            }
            _ => None,
        };
        let Some(failed) = host else {
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: self.check_failed_seen(&result.output, repaired),
                logs: vec![result.log],
            }));
        };
        let file: Vec<_> = match failed.is_empty() {
            // The base run of the suspects was killed at base_timeout_secs
            // and named no test: one ticket for the check timing out.
            true => {
                let body = format!(
                    "The local check of {} at {commit} timed out, and its rerun on the \
                     base commit of {} was killed at base_timeout_secs too, naming no \
                     test, while CI on the base is green, so the host is at fault. \
                     The lane went on; CI is the merge gate. Log: {}",
                    ticket.id,
                    suspects
                        .iter()
                        .map(|test| format!("`{test}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    result.log
                );
                let title = "Host times out the local check on the base".to_string();
                vec![("check timeout".to_string(), filed(ticket, title, body))]
            }
            false => failed
                .iter()
                .map(|test| {
                    let body = format!(
                        "`{test}` fails the local check of {} at {commit} and on the base \
                     commit, while CI on the base is green, so the host is at fault. \
                     The lane went on; CI is the merge gate. Log: {}",
                        ticket.id, result.log
                    );
                    (
                        test.clone(),
                        filed(ticket, format!("Host fails test: {test}"), body),
                    )
                })
                .collect(),
        };
        let then = [row(&Event::Checked {
            job,
            commit,
            receipt: None,
        })?];
        self.store
            .file_once(self.held(ticket.id), "host.filed", &file, &then)?;
        Ok(())
    }

    /// Finish a merged ticket, or one asked to close with no merge, in
    /// sub-steps: close the PR (a close request only), post the resolution
    /// note, close the issue, remove the worktree, delete the remote branch,
    /// then close the ticket. Each sub-step's event is appended
    /// after its work, so a pass that dies resumes at the first sub-step the
    /// record does not show. Posting the note is idempotent by its marker, so
    /// a pass that died between the post and its event posts nothing twice.
    /// An internal ticket, or one with no issue, publishes nothing.
    ///
    /// A close with no merge first saves the worktree as it stands, under
    /// `refs/yard/closed/<ticket>` on the remote, before anything is closed
    /// or removed, and saves it again on a retry while the worktree is there. When the save fails the ticket parks `job_failed` for the
    /// closer with git's error and nothing else happens: a second close runs
    /// it again, and an unpark ends the request (the ticket's step runs).
    fn after_merge(&self, ticket: &Ticket, facts: &Facts) -> Result<(), Halt> {
        if facts.close_reason.is_some() {
            self.stop_jobs(ticket, facts)?;
        }
        let github = self.github.for_ticket(ticket.id);
        // The record names the PR once its open is recorded. A crash between
        // the open and that event leaves no number, so a close looks the lane
        // branch's PR up. A moved ticket's PR is on its own `branch`, which
        // exists before any claim: a close before the first claim has no
        // worktree on record and still closes that PR.
        let pr = match (
            facts.pr,
            &facts.worktree,
            &facts.close_reason,
            &ticket.branch,
        ) {
            (Some(pr), ..) => Some(pr),
            (None, Some(lane), Some(_), _) => {
                github.find_pr(&ticket.repo, &pr_branch(ticket, lane))?
            }
            (None, None, Some(_), Some(branch)) => github.find_pr(&ticket.repo, branch)?,
            _ => None,
        };
        // A close request does not say whether its PR merged. GitHub does, and
        // a PR merged by hand makes the ticket merged, not abandoned. With no
        // close request and no `merge.done`, the PR read merged: by hand, or
        // by a pass that died before it recorded the merge.
        let mut seen = match pr {
            Some(pr) if !facts.merged => Some(github.fetch_pr(&ticket.repo, pr)?),
            _ => None,
        };
        // The work is saved before the PR is closed or anything is removed,
        // and again on every try until the worktree is gone, so what a job
        // or a role left in it between two tries is in the ref. A PR merged
        // outside yardd has its work on main: nothing to save.
        let merged_by_hand = seen.as_ref().map(|seen| seen.state) == Some(PrState::Merged);
        if facts.close_reason.is_some()
            && !facts.merged
            && !merged_by_hand
            && !facts.worktree_removed
        {
            self.save_closed(ticket, facts)?;
        }
        if let (Some(_), Some(pr)) = (&facts.close_reason, pr)
            && seen.as_ref().map(|seen| seen.state) == Some(PrState::Open)
        {
            let marker = format!("<!-- yard:pr-closed {} -->", ticket.id);
            github.close_pr(&ticket.repo, pr, &marker, CLOSED_WITHOUT_MERGE)?;
            // A merge may have landed between the read and the close, and then
            // the close changed nothing. What GitHub says now is the state.
            seen = Some(github.fetch_pr(&ticket.repo, pr)?);
        }
        let pr_state = seen.as_ref().map(|seen| seen.state);
        // A merged PR the record has no `merge.done` for gets it now, before
        // the other sub-steps, so the ticket counts as merged in the spend
        // median and the note names the merge commit.
        let refolded;
        let facts = match (pr, seen) {
            (
                Some(pr),
                Some(PrSnapshot {
                    state: PrState::Merged,
                    merge_commit: Some(commit),
                    ..
                }),
            ) => {
                self.append(ticket.id, &Event::Merged { pr, commit })?;
                refolded = Facts::fold(&self.events(ticket.id)?);
                &refolded
            }
            _ => facts,
        };
        let merged =
            facts.close_reason.is_none() || facts.merged || pr_state == Some(PrState::Merged);
        if let (Some(_), Some(pr)) = (&facts.close_reason, pr)
            && !merged
            && !facts.pr_closed
        {
            self.append(ticket.id, &Event::PrClosed { pr })?;
        }
        if let Some(issue) = ticket.github_issue.filter(|_| !ticket.internal) {
            if !facts.noted {
                let marker = format!("<!-- yard:resolution {} -->", ticket.id);
                let note = Self::resolution(facts, merged);
                github.post_resolution(&ticket.repo, issue, &marker, &note)?;
                self.append(ticket.id, &Event::ResolutionNoted { issue })?;
            }
            if !facts.issue_closed {
                let how = match merged {
                    true => IssueClose::Completed,
                    false => IssueClose::NotPlanned,
                };
                github.close_issue(&ticket.repo, issue, how)?;
                self.append(ticket.id, &Event::IssueClosed { issue })?;
            }
        }
        // The record may not name the worktree: the claim step makes it before
        // it merges main, so a conflict or a crash leaves one with no
        // `claim.done`. The git port finds it by repo and ticket.
        if !facts.worktree_removed {
            let Worktree { path, .. } = self.git.remove_worktree(&ticket.repo, ticket.id)?;
            self.append(ticket.id, &Event::WorktreeRemoved { path })?;
        }
        // Last, so the PR closed above can no longer reopen onto a deleted branch.
        if !facts.branch_deleted {
            let imported = ticket.branch.as_deref();
            let branch = self.git.delete_branch(&ticket.repo, ticket.id, imported)?;
            self.append(ticket.id, &Event::BranchDeleted { branch })?;
        }
        // Closing, the event and the release are one transaction: a closed
        // ticket with no `after_merge.done` could never be claimed again to
        // finish.
        let event = |unblocked: &[TicketId]| {
            let unblocked = unblocked.to_vec();
            Event::AfterMerge { unblocked }.to_row()
        };
        self.store.finish_ticket(self.held(ticket.id), event)?;
        Ok(())
    }

    /// Save the closed ticket's worktree under its ref and record it; park
    /// for the closer when the commit or the push fails. A host that is down
    /// is a wait, as anywhere else.
    ///
    /// The push step's compare runs first, on the commit the save would push
    /// (parks.md section 3b): a workflow change is not pushed, and the ticket
    /// parks `workflow_edit` for that reason's taker, the close standing.
    /// Once an unpark released that park, the taker has pushed the change to
    /// the ref, and the save is pushed with no compare. A save GitHub refuses
    /// for want of `workflows` parks the same way, with its message.
    fn save_closed(&self, ticket: &Ticket, facts: &Facts) -> Result<(), Halt> {
        let reference = crate::ports::git::closed_ref(ticket.id);
        let held = |commit: Option<CommitSha>, paths: Vec<String>, refusal: Option<&str>| {
            let commit = commit.unwrap_or_else(|| CommitSha("the worktree as it stands".into()));
            self.store
                .hold_close(self.held(ticket.id), &commit, &reference, &paths)?;
            let mut report = ParkReport {
                step: Step::AfterMerge,
                reason: ParkReason::WorkflowEdit,
                seen: close_workflow_seen(ticket.id, &reference, &commit, &paths, refusal),
                logs: Vec::new(),
            };
            let (name, payload) = self.parked_row(&mut report)?;
            self.store
                .append_held(self.held(ticket.id), &name, &payload)?;
            Err(Halt::Parked(report))
        };
        let compared = match self.git.closed_workflows(&ticket.repo, ticket.id) {
            Ok(compared) => compared,
            Err(error @ PortError::HostDown { .. }) => return Err(error.into()),
            Err(error) => return self.save_failed(ticket, facts, &reference, error),
        };
        let Some(compared) = compared else {
            return Ok(());
        };
        if !facts.close_save_released {
            let edits = super::workflow_edits(&compared.files);
            if !edits.paths.is_empty() {
                return held(Some(compared.commit), edits.paths, None);
            }
        }
        let error = match self.git.save_closed(&ticket.repo, ticket.id) {
            Ok(Some(commit)) => {
                self.append(ticket.id, &Event::CloseSaved { reference, commit })?;
                return Ok(());
            }
            Ok(None) => return Ok(()),
            Err(error @ PortError::HostDown { .. }) => return Err(error.into()),
            Err(error) => error,
        };
        if let PortError::Failed { message, .. } = &error
            && let Some(paths) = super::refused_for_workflows(message)
        {
            return held(Some(compared.commit), paths, Some(message));
        }
        self.save_failed(ticket, facts, &reference, error)
    }

    /// The close's save failed for a reason no role's push fixes: park
    /// `job_failed` for the closer with git's error.
    fn save_failed(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        reference: &str,
        error: PortError,
    ) -> Result<(), Halt> {
        let mut report = ParkReport {
            step: Step::AfterMerge,
            reason: ParkReason::JobFailed,
            seen: format!(
                "the close could not save the worktree to {reference}, so nothing was closed \
                 or removed: {error}. another `yard ticket close` tries again; `yard unpark` drops the close"
            ),
            logs: Vec::new(),
        };
        let (name, mut payload) = self.parked_row(&mut report)?;
        if let (Some(closer), serde_json::Value::Object(map)) = (&facts.closed_by, &mut payload) {
            map.insert("for".to_string(), serde_json::Value::String(closer.clone()));
        }
        self.store
            .append_held(self.held(ticket.id), &name, &payload)?;
        Err(Halt::Parked(report))
    }

    /// Stop every job of the ticket that has not ended and record it ended,
    /// before the abandon path removes anything. A close request drops the
    /// claim while a job may still run in the worktree. The pass lock keeps
    /// the old holder's pass on this host from running beside this one, so no
    /// job starts while these are stopped.
    ///
    /// Each stop is recorded as `job.stopped` with the reason `ticket closed`
    /// and the worktree's head and uncommitted paths read before it; no
    /// report goes out, since the ticket is closing.
    fn stop_jobs(&self, closing: &Ticket, facts: &Facts) -> Result<(), ConductorError> {
        let ticket = closing.id;
        let jobs = self.store.unfinished_jobs(ticket)?;
        let state = match jobs.is_empty() {
            true => None,
            false => self.git.state(&closing.repo, ticket)?,
        };
        for job in jobs {
            // Recorded first: a pass that dies between the stop and the
            // record would leave a job that is no longer unfinished, and
            // nothing to retry the record from. One already recorded (by
            // `yard job stop`, or by a pass that died before the stop took)
            // is not recorded twice.
            if !facts.stopped.iter().any(|(stopped, _)| *stopped == job.id) {
                let stopped = Event::JobStopped {
                    job: job.id,
                    by: facts.closed_by.clone().unwrap_or_default(),
                    why: Some(CLOSE_STOP.to_string()),
                    head: state.as_ref().map(|state| state.head.clone()),
                    uncommitted: state
                        .as_ref()
                        .map(|state| state.uncommitted.clone())
                        .unwrap_or_default(),
                };
                self.append(ticket, &stopped)?;
            }
            self.jobs.stop(&job.key)?;
            let handle = match job.handle {
                Some(handle) => Some(JobHandle(handle)),
                None => self.jobs.find(&job.key)?,
            };
            let (log, tokens, usage) = match handle {
                Some(handle) => {
                    let result = self.jobs.result(&handle)?;
                    (result.log, result.tokens, result.usage)
                }
                None => (String::new(), None, Usage::default()),
            };
            self.store
                .finish_job_using(job.id, JobState::Failed, &log, tokens, &usage)?;
        }
        Ok(())
    }

    /// The resolution note: what was done, and nothing else (descriptions.md,
    /// amendment 2). Decisions, console posts and the close reason stay in
    /// yard's store: the issue is public.
    fn resolution(facts: &Facts, merged: bool) -> String {
        match (merged, facts.pr, &facts.merge_commit) {
            (false, _, _) => CLOSED_WITHOUT_MERGE.to_string(),
            (_, Some(pr), Some(commit)) => format!("Resolved by #{pr}, merged as {commit}."),
            (_, Some(pr), None) => format!("Resolved by #{pr}."),
            (_, None, _) => "Resolved.".to_string(),
        }
    }

    /// Run the step's job and record it. A job that fails parks the step.
    ///
    /// The job's row and key are recorded before the runner is asked to start
    /// it, and the handle after. An earlier pass that died partway left an
    /// unfinished job of this kind: this pass waits on that job instead of
    /// starting a second one in the same worktree, asking the runner for it by
    /// key when the handle was never recorded.
    fn job(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
    ) -> Result<(JobId, JobResult), Halt> {
        loop {
            let (job, state, result, retried) = self.run_job(step, run, spec, on, true)?;
            if state == JobState::Succeeded {
                return Ok((job, result));
            }
            if retried {
                continue;
            }
            return Err(self.job_failed(step, spec, result)?);
        }
    }

    /// The park for a `kind` job that failed with `result` and is not
    /// retried. `Ok` is the park to return; `Err` is a read that failed.
    fn job_failed(&self, step: Step, spec: &JobSpec, result: JobResult) -> Result<Halt, Halt> {
        let kind = spec.kind;
        let facts = Facts::fold(&self.events(spec.ticket)?);
        let cut = result.cut;
        let mut logs = vec![result.log];
        let retried = facts
            .retried
            .into_iter()
            .filter(|(k, c, rule)| *k == kind && *c == facts.head && rule != QUOTA)
            .map(|(_, _, rule)| rule)
            .collect::<Vec<_>>();
        let no_block = match retried.iter().any(|rule| rule == NO_BLOCK) {
            true => self.no_block_retried(spec)?,
            false => None,
        };
        let first_tail = no_block.map(|first| {
            let text = std::fs::read_to_string(&first.log).unwrap_or_default();
            let tail = tail(&text, NO_BLOCK_SEEN).to_string();
            // The first job's own parse error, when its result still reads.
            let error = first
                .handle
                .and_then(|handle| self.jobs.result(&JobHandle(handle)).ok())
                .and_then(|first| match first.output {
                    JobOutput::NoBlock { error } => Some(error),
                    _ => None,
                });
            logs.push(first.log);
            (error, tail)
        });
        let seen = match (&result.output, first_tail, retried.first()) {
            (JobOutput::NoBlock { error }, Some((_, tail)), _) => format!(
                "the {kind} job failed its parse twice, retried once ({NO_BLOCK}): \
                 {error}. The first job's last message, its last {NO_BLOCK_SEEN} \
                 bytes:\n\n{tail}"
            ),
            (_, Some((error, tail)), _) => {
                let error = error.unwrap_or_else(|| "no parse error recorded".to_string());
                format!(
                    "the {kind} job failed, retried once after its first run's output \
                     failed its parse ({NO_BLOCK}: {error}), and the retry failed for \
                     another reason (its log is attached). The first job's last message, \
                     its last {NO_BLOCK_SEEN} bytes:\n\n{tail}"
                )
            }
            (_, None, Some(rule)) if rule == CUT => format!(
                "the {kind} job was cut short with no end recorded (a restart, a kill or \
                 a lost worker), retried once ({CUT}) with the same input, and the retry \
                 {}",
                if cut {
                    "was cut short too"
                } else {
                    "failed too"
                }
            ),
            (_, None, Some(rule)) if rule == NO_RESULT && cut => format!(
                "the {kind} job ended its turn with no result recorded, retried once \
                 ({NO_RESULT}) with the same input, and the retry was cut short with no \
                 end recorded (a restart, a kill or a lost worker)"
            ),
            (_, None, Some(rule)) if rule == NO_RESULT => format!(
                "the {kind} job ended its turn twice with no result recorded: \
                 retried once ({NO_RESULT})"
            ),
            (_, None, Some(rule)) => format!(
                "the {kind} job failed, retried once after its first run never reached a \
                 model ({rule})"
            ),
            (_, None, None) => format!("the {kind} job failed"),
        };
        Ok(Halt::Park(ParkReport {
            step,
            reason: ParkReason::JobFailed,
            seen,
            logs,
        }))
    }

    /// [`Conductor::job`] without the park: how the job ended, for a step that
    /// reads a failed job's output.
    ///
    /// `on` is the commit a check is for. It is recorded with the job before
    /// the job starts, and a check left behind on another commit is not
    /// adopted: it checked that commit, not this one, so it is stopped, ended
    /// as discarded, and a fresh check starts.
    ///
    /// A job that `job.stopped` names parks at `step` with `stopped`,
    /// however it ended and whatever `retry` says.
    ///
    /// With `retry`, a failed job that never reached a model, of a kind not
    /// yet retried on this head, ends in the same transaction that appends
    /// `job.retried`, and the last field is `true`: the caller starts it once
    /// more. A pass that dies before that transaction leaves the job
    /// unfinished, and the next pass waits on it and decides again.
    ///
    /// Any other job ends with the step's next write under the claim: its
    /// done event, review, verify or park (see
    /// [`Store::end_job_with_next_write`]). A pass that dies first leaves it
    /// unfinished, and the next pass adopts it by key instead of starting
    /// another.
    /// Pick the entry `job` starts on, record it on the job's row and as
    /// `job.model_picked`, the job's start; a job that picks no model records
    /// `job.started`. With no entry the rules allow, the job ends as not
    /// started and the pass waits at `step`. Returns the spec to start: when
    /// the ticket was edited since `spec`'s brief was built, the brief begins
    /// with the new text. The revision is read in the transaction that appends
    /// the start, so an edit lands wholly before the brief or wholly after the
    /// start. Returns `None`, with nothing appended, when the job's inputs
    /// were written for another revision by a pass that died before the
    /// supervisor took them, for an entry the ticket's `not-harness:`
    /// marks pass over now, or when those marks changed since the pick: the
    /// caller discards the job and reserves another.
    fn pick(
        &self,
        step: Step,
        job: &crate::store::Job,
        spec: &JobSpec,
    ) -> Result<Option<JobSpec>, Halt> {
        // The ticket's `not-harness:` marks as they stand now (move.md
        // section 9): every job kind, reviews and verifies included.
        let ticket = self.store.ticket(spec.ticket)?;
        // An author's job of a `continue` node runs in the lane's session,
        // whose model its pick prefers (`docs/design/pipeline.md`, section
        // 4).
        let node = lane_node(self.shape(&ticket).pipeline, spec);
        let session = match node {
            Some(node) if node.session.unwrap_or(Session::Continue) == Session::Continue => {
                self.store.lane_session(spec.ticket)?
            }
            _ => None,
        };
        // The dispatch stops of this step where the job runs, read at each
        // pick: a stop another lane recorded since the last one bars its
        // entry now.
        let (host, step_node) = (self.exec_host(spec.kind, None)?, self.stop_node(spec)?);
        let spec = &JobSpec {
            not_harness: ticket.not_harness.clone(),
            lane: LaneJob {
                session_model: session
                    .as_ref()
                    .filter(|session| session.job.is_some())
                    .and_then(|session| session.model.clone()),
                ..spec.lane.clone()
            },
            quota: QuotaView {
                stopped: self.store.dispatch_stopped(&host, &step_node)?,
                ..spec.quota.clone()
            },
            ..spec.clone()
        };
        let picked = self.jobs.pick(spec);
        self.track_harness(&ticket)?;
        // Every entry of the list the ticket's marks pass over now, past the
        // one chosen too: the entry an earlier pass left a job's inputs
        // written for may sit after the one this pick takes.
        let mut barred: Vec<String> = Vec::new();
        let model = match picked {
            Some(crate::ports::job_runner::Pick {
                chosen: None,
                skipped,
                harness_gap,
                ..
            }) => {
                let why = no_entry(spec.kind, spec.tier, &skipped);
                let log = format!("{}{why}", crate::store::NOT_STARTED);
                self.store
                    .end_unstarted_job(self.held(spec.ticket), &job.key, &log)?;
                // Every entry passed over for a harness the host refuses or
                // the ticket's marks: time does not cure that, so the ticket
                // parks and its lane frees (`docs/design/models.md`, M6).
                if harness_gap {
                    let host = self.config.holder.strip_prefix("run@");
                    let host = host.unwrap_or(&self.config.holder);
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::HostFit,
                        seen: format!("host {host} can run no entry of the step: {why}"),
                        logs: Vec::new(),
                    }));
                }
                // An entry quota keeps out, or a review's family rule does,
                // makes it a wait on quota (`docs/design/models.md`, section
                // 4): a review with no family left waits as one with no
                // provider left, and its alert names the families.
                let reviews = matches!(
                    spec.kind,
                    JobKind::Review | JobKind::Behaviour | JobKind::Verify
                );
                let mut out: Vec<String> = Vec::new();
                for (_, why) in &skipped {
                    let family = reviews
                        && spec.authors.iter().any(|family| {
                            *why == crate::ports::job_runner::live::family_why(family)
                        });
                    if (family || spec.quota.gives(why)) && !out.contains(why) {
                        out.push(why.clone());
                    }
                }
                // An entry a dispatch stop on this host keeps out makes it a
                // wait on the stop: it holds no lane, and a resume ends it
                // (`docs/design/models.md`, amendment 2026-12-11).
                let stopped: Vec<String> = skipped
                    .iter()
                    .filter(|(_, why)| spec.quota.stops(why))
                    .map(|(_, why)| why.clone())
                    .collect();
                let wait = match (stopped.is_empty(), out.is_empty()) {
                    (false, _) => Wait::DispatchStopped(spec.kind, stopped),
                    (true, true) => Wait::NoModel(why),
                    (true, false) => Wait::Quota(spec.kind, out),
                };
                return Err(Halt::Wait(step, wait));
            }
            Some(crate::ports::job_runner::Pick {
                chosen: Some(model),
                skipped,
                list,
                marked,
                ..
            }) => {
                self.store.set_job_model(job.id, &model, spec.tier)?;
                barred = marked;
                Some((model, skipped, list))
            }
            None => None,
        };
        let cut_retry = self.last_retried_for(spec, CUT, Some(job.id))?;
        let plan = self.lane_plan(
            spec,
            node,
            session.as_ref(),
            model.as_ref().map(|(model, ..)| model.model.as_str()),
            cut_retry,
        );
        // A job that an earlier pass started on an entry in `barred`, and
        // left with its inputs written, is discarded as it is for another
        // revision, since the supervisor would take those inputs as they are.
        let started = self
            .store
            .append_held_at_start(self.held(spec.ticket), |ticket, rows| {
                let mut started = self.rebrief(spec, ticket)?;
                // The marks are read again here, in the transaction: a mark
                // set since the pick above leaves the job unstarted, and the
                // next pick reads it.
                // A dispatch stop recorded since the pick bars its entry too.
                let stopped = match &model {
                    Some((model, ..)) => self
                        .store
                        .dispatch_stop(&host, &step_node, &model.model)?
                        .is_some(),
                    None => false,
                };
                if started_at(rows, job.id).is_some_and(|had| had != started.revision)
                    || ticket.not_harness != spec.not_harness
                    || picked_model(rows, job.id).is_some_and(|was| barred.contains(&was))
                    || stopped
                {
                    return Ok((None, None));
                }
                self.mark_briefed(job, &mut started)?;
                if let Some(node) = node {
                    self.lane_brief(&plan, node, session.as_ref(), ticket, &mut started)?;
                }
                let event = match model {
                    Some((model, skipped, list)) => Event::JobModelPicked {
                        job: job.id,
                        model: model.model,
                        provider: model.provider,
                        skipped: skipped
                            .into_iter()
                            .map(|(model, why)| Skipped { model, why })
                            .collect(),
                        revision: Some(started.revision),
                        list: list
                            .into_iter()
                            .map(|(model, provider)| Listed { model, provider })
                            .collect(),
                        session: Some(plan.name().to_string()),
                        why: plan.why().map(str::to_string),
                    },
                    None => Event::JobStarted {
                        job: job.id,
                        revision: started.revision,
                    },
                };
                let row = event.to_row().map_err(StoreError::Json)?;
                Ok((Some(started), Some(row)))
            })?;
        Ok(started)
    }

    /// Which session `spec`'s job runs in, its model `model`: a fresh one
    /// for a review, a verify or a `fresh` node; for a `continue` node the
    /// lane's `session` resumed, or a new one, and why, when it cannot be:
    /// another model, another host or worktree path (a harness finds a
    /// session by the directory it ran in), a session the runner cannot
    /// resume (its file is gone), or a `yard session reset`.
    fn lane_plan(
        &self,
        spec: &JobSpec,
        node: Option<&Node>,
        session: Option<&LaneSession>,
        model: Option<&str>,
        cut_retry: bool,
    ) -> LanePlan {
        if node.is_none_or(|node| node.session == Some(Session::Fresh)) {
            return LanePlan::Fresh;
        }
        let Some(session) = session else {
            return LanePlan::New(None);
        };
        // The retry of a cut job is a fresh job with the full brief, not a
        // resume that is sent only what is new.
        if cut_retry {
            return LanePlan::New(Some("cut"));
        }
        let Some(from) = &session.job else {
            // A session given up because the harness refused it after the
            // job started has no job and no reset.
            return LanePlan::New(Some(match session.reset_at {
                Some(_) => "reset",
                None => "refused",
            }));
        };
        let id = crate::ports::job_runner::live::model_id;
        if session.model.as_deref().map(id) != model.map(id) {
            return LanePlan::New(Some("model"));
        }
        if session.host.as_deref() != Some(self.config.host.as_str()) {
            return LanePlan::New(Some("host"));
        }
        if session.worktree.as_deref() != Some(&*spec.worktree.to_string_lossy()) {
            return LanePlan::New(Some("worktree"));
        }
        let from_job = JobHandle(from.clone());
        if model.is_some_and(|model| !self.jobs.same_harness(&from_job, model)) {
            return LanePlan::New(Some("harness"));
        }
        if !self.jobs.can_resume(&from_job) {
            return LanePlan::New(Some("refused"));
        }
        LanePlan::Resume(from.clone())
    }

    /// Fill what an author's job of `node` carries for the lane's session
    /// by `plan`: the brief put back after a compaction and the window it
    /// compacts at; for a new session after an earlier one, the newest
    /// handoff of each earlier author node in its brief; for a resume, the
    /// job it continues and what is new since `session`'s last prompt.
    fn lane_brief(
        &self,
        plan: &LanePlan,
        node: &Node,
        session: Option<&LaneSession>,
        ticket: &Ticket,
        started: &mut JobSpec,
    ) -> Result<(), StoreError> {
        if *plan == LanePlan::Fresh {
            return Ok(());
        }
        started.lane.restore = Some(restore_brief(self.store, ticket)?);
        started.lane.compact_window_tokens = Some(node.compact_window_tokens);
        // A new session is sent what the earlier ones handed off; so is a
        // resume, in case the harness refuses it and the job starts new.
        let handoffs = self.store.newest_session_handoffs(ticket.id)?;
        let why = match plan {
            LanePlan::New(Some(why)) => why_said(why),
            LanePlan::New(None) => "none was kept for them",
            _ => why_said("refused"),
        };
        let earlier = crate::store::earlier_handoffs_section(&handoffs, why);
        if !earlier.is_empty() {
            started.brief = format!("{}\n\n{earlier}", started.brief.trim_end());
        }
        if let (LanePlan::Resume(from), Some(session)) = (plan, session) {
            let full = started.brief.clone();
            let full = match full.find("\n\n## Earlier work on this ticket\n") {
                Some(at) => &full[..at],
                None => &full,
            };
            started.lane.news = Some(lane_news(self.store, ticket, full, session)?);
            started.lane.resume = Some(from.clone());
            if let Some(window) = node.enter_window_tokens {
                started.lane.compact_window_tokens = Some(window);
            }
        }
        Ok(())
    }

    /// The pick of `job` said it resumes the lane's session and the runner
    /// refused at once, so a new one started: record the pick again as that,
    /// `session` `new` and why `refused`, so the record names the session
    /// the job ran in. The latest `job.model_picked` of a job is the one read.
    fn lane_restarted(&self, ticket: TicketId, job: JobId) -> Result<(), Halt> {
        let picked = self
            .events(ticket)?
            .into_iter()
            .rev()
            .find_map(|event| match event {
                Event::JobModelPicked { job: id, .. } if id == job => Some(event),
                _ => None,
            });
        if let Some(Event::JobModelPicked {
            job,
            model,
            provider,
            skipped,
            revision,
            list,
            ..
        }) = picked
        {
            self.append(
                ticket,
                &Event::JobModelPicked {
                    job,
                    model,
                    provider,
                    skipped,
                    revision,
                    list,
                    session: Some("new".to_string()),
                    why: Some("refused".to_string()),
                },
            )?;
        }
        Ok(())
    }

    /// Record that `spec`'s job, `handle`, was given a prompt in the lane's
    /// session: a new one when `new`.
    fn lane_prompted(
        &self,
        spec: &JobSpec,
        key: &str,
        handle: &JobHandle,
        new: bool,
    ) -> Result<(), Halt> {
        let worktree = spec.worktree.to_string_lossy();
        let model = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|job| job.key == key)
            .and_then(|job| job.model);
        let place = crate::store::LanePlace {
            model: model.as_deref(),
            host: &self.config.host,
            worktree: &worktree,
        };
        self.store
            .lane_session_prompted(spec.ticket, &handle.0, &place, spec.revision, new)?;
        Ok(())
    }

    /// In the transaction that starts `job`: record from when a decision
    /// that comes into force is sent to it running (`docs/design/harness.md`
    /// section 2), and put the notes to the lane no job has read under
    /// `## Notes` at the head of an author-side job's brief, once. A decision
    /// whose Amendments line its brief lacks came into force after the brief
    /// was built, and is sent with those after it.
    fn mark_briefed(
        &self,
        job: &crate::store::Job,
        started: &mut JobSpec,
    ) -> Result<(), StoreError> {
        if !crate::store::takes_decisions(started.kind) {
            return Ok(());
        }
        let now = self.store.now();
        let briefed = amendment_items(self.store, started.ticket)?
            .iter()
            .filter(|item| !started.brief.contains(&item.line))
            .map(|item| item.in_force_at)
            .min()
            .map_or(now, |at| at.min(now));
        self.store.set_job_briefed(job.id, briefed)?;
        if crate::store::author_side(started.kind) {
            let notes = self.store.lane_notes_waiting(started.ticket)?;
            if !notes.is_empty() {
                started.brief = format!("{}{}", notes_section(&notes), started.brief);
            }
        }
        Ok(())
    }

    /// Let go of any `host:<name>:harness` wait `ticket` holds (D-164-1).
    /// A pick that finds no entry its host can run now parks the ticket
    /// (`docs/design/models.md`, M6) instead of waiting, so no pass holds
    /// one; a wait opened before that rule ends with the ticket's next pass.
    fn track_harness(&self, ticket: &Ticket) -> Result<(), StoreError> {
        for held in self.store.conditions_held(ticket.id)? {
            if crate::store::harness_host(&held).is_some() {
                self.store.condition_release(&held, ticket.id)?;
            }
        }
        Ok(())
    }

    /// The `{{docs}}` section of a `kind` job on `ticket`: the files the
    /// repo's `docs` config names it (move.md section 9), less those not at
    /// the base head, which are logged, then the `rule`. Empty when the
    /// config names nothing.
    fn docs(&self, ticket: TicketId, kind: JobKind) -> Result<String, Halt> {
        let docs = &self.config().docs;
        let Some(worktree) = Facts::fold(&self.events(ticket)?).worktree else {
            return Ok(String::new());
        };
        let changed = match Docs::reads_diff(kind) && !docs.by_path.is_empty() {
            true => self.git.changed_paths(&worktree)?,
            false => Vec::new(),
        };
        let labels = self.store.ticket(ticket)?.labels;
        let named = docs.named(kind, &labels, &changed);
        let found = self.git.on_main(&worktree, &named)?;
        for missing in named.iter().filter(|file| !found.contains(file)) {
            eprintln!("yardd: {ticket}: the doc {missing} is not at the base head; left out");
        }
        let mut section = String::new();
        if !found.is_empty() {
            section.push_str("## Repo docs\n\nRead these files of the repo before you start:\n\n");
            for file in &found {
                section.push_str(&format!("- `{file}`\n"));
            }
        }
        if let Some(rule) = &docs.rule {
            section.push_str(&format!("\n{rule}\n"));
        }
        Ok(section.trim_start().to_string())
    }

    /// `spec` with its brief built from `ticket`'s text, when `ticket` is at
    /// a later revision than the one the brief began with: what the brief
    /// added after the ticket's text (amendments, a diagnosis, a CI failure)
    /// is kept.
    fn rebrief(&self, spec: &JobSpec, ticket: &Ticket) -> Result<JobSpec, StoreError> {
        let mut started = spec.clone();
        if ticket.revision == spec.revision {
            return Ok(started);
        }
        let old = self
            .store
            .ticket_text_at(ticket.id, spec.revision)?
            .map(|(title, body)| ticket_text(&title, &body));
        let rest = old
            .as_deref()
            .and_then(|old| spec.brief.strip_prefix(old))
            .ok_or_else(|| StoreError::Refused {
                ticket: ticket.id,
                reason: format!(
                    "the {} job's brief does not begin with the text of revision {}",
                    spec.kind, spec.revision
                ),
            })?;
        started.brief = format!("{}{rest}", ticket_text(&ticket.title, &ticket.body));
        started.revision = ticket.revision;
        Ok(started)
    }

    /// The author's claims a review or verify of `ticket` is sent: the
    /// newest author handoff's four fields, and a bug's diagnosis
    /// (`docs/design/pipeline.md`, section 3).
    fn author_claims(&self, ticket: &Ticket) -> Result<String, StoreError> {
        let author = self.store.newest_author_handoff(ticket.id)?;
        let diagnosis = match ticket.kind {
            TicketKind::Bug => self.store.newest_handoff_of(ticket.id, "diagnose")?,
            _ => None,
        };
        Ok(crate::store::reviewer_claims(
            author.as_ref(),
            diagnosis.as_ref(),
            &|handoff| self.store.configured_reviewer_fields(handoff),
        ))
    }

    /// Record the tools version `job` runs with, unless it is recorded or
    /// the job is unpinned. A job found again after `yardd` stopped between
    /// its start and this record has its version read from its host.
    fn record_tools(&self, job: JobId, handle: &JobHandle) -> Result<(), StoreError> {
        if self.store.job_tools(job)?.is_some() {
            return Ok(());
        }
        if let Some(tools) = self.jobs.tools(handle) {
            self.store
                .set_job_tools(job, &tools.version, &tools.unpinned)?;
        }
        Ok(())
    }

    /// Whether `spec`'s job ends through `yard job end`: an author's job
    /// (build, fix, diagnose, questions, and the check and merge repairs
    /// that run as a build or fix), or a review or verify, on a runner whose
    /// jobs can run the tool.
    fn ends_through_tool(&self, spec: &JobSpec) -> bool {
        (author_node(spec).is_some() || is_reviewer(spec.kind))
            && self.jobs.ends_through_tool(spec.kind)
    }

    /// Stop before `step` when it starts a job whose result this runner
    /// cannot give: nothing is started or recorded, so `yardd` goes on from
    /// this step (D-474-1). Asked before any side effect of the step.
    fn needs_yardd(&self, step: Step, ticket: &Ticket) -> Result<(), ConductorError> {
        let kind = match step {
            Step::Diagnose => JobKind::Diagnose,
            Step::Review => JobKind::Review,
            Step::Verify => JobKind::Verify,
            _ => return Ok(()),
        };
        match self.jobs.reads_result(kind) {
            true => Ok(()),
            false => Err(ConductorError::NeedsYardd {
                ticket: ticket.id,
                step,
            }),
        }
    }

    /// The step whose model list the job's node names with `models`.
    fn node_models(&self, spec: &JobSpec, step: Step) -> Result<Option<JobKind>, Halt> {
        use crate::conductor::pipeline::{Brief, NodeType};
        let Some(author) = author_node(spec) else {
            return Ok(None);
        };
        if author == "merge" {
            return Ok(None);
        }
        let ticket = self.store.ticket(spec.ticket)?;
        let facts = Facts::fold(&self.events(spec.ticket)?);
        let shape = self.shape(&ticket);
        let node = match author {
            "repair" => shape
                .pipeline
                .nodes
                .iter()
                .find(|node| node.kind == NodeType::Job(Brief::Repair)),
            _ => shape.pipeline.job_due(shape, &facts, step),
        };
        Ok(node
            .and_then(|node| node.models.as_deref())
            .and_then(crate::conductor::pipeline_load::models_step))
    }

    /// The ticket's worktree as its record gives it. Kept out of line: the
    /// fold's frame would otherwise swell `run_job`'s.
    #[inline(never)]
    fn worktree_of(&self, ticket: TicketId) -> Result<Option<Worktree>, ConductorError> {
        Ok(Facts::fold(&self.events(ticket)?).worktree)
    }

    fn run_job(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
        retry: bool,
    ) -> Result<(JobId, JobState, JobResult, bool), Halt> {
        let kind = spec.kind;
        // A job whose result this runner cannot give is not started: the
        // ticket stays at this step for `yardd` (D-474-1).
        if !self.jobs.reads_result(kind) {
            Err(ConductorError::NeedsYardd {
                ticket: spec.ticket,
                step,
            })?;
        }
        let mut filled = spec.clone();
        // A fix prefers the family of the ticket's build.
        if kind == JobKind::Fix {
            filled.builder = self.store.build_family(spec.ticket)?;
        }
        if kind != JobKind::Check {
            filled.docs = self.docs(spec.ticket, kind)?;
            filled.quota = self.store.quota_view()?;
            (filled.quota.tried, filled.quota.same) = self.retry_chain(spec.ticket, run, kind)?;
        }
        // The model list a job node of the pipeline names.
        filled.models = self.node_models(spec, step)?;
        // The head the job judges: a review runner fetches it by itself.
        filled.head = on.cloned();
        // A `command` node runs in the lane's worktree, the tree whose
        // change the conductor reads: with no head, the runner does not
        // move it to a build slot's checkout.
        if spec.command.is_some() {
            filled.head = None;
        }
        // The turn after one that recorded no result: a fresh job given
        // the brief, what the first left uncommitted, and the way to end.
        let unfinished_before = self.last_retried_for(spec, NO_RESULT, None)?
            || self.last_retried_for(spec, CUT, None)?;
        if is_reviewer(kind) && self.ends_through_tool(spec) && unfinished_before {
            filled.brief.push_str(
                "\n\n## The last turn recorded no result\n\nThe last job sent this review \
                 ended its turn without `yard job end`. Do the review, and end with `yard job \
                 end approved` or `yard job end findings` and its form.\n",
            );
        } else if author_node(spec).is_some() && unfinished_before {
            let worktree = self.worktree_of(spec.ticket)?;
            let left = worktree.and_then(|worktree| self.git.uncommitted(&worktree).ok());
            let left = match left {
                Some(left) if left.is_empty() => "Nothing.".to_string(),
                Some(left) => format!("```\n{left}\n```"),
                None => "Run `git status` and `git diff HEAD` to see it.".to_string(),
            };
            // A runner whose jobs do not end through the tool is told no
            // way to end: it ends as it always does.
            let (why, ending) = match self.ends_through_tool(spec) {
                true => (
                    "ended its turn without `yard job end`",
                    ", and end with `yard job end done`, `question` or `blocked` and its form",
                ),
                false => ("did not finish: it was cut short", ""),
            };
            filled.brief.push_str(&format!(
                "\n\n## The last turn recorded no result\n\nThe last job on this ticket \
                 {why}. What it left uncommitted:\n\n{left}\n\nCarry on from there{ending}.\n"
            ));
        }
        let spec = &filled;
        let (job, handle) = loop {
            let (job, left_behind) = loop {
                let (job, left_behind) =
                    self.store.reserve_job(self.held(spec.ticket), run, kind)?;
                // A job left behind from before trust ran where a lane could
                // shape its result, which would not count: it is stopped where
                // it runs and another is sent to the review worker.
                if left_behind
                    && self.jobs.recorded_by(kind).is_some()
                    && !self.store.job_to_review_worker(job.id)?
                {
                    self.jobs.stop(&job.key)?;
                    let log =
                        "discarded: it started before review trust, so its result would not count";
                    self.finish_stopped(job.id, &job.key, log)?;
                    continue;
                }
                match on {
                    Some(commit) if left_behind && job.commit.as_ref() != Some(commit) => {
                        self.jobs.stop(&job.key)?;
                        let started = job.commit.as_ref().map_or("an unrecorded commit", |c| &c.0);
                        let log = format!("discarded: started on {started}, not {commit}");
                        self.finish_stopped(job.id, &job.key, &log)?;
                    }
                    Some(commit) if !left_behind => {
                        self.store.set_job_commit(job.id, commit)?;
                        break (job, left_behind);
                    }
                    _ => break (job, left_behind),
                }
            };
            // A check or merge repair runs as a build or fix job: its node
            // tells `yard job end` which form it ends with. A job node that
            // names a form: a shipped form's node, or a `[forms.<name>]`,
            // which `yard job end` checks against. The check repair's is
            // its own node's, found by brief: it runs inside the check step.
            if let Some(author) = author_node(spec) {
                use crate::conductor::pipeline::{Brief, NodeType};
                let ticket = self.store.ticket(spec.ticket)?;
                let facts = Facts::fold(&self.events(spec.ticket)?);
                let shape = self.shape(&ticket);
                let named = match author {
                    "merge" => None,
                    "repair" => shape
                        .pipeline
                        .nodes
                        .iter()
                        .find(|node| node.kind == NodeType::Job(Brief::Repair))
                        .and_then(|node| node.form.clone()),
                    _ => shape
                        .pipeline
                        .job_due(shape, &facts, step)
                        .and_then(|node| node.form.clone()),
                };
                match named {
                    Some(form) if self.config.pipelines.loaded.forms.contains_key(&form) => {
                        let node = format!("{}{form}", crate::store::CONFIGURED_FORM);
                        self.store.set_job_node(job.id, &node)?;
                    }
                    Some(form) if crate::store::form(&form).is_some() => {
                        self.store.set_job_node(job.id, &form)?;
                    }
                    _ if matches!(author, "repair" | "merge") => {
                        self.store.set_job_node(job.id, author)?;
                    }
                    _ => {}
                }
            }
            if let Some(handle) = job.handle.clone() {
                // A pass that died after the handle was recorded and before
                // the tools were: its job still runs with some.
                let handle = JobHandle(handle);
                self.record_tools(job.id, &handle)?;
                break (job, handle);
            }
            let started = match left_behind {
                true => self.jobs.find(&job.key)?,
                false => None,
            };
            let handle = match started {
                Some(handle) => handle,
                None => {
                    let Some(started) = self.pick(step, &job, spec)? else {
                        // Its inputs, written before the pass died, hold
                        // an older brief than the one the start would
                        // record, or an entry the marks bar: no supervisor
                        // ever took them, so the
                        // job is stopped and another is started in its
                        // place.
                        self.jobs.stop(&job.key)?;
                        let log = "discarded: its inputs were written for another revision of the ticket, \
                             or for an entry its not-harness marks or a dispatch stop pass over";
                        self.finish_stopped(job.id, &job.key, log)?;
                        continue;
                    };
                    // The runner marks a job it sends to the review worker, as
                    // the launch goes out, and clears it if none does.
                    let (handle, fresh) = self.start_or_resume(step, &started, &job)?;
                    // The notes the brief carries are read once the job is
                    // launched on it; a lane's resume carries them in what
                    // is new. Another resume carries only its short ask, so
                    // they stay waiting and are sent to the session.
                    let given = match (fresh, &started.lane.news) {
                        (true, _) => Some(&started.brief),
                        (false, news) => news.as_ref(),
                    };
                    if let Some(given) = given
                        && crate::store::author_side(started.kind)
                    {
                        self.store
                            .brief_lane_notes(started.ticket, &job.key, given)?;
                    }
                    // A check names the build slot it holds (repos.md
                    // section 3), so a restart keeps it on that slot.
                    if let Some(slot) = self.jobs.slot(&job.key) {
                        let (name, payload) = Event::CheckStarted { job: job.id, slot }
                            .to_row()
                            .map_err(StoreError::Json)?;
                        self.store
                            .append_held(self.held(spec.ticket), &name, &payload)?;
                    }
                    handle
                }
            };
            self.store.set_job_handle(job.id, &handle.0)?;
            self.record_tools(job.id, &handle)?;
            break (job, handle);
        };
        // A job runs, started now or found running after a restart: the
        // ticket waits on nothing (worker.md section 6b).
        if let Err(error) = self.store.wait_end(spec.ticket) {
            eprintln!("yardd: ending {}'s wait: {error}", spec.ticket);
        }
        let key = job.key.clone();
        let job = job.id;
        // Wait in slices of half the lease, renewing the claim between them.
        // The merge lock is kept by its own keeper, not renewed here.
        let state = loop {
            let (holder, lease) = (&self.config().holder, self.config().lease);
            match self.jobs.wait_for(&handle, lease / 2)? {
                Some(state) => break state,
                // The host marks are read at every renewal, so a mark set,
                // changed or cleared while the job runs ends the pass at the
                // next one (identities.md section 3). A close job renews as
                // `hold_claim` does, past them.
                None if match step == Step::AfterMerge {
                    true => self.store.renew_claim(spec.ticket, holder, lease)?,
                    false => match self.store.renew_claim_for_work(spec.ticket, holder, lease) {
                        Ok(renewed) => renewed,
                        // The rule now bars this work on this host: the
                        // job stops with the pass, and is not left running
                        // for a later pass to adopt.
                        Err(StoreError::Refused { ticket, reason }) => {
                            self.jobs.stop(&key)?;
                            if is_reviewer(kind) {
                                self.reset_strays(spec.ticket, job, on)?;
                            }
                            let log = format!("stopped: {reason}");
                            self.finish_stopped(job, &key, &log)?;
                            return Err(StoreError::Refused { ticket, reason }.into());
                        }
                        Err(other) => return Err(other.into()),
                    },
                } => {}
                None => Err(StoreError::ClaimLost {
                    ticket: spec.ticket,
                    holder: holder.clone(),
                })?,
            }
        };
        let result = self.jobs.result(&handle)?;
        // An author's job that recorded its result with `yard job end` ends
        // by that result: nothing is read from its text.
        let (state, mut result, handoff_park) = self.by_handoff(step, spec, job, state, result)?;
        // A question pass on a runner whose jobs cannot run `yard job end`
        // (a `--direct` run) has no way to give its questions: it reads as
        // none, with a warning, so such a run can still build.
        if kind == JobKind::Questions
            && !self.jobs.ends_through_tool(kind)
            && state == JobState::Succeeded
            && result.output == JobOutput::None
        {
            result.output = JobOutput::Questions {
                questions: Vec::new(),
                description: Description::Ok,
                warning: Some(
                    "this runner's jobs cannot run `yard job end`: no questions read".to_string(),
                ),
            };
        }
        // An author's job whose turn the harness ended well, with no result
        // recorded through the tool, whatever its text says: it did not
        // finish.
        let no_result = self.ends_through_tool(spec)
            && state == JobState::Succeeded
            && handoff_park.is_none()
            && self.store.handoff(job)?.is_none();
        let state = match no_result {
            true => JobState::Failed,
            false => state,
        };
        // A model job cut short, its process or host gone with no end
        // recorded (a restart, a kill, a lost worker), that recorded no
        // result either. A check, a timeout or a harness that failed is no
        // cut: each keeps its own rule.
        let cut = result.cut
            && kind != JobKind::Check
            && state == JobState::Failed
            && handoff_park.is_none()
            && self.store.handoff(job)?.is_none();
        // A job `yard job stop` stopped parks, with no retry or check repair,
        // also when it ended well before the stop reached it.
        let stopped = Facts::fold(&self.events(spec.ticket)?).stopped;
        let stopped = stopped.into_iter().find(|(stopped, _)| *stopped == job);
        // A build or fix that succeeded is saved once the conductor has
        // committed what it left, so the saved head is the one `build.done`
        // or `fix.done` records. A job that did not succeed, or was stopped
        // or blocked, never reaches that commit: its dirty files are saved
        // now. A review or verify saves nothing: what it left is discarded
        // and named (pipeline.md, D-640-1).
        let commits_after = state == JobState::Succeeded
            && stopped.is_none()
            && handoff_park.is_none()
            && !matches!(result.output, JobOutput::Blocked(_))
            && spec.conflict.is_none()
            && matches!(kind, JobKind::Build | JobKind::Fix);
        if is_reviewer(kind) {
            self.reset_strays(spec.ticket, job, on)?;
        } else if !commits_after {
            self.save_wip(spec.ticket, job)?;
        }
        if let Some((_, by)) = stopped {
            let went_on = reached_model(&result);
            let spent = (result.tokens, result.usage);
            self.store
                .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
            // A job stopped after a model turn ends the run of instant
            // failures; one stopped before it neither counts nor resets.
            if went_on {
                self.dispatch_went_on(spec, job, true)?;
            }
            return Err(Halt::Park(ParkReport {
                step,
                reason: ParkReason::Stopped,
                seen: format!("the {kind} job was stopped by {by}"),
                logs: vec![result.log],
            }));
        }
        // A job that recorded a result went past a model turn: the run of
        // instant failures ends, however it ended.
        if handoff_park.is_some() || matches!(result.output, JobOutput::Blocked(_)) {
            self.dispatch_went_on(spec, job, true)?;
        }
        if let Some(report) = handoff_park {
            let spent = (result.tokens, result.usage);
            self.store
                .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
            return Err(Halt::Park(report));
        }
        // A job that says the host, a tool or a guard stopped it parks for
        // switchyard: no retry, no fix round and no check.
        if let JobOutput::Blocked(blocked) = &result.output {
            let spent = (result.tokens, result.usage);
            self.store
                .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
            let reason = match blocked.kind {
                BlockedKind::Environment => ParkReason::Environment,
                BlockedKind::Denied => ParkReason::Denied,
            };
            // What yard recorded of the job, for the taker to find it by.
            let row = self
                .store
                .jobs(spec.ticket)?
                .into_iter()
                .find(|row| row.id == job);
            let model = job_model(row.as_ref());
            let head = self
                .worktree_of(spec.ticket)?
                .and_then(|worktree| self.git.current_head(&worktree).ok())
                .map_or_else(|| "unknown".to_string(), |head| head.0);
            let about = Evidence {
                host: &self.config().host,
                job: Some(job),
                model,
                head,
            };
            let seen = blocked_seen(&about, kind, spec, blocked, &result.log);
            return Err(Halt::Park(ParkReport {
                step,
                reason,
                seen,
                logs: vec![result.log],
            }));
        }
        // A job that failed before any model turn counts toward a dispatch
        // stop of its step where it ran; any other end resets the count.
        match self.instant_error(state, no_result, &result) {
            Some(error) => {
                if let Counted::Stopped(halt) =
                    self.dispatch_failed(step, spec, job, true, &error)?
                {
                    // Ended here, in its own write: a halt discards what a
                    // pass buffers, and the job must not be taken up again.
                    self.store.finish_job_using(
                        job,
                        state,
                        &result.log,
                        result.tokens,
                        &result.usage,
                    )?;
                    return Err(halt);
                }
            }
            None => self.dispatch_went_on(spec, job, true)?,
        }
        let ended = (state, result.log.as_str(), result.tokens, &result.usage);
        let retried = match retry {
            true => self.retried(spec, job, state, &result, no_result, cut)?,
            false => None,
        };
        match &retried {
            Some(event) => {
                let (name, payload) = event.to_row().map_err(StoreError::Json)?;
                // The session is given up first, so the retry starts a new
                // one from the handoffs; a pass that dies after this finds
                // the job unfinished and decides again.
                if matches!(event, Event::JobRetried { rule, .. } if rule == SESSION_REFUSED) {
                    self.store.lane_session_refused(spec.ticket)?;
                }
                let held = self.held(spec.ticket);
                self.store
                    .finish_job_held(held, job, ended, (&name, &payload))?;
            }
            None => {
                let (state, log, tokens, usage) = ended;
                self.store.end_job_with_next_write(
                    spec.ticket,
                    job,
                    state,
                    log,
                    (tokens, usage.clone()),
                );
            }
        }
        Ok((job, state, result, retried.is_some()))
    }

    /// What the retries before this job give it, when it is one: the job
    /// the pass started last of `kind` that ended with a `job.retried` has a
    /// retry in this job, and so has the one before it, while each did. The
    /// entries of those retried under rule `quota` are `tried`, which no
    /// retry of the chain takes again (`docs/design/models.md`, section 3), so
    /// the retries end after the list's length. The entry of the last, when
    /// its rule is any other, is `same`: that retry starts on it again. A job
    /// that ended with no retry breaks the chain, so the next one of the pass
    /// starts over, and the next pass begins with none. Read from the
    /// record, so a pass that died and came back keeps it.
    fn retry_chain(
        &self,
        ticket: TicketId,
        run: RunId,
        kind: JobKind,
    ) -> Result<(std::collections::BTreeSet<String>, Option<String>), Halt> {
        let retried: std::collections::BTreeMap<JobId, String> = self
            .events(ticket)?
            .into_iter()
            .filter_map(|event| match event {
                Event::JobRetried { job, rule, .. } => Some((job, rule)),
                _ => None,
            })
            .collect();
        Ok(retry_chain_of(
            self.store.jobs(ticket)?,
            &retried,
            run,
            kind,
        ))
    }

    /// Whether the failed `job` hit its provider's limit: its output matches
    /// one of `[quota] limit_patterns` or its provider's. When it did, the
    /// provider is marked `depleted` until the reset the message gives, or
    /// `[quota] backoff_minutes` from now when it gives none or one already
    /// past (`docs/design/models.md`, section 2). A job that ran on no
    /// model hit no limit.
    fn hit_limit(&self, spec: &JobSpec, job: JobId, result: &JobResult) -> Result<bool, Halt> {
        let row = self.store.jobs(spec.ticket)?;
        let Some(provider) = row
            .into_iter()
            .find(|row| row.id == job)
            .and_then(|row| row.provider)
        else {
            return Ok(false);
        };
        let quota = &self.config().quota;
        // The job's text, and the harness's own error output: a builtin
        // harness writes its limit message to the second alone. A file never
        // written is no output; one that cannot be read is an error, not a
        // job that hit no limit.
        let mut reset = None;
        for path in std::iter::once(&result.log).chain(&result.errors) {
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(source) => {
                    let path = path.clone();
                    return Err(ConductorError::JobOutput { path, source }.into());
                }
            };
            reset = quota.limit(&provider, &String::from_utf8_lossy(&bytes));
            if reset.is_some() {
                break;
            }
        }
        let Some(reset) = reset else {
            return Ok(false);
        };
        let now = self.store.now();
        let backoff = Duration::from_secs(u64::from(quota.backoff_minutes) * 60);
        let until = match reset.map(Timestamp) {
            Some(reset) if reset > now => reset,
            _ => now.plus(backoff),
        };
        self.store.quota_depleted(&provider, until)?;
        Ok(true)
    }

    /// Whether `job` ended with a question: it parked for an answer and did
    /// no work to adopt, whatever state the runner read. An answer runs the
    /// node again, so recovery never takes such a job as the node's result.
    fn asked_question(&self, job: JobId) -> bool {
        matches!(self.store.handoff(job), Ok(Some(handoff)) if handoff.outcome == "question")
    }

    /// How an author's job ends by the result it recorded with `yard job
    /// end` (`docs/design/pipeline.md`, sections 2 and 3). `done`
    /// succeeds, whatever the runner read, so a job killed after it
    /// recorded `done` (idle watchdog, timeout) is not a failure; a
    /// diagnosis or a question pass gets its output from the form.
    /// `question` parks with reason `question` for the role its kind
    /// names. `blocked` raises today's parks: `environment` and `denied`
    /// are a blocked job, `main_red` is a check repair's red main, and any
    /// other parks as a failed job. A job with no recorded result ends as
    /// the runner read it.
    fn by_handoff(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        mut result: JobResult,
    ) -> Result<(JobState, JobResult, Option<ParkReport>), Halt> {
        let kind = spec.kind;
        // A review's or a verify's findings are in its form, never in its
        // text: a form the job sent is its output (`docs/design/pipeline.md`,
        // section 2). The reading the host that ran a verify took is kept.
        if is_reviewer(kind) {
            let Some(handoff) = self.store.handoff(job)? else {
                return Ok((state, result, None));
            };
            let reading = match &result.output {
                JobOutput::Reading { reading } => Some(reading.clone()),
                _ => None,
            };
            let sent: Vec<FindingId> = spec.findings.iter().map(|finding| finding.id).collect();
            let output = match kind {
                JobKind::Verify => reviewer_forms::verify_verdict(&handoff.form, &sent),
                _ => reviewer_forms::review_output(&handoff.form),
            };
            // The form decides, as an author's `done` does: a reviewer killed
            // after recording it, while it wrote its closing text, ended its
            // work, so the runner's failed state gives way to it.
            let state = if output.is_ok() {
                JobState::Succeeded
            } else {
                state
            };
            result.output = match output {
                Ok(JobOutput::Verify {
                    open,
                    new,
                    surveyor,
                    preexisting,
                    causes,
                    elsewhere,
                    quotes,
                    titles,
                    ..
                }) => JobOutput::Verify {
                    reading: reading.filter(|_| !open.is_empty()),
                    open,
                    new,
                    surveyor,
                    preexisting,
                    causes,
                    elsewhere,
                    quotes,
                    titles,
                },
                Ok(output) => output,
                // Checked when the job ended: a form that no longer reads,
                // such as one sent findings closed since, is no output.
                Err(_) => JobOutput::None,
            };
            return Ok((state, result, None));
        }
        if author_node(spec).is_none() {
            return Ok((state, result, None));
        }
        let Some(handoff) = self.store.handoff(job)? else {
            return Ok((state, result, None));
        };
        let park = |reason, seen: String, result: JobResult| {
            let report = ParkReport {
                step,
                reason,
                seen,
                logs: vec![result.log.clone()],
            };
            Ok((state, result, Some(report)))
        };
        match handoff.outcome.as_str() {
            // The handoff decides: a job that recorded `done` and was then
            // killed, by the idle watchdog or at its timeout, while it wrote
            // its closing text, ended its work. The kill ended the process,
            // not the job, so the runner's failed state and whatever it read
            // from the cut-off text give way to the handoff.
            "done" => {
                match kind {
                    JobKind::Diagnose => match diagnosis_of(&handoff.form) {
                        Some(verdict) => result.output = JobOutput::Diagnosis(verdict),
                        None => result.output = JobOutput::None,
                    },
                    JobKind::Questions => {
                        result.output = JobOutput::Questions {
                            questions: strings(&handoff.form["questions"]),
                            description: Description::parse(handoff.text("description"))
                                .unwrap_or_default(),
                            warning: None,
                        }
                    }
                    _ => result.output = JobOutput::None,
                }
                Ok((JobState::Succeeded, result, None))
            }
            "question" => {
                let seen = format!(
                    "the {kind} job asks ({}): {} It checked: {}",
                    handoff.text("kind"),
                    handoff.text("question"),
                    handoff.text("checked"),
                );
                park(ParkReason::Question, seen, result)
            }
            "blocked" => {
                let blocked = &handoff.form["blocked"];
                let field = |name: &str| blocked[name].as_str().map(str::to_string);
                let details = field("details").unwrap_or_default();
                let blocked_kind = field("kind").unwrap_or_default();
                let as_blocked = |kind| {
                    JobOutput::Blocked(Blocked {
                        kind,
                        text: details.clone(),
                        command: field("command"),
                        cwd: field("cwd"),
                        refused: field("refused"),
                        reading: None,
                    })
                };
                result.output = match blocked_kind.as_str() {
                    "environment" => as_blocked(BlockedKind::Environment),
                    "denied" => as_blocked(BlockedKind::Denied),
                    "main_red" if spec.repair.is_some() => JobOutput::MainRed {
                        what: details.clone(),
                    },
                    _ => {
                        let seen =
                            format!("the {kind} job ended blocked ({blocked_kind}): {details}");
                        return park(ParkReason::JobFailed, seen, result);
                    }
                };
                Ok((JobState::Failed, result, None))
            }
            _ => Ok((state, result, None)),
        }
    }

    /// The `job.retried` event for a job that ended in `state` with `result`:
    /// `None` unless it failed without reaching a model, or failed only in
    /// delivering its block ([`JobOutput::NoBlock`], rule `no_block`), or
    /// ended its turn with no result recorded (`no_result`), or was cut
    /// short with no end recorded (`cut`), and its kind has had no retry
    /// under that rule on this head. Each rule counts its own retry, but
    /// `no_result` and `cut` share one: either spends it.
    fn retried(
        &self,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: &JobResult,
        no_result: bool,
        cut: bool,
    ) -> Result<Option<Event>, Halt> {
        if state != JobState::Failed {
            return Ok(None);
        }
        let facts = Facts::fold(&self.events(spec.ticket)?);
        if self.hit_limit(spec, job, result)? {
            return Ok(Some(Event::JobRetried {
                job,
                kind: spec.kind,
                rule: QUOTA.to_string(),
                commit: facts.head,
            }));
        }
        let rule = match &result.output {
            JobOutput::NoBlock { .. } => NO_BLOCK,
            // A build whose turn ended well with no result recorded gets one
            // more turn (`docs/design/pipeline.md`). A harness failure or a
            // timeout is no ended turn: it follows the rules below.
            _ if no_result => NO_RESULT,
            // A job cut short gets one more turn with the same input
            // (`docs/design/parks.md`, section 1).
            _ if cut => CUT,
            _ => {
                let text = std::fs::read_to_string(&result.log).unwrap_or_default();
                // Claude prints its refusal to resume on stderr, with an
                // empty final text: the harness's error output counts too.
                // Read lossily, as `hit_limit` does: a stray invalid byte
                // beside the refusal must not hide it.
                let errors = result
                    .errors
                    .as_ref()
                    .and_then(|path| std::fs::read(path).ok())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                let refused = session_refused(&text) || session_refused(&errors);
                if refused && self.resumed_lane_job(spec.ticket, job)? {
                    SESSION_REFUSED
                } else {
                    match never_reached_model(state, &text) {
                        Some(rule) => rule,
                        None => return Ok(None),
                    }
                }
            }
        };
        let kind = spec.kind;
        let spent_by = |r: &str| r == rule || (unfinished(rule) && unfinished(r));
        if facts
            .retried
            .iter()
            .any(|(k, c, r)| *k == kind && *c == facts.head && spent_by(r))
        {
            // The retry is spent, but the session is still dead: give it up
            // so the next author job starts new and does not resume it again.
            if rule == SESSION_REFUSED {
                self.store.lane_session_refused(spec.ticket)?;
            }
            return Ok(None);
        }
        Ok(Some(Event::JobRetried {
            job,
            kind,
            rule: rule.to_string(),
            commit: facts.head,
        }))
    }

    /// Whether `job` ran in the lane's session resumed: its pick recorded
    /// `session` `resumed`.
    fn resumed_lane_job(&self, ticket: TicketId, job: JobId) -> Result<bool, Halt> {
        Ok(self
            .events(ticket)?
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::JobModelPicked {
                    job: id, session, ..
                } if *id == job => Some(session.as_deref() == Some("resumed")),
                _ => None,
            })
            == Some(true))
    }

    /// Record that `job`, whose job `key` was just stopped, failed with `log`,
    /// with the tokens and cost its runner kept: a stopped job still ran its
    /// turns, and its row names its runner.
    fn finish_stopped(&self, job: JobId, key: &str, log: &str) -> Result<(), StoreError> {
        let kept = match self.jobs.find(key) {
            Ok(Some(handle)) => self.jobs.result(&handle).ok(),
            _ => None,
        };
        let (tokens, usage) = kept.map_or((None, Usage::default()), |r| (r.tokens, r.usage));
        self.store
            .finish_job_using(job, JobState::Failed, log, tokens, &usage)
    }

    /// Start `job`, or, when it is the `no_block` retry of a job the runner
    /// can resume, resume that job's session with [`NO_BLOCK_ASK`]. A resume
    /// that cannot start falls back to a fresh start: still the one retry.
    /// The gate mints each start's lane token once the start is let through,
    /// so a start it queues or refuses leaves no token behind.
    fn start_or_resume(
        &self,
        step: Step,
        spec: &JobSpec,
        job: &Job,
    ) -> Result<(JobHandle, bool), Halt> {
        // An author's job of a `continue` node resumes the lane's session
        // when its pick said it can, and starts a new one in its place when
        // the harness refuses: the brief already carries the handoffs.
        if let Some(from) = &spec.lane.resume {
            let news = spec.lane.news.clone().unwrap_or_default();
            match self
                .jobs
                .resume(&job.key, &JobHandle(from.clone()), spec, &news)
            {
                Ok(handle) => {
                    self.lane_prompted(spec, &job.key, &handle, false)?;
                    return Ok((handle, false));
                }
                Err(error) if tools_lost(&error) => return Err(tools_halt(step, error)),
                Err(PortError::Failed { message, .. }) => {
                    eprintln!(
                        "yardd: {}: the lane's session {from} cannot be resumed, a new one \
                         starts: {message}",
                        spec.ticket
                    );
                }
                Err(PortError::NotImplemented { .. }) => {}
                Err(error) => return Err(error.into()),
            }
            let spec = &JobSpec {
                lane: LaneJob {
                    resume: None,
                    news: None,
                    ..spec.lane.clone()
                },
                ..spec.clone()
            };
            let handle = self.start_fresh(step, spec, job)?;
            self.lane_restarted(spec.ticket, job.id)?;
            self.lane_prompted(spec, &job.key, &handle, true)?;
            return Ok((handle, true));
        }
        let from = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .rev()
            .find(|earlier| earlier.kind == spec.kind && earlier.id < job.id);
        // A resume carries only the short ask, so the session must already
        // hold the brief this job would start with: an edit since it began
        // starts a fresh job on the new text.
        let resumable = match from {
            Some(from)
                if self.retried_for_no_block(spec.ticket, from.id)?
                    && started_at(&self.store.events(spec.ticket)?, from.id)
                        .is_none_or(|had| had == spec.revision) =>
            {
                from.handle.map(JobHandle)
            }
            _ => None,
        };
        if let Some(from) = resumable.filter(|from| self.jobs.can_resume(from)) {
            match self.jobs.resume(&job.key, &from, spec, NO_BLOCK_ASK) {
                Ok(handle) => return Ok((handle, false)),
                // A resume runs with the tools its session started with: when
                // they are gone and could not be installed again, a fresh
                // start would change them under the session's history.
                Err(error) if tools_lost(&error) => return Err(tools_halt(step, error)),
                Err(PortError::Failed { .. } | PortError::NotImplemented { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let handle = self.start_fresh(step, spec, job)?;
        // The first job of a lane's session, or one that replaces it.
        if spec.lane.restore.is_some() {
            self.lane_prompted(spec, &job.key, &handle, true)?;
        }
        Ok((handle, true))
    }

    /// Start `job` fresh. A start whose version is gone for good fails the
    /// job the same way: `job_failed`, naming it, never an anonymous
    /// `pass_failed`. The runner refusing it, or its harness not starting, is
    /// an instant failure, which counts toward a dispatch stop; a refusal of
    /// yardd's own (the gate) is no failure of the step.
    fn start_fresh(&self, step: Step, spec: &JobSpec, job: &Job) -> Result<JobHandle, Halt> {
        match self.jobs.start(&job.key, spec) {
            Err(error) if tools_lost(&error) => Err(tools_halt(step, error)),
            Err(PortError::Failed { port, message }) if port != "yardd" => {
                // The job stays reserved and the next pass takes it up again:
                // the store counts it once, however often it is refused.
                if let Counted::Stopped(halt) =
                    self.dispatch_failed(step, spec, job.id, false, &message)?
                {
                    // The job that made the stop is ended, so it is not
                    // taken up again after a resume.
                    self.store.finish_job_using(
                        job.id,
                        JobState::Failed,
                        &message,
                        None,
                        &Usage::default(),
                    )?;
                    return Err(halt);
                }
                Err(PortError::Failed { port, message }.into())
            }
            started => Ok(started?),
        }
    }

    /// Whether the newest job of `spec`'s kind ended with a `job.retried`
    /// under `rule`; with `before`, the newest one older than that job, so a
    /// job already reserved for the retry is not the one asked about.
    fn last_retried_for(
        &self,
        spec: &JobSpec,
        rule: &str,
        before: Option<JobId>,
    ) -> Result<bool, Halt> {
        let last = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .rev()
            .find(|job| job.kind == spec.kind && before.is_none_or(|before| job.id < before));
        let Some(last) = last else {
            return Ok(false);
        };
        Ok(self.events(spec.ticket)?.iter().any(|event| {
            matches!(event, Event::JobRetried { job, rule: r, .. } if *job == last.id && r == rule)
        }))
    }

    /// Whether `job` ended with a `job.retried` under rule `no_block`.
    fn retried_for_no_block(&self, ticket: TicketId, job: JobId) -> Result<bool, Halt> {
        Ok(self.events(ticket)?.iter().any(|event| {
            matches!(event, Event::JobRetried { job: id, rule, .. } if *id == job && rule == NO_BLOCK)
        }))
    }

    /// The log of the job of `spec`'s kind whose `no_block` retry is recorded
    /// on the present head, when there is one.
    fn no_block_retried(&self, spec: &JobSpec) -> Result<Option<FirstJob>, Halt> {
        let facts = Facts::fold(&self.events(spec.ticket)?);
        let first = self
            .events(spec.ticket)?
            .into_iter()
            .find_map(|event| match event {
                Event::JobRetried {
                    job,
                    kind,
                    rule,
                    commit,
                } if kind == spec.kind && rule == NO_BLOCK && commit == facts.head => Some(job),
                _ => None,
            });
        let Some(first) = first else {
            return Ok(None);
        };
        let jobs = self.store.jobs(spec.ticket)?;
        Ok(jobs
            .into_iter()
            .find(|job| job.id == first)
            .map(|job| FirstJob {
                log: job.log.unwrap_or_default(),
                handle: job.handle,
            }))
    }
}

/// [`Conductor::retry_chain`] over `jobs`, oldest first, and the rule each
/// job that ended with a `job.retried` was retried under.
fn retry_chain_of(
    jobs: Vec<crate::store::Job>,
    retried: &std::collections::BTreeMap<JobId, String>,
    run: RunId,
    kind: JobKind,
) -> (std::collections::BTreeSet<String>, Option<String>) {
    let mut tried = std::collections::BTreeSet::new();
    let mut same = None;
    let mut chain = jobs
        .into_iter()
        .rev()
        .filter(|job| job.run == run && job.kind == kind)
        .peekable();
    let mut last = true;
    while let Some(job) = chain.next_if(|job| retried.contains_key(&job.id)) {
        match retried[&job.id].as_str() {
            QUOTA => tried.extend(job.model),
            _ if last => same = job.model,
            _ => {}
        }
        last = false;
    }
    (tried, same)
}

/// The wait a merge hold puts a ticket at merge on, naming who held it and why.
fn merge_held(hold: &crate::store::MergeHold) -> Wait {
    Wait::MergeHeld(format!("held by {}: {}", hold.by, hold.why))
}

/// Main of a repo while it is red (`docs/design/order.md`, section 4): its
/// head, when GitHub gives it, and the names of its failed checks that count.
struct RedMain {
    commit: Option<CommitSha>,
    failed: Vec<String>,
}

impl RedMain {
    /// Every name in `failed` fails on main too, and there is at least one.
    fn covers(&self, failed: &[&str]) -> bool {
        !failed.is_empty()
            && failed
                .iter()
                .all(|name| self.failed.iter().any(|m| m == name))
    }

    fn what(&self) -> String {
        self.failed.join(", ")
    }
}

/// The section a check repair's brief gets while main is red.
fn main_red_note(repo: &str, red: &RedMain) -> String {
    let commit = red
        .commit
        .as_ref()
        .map_or("its head", |commit| commit.0.as_str());
    format!(
        "\n\n## Main is red\n\nMain of {repo} is red at {commit}: {} fail there. \
         When the local check fails only for what fails on main, change nothing and \
         end with `yard job end blocked`, `blocked` of kind `main_red` with what fails as \
         its `details`; the ticket waits for main \
         and its check runs again once main is green.\n",
        red.what()
    )
}

/// The section a brief of a job that runs the tests gets listing main's
/// known failing tests (order.md section 4); nothing when there are none.
fn known_failures_note(known: &[(String, Option<TicketId>)]) -> String {
    if known.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "\n\n## Main's known failing tests\n\nThese tests fail on main now, each with the \
         ticket that owns it:\n\n",
    );
    for (test, owner) in known {
        let owner = owner.map_or_else(|| "no fix ticket yet".to_string(), |id| id.to_string());
        text.push_str(&format!("- `{test}`: {owner}\n"));
    }
    text.push_str(
        "\nWhen your test run fails only on tests named here, by exact name, the failures are \
         main's, not yours: do not end blocked for them. Finish the ticket and end `done`, with \
         a line in `check` naming them as main's known failures, each with its ticket. A failure \
         of any test not named here is yours.\n",
    );
    text
}

/// The job whose `no_block` retry is recorded: its log and runner handle.
struct FirstJob {
    log: String,
    handle: Option<String>,
}

/// The retry rule for a job that ended done but whose last message held no
/// block, or one that did not parse.
/// What a `ci_failed` park says when GitHub refused to rerun the failed jobs:
/// the alert to the owner reads it as no rerun left.
const RERUN_REFUSED: &str = "rerun refused";
/// The ticket's events that bound a stretch of one head with a required check
/// queued; `{head}` in the payload.
const QUEUED_SEEN: &str = "ci.queued_seen";
const QUEUED_GONE: &str = "ci.queued_gone";

const NO_BLOCK: &str = "no_block";
/// The paragraph a brief gets when work on its ticket exists on the branch
/// (move.md section 4), in the briefs dir; `{{pr}}` is ` (PR #<n>)` for an
/// open PR, else empty.
pub const EXISTING_WORK_BRIEF: &str = "existing-work.md";

/// The retry rule for a build that ended its turn with no `yard job end`.
const NO_RESULT: &str = "no_result";
/// The retry rule for a model job cut short: its process or host went with
/// no end recorded. It shares [`NO_RESULT`]'s one retry per kind and commit.
const CUT: &str = "cut";

/// Whether `rule` is one of the two that share one retry: a job that did not
/// finish, by ending its turn early or by being cut short.
fn unfinished(rule: &str) -> bool {
    rule == NO_RESULT || rule == CUT
}

/// The rule of a retry of a lane's resumed job that the harness refused after
/// it started: the session was deleted or expired, so the retry starts a new
/// one (`docs/design/pipeline.md`, section 4).
const SESSION_REFUSED: &str = "session_refused";

/// Whether a failed job's final text is a harness refusing to resume a
/// session it does not hold.
fn session_refused(text: &str) -> bool {
    // Claude's wording, and Fiber's hub refusing to subscribe to a session
    // it does not hold.
    text.contains("No conversation found") || text.contains("hub rejected subscribe")
}

/// The `job.retried` rule of a job started again on the next entry of its
/// list after it failed on its provider's limit (`docs/design/models.md`,
/// section 3). It is counted apart from the one retry of the other rules,
/// and bounded by the list: each such failure marks a provider out.
const QUOTA: &str = "quota";

/// What a `no_block` retry that resumes the job's session asks of it.
const NO_BLOCK_ASK: &str = "Your last message did not end with the one block the brief asks \
for; reply with that block and the `STATUS:` line only.";

/// How many bytes of the first job's last message a `no_block` park shows.
const NO_BLOCK_SEEN: usize = 2000;

/// The `seen` of an `environment` or `denied` park: what the job said, and
/// what yard knows of it. An `environment` park adds a reading of the host,
/// taken now: a build killed for memory prints no error of its own.
fn blocked_seen(
    about: &Evidence,
    kind: JobKind,
    spec: &JobSpec,
    blocked: &Blocked,
    log: &str,
) -> String {
    let mut seen = match blocked.kind {
        BlockedKind::Environment => format!(
            "the {kind} job says the host or a tool stopped it: {}\n",
            blocked.text
        ),
        BlockedKind::Denied => {
            let part = |part: &Option<String>| part.clone().unwrap_or_else(|| "not given".into());
            format!(
                "the {kind} job says a guard refused a command it needs: {}\n\
                 command: {}\ncwd: {}\nrefused: {}\n",
                blocked.text,
                part(&blocked.command),
                part(&blocked.cwd),
                part(&blocked.refused),
            )
        }
    };
    seen.push_str(&about.lines(&spec.worktree.display().to_string(), log));
    if blocked.kind == BlockedKind::Environment {
        // Taken by the host that ran the job: yardd's own is another machine
        // when a worker ran it.
        let reading = blocked
            .reading
            .as_deref()
            .unwrap_or("not read: the host that ran the job gave none");
        seen.push_str(&format!("\nhost reading: {reading}"));
    }
    seen
}

/// What yard knows of a job that parks blocked, or of a verify whose
/// findings park `environment`, beside what the job said.
struct Evidence<'a> {
    host: &'a str,
    /// `None` when the record names no job.
    job: Option<JobId>,
    /// The model the job's row records, with its family and provider.
    model: String,
    /// The worktree's head when the job ended.
    head: String,
}

impl Evidence<'_> {
    /// The host, job, model, head, worktree and log, one per line.
    fn lines(&self, worktree: &str, log: &str) -> String {
        let job = self
            .job
            .map_or_else(|| "not recorded".to_string(), |job| job.0.to_string());
        format!(
            "host: {}\njob: {job}\nmodel: {}\nhead: {}\nworktree: {worktree}\nlog: {log}",
            self.host, self.model, self.head
        )
    }
}

/// The model a job's row records, with its family and provider.
fn job_model(row: Option<&crate::store::Job>) -> String {
    row.map_or_else(
        || "not recorded".to_string(),
        |row| match &row.model {
            Some(model) => format!(
                "{model} (family {}, provider {})",
                row.family.as_deref().unwrap_or("unknown"),
                row.provider.as_deref().unwrap_or("unknown")
            ),
            None => "none (no model ran)".to_string(),
        },
    )
}

/// The last `bytes` bytes of `text` at most, starting on a char boundary.
fn tail(text: &str, bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// A test on a failed job's final text.
type Rule = fn(&str) -> bool;

/// What shows that a failed job never reached a model: each rule's name and
/// its test on the job's final text. Add a rule here, in one line.
const NEVER_REACHED_MODEL: &[(&str, Rule)] = &[
    // The harness refused the prompt before any model ran.
    ("hub_rejected_prompt", |text| {
        first_line(text).starts_with("hub rejected prompt:")
    }),
];

/// The rule that shows a job that ended in `state` with final `text` never
/// reached a model, or `None` when it did or succeeded.
fn never_reached_model(state: JobState, text: &str) -> Option<&'static str> {
    if state != JobState::Failed {
        return None;
    }
    NEVER_REACHED_MODEL
        .iter()
        .find(|(_, matches)| matches(text))
        .map(|(rule, _)| *rule)
}

/// How many of a build job's last lines a `nothing_built` park shows.
const NOTHING_BUILT_LINES: usize = 20;

/// The last `count` lines of `text`, in order.
/// The ticket revision the latest start of `job` in `rows` records, `1` on
/// a start from before it was recorded; `None` when no start is recorded.
fn started_at(rows: &[crate::store::EventRow], job: JobId) -> Option<i64> {
    rows.iter()
        .rev()
        .filter_map(|row| Event::from_row(row).ok())
        .find_map(|event| match event {
            Event::JobModelPicked {
                job: id, revision, ..
            } if id == job => Some(revision.unwrap_or(1)),
            Event::JobStarted { job: id, revision } if id == job => Some(revision),
            _ => None,
        })
}

/// The model the latest start of `job` in `rows` picked, `None` when it picked
/// none or no start is recorded.
fn picked_model(rows: &[crate::store::EventRow], job: JobId) -> Option<String> {
    rows.iter()
        .rev()
        .filter_map(|row| Event::from_row(row).ok())
        .find_map(|event| match event {
            Event::JobModelPicked { job: id, model, .. } if id == job => Some(Some(model)),
            Event::JobStarted { job: id, .. } if id == job => Some(None),
            _ => None,
        })
        .flatten()
}

/// The `job` node of `pipeline` an author's job of `spec` runs as; `None`
/// for any other job.
fn lane_node(pipeline: &'static Pipeline, spec: &JobSpec) -> Option<&'static Node> {
    use crate::conductor::pipeline::{Brief, NodeType};
    let name = author_node(spec)?;
    // The node whose brief the job runs as, whatever it is named; a merge
    // conflict runs as the `fix` brief.
    let brief = match name {
        "build" => Brief::Build,
        "repair" => Brief::Repair,
        "diagnose" => Brief::Diagnose,
        "questions" => Brief::Questions,
        _ => Brief::Fix,
    };
    pipeline
        .nodes
        .iter()
        .find(|node| node.kind == NodeType::Job(brief))
        .or_else(|| pipeline.author_node(name))
}

/// Which session a job runs in (`docs/design/pipeline.md`, section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
enum LanePlan {
    /// A session that ends with the job: a review, a verify, a `fresh` node.
    Fresh,
    /// A new author session, and why the old one could not be resumed;
    /// `None` for the lane's first.
    New(Option<&'static str>),
    /// The lane's author session, resumed from the job keyed so.
    Resume(String),
}

impl LanePlan {
    /// As `job.model_picked` records it.
    fn name(&self) -> &'static str {
        match self {
            LanePlan::Fresh => "fresh",
            LanePlan::New(_) => "new",
            LanePlan::Resume(_) => "resumed",
        }
    }

    fn why(&self) -> Option<&'static str> {
        match self {
            LanePlan::New(why) => *why,
            _ => None,
        }
    }
}

/// Why a new author session started, as its brief says it.
fn why_said(why: &str) -> &'static str {
    match why {
        "model" => "this job runs on another model",
        "host" => "this job runs on another host",
        "worktree" => "the worktree moved to another path",
        "harness" => "this job runs in another harness",
        "reset" => "a role reset it",
        "cut" => "its last job was cut short",
        _ => "the harness could not resume it",
    }
}

/// What a lane's session is given again after the harness compacts it: the
/// ticket's id, title and body with its done-when list, every decision on
/// it, and its open findings. Not a handoff: the summary covers what one
/// would say (`docs/design/pipeline.md`, section 4).
fn restore_brief(store: &Store, ticket: &Ticket) -> Result<String, StoreError> {
    let findings: String = store
        .open_findings(ticket.id)?
        .iter()
        .map(|finding| {
            format!(
                "- [{}] ({}) {}\n",
                finding.id.0, finding.cause, finding.body
            )
        })
        .collect();
    let findings = match findings.is_empty() {
        true => "None.\n".to_string(),
        false => findings,
    };
    Ok(format!(
        "## Ticket {}\n\n{}\n\n## Decisions on it\n\n{}\n## Open findings\n\n{findings}",
        ticket.id,
        ticket_text(&ticket.title, ticket.body.trim_end()),
        amendments(store, ticket.id)?,
    ))
}

/// What a resumed session is sent of `brief`, its node's full brief, as new
/// since `session`'s last prompt: the notes the brief opens with; the
/// ticket's text only when it was edited since; the decisions in force since;
/// and everything the brief adds after the ticket's text, such as a CI
/// failure, a diagnosis or what an earlier turn left.
fn lane_news(
    store: &Store,
    ticket: &Ticket,
    brief: &str,
    session: &LaneSession,
) -> Result<String, StoreError> {
    let text = ticket_text(&ticket.title, &ticket.body);
    let (notes, rest) = match brief.find(&text) {
        Some(at) => (&brief[..at], &brief[at + text.len()..]),
        None => ("", brief),
    };
    let mut news = notes.to_string();
    if session.revision != Some(ticket.revision) {
        news.push_str(&format!(
            "## The ticket was edited\n\nThe ticket was edited since your last prompt. It \
             now reads:\n\n{text}\n\n"
        ));
    }
    let since = session.prompted_at.unwrap_or(Timestamp(0));
    let mut new: String = amendment_items(store, ticket.id)?
        .iter()
        .filter(|item| item.in_force_at > since)
        .map(|item| format!("{}\n", item.line))
        .collect();
    if new.is_empty() {
        new.push_str("None since your last prompt.\n");
    }
    let rest = rest.replacen(
        &format!("## Amendments\n\n{}", amendments(store, ticket.id)?),
        &format!("## Amendments since your last prompt\n\n{new}"),
        1,
    );
    news.push_str(rest.trim_start());
    Ok(news)
}

/// The ticket's text a brief begins with: its title, then its body.
fn ticket_text(title: &str, body: &str) -> String {
    format!("{title}\n\n{body}")
}

/// The brief section of a fix sent for CI: what failed on `commit`, with
/// the last [`CI_LOG_LINES`] lines of each failed job's log.
fn ci_failure(commit: &CommitSha, logs: &[FailedLog]) -> String {
    let mut text = format!(
        "## CI failed\n\nCI failed on {commit} and a role ruled on it: the amendments hold \
         the ruling. Make the change it names so CI passes, without weakening or deleting a \
         test the ticket asked for. Leave your changes uncommitted: yard commits them. There are \
         no findings for this fix: give no `claims`.\n"
    );
    if logs.is_empty() {
        text.push_str("\nGitHub gave no failed job's log.\n");
    }
    for FailedLog { job, log } in logs {
        let tail = match log.is_empty() {
            true => "(GitHub no longer has this log)".to_string(),
            false => last_lines(log, CI_LOG_LINES),
        };
        text.push_str(&format!("\n### {job}\n\n```text\n{tail}\n```\n"));
    }
    text
}

/// How many lines of each failed CI job's log a CI fix's brief carries.
const CI_LOG_LINES: usize = 200;

/// How many lines of a failed merge check's log `merge_check.failed`
/// carries: as many as a failed check's repair is given.
const MERGE_CHECK_LINES: usize = 200;

/// How many lines of a failed merge check's log the `seen` of its park
/// carries.
const MERGE_CHECK_SEEN_LINES: usize = 20;

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// The first line of `text` that is not blank.
fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// The note a ticket's filer gets when the question pass finds its body
/// missing a part it opens with (`docs/design/descriptions.md`, section 3),
/// or when its title is longer than `title_max` (section 7), as an imported
/// one may be: what is wrong, and that the build goes on. `None` when
/// nothing is.
fn missing_parts_note(
    ticket: &Ticket,
    description: Description,
    title_max: usize,
) -> Option<String> {
    let mut lines = Vec::new();
    let missing = description.missing();
    if !missing.is_empty() {
        let parts = missing
            .iter()
            .map(|part| format!("`## {part}`"))
            .collect::<Vec<_>>()
            .join(" and ");
        lines.push(format!(
            "the question pass finds no {parts} part: what goes wrong today and what is \
             different after, in words a reader who has not seen the code follows."
        ));
    }
    let length = chars(&ticket.title);
    if length > title_max {
        lines.push(format!(
            "its title is too long: {length} characters, over the limit of {title_max}. \
             Retitle it with `yard ticket edit --title`."
        ));
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "{} {}: {} The build goes on; nothing parks.",
        ticket.id,
        ticket.title,
        lines.join(" And ")
    ))
}

/// A build's brief: the ticket's, then the confirmed cause's file, line and
/// reproduction, which the build must make pass, then the diagnosis report's
/// text, read here, so a build on another host does not need this host's
/// files (review-rounds.md, section 2a).
fn with_diagnosis(brief: String, facts: &Facts, handoff: Option<String>) -> String {
    let Some(path) = &facts.diagnosis else {
        return brief;
    };
    let cause = match &facts.verdict {
        Some(Diagnosis::Confirmed {
            file,
            line,
            test,
            command,
            test_patch,
            ..
        }) => {
            let mut lines = vec![format!("Cause: `{file}:{line}`")];
            if let Some(test) = test {
                lines.push(format!("Reproduction, a test: `{test}`"));
            }
            if let Some(command) = command {
                lines.push(format!("Reproduction, a command: `{command}`"));
            }
            lines.push(
                "The reproduction above must pass when you are done; keep it as a test."
                    .to_string(),
            );
            if let Some(patch) = test_patch {
                lines.push(format!(
                    "\nThe diagnosis wrote this test and saw it fail. Keep it and make it \
                     pass; do not weaken it.\n\n```diff\n{}\n```",
                    patch.trim_end()
                ));
            }
            format!("\n\n## Diagnosis\n\n{}", lines.join("\n"))
        }
        _ => String::new(),
    };
    // The diagnosis's handoff; a diagnosis recorded before forms gave its
    // report as text.
    let report = handoff.unwrap_or_else(|| read_report(path));
    format!("{brief}{cause}\n\n## Diagnosis report\n\n{report}")
}

/// The node of the author's job `spec` starts, whose form it ends with
/// through `yard job end`: `repair` for a check repair and `merge` for a
/// merge repair (each a build or fix job), else its kind's. `None` for a
/// job that is not an author's.
fn author_node(spec: &JobSpec) -> Option<&'static str> {
    match spec.kind {
        JobKind::Build | JobKind::Fix if spec.repair.is_some() => Some("repair"),
        JobKind::Build | JobKind::Fix if spec.conflict.is_some() => Some("merge"),
        JobKind::Build => Some("build"),
        JobKind::Fix => Some("fix"),
        JobKind::Diagnose => Some("diagnose"),
        JobKind::Questions => Some("questions"),
        _ => None,
    }
}

/// The strings of a JSON list; anything else gives none.
fn strings(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The verdict a diagnosis's form gives, as `yard job end` checked it: a
/// confirmed cause with its place and reproduction, or what was ruled out.
fn diagnosis_of(form: &serde_json::Value) -> Option<Diagnosis> {
    let text = |value: &serde_json::Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    match form["verdict"].as_str()? {
        "confirmed" => {
            let reproduce = &form["reproduce"];
            Some(Diagnosis::Confirmed {
                file: text(&form["file"])?,
                line: form["line"].as_u64()?,
                test: text(&reproduce["test"]),
                command: text(&reproduce["command"]),
                local: reproduce["local"].as_bool()?,
                ci_job: text(&reproduce["ci_job"]),
                written: reproduce["written"].as_bool().unwrap_or(false),
                test_patch: None,
            })
        }
        "not_found" => {
            let ruled_out = strings(&form["ruled_out"]);
            (!ruled_out.is_empty()).then_some(Diagnosis::NotFound { ruled_out })
        }
        _ => None,
    }
}

/// A diagnosis's handoff as the build and the reviewers read it: what goes
/// wrong, the cause, and what was ruled out.
fn diagnosis_report(form: &serde_json::Value) -> String {
    let mut lines = Vec::new();
    let text = |name: &str| form[name].as_str().unwrap_or_default().trim().to_string();
    for (label, name) in [("Symptoms", "symptoms"), ("Cause", "cause")] {
        let value = text(name);
        if !value.is_empty() {
            lines.push(format!("{label}: {value}"));
        }
    }
    let ruled_out = strings(&form["ruled_out"]);
    if !ruled_out.is_empty() {
        lines.push("Ruled out:".to_string());
        lines.extend(ruled_out.iter().map(|entry| format!("- {entry}")));
    }
    let rejected = text("rejected");
    if !rejected.is_empty() {
        lines.push(format!("Tried and dropped: {rejected}"));
    }
    lines.join("\n")
}

/// A fix form's `claims`, in the form's order: each finding it names, with
/// its claim word and line.
fn form_claims(form: &serde_json::Value) -> Vec<(FindingId, String, String)> {
    form["claims"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, claim)| {
            let id = crate::store::finding_key(key)?;
            let word = claim["claim"].as_str()?.to_string();
            let line = claim["line"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            Some((FindingId(id), word, line))
        })
        .collect()
}

/// A fix form's `evidence`, in the form's order.
fn form_evidence(form: &serde_json::Value) -> Vec<(FindingId, String)> {
    form["evidence"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, text)| {
            let id = crate::store::finding_key(key)?;
            Some((FindingId(id), text.as_str()?.trim_end().to_string()))
        })
        .collect()
}

/// The open findings for a verify, each with the last fix's claim beside it,
/// its latest evidence and the last fix's notes on its evidence:
/// those it was sent and claimed no fix for first, then the rest in order.
fn claimed(findings: Vec<Finding>, facts: &Facts) -> Vec<Finding> {
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for mut finding in findings {
        let line = facts
            .fix_claims
            .iter()
            .find(|(id, _)| *id == finding.id)
            .map(|(_, line)| line.clone());
        let unclaimed = facts.fix_unclaimed.contains(&finding.id);
        let sent = facts.fix_findings.is_empty() || facts.fix_findings.contains(&finding.id);
        let claim = match line {
            Some(line) if unclaimed => format!("unclaimed: {line}"),
            Some(line) => line,
            None if unclaimed => "unclaimed: the fix gave no claim for it".to_string(),
            None if sent => "none: the fix gave no claim for it".to_string(),
            None => "none: the fix was not sent it".to_string(),
        };
        finding.body = format!("{}\n  - The fix's claim: {claim}", finding.body);
        if let Some((_, job, text)) = facts.evidence.iter().find(|(of, ..)| *of == finding.id) {
            finding.body = format!(
                "{}\n  - Evidence from fix job {job}, a claim to check:\n{}",
                finding.body,
                describe::quoted(text, "    ")
            );
        }
        for note in facts
            .fix_evidence_notes
            .iter()
            .filter(|note| note.finding == finding.id)
        {
            finding.body = format!("{}\n  - Evidence note: {}", finding.body, note.case.says());
        }
        match unclaimed {
            true => first.push(finding),
            false => rest.push(finding),
        }
    }
    first.extend(rest);
    first
}

/// The last fix's notes on evidence for a finding that is not an
/// open one, so no finding in the verify carries them: a section for the
/// brief, or nothing. The ids are not findings to judge.
fn unmatched_notes(findings: &[Finding], facts: &Facts) -> String {
    let lines: Vec<String> = facts
        .fix_evidence_notes
        .iter()
        .filter(|note| findings.iter().all(|finding| finding.id != note.finding))
        .map(|note| format!("- id {}: {}", note.finding.0, note.case.says()))
        .collect();
    match lines.is_empty() {
        true => String::new(),
        false => format!(
            "\n\n## Evidence notes\n\nThe fix's evidence for ids that are not findings \
             open in this verify. They are not findings to judge:\n\n{}",
            lines.join("\n")
        ),
    }
}

/// The findings the last verify of this fix kept open with no line quoted
/// from the commit it verified: a section for the retry's brief, or nothing
/// (D-203-1).
fn unquoted_note(unquoted: &[FindingId], open: &[FindingId], commit: &CommitSha) -> String {
    let ids: Vec<String> = unquoted
        .iter()
        .filter(|id| open.contains(id))
        .map(|id| id.0.to_string())
        .collect();
    if ids.is_empty() {
        return String::new();
    }
    format!(
        "\n\n## Kept open with no quote\n\nThe last verify of this fix kept {} open without \
         quoting a line of {commit} that still shows the defect, or without saying why the \
         fix's named test does not cover it. Judge them again against the fix report above. \
         Keep one open only with its quote; one left open again without a quote counts toward \
         `finding_stuck`.",
        ids.join(", ")
    )
}

/// `record` with `by`, the actor of the review or verify it records, in its
/// payload: the review worker's identity once trust is on, and nothing before.
fn recorded_by(
    (name, mut payload): (String, serde_json::Value),
    by: Option<&str>,
) -> (String, serde_json::Value) {
    if let (Some(by), serde_json::Value::Object(fields)) = (by, &mut payload) {
        fields.insert("by".to_string(), serde_json::json!(by));
    }
    (name, payload)
}

/// Whether a `kind` job's result comes only through `yard job end`: a
/// review, behaviour review, verify or diagnose has no other reading.
pub fn ends_only_through_tool(kind: JobKind) -> bool {
    is_reviewer(kind) || kind == JobKind::Diagnose
}

/// Whether a `kind` job is a reviewer's: a review, a behaviour review or a
/// verify, which ends with its findings in its form.
pub fn is_reviewer(kind: JobKind) -> bool {
    matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify)
}

/// A job's report, for a brief. Decoded lossily: a copy cut to its last
/// 64 MiB can start inside a UTF-8 character.
fn read_report(path: &str) -> String {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => format!("(the report at {path} cannot be read: {error})"),
    }
}

/// An event as the name and payload the store appends.
/// `resolved`, a `merge.resolved` measured on a merge of main, as the
/// resolution of `head`, that merge amended by a renumber of the branch's
/// migrations.
fn resolved_at(resolved: Event, head: &CommitSha) -> Event {
    match resolved {
        Event::MergeResolved {
            conflicted,
            differs,
            added,
            dropped,
            full,
            ..
        } => Event::MergeResolved {
            commit: head.clone(),
            conflicted,
            differs,
            added,
            dropped,
            full,
        },
        other => other,
    }
}

fn row(event: &Event) -> Result<(String, serde_json::Value), StoreError> {
    Ok(event.to_record()?)
}

/// A ticket the conductor files about `from`: a bug in the same repo, open to
/// triage like any other.
/// Every this many repaired merges of main on a ticket, a `report` names it
/// to the role that takes `merge_conflict` parks.
pub const REPAIRS_REPORTED: usize = 3;

/// The sender of the posts the conductor writes.
const REPORT_SENDER: &str = "yardd";

/// What the PR body says of the merges of main a fix job repaired: per
/// merge, the files that conflicted and which review read the resolution.
fn merge_note(repairs: &[Repaired]) -> String {
    let mut note = "Merges of main whose conflicts a fix job repaired. A model wrote each, so \
                    its resolution is reviewed; a clean merge of main keeps earlier reviews."
        .to_string();
    for repair in repairs {
        let (main, commit) = (&repair.main, &repair.commit);
        let review = match repair.full {
            None => format!(
                "one review of the resolution reads it on {commit}: each file where the merge \
                 differs from git's own merge of its parents. The code and behaviour reviews \
                 stand; their findings so far still count"
            ),
            Some(full) => format!(
                "the code and behaviour reviews ran again on {commit}, in place of a review of \
                 the resolution alone: {}",
                full.describe()
            ),
        };
        note.push_str(&format!(
            "\n\n- main {main}, conflicted in {}, repaired as {commit}: {review}.",
            repair.files.join(", ")
        ));
    }
    note
}

/// The merge review's section: the ticket's title for what this branch
/// meant, per file the subjects of the base branch's commits since the merge
/// base, and the diff of the resolution, which names only the files
/// `merge.resolved` names.
fn resolution_section(
    ticket: &Ticket,
    resolved: &MergeResolved,
    resolution: &Resolution,
) -> String {
    let list = |files: &[String]| match files.is_empty() {
        true => "none".to_string(),
        false => files
            .iter()
            .map(|file| format!("`{file}`"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let mut text = format!(
        "This branch ({}); its title and text are in the brief above.\n\nThe merge commit: {}. \
         Conflicted: {}. Differs from git's own merge: {}.\n\nThe base branch, per file, its \
         commits since the merge base:\n\n",
        ticket.id,
        resolved.commit,
        list(&resolved.conflicted),
        list(&resolved.differs)
    );
    for (file, subjects) in &resolution.subjects {
        let subjects = match subjects.is_empty() {
            true => "(none touched it)".to_string(),
            false => subjects.join("; "),
        };
        text.push_str(&format!("- `{file}`: {subjects}\n"));
    }
    text.push_str(&undone_section(ticket, resolution));
    format!("{text}\n## The resolution\n\n{}", resolution.diff)
}

/// Per conflicted file, each change of either side the resolution undid: a
/// change from main under the subject of the main commit that made it, a
/// change from the branch as the ticket's. Ask the reviewer about each.
fn undone_section(ticket: &Ticket, resolution: &Resolution) -> String {
    let mut text = "\nWhat the resolution undid, per conflicted file (a line a side added that \
                    the merge lacks is dropped; a line a side deleted that the merge holds is \
                    restored). Say for each whether undoing it was right:\n\n"
        .to_string();
    for file in &resolution.conflicted {
        if resolution.binary.contains(file) {
            text.push_str(&format!("- `{file}`: binary, not compared line by line\n"));
            continue;
        }
        let undone: Vec<_> = resolution
            .undone
            .iter()
            .filter(|undone| &undone.file == file)
            .collect();
        if undone.is_empty() {
            text.push_str(&format!("- `{file}`: nothing undone\n"));
            continue;
        }
        text.push_str(&format!("- `{file}`:\n"));
        for undone in undone {
            let what = match undone.restored {
                true => "restored, a line deleted by",
                false => "dropped, a line added by",
            };
            let by = match &undone.main {
                Some(subject) => format!("main's commit \"{subject}\""),
                None => format!("this ticket ({})", ticket.id),
            };
            let line = match undone.line.trim().is_empty() {
                true => format!("(a blank line, {:?})", undone.line),
                false => format!("`{}`", undone.line),
            };
            text.push_str(&format!("  - {what} {by}: {line}\n"));
        }
    }
    text
}

/// What a fix job a ruling on a `workflow_edit` park started is told, past
/// the park and the ruling `with_answered_park` gives it.
fn workflow_sent_back(paths: &[String]) -> String {
    let paths = match paths.is_empty() {
        true => "a workflow file".to_string(),
        false => paths.join(", "),
    };
    format!(
        "## The workflow change was sent back\n\nThe push of this branch was held because it \
         changes {paths} under `.github/workflows/`, and the ruling above sends that change \
         back. Change those paths as the ruling says. A push that still changes a workflow \
         parks again for a holder of `workflows`.\n"
    )
}

/// The `seen` of the `workflow_edit` park a close's save opens: the ref, the
/// commit and the paths, and what the taker does.
fn close_workflow_seen(
    ticket: TicketId,
    reference: &str,
    commit: &CommitSha,
    paths: &[String],
    refusal: Option<&str>,
) -> String {
    let paths = match paths.is_empty() {
        true => "a workflow".to_string(),
        false => paths.join(", "),
    };
    let mut seen = format!(
        "The close saves the worktree to {reference}, and commit {} edits {paths}, which no \
         token without `workflows` may push. Get it with `yard park bundle {ticket} --out \
         <file>`, push it to {reference} with `yard gh-token --workflows`, then `yard unpark \
         {ticket}`: yardd saves the worktree again and the close goes on.",
        commit.0
    );
    if let Some(refusal) = refusal {
        seen.push_str(&format!("\nGitHub refused the save: {refusal}"));
    }
    seen
}

/// The park of a push held because it edits a workflow: what the taker
/// pushes and how it releases it.
fn workflow_edit(
    step: Step,
    head: &CommitSha,
    edits: &super::WorkflowEdits,
    question: Option<i64>,
) -> ParkReport {
    let paths = match edits.paths.is_empty() {
        true => "a workflow".to_string(),
        false => edits.paths.join(", "),
    };
    let mut seen = format!(
        "The push of {} edits {paths}. Push {} to the branch with `yard gh-token --workflows`, \
         then `yard unpark`; yardd checks the remote branch is at it.",
        head.0, head.0
    );
    if let Some(question) = question {
        seen.push_str(&format!(
            "\nIt changes the `permissions:` of {}: push only after the owner approves \
             question {question}; the unpark waits for that answer.",
            edits.permissions.join(", ")
        ));
    }
    ParkReport {
        step,
        reason: ParkReason::WorkflowEdit,
        seen,
        logs: Vec::new(),
    }
}

/// The remote branch the ticket's PR is from: its `branch`, else the lane's.
fn pr_branch(ticket: &Ticket, lane: &Worktree) -> String {
    ticket.branch.clone().unwrap_or_else(|| lane.branch.clone())
}

/// Where a flake was seen: in CI, or in the local check on this host.
#[derive(Debug, Clone, Copy)]
enum Seen {
    Ci,
    /// In the local check job `JobId`.
    Local(JobId),
}

/// A failed check's suspects: its failed tests, then the ones still
/// running when it was killed at its timeout.
fn suspects(output: &JobOutput) -> Vec<String> {
    match output {
        JobOutput::Check {
            failed, running, ..
        } => failed.iter().chain(running).cloned().collect(),
        _ => Vec::new(),
    }
}

/// A failed check as `check.failed` records it: its failed tests and, for a
/// check killed at its timeout, the tests still running then.
fn failure_of(output: &JobOutput) -> (Vec<String>, Option<Vec<String>>) {
    match output {
        JobOutput::Check {
            failed,
            running,
            exit,
            ..
        } => {
            let timed_out = CheckEnd::of(exit) == CheckEnd::TimedOut;
            (failed.clone(), timed_out.then(|| running.clone()))
        }
        _ => (Vec::new(), None),
    }
}

fn filed(from: &Ticket, title: String, body: String) -> NewTicket {
    NewTicket {
        github_issue: None,
        repo: from.repo.clone(),
        title,
        body: format!("{body}\n\nFiled by the conductor for {}.", from.id),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    }
}

/// The ticket for a finding a verify found was there before this change,
/// under the verify's `title` when it gives one that fits in `max`.
fn preexisting_ticket(
    from: &Ticket,
    finding: &Finding,
    title: Option<&str>,
    max: usize,
) -> NewTicket {
    let body = format!(
        "{}\n\nA review of {} found this, and the scoped verify judged it is about \
         behaviour that change did not introduce (finding {}).",
        finding.body, from.id, finding.id
    );
    filed(from, filed_title(title, &finding.body, max), body)
}

/// The follow-up ticket for a finding deferred while `from` fixes a red
/// main (order.md, Amendment 2026-12-12), linking the finding.
fn follow_up_ticket(from: &Ticket, finding: &Finding, max: usize) -> NewTicket {
    let body = format!(
        "{}\n\nA review of {} found this (finding {}) while that ticket was the fix for \
         {}'s red main. The finding did not say the change leaves main red, so it was \
         deferred here instead of holding the fix for another round (DECISION-trial-1).",
        finding.body, from.id, finding.id, from.repo
    );
    filed(from, filed_title(None, &finding.body, max), body)
}

/// The section a review of a red main's fix is given: main's failing
/// checks, and how to mark a finding that says the change does not fix
/// them.
fn red_main_review(repo: &str, red: &RedMain) -> String {
    let checks = match red.failed.is_empty() {
        true => "no check named".to_string(),
        false => red
            .failed
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let at = red
        .commit
        .as_ref()
        .map_or(String::new(), |commit| format!(" at {}", commit.0));
    format!(
        "## Main is red\n\nThis ticket is marked as the fix for {repo}'s red main. \
         Main fails{at}: {checks}. While main is red, only a finding that says this change \
         does not fix that failure goes back to a fix round; every other finding is filed \
         as a follow-up ticket. Set `\"blocks_main\": true` on each finding that says \
         the change does not fix that failure, and on no other."
    )
}

/// The ticket for a defect a verify saw in code the fix did not touch,
/// under the verify's `title` when it gives one that fits in `max`.
fn sighting_ticket(from: &Ticket, text: &str, title: Option<&str>, max: usize) -> NewTicket {
    let body = format!(
        "{text}\n\nA scoped verify of {} saw this in code its fix did not touch.",
        from.id
    );
    filed(from, filed_title(title, text, max), body)
}

/// The files `text` may cite and the code it quotes, for the on-main check
/// (D-506-1). The file is the first `<path>:<line>` (as titles read it,
/// [`path_line`]): the text's opening one, else the first word that is one,
/// stripped of quotes and brackets. With none, every word that reads as a
/// file name (a `/` in it, or a `.` and an extension) is a candidate, for
/// `` `test_threads` in worker.toml is refused ``. The code is every span
/// quoted in backticks, single quotes or double quotes that does not name a
/// candidate file: each must be on main, so one that is gone from main is
/// caught wherever it stands in the text. No candidate means the citation
/// cannot be checked.
fn citation(text: &str) -> (Vec<String>, Vec<String>) {
    let strip = |word: &str| {
        word.trim_matches(|c: char| "`'\"()[]{},;".contains(c))
            .trim_end_matches(['.', ':'])
            .to_string()
    };
    let cited = |word: &str| path_line(&strip(word)).map(|(path, _)| path.to_string());
    let first = path_line(text.trim())
        .map(|(path, _)| path.trim_matches('`').to_string())
        .or_else(|| text.split_whitespace().find_map(cited));
    let mut paths: Vec<String> = first.into_iter().collect();
    if paths.is_empty() {
        for word in text.split_whitespace().map(strip) {
            if looks_like_file(&word) && !paths.contains(&word) {
                paths.push(word);
            }
        }
    }
    let mut quotes: Vec<String> = Vec::new();
    for span in quoted_spans(text) {
        let span = span.trim();
        let names_file = paths.iter().any(|path| path == span)
            || cited(span).is_some_and(|path| paths.contains(&path));
        if !span.is_empty() && !names_file && !quotes.iter().any(|known| known == span) {
            quotes.push(span.to_string());
        }
    }
    (paths, quotes)
}

/// The spans of `text` between a pair of backticks, single quotes or double
/// quotes. A single or double quote opens a span only after a character that
/// is not a letter or digit and before one that is not a space, and closes
/// it at the next like quote that follows a non-space and precedes a
/// character that is not a letter or digit, so an apostrophe in a word
/// ("the user's list") quotes nothing.
fn quoted_spans(text: &str) -> Vec<&str> {
    let mut spans: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for quote in ['\'', '"'] {
        let mut at = 0;
        while at < chars.len() {
            let (start, c) = chars[at];
            let opens = c == quote
                && (at == 0 || !chars[at - 1].1.is_alphanumeric())
                && chars
                    .get(at + 1)
                    .is_some_and(|(_, next)| !next.is_whitespace());
            if !opens {
                at += 1;
                continue;
            }
            let close = (at + 2..chars.len()).find(|&to| {
                chars[to].1 == quote
                    && !chars[to - 1].1.is_whitespace()
                    && chars
                        .get(to + 1)
                        .is_none_or(|(_, next)| !next.is_alphanumeric())
            });
            match close {
                Some(to) => {
                    spans.push(&text[start + 1..chars[to].0]);
                    at = to + 1;
                }
                None => at += 1,
            }
        }
    }
    spans
}

/// Whether `word` reads as a file name: a `/` in it, or a `.` between a
/// name and an alphanumeric extension of two or more characters that starts
/// with a letter (so `e.g` is not one).
fn looks_like_file(word: &str) -> bool {
    let extension = word.rsplit_once('.').is_some_and(|(name, extension)| {
        !name.is_empty()
            && extension.len() >= 2
            && extension.starts_with(|c: char| c.is_ascii_alphabetic())
            && extension.chars().all(|c| c.is_ascii_alphanumeric())
    });
    !word.contains(char::is_whitespace) && (word.contains('/') || extension)
}

/// What a `titles` key names, once its spelling is read: ` 14 ` is finding
/// 14 and `elsewhere:00` is the first `elsewhere` string.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TitleKey {
    Finding(FindingId),
    Elsewhere(usize),
}

fn title_key(key: &str) -> Option<TitleKey> {
    match key.strip_prefix("elsewhere:") {
        Some(n) => n.parse().ok().map(TitleKey::Elsewhere),
        None => key
            .trim()
            .parse()
            .ok()
            .map(|id| TitleKey::Finding(FindingId(id))),
    }
}

/// The title the verify gave for `wanted`, under whichever spelling of its
/// key.
fn given_title(
    titles: &std::collections::BTreeMap<String, String>,
    wanted: TitleKey,
) -> Option<&str> {
    titles
        .iter()
        .find(|(key, _)| title_key(key) == Some(wanted))
        .map(|(_, title)| title.as_str())
}

/// The title yardd files a finding's `text` under: the verify's `given`
/// title when it is one non-empty line of at most `max` characters, else
/// one made from the text (descriptions.md, section 7, D-444-1).
fn filed_title(given: Option<&str>, text: &str, max: usize) -> String {
    match given.map(str::trim) {
        Some(title)
            if !title.is_empty() && !title.contains(char::is_control) && chars(title) <= max =>
        {
            title.to_string()
        }
        _ => fallback_title(text, max),
    }
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// A title made from a finding's `text`, at most `max` characters, never
/// empty and never only `…`. Text that opens with `<path>:<line>` is
/// `Review finding in <path>` when that fits; otherwise the prefix and its
/// separator are dropped and the rest's first words are kept, cut before
/// the word that would pass `max - 1` and ended with `…`. A first word
/// that alone passes `max - 1` is cut inside.
fn fallback_title(text: &str, max: usize) -> String {
    let text = text.trim();
    let mut rest = text;
    if let Some((path, after)) = path_line(text) {
        let title = format!("Review finding in {path}");
        if chars(&title) <= max {
            return title;
        }
        rest = after;
    }
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    if words.is_empty() {
        // A finding that is only a path: its own words.
        words = text.split_whitespace().collect();
    }
    if words.is_empty() {
        return "Review finding".chars().take(max.max(1)).collect();
    }
    let whole = words.join(" ");
    if chars(&whole) <= max {
        return whole;
    }
    let keep = max.saturating_sub(1).max(1);
    let mut title = String::new();
    for word in &words {
        let next = match title.is_empty() {
            true => chars(word),
            false => chars(&title) + 1 + chars(word),
        };
        if next > keep {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    if title.is_empty() {
        title = words[0].chars().take(keep).collect();
    }
    title.push('…');
    title
}

/// The path of text that opens `<path>:<line>` (a run of non-space
/// characters without `:`, a colon, digits), and the text after that prefix
/// and its separator: a range or column (`-40`, `:7`) and the `:`, `-`,
/// `—` or `–` and spaces before the finding's words.
fn path_line(text: &str) -> Option<(&str, &str)> {
    let (path, after) = text.split_once(':')?;
    if path.is_empty() || path.contains(char::is_whitespace) {
        return None;
    }
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let mut after = &after[digits..];
    // A range or a column: `-40`, `:7`, `,12`.
    loop {
        let mut it = after.chars();
        match (it.next(), it.next()) {
            (Some('-' | ':' | ','), Some(c)) if c.is_ascii_digit() => {
                after = after[1..].trim_start_matches(|c: char| c.is_ascii_digit());
            }
            _ => break,
        }
    }
    let rest = after.trim_start_matches(|c: char| c.is_whitespace() || ":-—–".contains(c));
    Some((path, rest))
}

/// The park for a ticket whose `branch` is gone from the remote: it never
/// falls back to a fresh branch.
fn branch_missing(step: Step, branch: &str) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::BranchMissing,
        seen: format!("the ticket's branch `{branch}` is not on the remote"),
        logs: Vec::new(),
    })
}

/// The most lines a diagnosis's test patch may hold: one test is never
/// longer (review-rounds.md, section 2e).
const TEST_PATCH_LINES: usize = 200;

fn unusable(step: Step, kind: JobKind, result: JobResult) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::JobFailed,
        seen: format!("the {kind} job ended without {kind} output"),
        logs: vec![result.log],
    })
}

/// Why no check started on `commit` (parks.md section 2): the workflows'
/// path filters drop every path the branch changes (and no workflow lets one
/// through), or GitHub should have created a run and did not. The first is
/// said only when each workflow's filter is read and compared with the
/// changed paths; a file that is not understood counts as one that may run.
fn ci_missing_cause(
    commit: &CommitSha,
    workflows: Result<Vec<String>, String>,
    changed: Result<Vec<String>, String>,
) -> String {
    use super::path_filter::{Verdict, verdict};
    match (workflows, changed) {
        (Ok(texts), Ok(changed)) => {
            let verdicts: Vec<Verdict> = texts.iter().map(|text| verdict(text, &changed)).collect();
            let ignored =
                verdicts.contains(&Verdict::Ignored) && verdicts.iter().all(|v| *v != Verdict::May);
            match ignored {
                true => "every changed path is ignored by the workflows".to_string(),
                false => format!("no workflow run was created for {}", commit.0),
            }
        }
        (Err(error), _) | (_, Err(error)) => format!(
            "no workflow run was created for {} (the workflows or the changed paths were not read: {error})",
            commit.0
        ),
    }
}

/// The `ci_missing` park for a PR with no check at `commit`, when the window
/// since its push, the latest unpark or the PR's opening, whichever is
/// latest, has run out at `now`. A `pull_request` run cannot start before the
/// PR exists, so time before `open_pr.done` never counts. The window is the
/// store's clock against the record's stamps.
fn ci_missing_report(
    rows: &[EventRow],
    now: Timestamp,
    commit: &CommitSha,
    window: Duration,
) -> Option<ParkReport> {
    let pushed_at = rows
        .iter()
        .filter(|row| row.name == "push.done" && row.payload["commit"].as_str() == Some(&commit.0))
        .map(|row| row.at)
        .max();
    let unparked_at = rows
        .iter()
        .filter(|row| row.name == UNPARKED)
        .map(|row| row.at)
        .max();
    let opened_at = rows
        .iter()
        .filter(|row| row.name == "open_pr.done")
        .map(|row| row.at)
        .max();
    let start = pushed_at.max(unparked_at).max(opened_at)?;
    let waited = u64::try_from(now.0 - start.0).unwrap_or(0);
    let waited = Duration::from_millis(waited);
    if waited <= window {
        return None;
    }
    let short: String = commit.0.chars().take(7).collect();
    let minutes = waited.as_secs() / 60;
    Some(ParkReport {
        step: Step::WaitCi,
        reason: ParkReason::CiMissing,
        seen: format!("no check started on {short} in {minutes} minutes"),
        logs: Vec::new(),
    })
}

/// What the job after an override's unpark is told: the refused command,
/// the decision and its ratification, and to run the command once, word for
/// word (identities.md ticket 18); or, after `--ran`, that a role ran it.
fn override_section(found: &serde_json::Value) -> String {
    let part = |key: &str| found[key].as_str().unwrap_or("not recorded").to_string();
    if found["ran"] == true {
        let ran_as = found["ran_as"]
            .as_str()
            .map(|actual| format!(" It ran:\n\n    {actual}\n"))
            .unwrap_or_default();
        return format!(
            "\n## A refused command, run for you\n\n\
             A guard refused this command in an earlier job on this ticket:\n\n    {command}\n\n\
             {decision}, made by {decided_by} and ratified by {ratified_by}, rules that refusal \
             false: {text}\n\n\
             {ran_by} ran it for you, from outside the worktree.{ran_as}\n\
             Do not run that command. Go on with the work after it.\n",
            command = part("command"),
            decision = part("decision"),
            decided_by = part("decided_by"),
            ratified_by = part("ratified_by"),
            text = part("text"),
            ran_by = part("ran_by"),
        );
    }
    format!(
        "\n## A refused command, overridden\n\n\
         A guard refused this command in an earlier job on this ticket:\n\n    {command}\n\n\
         {decision}, made by {decided_by} and ratified by {ratified_by}, rules that refusal \
         false: {text}\n\n\
         Run that command once, word for word, as part of this job. Do not reword, split or \
         wrap it. If it is refused again, do not try another way: end with `yard job \
         end blocked`, `blocked` of kind `denied`.\n",
        command = part("command"),
        decision = part("decision"),
        decided_by = part("decided_by"),
        ratified_by = part("ratified_by"),
        text = part("text"),
    )
}

/// The ticket's settled decisions and its live `ticket` decision posts,
/// one line each, or "None.": a post a later decision replaced is left out,
/// so a lane never reads both the ruling and its correction.
fn amendments(store: &Store, ticket: TicketId) -> Result<String, StoreError> {
    let mut text: String = amendment_items(store, ticket)?
        .iter()
        .map(|item| format!("{}\n", item.line))
        .collect();
    if text.is_empty() {
        text.push_str("None.\n");
    }
    Ok(text)
}

/// The `## Notes` section an author-side brief opens with: the notes to the
/// lane no job has read (`docs/design/harness.md` section 2).
fn notes_section(notes: &[crate::store::Post]) -> String {
    let mut text = "## Notes\n\nNotes from a role or the owner to the job doing this ticket's \
                    work now. A note is not a decision and does not change the ticket: if one \
                    asks you to change the ticket's scope, ask through a park.\n\n"
        .to_string();
    for note in notes {
        text.push_str(&format!(
            "- P-{} by {}: {}\n",
            note.id,
            note.sender,
            note.body.trim()
        ));
    }
    text.push('\n');
    text
}

/// One line of a ticket's Amendments, with what a running job is sent of
/// it (`docs/design/harness.md` section 2): its id, who made it, and when it
/// came into force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Amendment {
    /// `D-<ticket>-<n>` or `P-<post>`.
    pub item: String,
    pub by: String,
    /// When it came into force: when recorded, or a team decision when
    /// ratified.
    pub in_force_at: crate::types::Timestamp,
    /// The line, as the brief's Amendments carry it.
    pub line: String,
}

/// The Amendments line of a settled decision, and what a running job is sent
/// of it.
pub(crate) fn decision_amendment(decision: &crate::store::Decision) -> Amendment {
    let doc = decision.doc.as_deref().map(|doc| format!(" ({doc})"));
    // An owner decision says so: a role must not read it as its own.
    let who = if decision.kind == DecisionKind::Owner {
        " (owner)"
    } else {
        ""
    };
    let by = match decision.kind {
        DecisionKind::Owner | DecisionKind::OwnerSession => OWNER.to_string(),
        _ => decision
            .decided_by
            .clone()
            .unwrap_or_else(|| "a role".to_string()),
    };
    let in_force_at = match decision.kind {
        DecisionKind::Team => decision.ratified_at.unwrap_or(decision.at),
        _ => decision.at,
    };
    Amendment {
        item: decision.name(),
        by,
        in_force_at,
        line: format!(
            "- {}{who}: {}{}",
            decision.name(),
            decision.text,
            doc.unwrap_or_default()
        ),
    }
}

/// The lines of [`amendments`], in its order.
pub(crate) fn amendment_items(
    store: &Store,
    ticket: TicketId,
) -> Result<Vec<Amendment>, StoreError> {
    let mut items = Vec::new();
    // An owner answer recorded in session is carried only while it holds: a
    // later owner answer on its subject replaces it, and a later console
    // answer is carried in its place.
    let (settled, console) = store.holding_decisions(ticket)?;
    for post in &console {
        items.push(Amendment {
            item: format!("P-{}", post.id),
            by: post.sender.clone(),
            in_force_at: post.at,
            line: format!(
                "- The owner answered on the console (post {}), after an earlier answer in \
                 session, and this holds: {}",
                post.id, post.body
            ),
        });
    }
    for decision in &settled {
        items.push(decision_amendment(decision));
    }
    for post in &store.amending_decision_posts(ticket)? {
        items.push(Amendment {
            item: format!("P-{}", post.id),
            by: post.sender.clone(),
            in_force_at: store.decision_in_force_at(post)?,
            line: format!("- P-{} by {}: {}", post.id, post.sender, post.body.trim()),
        });
    }
    Ok(items)
}

/// Whether `error` is a launch refused because the tools version its job
/// must run with is gone and could not be installed again.
fn tools_lost(error: &PortError) -> bool {
    matches!(error, PortError::Failed { message, .. }
        if message.contains(crate::worker::TOOLS_GONE_AGAIN))
}

/// The park for [`tools_lost`]: `job_failed`, with the version named in what
/// was seen.
fn tools_halt(step: Step, error: PortError) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::JobFailed,
        seen: match error {
            PortError::Failed { message, .. } => message,
            other => other.to_string(),
        },
        logs: Vec::new(),
    })
}

/// `brief` with the park that `ruling` released, by its `seq`, and the
/// ruling's text while it holds: an owner answer recorded in session that
/// was ended, used, expired or replaced since the unpark leaves its words
/// out.
fn answered_park(
    store: &Store,
    ticket: TicketId,
    ruling: &str,
    brief: String,
) -> Result<String, StoreError> {
    let rows = store.events(ticket)?;
    let unparked = rows
        .iter()
        .rposition(|row| row.name == "unparked" && row.payload["ruling"] == ruling);
    let park = unparked.and_then(|at| rows[..at].iter().rev().find(|row| row.name == "parked"));
    let Some(park) = park else {
        return Ok(brief);
    };
    let field = |name: &str| park.payload[name].as_str().unwrap_or_default().to_string();
    let ruled = store
        .decisions(ticket)?
        .into_iter()
        .find(|decision| decision.name() == ruling);
    let holds = match &ruled {
        Some(decision) if decision.kind == crate::store::DecisionKind::OwnerSession => store
            .holding_decisions(ticket)?
            .0
            .iter()
            .any(|held| held.name() == decision.name()),
        _ => true,
    };
    let head = format!(
        "{brief}\n\n## The park this job answers\n\nPark {seq}: the ticket parked `{reason}` at \
         the {step} step: {seen}\n\n",
        seq = park.seq,
        reason = field("reason"),
        step = field("step"),
        seen = field("seen"),
    );
    if !holds {
        return Ok(format!(
            "{head}It was released with ruling {ruling}, which no longer holds, so its words are \
             not given here. Read `yard read --decisions --ticket {ticket}` and act only on an \
             answer that holds.\n"
        ));
    }
    let text = ruled.map_or_else(String::new, |decision| decision.text);
    Ok(format!(
        "{head}It was released with ruling {ruling}: {text}\n\nThis job answers that park: act on \
         the ruling.\n"
    ))
}

mod dispatch_stop;
use dispatch_stop::{Counted, reached_model};

#[cfg(test)]
mod tests {
    use super::*;

    /// D-506-1: a finding cites the file of its first `<path>:<line>`, else
    /// any file name in it, and quotes every backtick, single-quoted or
    /// double-quoted span that names no file.
    #[test]
    fn a_citation_is_the_file_cited_and_the_first_code_quoted() {
        let cite = |text: &str| {
            let (paths, quotes) = citation(text);
            (paths.join("|"), quotes.join("|"))
        };
        let pair = |paths: &str, quotes: &str| (paths.to_string(), quotes.to_string());
        assert_eq!(
            cite("src/widget.rs:12-40: `let n = list[0];` panics on an empty list"),
            pair("src/widget.rs", "let n = list[0];")
        );
        assert_eq!(
            cite("`yard/src/config.rs:88`: `test_threads` is refused, see `deny_unknown`"),
            pair("yard/src/config.rs", "test_threads|deny_unknown")
        );
        assert_eq!(
            cite("The check drops `RUST_TEST_THREADS` (src/check.rs:9)."),
            pair("src/check.rs", "RUST_TEST_THREADS")
        );
        assert_eq!(
            cite("src/list.rs:9: the list loses its last item"),
            pair("src/list.rs", "")
        );
        // Every quoted span is code to find: a later one is checked too.
        assert_eq!(
            cite("src/widget.rs:4: `parse()` calls `old_call()` without checking it"),
            pair("src/widget.rs", "parse()|old_call()")
        );
        // Single and double quotes quote code too; an apostrophe does not.
        assert_eq!(
            cite("src/widget.rs:4: 'let n = list[0];' panics on an empty list"),
            pair("src/widget.rs", "let n = list[0];")
        );
        assert_eq!(
            cite("src/widget.rs:4: \"let n = list[0];\" panics on the user's list"),
            pair("src/widget.rs", "let n = list[0];")
        );
        assert_eq!(
            cite("src/widget.rs:4: the users' list isn't checked"),
            pair("src/widget.rs", "")
        );
        // No line number: the file names in the text, the span that is not one.
        assert_eq!(
            cite("`test_threads` in worker.toml is rejected"),
            pair("worker.toml", "test_threads")
        );
        assert_eq!(
            cite("`src/gone.rs` calls `old_call()` without checking its error."),
            pair("src/gone.rs", "old_call()")
        );
        assert_eq!(
            cite("src/gone.rs leaks a handle; see src/other.rs"),
            pair("src/gone.rs|src/other.rs", "")
        );
        // Nothing that reads as a file: nothing to check.
        assert_eq!(
            cite("the widget drops its fourth item, e.g. when full"),
            pair("", "")
        );
    }

    /// descriptions.md, section 7 and D-444-1: a title yardd files is the
    /// verify's when it fits, else `Review finding in <path>`, else the
    /// text's own words cut at a word, else one over-long word cut inside;
    /// never past `max` characters, never empty, never only `…`.
    #[test]
    fn a_filed_title_is_the_given_one_else_a_fallback_within_the_limit() {
        let text = "src/widget.rs:12-40: the widget drops its fourth item";
        assert_eq!(
            filed_title(Some("A full widget refuses a fourth item"), text, 80),
            "A full widget refuses a fourth item"
        );
        let long = "é".repeat(81);
        for given in [
            None,
            Some(""),
            Some("   "),
            Some(long.as_str()),
            Some("two\nlines"),
        ] {
            assert_eq!(
                filed_title(given, text, 80),
                "Review finding in src/widget.rs",
                "{given:?}"
            );
        }
        // Exactly at the limit, counted in characters, is taken.
        let fits = "é".repeat(80);
        assert_eq!(filed_title(Some(&fits), text, 80), fits);

        // No `path:line` prefix: the words, cut before the one that would
        // pass `max - 1`, ended with `…`.
        let words = "the widget drops its fourth item when the list is full and nobody notices";
        let title = fallback_title(words, 30);
        assert_eq!(title, "the widget drops its fourth…");
        assert!(title.chars().count() <= 30);
        assert_eq!(fallback_title("short text", 30), "short text");

        // A path too long for `Review finding in <path>`: the finding's own
        // words, without the prefix and its separator.
        let deep = format!(
            "{}/widget.rs:7 — the widget drops its fourth item",
            "d".repeat(80)
        );
        let title = fallback_title(&deep, 80);
        assert_eq!(title, "the widget drops its fourth item");
        let title = fallback_title(&deep, 20);
        assert_eq!(title, "the widget drops…");
        assert!(title.chars().count() <= 20);

        // One over-long token, alone or as a finding that is only a path:
        // cut inside it at `max - 1` and ended with `…`.
        let token = "x".repeat(100);
        let title = fallback_title(&token, 80);
        assert_eq!(title, format!("{}…", "x".repeat(79)));
        assert_eq!(title.chars().count(), 80);
        let only_path = format!("{}:12", "p".repeat(100));
        let title = fallback_title(&only_path, 80);
        assert_eq!(title.chars().count(), 80);
        assert!(title.starts_with("ppp") && title.ends_with('…'), "{title}");

        // Never empty.
        assert_eq!(fallback_title("  ", 80), "Review finding");
    }

    /// After `--ran` the next job is told a role ran the command, and what
    /// it ran, and is told not to run it.
    #[test]
    fn the_brief_after_a_ran_override_says_a_role_ran_the_command() {
        let found = serde_json::json!({
            "decision": "D-1-1", "command": "git push origin HEAD:yard/t-1",
            "text": "the guard is wrong", "decided_by": "surveyor", "ratified_by": "flywheel",
            "ran": true, "ran_by": "flywheel", "ran_as": "git push origin abc:yard/t-1",
        });
        let brief = override_section(&found);
        assert!(
            brief.contains("    git push origin HEAD:yard/t-1\n"),
            "{brief}"
        );
        assert!(brief.contains("flywheel ran it for you"), "{brief}");
        assert!(
            brief.contains("    git push origin abc:yard/t-1\n"),
            "{brief}"
        );
        assert!(brief.contains("Do not run that command"), "{brief}");
        assert!(!brief.contains("Run that command once"), "{brief}");
    }

    /// parks.md P2: the checks-wait clock starts at the step that began the
    /// wait. Reviews that took 61 minutes after the push do not make the
    /// first wait on a new pending check late, and a note or a queue
    /// sighting during the wait does not restart it.
    #[test]
    fn the_checks_wait_runs_from_the_step_before_it_not_from_the_push() {
        let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
            seq,
            ticket: TicketId(1),
            name: name.to_string(),
            payload: serde_json::json!({}),
            at: Timestamp(minute * 60_000),
        };
        let minute = |at: Option<Timestamp>| at.map(|at| at.0 / 60_000);
        let rows = [
            row(1, "push.done", 0),
            row(2, "open_pr.done", 1),
            row(3, "review.done", 61),
        ];
        assert_eq!(minute(wait_since(&rows)), Some(61));
        let rows = [
            row(1, "push.done", 0),
            row(2, "review.done", 61),
            row(3, "ci.queued_seen", 62),
            row(4, "ticket.edited", 63),
            row(5, "park.moved", 64),
        ];
        assert_eq!(minute(wait_since(&rows)), Some(61));
        assert_eq!(wait_since(&[]), None);
    }

    /// t-293: a head pushed 70 minutes before its PR opens is not
    /// `ci_missing` when the PR opens; the window runs from the opening.
    #[test]
    fn the_ci_missing_window_runs_from_the_pr_opening_not_the_push() {
        let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
            seq,
            ticket: TicketId(1),
            name: name.to_string(),
            payload: serde_json::json!({ "commit": "ce9d75bd" }),
            at: Timestamp(minute * 60_000),
        };
        let commit = CommitSha("ce9d75bd".to_string());
        let window = Duration::from_secs(30 * 60);
        let at = |minute: i64| Timestamp(minute * 60_000);
        let rows = [
            row(1, "push.done", 0),
            row(2, UNPARKED, 0),
            row(3, "open_pr.done", 70),
        ];
        assert!(ci_missing_report(&rows, at(70), &commit, window).is_none());
        assert!(ci_missing_report(&rows, at(100), &commit, window).is_none());
        let report = ci_missing_report(&rows, at(101), &commit, window).expect("parks");
        assert_eq!(report.reason, ParkReason::CiMissing);
        assert!(report.seen.contains("in 31 minutes"), "{}", report.seen);
    }

    /// worker.md 6b: a hold of `yardd`'s names its limit in the wait, a
    /// full job cap and a red main among them; GitHub's limit names none.
    #[test]
    fn a_hold_of_yardds_names_its_limit_in_the_wait() {
        use crate::ports::HeldBy;
        let wait = Duration::from_secs(60);
        let job_cap = HeldBy::JobCap {
            ahead: None,
            placed: true,
            host: "mac".to_string(),
        };
        assert_eq!(
            limited("yardd", wait, job_cap.clone()),
            Wait::Held(wait, job_cap)
        );
        assert_eq!(
            limited("yardd", wait, HeldBy::MainRed),
            Wait::Held(wait, HeldBy::MainRed)
        );
        assert_eq!(
            limited("github", wait, HeldBy::Port),
            Wait::RateLimited(wait)
        );
    }

    /// worker.md 6b: a checks wait is `ci_queued` from the sighting of a
    /// queued check on the pass's head, in this visit to the step, until it
    /// is seen gone. One from an earlier visit (before a rerun) or an
    /// earlier head does not count.
    #[test]
    fn a_checks_wait_is_queued_only_by_a_sighting_on_this_head_and_visit() {
        let row = |seq: i64, name: &str, payload: serde_json::Value| crate::store::EventRow {
            seq,
            ticket: TicketId(1),
            name: name.to_string(),
            payload,
            at: Timestamp(seq * 60_000),
        };
        let pushed = |commit: &str| serde_json::json!({ "commit": commit });
        let head = |commit: &str| serde_json::json!({ "head": commit });
        let mut rows = vec![row(1, "push.done", pushed("c1"))];
        assert!(!checks_queued(&rows), "before the sighting it is ci");
        rows.push(row(2, "ci.queued_seen", head("c1")));
        assert!(checks_queued(&rows));
        rows.push(row(3, "ci.queued_gone", head("c1")));
        assert!(!checks_queued(&rows), "after the check left the queue");

        let earlier_visit = [
            row(1, "push.done", pushed("c1")),
            row(2, "ci.queued_seen", head("c1")),
            row(3, "wait_ci.rerun", serde_json::json!({})),
        ];
        assert!(!checks_queued(&earlier_visit));

        let earlier_head = [
            row(1, "push.done", pushed("c1")),
            row(2, "ci.queued_seen", head("c1")),
            row(3, "push.done", pushed("c2")),
        ];
        assert!(!checks_queued(&earlier_head));
    }

    /// An event that is no step of the ticket's own work starts no wait: a
    /// tier set at minute 59, a rounds acknowledgement, a spend stop or a
    /// queue sighting leaves the clock where the push put it.
    #[test]
    fn a_record_that_is_no_step_does_not_restart_the_checks_wait() {
        let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
            seq,
            ticket: TicketId(1),
            name: name.to_string(),
            payload: serde_json::json!({}),
            at: Timestamp(minute * 60_000),
        };
        let mut rows = vec![row(1, "push.done", 0), row(2, "open_pr.done", 1)];
        for (seq, name) in [
            "tier.set",
            "rounds.acknowledged",
            "spend.stopped",
            "job.started",
            "flake.seen",
            "finding.evidence",
            "ticket.fixes_main",
        ]
        .into_iter()
        .enumerate()
        {
            rows.push(row(seq as i64 + 3, name, 59));
        }
        assert_eq!(wait_since(&rows).map(|at| at.0 / 60_000), Some(1));
        // A rerun is a step.
        rows.push(row(20, "wait_ci.rerun", 62));
        assert_eq!(wait_since(&rows).map(|at| at.0 / 60_000), Some(62));
    }

    #[test]
    fn a_report_cut_inside_a_utf8_character_still_reaches_the_build_brief() {
        let path = crate::testing::temp_path("report");
        // The tail of `é`, then the report.
        std::fs::write(&path, b"\xa9 the cause is the widget\n").unwrap();
        let facts = Facts {
            diagnosis: Some(path.display().to_string()),
            ..Facts::default()
        };
        let brief = with_diagnosis("Fix it".to_string(), &facts, None);
        let _ = std::fs::remove_file(&path);
        assert!(brief.contains("the cause is the widget"), "{brief}");
    }

    #[test]
    fn a_park_gets_the_matching_hints_in_config_order_once() {
        let hint = |pattern: &str, hint: &str| EnvironmentHint {
            pattern: pattern.to_string(),
            hint: hint.to_string(),
        };
        let hints = [
            hint("from_session", "run it with FIBER_NO_SESSION=1"),
            hint("FROM_SESSION", "not matched: the pattern is case-sensitive"),
            hint("disk", "free space under /tmp"),
            hint("disk", "free space under /tmp"),
        ];
        let park = |seen: &str| ParkReport {
            step: Step::Build,
            reason: ParkReason::JobFailed,
            seen: seen.to_string(),
            logs: Vec::new(),
        };
        let seen = "the test refuses from_session on a full disk";
        assert_eq!(
            park(seen).with_hints(&hints).seen,
            format!("{seen}\nrun it with FIBER_NO_SESSION=1\nfree space under /tmp")
        );
        // A park whose text matches no pattern is left as it is.
        let other = park("the check failed");
        assert_eq!(other.clone().with_hints(&hints), other);
        // Only the text as recorded is matched, not a hint's words: the
        // second pattern is only in the first hint.
        let chained = [
            hint("from_session", "the disk is fine"),
            hint("disk", "not matched: only in another hint"),
        ];
        assert_eq!(
            park("from_session").with_hints(&chained).seen,
            "from_session\nthe disk is fine"
        );
        // A last line of the original text that equals a hint stays: it is
        // not taken for a hint already added, and the pattern in it matches.
        let log = "build refused\nfrom_session";
        let same = [hint("from_session", "from_session")];
        assert_eq!(
            park(log).with_hints(&same).seen,
            "build refused\nfrom_session\nfrom_session"
        );
        let unmatched = [hint("no such text", "free disk space")];
        let log = "the log ends\nfree disk space";
        assert_eq!(park(log).with_hints(&unmatched).seen, log);
    }

    /// A process spawned while a pass holds its lock has a copy of the lock
    /// file until its exec closes it. The pass ending still frees the lock.
    /// F-1239, F-1240: the retries a job inherits are those of the chain of
    /// jobs before it that each ended with a retry; a job that ended
    /// otherwise starts the chain over.
    #[test]
    fn a_retry_chain_ends_at_the_job_that_ended_with_no_retry() {
        let job = |id: i64, run: i64, kind: JobKind, model: &str| crate::store::Job {
            id: JobId(id),
            run: RunId(run),
            kind,
            key: format!("k{id}"),
            handle: None,
            state: None,
            log: None,
            tokens: None,
            usage: Default::default(),
            model: Some(model.to_string()),
            family: None,
            provider: None,
            tier: None,
            commit: None,
            started_at: Timestamp(0),
            ended_at: None,
        };
        let retried = |rules: &[(i64, &str)]| -> std::collections::BTreeMap<JobId, String> {
            rules
                .iter()
                .map(|(id, rule)| (JobId(*id), rule.to_string()))
                .collect()
        };
        let fix = JobKind::Fix;
        let jobs = vec![
            job(1, 1, fix, "a"),
            job(2, 1, fix, "b"),
            job(3, 1, fix, "c"),
            job(4, 1, JobKind::Verify, "v"),
        ];
        // `a` hit a limit, but the newest fix, `c`, ended with no retry: the
        // next fix is a new job and inherits nothing.
        let none = retry_chain_of(jobs.clone(), &retried(&[(1, QUOTA)]), RunId(1), fix);
        assert_eq!(none, (Default::default(), None));
        // `b` hit a limit after `a` did: `c` is the retry of both.
        let both = retry_chain_of(
            jobs.clone(),
            &retried(&[(1, QUOTA), (2, QUOTA), (3, QUOTA)]),
            RunId(1),
            fix,
        );
        assert_eq!(both.0.into_iter().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(both.1, None);
        // A refusal after a limit: the retry stays on the refused entry and
        // still leaves the one that hit its limit tried.
        let refused = retry_chain_of(
            jobs.clone(),
            &retried(&[(2, QUOTA), (3, "hub_rejected_prompt")]),
            RunId(1),
            fix,
        );
        assert_eq!(refused.0.into_iter().collect::<Vec<_>>(), ["b"]);
        assert_eq!(refused.1.as_deref(), Some("c"));
        // Another run's jobs are no part of it.
        let later = retry_chain_of(jobs, &retried(&[(2, QUOTA)]), RunId(2), fix);
        assert_eq!(later, (Default::default(), None));
    }

    #[test]
    fn a_failed_job_never_reached_a_model_when_its_first_line_is_a_hub_refusal() {
        let refused = "\n  hub rejected prompt: too long\nmore";
        assert_eq!(
            never_reached_model(JobState::Failed, refused),
            Some("hub_rejected_prompt")
        );
        assert_eq!(never_reached_model(JobState::Succeeded, refused), None);
        let later = "the model said\nhub rejected prompt: no";
        assert_eq!(never_reached_model(JobState::Failed, later), None);
        assert_eq!(never_reached_model(JobState::Failed, ""), None);
    }

    #[test]
    fn a_pass_lock_is_free_once_dropped_though_a_copy_of_its_file_is_open() {
        let dir = crate::testing::temp_path("passes");
        let id = TicketId(1);
        let held = lock_pass(&dir, id).unwrap().unwrap();
        let copy = held.0.try_clone().unwrap();
        assert!(lock_pass(&dir, id).unwrap().is_none());

        drop(held);

        assert!(lock_pass(&dir, id).unwrap().is_some());
        drop(copy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lanes_amendments_carry_ticket_decision_posts_and_not_a_replaced_one() {
        use crate::store::testing::{store, ticket};
        use crate::store::{NewPost, NewReach, PostKind};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let post = |body: &str| NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Decision,
            ticket: Some(id),
            reply_to: None,
            body: body.to_string(),
        };
        assert_eq!(amendments(&store, id).unwrap(), "None.\n");
        let first = store.new_post(&post("Use the old crate.")).unwrap();
        store
            .new_post_reaching(
                &post("Use the new crate."),
                Some(&NewReach {
                    replaces: Some(first.id),
                    ..NewReach::default()
                }),
            )
            .unwrap();
        let text = amendments(&store, id).unwrap();
        assert!(text.contains("Use the new crate."), "{text}");
        assert!(!text.contains("old crate"), "{text}");
    }

    /// roles.md section 2b (R19): a `repo` decision is major, so it is in
    /// no lane's Amendments until its ratifier ratifies it, and the
    /// decision it replaces is until then; an objected one is in none, and
    /// a minor decision is in them from the moment it is recorded.
    #[test]
    fn a_repo_decision_reaches_the_amendments_only_once_ratified() {
        use crate::store::testing::{store, ticket};
        use crate::store::{NewPost, NewReach, PostKind, ReachKind};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let post = |sender: &str, kind: PostKind, reply_to: Option<i64>, body: &str| NewPost {
            sender: sender.to_string(),
            addressee: (kind == PostKind::Decision).then(|| "flywheel".to_string()),
            kind,
            ticket: Some(id),
            reply_to,
            body: body.to_string(),
        };
        let repo = |replaces: Option<i64>| NewReach {
            reach: Some(ReachKind::Repo),
            doc: Some("docs/contracts.md".to_string()),
            replaces,
            repos: vec!["example/widgets".to_string()],
            ..NewReach::default()
        };
        let ratify = |decision: i64| {
            let body = format!("RATIFIED {decision}");
            store
                .new_post_headed(
                    &post("flywheel", PostKind::Reply, Some(decision), &body),
                    &[],
                    &[],
                    Some("Rule"),
                )
                .unwrap();
        };
        let decide = |body: &str, replaces: Option<i64>| {
            store
                .new_post_with(
                    &post("surveyor", PostKind::Decision, None, body),
                    &[],
                    &[],
                    Some("Decide"),
                    (None, None),
                    Some(&repo(replaces)),
                )
                .unwrap()
                .id
        };
        let old = decide("Crates never depend on the CLI.", None);
        assert_eq!(amendments(&store, id).unwrap(), "None.\n");
        ratify(old);
        assert!(
            amendments(&store, id)
                .unwrap()
                .contains("never depend on the CLI")
        );
        let new = decide("Only the core crate may depend on the CLI.", Some(old));
        let text = amendments(&store, id).unwrap();
        assert!(text.contains("never depend on the CLI"), "{text}");
        assert!(!text.contains("Only the core crate"), "{text}");
        ratify(new);
        let text = amendments(&store, id).unwrap();
        assert!(!text.contains("never depend on the CLI"), "{text}");
        assert!(text.contains("Only the core crate"), "{text}");
        let objected = decide("No crate may depend on the CLI.", None);
        let body = format!("OBJECTION {objected}\nToo wide.");
        store
            .new_post_headed(
                &post("switchyard", PostKind::Reply, Some(objected), &body),
                &[],
                &[],
                Some("Rule"),
            )
            .unwrap();
        assert!(!amendments(&store, id).unwrap().contains("No crate may"));
        let minor = store
            .new_post_headed(
                &post("surveyor", PostKind::Decision, None, "One more round."),
                &[],
                &[],
                Some("Rule"),
            )
            .unwrap();
        assert!(amendments(&store, id).unwrap().contains("One more round."));
        let body = format!("OBJECTION {}", minor.id);
        store
            .new_post_headed(
                &post("switchyard", PostKind::Reply, Some(minor.id), &body),
                &[],
                &[],
                Some("Rule"),
            )
            .unwrap();
        assert!(amendments(&store, id).unwrap().contains("One more round."));
    }

    /// parks.md section 3: `yard note` on a ticket that is not parked goes
    /// to the caller, on a parked one to the park's taker; a note replaced
    /// by a second is in the next brief once, as the second.
    #[test]
    fn a_note_replaced_by_a_second_appears_once_in_the_next_brief() {
        use crate::store::testing::{store, ticket};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let first = store
            .note(id, "surveyor", "Use the old crate.", None)
            .unwrap();
        assert_eq!(first.addressee, "surveyor");
        store
            .append_event(
                id,
                "parked",
                &serde_json::json!({"reason": "job_failed", "seen": "x"}),
            )
            .unwrap();
        let second = store
            .note(id, "surveyor", "Use the new crate.", Some(first.id))
            .unwrap();
        assert_eq!(second.addressee, "flywheel");
        let text = amendments(&store, id).unwrap();
        assert_eq!(text.matches("crate.").count(), 1, "{text}");
        assert!(text.contains("Use the new crate."), "{text}");
    }

    /// harness.md section 2: on a host with `send_mid_run` false a decision
    /// is answered `ended` without reaching the worker, and the next brief's
    /// Amendments carry it. With it true the same send reaches the worker.
    #[test]
    fn with_send_mid_run_off_a_decision_is_answered_ended_and_is_in_the_next_brief() {
        use crate::ports::job_runner::live::LiveJobRunner;
        use crate::ports::job_runner::remote::{
            Connection, RemoteJobRunner, Workers, no_lane_token,
        };
        use crate::ports::job_runner::{JobHandle, JobRunner};
        use crate::store::testing::{store, ticket};
        use crate::store::{NewPost, PostKind};
        use crate::worker::protocol::Message;
        use crate::worker::tests::{RIGHT, temp_dir, worker_config};
        use std::io::{BufReader, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::{Arc, Mutex};

        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Decision,
                ticket: Some(id),
                reply_to: None,
                body: "Use the new crate.".to_string(),
            })
            .unwrap();
        let line = amendments(&store, id).unwrap();

        // A worker that answers every send `sent` and keeps its text.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
        let receiving = connection.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(client);
            while let Ok(Some(message)) = crate::worker::read(&mut reader) {
                receiving.receive(message);
            }
        });
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = seen.clone();
        let mut replies = server.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server);
            while let Ok(Some(Message::Send { id, text, .. })) = crate::worker::read(&mut reader) {
                kept.lock().unwrap().push(text);
                let ok = serde_json::json!("sent");
                replies
                    .write_all(Message::Reply { id, ok }.line().as_bytes())
                    .unwrap();
            }
        });
        let workers = Arc::new(Workers::default());
        assert!(workers.insert(connection));
        let dir = temp_dir("send-mid-run");
        let runner = |send_mid_run| RemoteJobRunner {
            workers: workers.clone(),
            host: "lane-host".to_string(),
            lane_token: no_lane_token(),
            policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
            review: None,
            order_review: None,
            send_mid_run,
        };
        let job = JobHandle(format!("t-{}-build-1000-1", id.0));

        assert_eq!(
            runner(false).send(&job, &line).unwrap(),
            harness::Sent::Ended
        );
        assert!(seen.lock().unwrap().is_empty());
        assert!(
            amendments(&store, id)
                .unwrap()
                .contains("Use the new crate.")
        );

        assert_eq!(runner(true).send(&job, &line).unwrap(), harness::Sent::Sent);
        assert_eq!(*seen.lock().unwrap(), [line]);
    }

    /// A repair a ruling started is told the ruling's words only while they
    /// hold: an owner record ended before the repair starts is left out of
    /// the brief.
    #[test]
    fn a_repair_brief_leaves_out_a_ruling_that_stopped_holding() {
        use crate::store::OwnerSaid;
        use crate::store::Terms;
        use crate::store::testing::{store, ticket};
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let park = serde_json::json!({
            "step": "check", "reason": "job_failed", "seen": "the check failed", "logs": [],
        });
        store.append_event(id, "parked", &park).unwrap();
        let decision = store
            .record_owner_said_with(
                &OwnerSaid {
                    ticket: Some(id),
                    topic: None,
                    text: "Retry the check on the other host.",
                    recorded_by: "surveyor",
                    said_at: store.now(),
                },
                &Terms {
                    asked: Some("What now?"),
                    covers: Some("one retry"),
                    life: crate::store::Life::Standing,
                    ..Terms::default()
                },
            )
            .unwrap();
        let ruling = decision.name();
        store
            .append_event(id, "unparked", &serde_json::json!({"ruling": ruling}))
            .unwrap();
        let brief = answered_park(&store, id, &ruling, "BRIEF".to_string()).unwrap();
        assert!(
            brief.contains("Retry the check on the other host."),
            "{brief}"
        );
        assert!(brief.contains("act on the ruling"), "{brief}");

        store
            .end_decision(&ruling, "flywheel", "the owner changed course")
            .unwrap();
        let brief = answered_park(&store, id, &ruling, "BRIEF".to_string()).unwrap();
        assert!(brief.contains("the check failed"), "{brief}");
        assert!(
            !brief.contains("Retry the check on the other host."),
            "{brief}"
        );
        assert!(!brief.contains("act on the ruling"), "{brief}");
        assert!(brief.contains("no longer holds"), "{brief}");
    }
}
