//! The steps of the common path and what running one can come to.
//!
//! Holds: `Step`, `Outcome`, `Wait`, `ParkReason`, `ParkReport`.
//!
//! Edit it for: A new park reason or wait. Additions only.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::values::github::PrWait;

/// The common path, in order. `Diagnose` runs only for a bug; `Fix` and
/// `Verify` repeat while findings stay open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Take the ticket; create or reuse its worktree and branch.
    Claim,
    /// The question pass: one cheap job that lists every question no doc
    /// answers. Runs on every ticket, after the claim.
    Questions,
    Diagnose,
    Build,
    /// The bare local check.
    Check,
    /// A `command` node's command, run as the check is
    /// (`docs/design/pipeline.md`, section 1).
    Command,
    /// A `park` node: the ticket waits on a role's unpark with the node's
    /// reason (`docs/design/pipeline.md`, section 1).
    Park,
    Push,
    OpenPr,
    WaitCi,
    /// Ask CI to rerun the failed jobs on the pushed commit: once per commit,
    /// off the common path.
    RerunCi,
    /// Merge main into the branch when GitHub reports the PR conflicts with
    /// it, at the CI wait or the merge step: off the common path, with no
    /// limit. A conflicting merge is sent to a fix job every time, unless an
    /// overlapping ticket ahead holds it (conductor-holes.md section 4).
    MergeMain,
    Review,
    Fix,
    /// The scoped verify of a fix.
    Verify,
    Merge,
    /// Close the ticket and list what it unblocks.
    AfterMerge,
    /// A `plan` node: the plan of the change, posted on the ticket
    /// (`docs/design/pipeline.md`, section 1).
    Plan,
    /// A `plan_verify` node: the plan read against the ticket and the docs,
    /// on a family other than the planner's.
    PlanVerify,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f)
    }
}

/// Why the conductor has nothing to do yet. A wait is not a park: the ticket
/// is fine and the same step is tried again later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// The PR read is not to be trusted yet.
    Pr(PrWait),
    /// The PR was not read, so its checks are unknown.
    PrNotRead,
    /// GitHub refused the merge, saying this; the PR is read again next pass.
    MergeRefused(String),
    /// At least one check is still running, and none has failed.
    ChecksPending,
    /// GitHub rate limited a call and asked for a wait longer than the adapter
    /// sleeps. Run the pass again after this long.
    RateLimited(std::time::Duration),
    /// `yardd` held the call and asked for this wait: every build slot is
    /// taken, or merges into the repo wait while its main is red. Not a
    /// GitHub outage. Names the limit that held it.
    Held(std::time::Duration, crate::values::port::HeldBy),
    /// The worker of the named host is not connected. Like a rate limit, it
    /// does not count toward `pass_failed`.
    HostDown(String),
    /// `[tools]` is set and the named host has no tools version yet: a job
    /// would start unpinned. Like `HostDown`, not a failure; a
    /// `yard tools deploy` ends it.
    NoTools(String),
    /// A job ended while every build slot on this host was taken. Its
    /// saved work and session continue when a slot is free, within bounds.
    BuildSlot(String),
    /// Another pass over the ticket holds its pass lock on this host.
    PassRunning,
    /// Its host's own work waits, so the ticket starts nothing more there:
    /// `yardd` moves it (parks.md section 3).
    Moving,
    /// The merge hold or overlap this pass read the ticket without a lane
    /// for has ended: its work starts once it is let into a free lane
    /// (worker.md section 6a).
    Lane,
    /// A shared-failure history comparison failed and will be retried.
    CiHistoryRead,
    /// CI was asked to rerun the failed jobs, and the PR still shows the
    /// attempt before; read the PR again later.
    Rerun,
    /// A failed Actions run has jobs still running, so it cannot be rerun
    /// yet; nothing was asked.
    FailedRunNotDone,
    /// No entry of the step's model list may run, for the reasons given.
    NoModel(String),
    /// No entry of the `kind` list may run, and quota keeps at least one
    /// out: each provider out, with when it resets. The ticket holds
    /// `quota:<kind>` (`docs/design/models.md`, section 4).
    Quota(crate::values::runner::JobKind, Vec<String>),
    /// No entry of the `kind` list may run on this host, and a dispatch stop
    /// keeps at least one out: each stop's why. The ticket holds no lane,
    /// and `yard host resume` ends the stop (`docs/design/models.md`,
    /// amendment 2026-12-11).
    DispatchStopped(crate::values::runner::JobKind, Vec<String>),
    /// Main of the ticket's repo is red and what failed is main's: the
    /// head's failed checks all fail on main, or a check repair ended
    /// `BLOCKED main_red`. Holds the checks that fail on main. The ticket
    /// goes on once main is green (`docs/design/order.md`, section 4).
    MainRed(String),
    /// The ticket carries a merge hold: every step before the merge ran,
    /// and the merge waits until the hold is cleared. Holds who set it and
    /// why (`docs/design/move.md`, section 3).
    MergeHeld(String),
    /// The head's diff touches the repo's `second_review` paths, or changes
    /// what a required check does, and the review or approval it needs is
    /// not recorded: holds what it waits for. A merge wait, not a park
    /// (`docs/design/move.md`, "A second review for named paths").
    SecondReview(String),
    /// A host check the head's diff calls for has not passed on it yet:
    /// it waits for a build slot on its host (repos.md section 2,
    /// `host_checks`). A merge wait with no limit: a queue, not a fault.
    HostCheck {
        check: String,
        host: String,
        detail: String,
    },
    /// Open blocker tickets prevent the merge, but not the preceding work;
    /// with no pushed head, they stop the next job or step.
    /// The ticket gives its lane up until the blockers close.
    Blockers(String),
    /// Merging main conflicts in files an open ticket ahead also changes:
    /// no repair starts until it merges, closes or parks, or
    /// `overlap_wait_minutes` passes. Holds `waits for t-A (files)`. A merge
    /// wait with cause `overlap` that gives its lane up, not a park
    /// (conductor-holes.md section 4, "Overlap waits for the ticket ahead").
    Overlap(String),
    /// A ruling's merge of main found main already in the branch and the
    /// check passed on it, yet GitHub still reports the PR as conflicting:
    /// its read is stale, so the PR is read again, not parked on.
    StaleConflict,
    /// `yard review trust-on` ran after this pass read its events and before
    /// it posted `yard/review` or merged: it did neither, and the next pass
    /// reads afresh (identities.md, the amendment of 2026-12-06).
    Fenced,
    /// The diagnosis found the bug shows only on the named host's
    /// platform, and the ticket was marked for that host and moved there:
    /// this pass ends, and its build runs there (review-rounds.md, section
    /// 2c). Until that host's lane takes it, it waits under the
    /// `host:<name>` hold, as any marked ticket does. A CI failure only in
    /// the repo's `mac_checks` marks and moves the ticket the same way
    /// before its fix job (t-940).
    Marked(String),
}

/// Why the conductor left the common path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParkReason {
    /// A job failed, or returned output the step cannot use.
    JobFailed,
    /// Merging main into the branch conflicts.
    MergeConflict,
    /// A check failed on the pushed commit.
    CiFailed,
    /// No check started on the pushed commit within the repo's
    /// `ci_start_minutes`: GitHub never created the runs.
    CiMissing,
    /// The PR was closed without merging.
    PrClosed,
    /// Round 6 would start and no role has acknowledged the alert.
    RoundLimit,
    /// The question pass found questions; surveyor settles them.
    Questions,
    /// An `UNDECIDED` finding's proposed doc line changes what a user sees;
    /// surveyor settles it, and the merge waits.
    Surveyor,
    /// The PR's head is a commit the record never pushed and not an ancestor
    /// of the pushed commit: someone else pushed. Yard never force-pushes or
    /// adopts that commit; a role decides.
    HeadMoved,
    /// Passes in a row ended in an error; `yardd` parked the ticket.
    PassFailed,
    /// GitHub refused the merge `limits.merge_refusals` times.
    MergeRefused,
    /// The last `limits.no_progress` events of the record are the same
    /// event: a step that runs and changes nothing.
    NoProgress,
    /// A build left no changed files and its head did not advance from its
    /// starting head; an older job without a baseline left no commit main lacks.
    NothingBuilt,
    /// A finding the last two verifies in a row left open: a third fix on the
    /// same brief will not close it, so a role decides.
    FindingStuck,
    /// The ticket's `branch` is not on the remote: its work cannot be
    /// started from it, and is never started afresh instead.
    BranchMissing,
    /// The owner pressed Stop on the console: the ticket's job was
    /// cancelled and a role decides what follows.
    Stopped,
    /// Written by `yard import github` (move.md section 3): a role says what
    /// the ticket waits on, or that it is ready, before it starts.
    Imported,
    /// The job said the host or a tool stopped it, not the change
    /// (`docs/design/parks.md`, section 2). No fix round, no check.
    Environment,
    /// The job said a permission guard refused a command it needs.
    Denied,
    /// `yard host forget` gave up the host the ticket was placed on: its
    /// worktree went with the host, not with the change.
    HostLost,
    /// The push would change a file under `.github/workflows/`, which no
    /// lane or conductor token may push: a role holding the `workflows`
    /// grant pushes it with its own token (`docs/design/identities.md`,
    /// section 5).
    WorkflowEdit,
    /// An open finding's cause is `spec_gap`: the ticket or a design
    /// document does not settle what is right, so no fix runs until the
    /// filer rules with `yard unpark --ruling`.
    SpecGap,
    /// The diagnosis found no cause: a bug builds only on a confirmed one,
    /// so a role gives it with `yard unpark --ruling`, runs the diagnosis
    /// once more on a larger model with `yard diagnose again`, or closes
    /// the ticket (`docs/design/review-rounds.md`, section 2b).
    CauseNotFound,
    /// The bug reproduces only where the local check does not run, and no
    /// CI job on the pull request proves the fix there: the diagnosis named
    /// none, or the named one did not succeed on the head. A role names
    /// one with `yard unpark --ci-job`, waives the proof with
    /// `--waive-proof`, or closes the ticket
    /// (`docs/design/review-rounds.md`, section 2c).
    NoCiJob,
    /// An author job ended `question`: it cannot go on without an answer no
    /// doc gives. The role its `kind` names answers with `yard answer`
    /// (`docs/design/pipeline.md`, section 2).
    Question,
    /// The last node the ticket did is not in its pipeline as config now
    /// gives it: a role puts it at a node with `yard ticket place`
    /// (`docs/design/pipeline.md`, "How the position is derived").
    PipelineChanged,
    /// No entry of a step's list is left on the ticket's host: every one
    /// was passed over for a harness the host refuses or the ticket's
    /// `not-harness` marks. Time does not cure it, so the pass parks
    /// instead of waiting (`docs/design/models.md`, M6). A `host:` mark to
    /// a host that fits, or a config change after which the host fits,
    /// ends it at the dispatcher's next tick.
    HostFit,
    /// Yard could not mark the draft PR ready after its last review round:
    /// GitHub refused (403, 404, 422), or an error that may clear failed
    /// again after one retry. `seen` holds GitHub's status and message; the
    /// repo's tools role mends the App's access (move.md, "Draft pull
    /// requests").
    ReadyFailed,
    /// The dispatcher took the ticket's lane for the fix of its repo's red
    /// main while it waited on CI with no job running (ci-throughput.md,
    /// section 6). It keeps its claim, and the dispatcher unparks it when a
    /// lane frees on its host or the fix merges or closes.
    Evicted,
    /// The repo's `pr_title` or `commit_message` names `{issue}` and the
    /// ticket has no linked issue (repos.md section 2, D-655-1): at the PR
    /// step or the merge, before anything is written. A role gives the
    /// ticket an issue or changes the key, then unparks.
    NoIssue,
    /// GitHub refused the App's merge of a PR that changes a file under
    /// `.github/workflows/` (403: the App lacks `workflows`, which it is
    /// never given), after every other gate passed. The coordinator merges
    /// it by hand with the head pinned, then unparks; the unpark runs the
    /// merge pass again, which finds it merged (parks.md section 2, t-909).
    MergeWorkflow,
    /// The built branch holds more than twice the repo's `split_lines`, at
    /// the PR step before the PR opens (pipeline.md, "Splitting a big
    /// ticket"). The park's taker splits the ticket, or rules with `yard
    /// unpark --ruling` that it stays whole, and the PR goes on.
    TooBig,
    /// A `plan_review` park node of the pipeline, after `plan_verify`: a
    /// planned stop, not a failure (pipeline.md, "Planning"). `seen` holds
    /// the plan as posted and `plan_verify`'s last result. The repo's role
    /// accepts with a plain `yard unpark`, rules with `--ruling`, splits
    /// with `yard ticket close --split`, or replans with `yard ticket
    /// place <t> plan --decision <D>`.
    PlanReview,
}

impl ParkReason {
    /// Every reason, in declaration order. The test
    /// `every_park_reason_is_listed` (store/lessons.rs) fails when a new one is left out.
    pub const ALL: [ParkReason; 33] = [
        ParkReason::JobFailed,
        ParkReason::MergeConflict,
        ParkReason::CiFailed,
        ParkReason::CiMissing,
        ParkReason::PrClosed,
        ParkReason::RoundLimit,
        ParkReason::Questions,
        ParkReason::Surveyor,
        ParkReason::HeadMoved,
        ParkReason::PassFailed,
        ParkReason::MergeRefused,
        ParkReason::NoProgress,
        ParkReason::NothingBuilt,
        ParkReason::FindingStuck,
        ParkReason::BranchMissing,
        ParkReason::Stopped,
        ParkReason::Imported,
        ParkReason::Environment,
        ParkReason::Denied,
        ParkReason::HostLost,
        ParkReason::WorkflowEdit,
        ParkReason::SpecGap,
        ParkReason::CauseNotFound,
        ParkReason::NoCiJob,
        ParkReason::Question,
        ParkReason::PipelineChanged,
        ParkReason::HostFit,
        ParkReason::ReadyFailed,
        ParkReason::Evicted,
        ParkReason::NoIssue,
        ParkReason::MergeWorkflow,
        ParkReason::TooBig,
        ParkReason::PlanReview,
    ];

    /// Unparking it means a role ruled: `yard unpark` refuses to release it
    /// without `--ruling` (review-rounds.md, section 1g). `yard diagnose
    /// again` releases a `cause_not_found` park with no ruling, once.
    pub fn needs_ruling(self) -> bool {
        matches!(
            self,
            ParkReason::SpecGap
                | ParkReason::CauseNotFound
                | ParkReason::NoCiJob
                | ParkReason::TooBig
        )
    }
}

/// The short report the conductor writes when it stops a ticket: the step,
/// what it saw, and where the logs are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkReport {
    pub step: Step,
    pub reason: ParkReason,
    pub seen: String,
    pub logs: Vec<String>,
}

/// Pure hint assembly on a passive park report.
pub trait ParkReportHints {
    fn with_hints(self, hints: &[crate::values::environment_hint::EnvironmentHint]) -> ParkReport;
}

impl ParkReportHints for ParkReport {
    /// Add matching hints in input order, each text once. Match the original
    /// `seen`, before adding any hint; call once on a newly built report.
    fn with_hints(
        mut self,
        hints: &[crate::values::environment_hint::EnvironmentHint],
    ) -> ParkReport {
        let mut added: Vec<&str> = Vec::new();
        for hint in crate::values::environment_hint::environment_hints(hints, &self.seen) {
            if !added.contains(&hint) {
                added.push(hint);
            }
        }
        for hint in added {
            self.seen = format!("{}\n{hint}", self.seen);
        }
        self
    }
}

/// What running a step, or a whole pass of the conductor, comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The step finished and its event is in the record. For a whole pass:
    /// the ticket is merged and closed.
    Done,
    /// Nothing to do until something outside changes; run again later.
    Wait { step: Step, on: Wait },
    /// The ticket left the common path. The report is in the record.
    Park(ParkReport),
}

impl Outcome {
    /// The word recorded as a run's outcome.
    pub fn name(&self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Wait { .. } => "wait",
            Outcome::Park(_) => "park",
        }
    }
}
