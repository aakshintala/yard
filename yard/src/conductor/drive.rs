//! The loop that moves one ticket: derive the position, run that step, append
//! what happened, derive again.
//!
//! Holds: `Conductor::run`: what each step does. A ticket marked `run` gets no
//! pass and no job: the claim, `admit` and the build gate refuse it
//! (`docs/design/parks.md` (Tickets no lane works)).
//!
//! Edit it for: Step behaviour: reruns, model choice, after-merge work.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::describe;
use super::event::{Event, Listed, Paced, Skipped};
use super::evidence;
use super::fix_quotes;
use super::measure::measure;
use super::pipeline::{Brief, FIX_CI_NODE, Node, NodeType, Pipeline, Session};
use super::position::{
    CheckFailed, EventState, Facts, LOST_CHECKS, MergeRepair, MergeResolved, PlacedReview,
    Position, REPAIRED_MERGE_FAILED, Repaired, Shape, environment_seen, failed_checks, next_step,
    place, spec_gap_seen, stuck_seen,
};
use super::position::{GroupPark, group_parks, one_park};
use super::review_gate::{self, Act, ReviewGate};
use super::settings::Settings;
use super::step::{Outcome, ParkReason, ParkReport, Step, Wait};
use crate::config::{Docs, FlakePolicy, touches_deep};
use crate::dispatcher::{PLACED, UNPARKED, placed};
use crate::ports::PortError;
use crate::ports::git::{FollowUp, Git, Located, MergeMain, Resolution, Start, Worktree};
use crate::ports::github::{
    BaseCi, Check, CheckState, FailedLog, FinishedMainRun, GitHub, IssueClose, Mergeable, OpenPr,
    PrRead, PrSnapshot, PrState, PrWait, Rerun, Reruns, ReviewStatus, Squash,
};
use crate::ports::job_runner::live::unusable as no_entry;
use crate::ports::job_runner::{
    Blocked, BlockedKind, CheckEnd, CheckFailure, Description, Diagnosis, JobHandle, JobKind,
    JobOutput, JobResult, JobRunner, JobSpec, JobState, LaneJob, MergeConflict, QuotaView,
    SessionStop, Usage,
};
use crate::store::LaneSession;
use crate::store::MergeStop;
use crate::store::PrWritten;
use crate::store::reviewer_forms;
use crate::store::{
    Causes, DecisionKind, EventKey, EventRow, FLAKY_TITLE, Finding, Held, Job, Marks, NewFindings,
    NewPost, NewTicket, OWNER, PostKind, ReceiptKey, ReviewKind, Store, StoreError, Ticket,
    TicketKind, TicketState, Verdict, WIP_FAILED, WIP_SAVED, command_hash,
};
use crate::types::{
    CommitSha, FindingId, JobId, LockWatch, PrNumber, RunId, TicketId, Tier, Timestamp,
};
use context_full::{CONTEXT_FULL, READING_LIMITS, context_filled, park_logs};
use red_main_brief::{red_main_review, red_main_verify};
use serde_json::json;

/// The rows [`ci_missing_report`] decides by.
const CI_MISSING_ROWS: [&str; 4] = ["push.done", UNPARKED, "open_pr.done", "merge.overlap_done"];

/// The current build's baseline, bounded by a new revision, placement, a
/// completed build, or a nothing-built park (whose release starts a new build).
fn build_baseline(store: &Store, ticket: TicketId) -> Result<Option<CommitSha>, StoreError> {
    build_start_head(store, ticket, "build.baseline")
}

/// A running build keeps its baseline even if the ticket is edited while it
/// starts or runs; the edit ends the scope for a subsequent build instead.
fn build_job_baseline(store: &Store, ticket: TicketId) -> Result<Option<CommitSha>, StoreError> {
    build_start_head_in_scope(store, ticket, "build.baseline", false)
}

/// Read a head recorded under `name` within the current build's scope: the
/// newest one, unless a record that ends the scope came after it.
fn build_start_head(
    store: &Store,
    ticket: TicketId,
    name: &str,
) -> Result<Option<CommitSha>, StoreError> {
    build_start_head_in_scope(store, ticket, name, true)
}

fn build_start_head_in_scope(
    store: &Store,
    ticket: TicketId,
    name: &str,
    edits_end_scope: bool,
) -> Result<Option<CommitSha>, StoreError> {
    let mut names = vec![name, "build.done", "ticket.placed", "ticket.reopened"];
    let baseline = name == "build.baseline";
    if baseline && edits_end_scope {
        names.extend(["ticket.edited", "ticket.body_changed"]);
    }
    let rows = store.newest_named(ticket, &names, i64::MAX)?;
    let Some(row) = rows.last().filter(|row| row.name == name) else {
        return Ok(None);
    };
    if baseline && store.parked_for_after(ticket, "nothing_built", row.seq)? {
        return Ok(None);
    }
    Ok(row.payload["head"]
        .as_str()
        .map(|head| CommitSha(head.to_string())))
}

mod merge_readback;
mod model_pin;
mod move_head;
mod notes;
mod overlap;
pub(crate) use model_pin::{ParkedJob, parked_job};
use model_pin::{chosen_by, pin_gone_why, pinned_why};
pub(crate) use overlap::{overlap_open, overlap_stands};
mod amend;
mod check_repeat;
pub use check_repeat::log_failures;
mod cancelled_run;
mod checks;
mod ci_ended;
mod ci_excepted;
mod ci_fix;
mod ci_repeat;
mod ci_verdict;
pub use ci_ended::{check_ci_ended_add, end_unwaited_ci, github_wait_over};
pub(crate) use ci_verdict::{Decider, Posted};
pub use main_green::{MainSince, check_main_green_add, main_since};
pub use released::{PortReleases, Releases, check_release_add, first_containing};
pub use run_ended::{check_run_ended_add, run_end_line, run_unreadable_line};
mod ci_excerpt;
mod close;
mod conditions;
mod context_full;
mod diagnosis_test;
mod dispatch;
mod filing;
mod fix_cancel;
mod fix_ci;
mod forms;
mod gave_up;
use gave_up::GAVE_UP;
mod generated;
mod group_check;
mod group_run;
mod host_checks;
mod job_skills;
mod lost_hub;
mod mac_only;
mod main_green;
mod merging;
mod pick;
mod plan_steps;
mod pr;
mod quarantine;
mod questions;
mod red_main_brief;
mod released;
mod repair;
mod run_ended;
mod run_job;
mod slot_wait;
mod steps;
mod strays;
mod verify_resume;
mod wait_ci;
use amend::*;
pub(crate) use amend::{amendment_items, decision_amendment};
use filing::*;
pub use fix_ci::FIX_CI_BRIEF;
use forms::*;
pub use forms::{ends_by_form, ends_only_through_tool, is_reviewer, leaves_no_work};
pub use group_check::RERUN_FIRST_BRIEF;
use group_run::{Member, Running};
pub use host_checks::OtherHosts;
use plan_steps::with_plan;

/// The hosts a ticket may be marked for and the OS each reports: what the
/// diagnose step reads when a diagnosis names a host (review-rounds.md,
/// section 2c). They depend on which workers are connected and what each
/// lists, which change during a pass, so the conductor reads them again on
/// each use and never holds them with the config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostFacts {
    /// Each host in `[hosts]` and why the ticket may not be marked for it,
    /// `None` when it may, as `yard ticket mark` refuses. A host not here
    /// is not in `[hosts]`.
    pub marks: std::collections::BTreeMap<String, Option<String>>,
    /// Each host in `[hosts]` and the OS its worker reports, `None` for a
    /// host not heard from yet or too old to say: the diagnose brief's
    /// Hosts section names it.
    pub kinds: std::collections::BTreeMap<String, Option<crate::config::HostKind>>,
    /// Hosts that do not take unmarked work.
    pub only_marked: std::collections::BTreeSet<String>,
}

pub struct Conductor<'a> {
    pub store: &'a Store,
    pub code_host: &'a dyn GitHub,
    pub jobs: &'a dyn JobRunner,
    pub git: &'a dyn Git,
    /// The name this conductor claims tickets under. One per lane.
    pub holder: String,
    /// The host this conductor runs on.
    pub host: String,
    /// Where the per-ticket pass locks are kept on this host.
    pub passes: PathBuf,
    /// The ticket's repo: the settings the conductor reads are this repo's.
    pub repo: String,
    /// The config in force as the pass began
    /// (`crate::settings::in_force`).
    pub config: Arc<crate::config::Config>,
    /// The config in force now, when a reload or a `yard set` can change it
    /// during the pass; `None` where `config` is all there is.
    #[allow(clippy::type_complexity)]
    pub fresh: Option<&'a dyn Fn() -> Arc<crate::config::Config>>,
    /// The hosts the ticket may be marked for, read again on each use;
    /// `None` where no host is known (a direct run, most tests).
    pub hosts: Option<&'a dyn Fn() -> HostFacts>,
    /// The other hosts a host check runs on; `None` where the pass reaches
    /// no host but its own, and a ticket a host check is due on waits there
    /// for `yardd`.
    pub others: Option<&'a dyn OtherHosts>,
    /// Counts the ticket against its host's lanes again, when it waited on
    /// GitHub's checks without one (worker.md section 6a). Called before the
    /// pass goes past reading, with no store transaction open; it never
    /// refuses, and a second call does nothing. `None` where no lanes are
    /// counted (a direct run, most tests).
    pub retake: Option<&'a dyn Fn() -> Result<bool, StoreError>>,
    /// Set when a job starting now is told that main is red; false as a
    /// conductor is built.
    pub told_main_red: std::sync::atomic::AtomicBool,
}

impl Conductor<'_> {
    /// Take the ticket's lane back, before work that reading GitHub, the
    /// store and local git is not: a step, a fresh worktree or a host check.
    /// `false` when the ticket must first wait for a free lane.
    fn takes_lane_back(&self) -> Result<bool, ConductorError> {
        self.retake.map_or(Ok(true), |retake| Ok(retake()?))
    }

    /// The hosts the ticket may be marked for, as they stand now.
    pub(crate) fn host_facts(&self) -> HostFacts {
        self.hosts.map(|read| read()).unwrap_or_default()
    }

    /// The repo's settings in force now: after a reload, the new file's.
    pub fn settings(&self) -> Settings<'_> {
        match self.fresh {
            Some(fresh) => Settings::new(fresh(), &self.repo),
            None => self.started(),
        }
    }

    /// The repo's settings as the pass began.
    fn started(&self) -> Settings<'_> {
        Settings::new(self.config.clone(), &self.repo)
    }

    /// The config to change, for a test that sets a key.
    #[doc(hidden)]
    pub fn config_mut(&mut self) -> &mut crate::config::Config {
        Arc::make_mut(&mut self.config)
    }

    /// The repo's table to change, for a test that sets a key of it.
    #[doc(hidden)]
    pub fn repo_mut(&mut self) -> &mut crate::config::Repo {
        let repo = self.repo.clone();
        self.config_mut()
            .repos
            .entry(repo)
            .or_insert_with(crate::config::Repo::unnamed)
    }
}

impl Conductor<'_> {
    /// The ticket's shape, on its repo's pipeline for its kind.
    fn shape(&self, ticket: &Ticket) -> Shape {
        Shape::from(ticket)
            .on(self.started().pipelines().for_kind(ticket.kind))
            .under(self.started().limits())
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
    #[error(
        "ticket {ticket} is placed on {}, not {}: a lapsed claim does not move it",
        crate::config::shown_host(.placed),
        crate::config::shown_host(.host)
    )]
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
    pub(crate) fn claim_lost(&self) -> bool {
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
pub(crate) const CLOSE_STOP: &str = "ticket closed";
/// The `why` of a `job.stopped` for a job still open when its ticket merged.
pub(crate) const MERGE_STOP: &str = "ticket merged";
/// The `why` of a `job.stopped` for a check job still open when the merge
/// call was about to be made.
pub(crate) const MERGE_CHECK_STOP: &str = "check still running at merge";

/// The whole of what yard posts to GitHub for a ticket closed with no merge:
/// the PR-close comment and the resolution note (descriptions.md, amendment 2).
pub(crate) const CLOSED_WITHOUT_MERGE: &str = "Closed without a merge.";

/// The close reason's first word for a branch whose diff against main is
/// empty: main carries its change already, so the ticket closes and its PR
/// closes unmerged (pipeline.md, "Already on main").
pub(crate) const ALREADY_ON_MAIN: &str = "already_on_main";

/// The close reason for a branch main carries already, naming the main
/// commit that carries it where one was found.
pub(crate) fn already_on_main_reason(commit: Option<&CommitSha>) -> String {
    match commit {
        Some(commit) => format!(
            "{ALREADY_ON_MAIN}: the branch's diff against main is empty; main carries the \
             change in {}",
            commit.0
        ),
        None => format!("{ALREADY_ON_MAIN}: the branch's diff against main is empty"),
    }
}

/// What yard posts on the PR and the issue for a ticket closed with no
/// merge: [`CLOSED_WITHOUT_MERGE`], or for `already_on_main` that with the
/// reason's words after it, which name only main's commit.
pub(crate) fn closed_note(reason: Option<&str>) -> String {
    match reason.and_then(|reason| reason.strip_prefix(ALREADY_ON_MAIN)) {
        Some(rest) => format!(
            "Closed without a merge: {}.",
            rest.trim_start_matches(':').trim()
        ),
        None => CLOSED_WITHOUT_MERGE.to_string(),
    }
}

/// Why a step did not finish: a park or a wait is an outcome, an error is not.
enum Halt {
    Park(ParkReport),
    /// Park, with the park already recorded by the step.
    Parked(ParkReport),
    /// Wait at this step on this.
    Wait(Step, Wait),
    /// A placement ended the step's check: the pass reads the record again.
    Superseded,
    Error(ConductorError),
    /// The job of a group's member runs: its step is called again once the
    /// job has ended (`group_run.rs`). No other step ends so.
    Running,
}

/// A step not run for a group's member ended as one does.
const NO_MEMBER: ConductorError = ConductorError::Missing("a group whose member runs");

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
pub(crate) fn queue_sighting<'a>(rows: &'a [EventRow], head: &str) -> Option<&'a EventRow> {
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
pub fn checks_queued(store: &Store, ticket: TicketId) -> Result<bool, StoreError> {
    // A row that does not parse is logged and counted, and left out.
    let Some(head) = crate::store::event_read::lenient_facts(store, ticket)?.pushed else {
        return Ok(false);
    };
    let rows = store.events_named(ticket, &QUEUE_CLOCK)?;
    Ok(queue_sighting(&rows, &head.0).is_some())
}

/// The records that begin a wait on a head's checks: a push, an adopted
/// head, a head moved past an unanswered merge, the PR opening or being
/// marked ready, a rerun, a merge of main, a finished review, fix or verify,
/// a settle, a repaired check or an unpark. The checks of the head start or
/// start again at each; a note, a tier, a mark, a queue sighting or a spend
/// stop starts nothing.
fn begins_checks_wait(name: &str) -> bool {
    name != QUEUED_SEEN && name != QUEUED_GONE && QUEUE_CLOCK.contains(&name)
}

/// The queue sightings, and the records [`begins_checks_wait`] names.
const QUEUE_CLOCK: [&str; 19] = [
    QUEUED_SEEN,
    QUEUED_GONE,
    "push.done",
    "head.adopted",
    "merge.head_moved",
    "open_pr.done",
    "pr.ready",
    "wait_ci.rerun",
    "wait_ci.merged_main",
    "wait_ci.merged_main_before_rerun",
    "merge.repaired",
    "merge.resolved",
    "check.repaired",
    "check.fixed",
    "review.done",
    "fix.done",
    "verify.done",
    "findings.settled",
    "unparked",
];

/// Since when a ticket has waited on its head's checks: the time of its last
/// record that [`begins_checks_wait`]. A pass that waits writes nothing, so
/// the clock runs from the step that began the wait, not from the push: a
/// head that waited on reviews is not late on its checks. `None` with no
/// such record.
pub(crate) fn wait_since(rows: &[crate::store::EventRow]) -> Option<Timestamp> {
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

use super::pipeline::SECOND_REVIEW;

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
    /// The group's member the step is run for, beside the others.
    member: Option<&'a Member>,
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
        #[cfg(test)]
        crate::conductor::settings::testing::saw(&self.config);
        let ticket = self.store.ticket(id)?;
        let Some(_pass) = lock_pass(&self.passes, id)? else {
            let facts = self.recorded_facts(id)?;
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
        let run = self.store.start_run(id, &self.host)?;
        // The last read of the PR, so keeping the conditions reads it no more.
        let mut read = None;
        let result = self.drive(&ticket, run, &mut read);
        if self.settings().access_only() && self.store.unfinished_jobs(id)?.is_empty() {
            self.store.release_claim(id, &self.holder)?;
        }
        // A failure to keep the conditions is not the pass failing: the next
        // pass keeps them again.
        if let Ok(report) = &result
            && let Err(error) = self.track_conditions(&ticket, &report.outcome, read)
        {
            eprintln!("yardd: conditions of {id}: {error}");
        }
        // A job whose outcome was never written stays unfinished: the next
        // pass adopts it.
        self.store.forget_job_end();
        self.store.end_run(run, run_outcome(&result))?;
        result
    }

    fn drive(
        &self,
        ticket: &Ticket,
        run: RunId,
        last_read: &mut Option<PrRead>,
    ) -> Result<Report, ConductorError> {
        let mut alerts = Vec::new();
        // Whether this pass has found the worktree where the record has it.
        let mut located = false;
        loop {
            // The counter is read before the events, so a `trust-on` between
            // the two leaves this pass with the older value, and fenced.
            let epoch = self.store.review_epoch()?;
            let mut facts = self.recorded_facts(ticket.id)?;
            facts.review_epoch = epoch;
            // A job already inside a step is allowed to save its result. At
            // the next boundary, give the lane back before any PR read.
            if self.settings().access_only() && self.store.unfinished_jobs(ticket.id)?.is_empty() {
                self.store.release_claim(ticket.id, &self.holder)?;
                let step = next_step(self.shape(ticket), &facts);
                return Ok(Report {
                    outcome: Outcome::Wait {
                        step,
                        on: Wait::Held(
                            std::time::Duration::from_secs(
                                self.settings().config().service.wait_secs,
                            ),
                            crate::ports::HeldBy::RepoPaused(format!(
                                "{}: access_only",
                                ticket.repo
                            )),
                        ),
                    },
                    alerts,
                });
            }
            // The worktree is read before the PR: a failed or limited read
            // of the old head must not hold back the new one. A requested
            // close reads no PR and holds its own claim below.
            if facts.unparked && !facts.finished && facts.close_reason.is_none() {
                self.hold_claim(ticket.id, false)?;
                if self.unparked_head(ticket, &facts)? {
                    continue;
                }
            }
            let pr = match if self.settings().access_only() {
                Ok(None)
            } else {
                self.read_pr(ticket, &facts)
            } {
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
            last_read.clone_from(&pr);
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
                        Err(Halt::Superseded) => continue,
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
                        Err(Halt::Running) => return Err(NO_MEMBER),
                    }
                    Some(self.judge_stale(&facts, worktree, read)?)
                }
                (pr, _) => pr,
            };
            // A repo that sets `ci_verdict` reads its CI from `yard/ci`,
            // decided now and posted once the claim is held.
            let (pr, verdict) = self.with_verdict(ticket, pr)?;
            let derived = place(self.shape(ticket), &facts, pr.as_ref());
            if derived.rounds.alert {
                alerts.push(derived.rounds.round);
            }
            if derived.position != Position::Finished {
                // A requested close claims without regard to blockers.
                let closing = derived.position == Position::Run(Step::AfterMerge)
                    && facts.close_reason.is_some();
                self.hold_claim(ticket.id, closing)?;
                if let Some(verdict) = &verdict {
                    self.post_verdict(ticket, verdict, facts.pr)?;
                }
                if facts.close_reason.is_some() && self.unparked_head(ticket, &facts)? {
                    continue;
                }
            }
            // Position is pure, so the window is judged here, against the
            // record the park is written to: a PR with no check is a wait until
            // the window since the push has run out. A ticket in an overlap
            // wait shows that wait and runs no window, and merges main when
            // the wait ends (t-991).
            let position = match derived.position {
                Position::Wait {
                    step: step @ (Step::WaitCi | Step::Merge),
                    on: Wait::Pr(PrWait::NoChecks { mergeable }),
                } => match self.overlap_holds(ticket.id, step)? {
                    Some(position) => position,
                    None => {
                        match self.park_ci_missing(ticket, &facts, step, mergeable, &mut located) {
                            Ok((Some(report), _)) => {
                                return Ok(Report {
                                    outcome: Outcome::Park(report),
                                    alerts,
                                });
                            }
                            Ok((None, true)) => Position::Run(Step::MergeMain),
                            Ok((None, false)) => derived.position,
                            Err(Halt::Superseded) => continue,
                            Err(Halt::Park(report)) => Position::Park(report),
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
                            Err(Halt::Error(ConductorError::Port(PortError::HostDown {
                                host,
                            }))) => {
                                return Ok(Report {
                                    outcome: Outcome::Wait {
                                        step,
                                        on: Wait::HostDown(host),
                                    },
                                    alerts,
                                });
                            }
                            Err(Halt::Error(ConductorError::Port(PortError::NoTools { host }))) => {
                                return Ok(Report {
                                    outcome: Outcome::Wait {
                                        step,
                                        on: Wait::NoTools(host),
                                    },
                                    alerts,
                                });
                            }
                            Err(Halt::Error(ConductorError::Port(PortError::RateLimited {
                                port,
                                wait,
                                held_by,
                                ..
                            }))) => {
                                return Ok(Report {
                                    outcome: Outcome::Wait {
                                        step,
                                        on: limited(port, wait, held_by),
                                    },
                                    alerts,
                                });
                            }
                            Err(Halt::Error(error)) => return Err(error),
                            Err(Halt::Running) => return Err(NO_MEMBER),
                        }
                    }
                },
                position => position,
            };
            // At the merge the required checks pass: yard's verdict on them.
            if position == Position::Run(Step::Merge) {
                self.ci_end(ticket, &facts, pr.as_ref(), Vec::new(), Vec::new())?;
            }
            // Read before the merge hold covers it: a rerun is not the merge,
            // so it goes on while the ticket is held.
            let checks_pending = match &position {
                Position::Wait {
                    step: step @ (Step::WaitCi | Step::Merge),
                    on: Wait::ChecksPending,
                } => Some(*step),
                _ => None,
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
            // A head move begun is finished before anything is waited on: the
            // PR may read open at the empty commit, which the record lacks.
            let position = match position {
                Position::Wait { step, .. } if facts.head_moving => Position::Run(step),
                position => position,
            };
            // A PR waiting on CI is looked at again: another PR may have
            // landed its change since the push (t-1125).
            if self.closed_on_main_while_waiting(ticket.id, &position, &facts)? {
                continue;
            }
            // A cancelled run nothing will replace is rerun, once.
            let position = match checks_pending {
                Some(step) => match self.rerun_cancelled(ticket, &facts, pr.as_ref(), step)? {
                    Some(report) => Position::Park(report),
                    None => position,
                },
                None => position,
            };
            let outcome = match position {
                Position::Finished => Outcome::Done,
                // A host check runs while CI does, so the merge waits for the
                // slower of the two only (repos.md section 2, t-917).
                Position::Wait {
                    step: Step::WaitCi,
                    on: Wait::ChecksPending,
                } if self.others.is_some() => {
                    // The check runs git on the worktree: a ticket just moved
                    // here has it made first, not the old host's path (t-1039).
                    let mut host_checks_started = self.store.monotonic();
                    match self
                        .relocate(&mut located, Step::WaitCi, ticket, &facts)
                        .and_then(|moved| match moved {
                            true => Ok(true),
                            false => {
                                host_checks_started = self.store.monotonic();
                                self.host_checks(ticket, run, &facts, Step::WaitCi, pr.as_ref())
                                    .map(|()| false)
                            }
                        }) {
                        Ok(true) => continue,
                        Ok(false) => {
                            // A long host check makes the snapshot too stale for
                            // queue tracking; a failed refresh says nothing.
                            if self.settings().access_only() {
                                *last_read = None;
                            } else if self.store.monotonic().saturating_sub(host_checks_started)
                                >= Duration::from_secs(10)
                            {
                                *last_read = self.read_pr(ticket, &facts).ok().flatten();
                            }
                            Outcome::Wait {
                                step: Step::WaitCi,
                                on: Wait::ChecksPending,
                            }
                        }
                        Err(Halt::Park(report)) => Outcome::Park(report),
                        Err(Halt::Parked(report)) => {
                            return Ok(Report {
                                outcome: Outcome::Park(report),
                                alerts,
                            });
                        }
                        Err(Halt::Wait(step, on)) => Outcome::Wait { step, on },
                        Err(Halt::Superseded) => continue,
                        Err(Halt::Error(error)) => return Err(error),
                        Err(Halt::Running) => return Err(NO_MEMBER),
                    }
                }
                Position::Wait { step, on } => Outcome::Wait { step, on },
                // Members of a group parked, on jobs or on findings.
                Position::Park(report)
                    if let parks = group_parks(self.shape(ticket), &facts)
                        && one_park(&parks).as_ref() == Some(&report) =>
                {
                    Outcome::Park(self.group_park(ticket, &facts, parks)?)
                }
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
                    // A blocked ticket's pass reads the job under way and
                    // takes no step after it. A close goes past blockers.
                    .blocked_start(ticket.id, None)?
                    .filter(|_| facts.close_reason.is_none())
                    .map_or(Ok(()), |on| Err(Halt::Wait(step, on)))
                    // Before a relocation, a tier raise or a PR body write
                    // changes the record the stop must leave as it is.
                    .and_then(|()| Ok(self.needs_yardd(step, ticket)?))
                    .and_then(|()| {
                        // Closing starts no lane work; in particular, a
                        // hold_over row must not stop the close itself.
                        if step == Step::AfterMerge && facts.close_reason.is_some() {
                            Ok(())
                        } else {
                            match self.takes_lane_back()? {
                                true => Ok(()),
                                false => Err(Halt::Wait(step, Wait::Lane)),
                            }
                        }
                    })
                    .and_then(|()| self.relocate(&mut located, step, ticket, &facts))
                    .and_then(|moved| match moved {
                        true => Ok(()),
                        // Nothing adds to a branch whose merge may still land.
                        false if move_head::due(step, &facts) => {
                            self.move_head(step, ticket, &facts)
                        }
                        false => self.step_or_group(step, ticket, run, &facts, pr.as_ref()),
                    }) {
                    Ok(()) | Err(Halt::Superseded) => continue,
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
                    // Git refused a merge of main for the worktree's own
                    // files: no pass gets past it until someone cleans the
                    // worktree, so it parks once with git's message
                    // (D-762-1). A plain unpark tries the merge again.
                    Err(Halt::Error(ConductorError::Port(PortError::MergeBlocked {
                        message,
                        ..
                    }))) => Outcome::Park(ParkReport {
                        step,
                        reason: ParkReason::Environment,
                        seen: message,
                        logs: Vec::new(),
                    }),
                    Err(Halt::Error(error)) => return Err(error),
                    Err(Halt::Running) => return Err(NO_MEMBER),
                },
            };
            let mut outcome = outcome;
            if self.settings().access_only()
                && let Outcome::Park(report) = &outcome
            {
                // `access_only.saved` keeps a completed job's deferred end
                // and its park report without opening a park or sending an
                // alert. Payload: the unmodified ParkReport. The step stays
                // where it was so disabling access_only can retry it.
                self.store.append_held(
                    self.held(ticket.id),
                    "access_only.saved",
                    &serde_json::to_value(report).map_err(StoreError::Json)?,
                )?;
                return Ok(Report {
                    outcome: Outcome::Wait {
                        step: report.step,
                        on: Wait::Held(
                            std::time::Duration::from_secs(
                                self.settings().config().service.wait_secs,
                            ),
                            crate::ports::HeldBy::RepoPaused(format!(
                                "{}: access_only",
                                ticket.repo
                            )),
                        ),
                    },
                    alerts,
                });
            }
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
            // A continuation is a new job: quota is read afresh rather
            // than bypassed as for a job that never reached its model.
            "unfinished" => break,
            // The move off a model: the next job does not stay on it.
            GAVE_UP => {}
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
         its `details` and a one-line `summary`; the ticket waits for main \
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

/// What a `ci_failed` park says when GitHub refused to rerun the failed jobs:
/// the alert to the owner reads it as no rerun left.
const RERUN_REFUSED: &str = "rerun refused";
/// The ticket's events that bound a stretch of one head with a required check
/// queued; `{head}` in the payload. A pass that first sees a required check
/// queued on `head` appends `ci.queued_seen`, and the ticket's queue time runs
/// from its time; `ci.queued_gone` ends the stretch when a later pass finds no
/// required check queued, so a rerun on the same head starts a new one. A new
/// head has no sighting. Written by `yardd`, not folded into the position.
const QUEUED_SEEN: &str = "ci.queued_seen";
const QUEUED_GONE: &str = "ci.queued_gone";

/// The paragraph a brief gets when work on its ticket exists on the branch
/// (move.md section 4), in the briefs dir; `{{pr}}` is ` (PR #<n>)` for an
/// open PR, else empty.
pub const EXISTING_WORK_BRIEF: &str = "existing-work.md";

/// The section a model job's brief gets when a build slot is kept for it
/// (worker.md section 6), in the briefs dir.
pub const SLOT_KEPT_BRIEF: &str = "slot-kept.md";

/// The retry rule for a build that ended its turn with no `yard job end`.
const NO_RESULT: &str = "no_result";
/// How the `no_result` retry of an author's job is asked to end, after
/// "Carry on from there".
const NO_RESULT_ENDING: &str = ". If the tests already passed on the work as it stands, do not \
run them again: record the result. Otherwise run the tests in the foreground and wait for them \
to exit: do not leave them running in the background. Only after they have exited, end with \
`yard job end done`, `question` or `blocked` and its form. `yard job end` takes the job's key \
from `YARD_JOB` when `--job` is left out; a session without that variable is given the key in \
its ending section";
/// The retry rule for a model job cut short: its process or host went with
/// no end recorded. It shares [`NO_RESULT`]'s one retry per kind and commit.
const CUT: &str = "cut";

/// The retry rule for a reviewer or verify job whose turn the harness ended
/// failed with no verdict and no cut: a hub or network fault mid-turn, such
/// as a short DNS outage (t-1025). It shares [`NO_RESULT`]'s one retry per
/// kind and commit.
const NO_VERDICT: &str = "no_verdict";

/// The closing line the harness client puts on every error text it builds
/// (`harness/src/fiber/hub.rs`): a turn it ended with no verdict.
const NO_VERDICT_LINE: &str = "The run ended without a verdict";

/// Whether a failed job's final text is the harness client's own error,
/// ending in [`NO_VERDICT_LINE`], not a model's answer.
fn ended_without_verdict(text: &str) -> bool {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| line.trim().trim_end_matches('.') == NO_VERDICT_LINE)
}

/// Whether `rule` is one of those that share one retry: a job that did not
/// finish, by ending its turn early, by being cut short, or by a reviewer's
/// turn the harness ended with no verdict.
fn unfinished(rule: &str) -> bool {
    rule == NO_RESULT || rule == CUT || rule == NO_VERDICT
}

/// The rule of a retry of a lane's resumed job that the harness refused after
/// it started: the session was deleted or expired, so the retry starts a new
/// one (`docs/design/pipeline.md`, section 4).
const SESSION_REFUSED: &str = "session_refused";

/// Whether a failed job's final text is a harness refusing to resume a
/// session it does not hold.
fn session_refused(text: &str) -> bool {
    // Claude's wording; Fiber's hub refusing to subscribe to a session it
    // does not hold, or refusing the `model` switch a resumed session is
    // sent before its prompt (t-1165); Grok Build's, which a run stopped
    // before grok saved its session meets too.
    text.contains("No conversation found")
        || text.contains("No session found with ID")
        || text.contains("hub rejected subscribe")
        || text.contains("hub rejected model")
}

/// The `job.retried` rule of a job started again on the next entry of its
/// list after it failed on its provider's limit (`docs/design/models.md`,
/// section 3). It is counted apart from the one retry of the other rules,
/// and bounded by the list: each such failure marks a provider out.
const QUOTA: &str = "quota";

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

/// The ticket revision the latest start of `job` in `rows` records, `1` on
/// a start from before it was recorded; `None` when no start is recorded.
fn started_at(rows: &[crate::store::EventRow], job: JobId) -> Option<i64> {
    rows.iter()
        .rev()
        .filter_map(crate::store::event_read::lenient_one)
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
        .filter_map(crate::store::event_read::lenient_one)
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
        "plan" => Brief::Plan,
        // A plan verify runs on another family than the planner's: it
        // resumes no author's session.
        "plan-verify" => return None,
        _ => Brief::Fix,
    };
    pipeline
        .nodes
        .iter()
        .find(|node| node.kind == NodeType::Job(brief))
        .or_else(|| pipeline.author_node(name))
        // A group's check has no `repair` node; a repair an older record
        // holds for it was the built-in one, on the author's session.
        .or_else(|| match brief {
            Brief::Repair => Pipeline::default_pipeline().node("repair"),
            _ => None,
        })
}

/// Which session a job runs in (`docs/design/pipeline.md`, section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
enum LanePlan {
    /// A session that ends with the job: a review, a `fresh` node, or a
    /// verify that does not resume its reviewer, and why not.
    Fresh(Option<&'static str>),
    /// A new author session, and why the old one could not be resumed;
    /// `None` for the lane's first.
    New(Option<&'static str>),
    /// The lane's author session, or for a verify the session of the
    /// reviewer whose findings it judges (`verify_resume`), resumed from
    /// the job whose handle this is.
    Resume(String),
}

impl LanePlan {
    /// As `job.model_picked` records it.
    fn name(&self) -> &'static str {
        match self {
            LanePlan::Fresh(_) => "fresh",
            LanePlan::New(_) => "new",
            LanePlan::Resume(_) => "resumed",
        }
    }

    fn why(&self) -> Option<&'static str> {
        match self {
            LanePlan::New(why) | LanePlan::Fresh(why) => *why,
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
        "context" => "its last job filled its context",
        "gave_up" => "its last job gave up with nothing changed",
        "unfinished" => "its last job saved work with more left to do",
        "size" => {
            "it went past its harness's cache TTL with a transcript over `[jobs] \
             resume_max_tokens`"
        }
        _ => "the harness could not resume it",
    }
}

mod dispatch_stop;
use dispatch_stop::{Counted, reached_model};

#[cfg(test)]
mod tests;
