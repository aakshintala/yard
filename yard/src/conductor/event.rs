//! The conductor's events: the names it appends to a ticket's record and the
//! payload each carries. `docs/contracts.md` lists them; keep the two in step.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::evidence::Note as EvidenceNote;
use super::measure::Full;
use super::step::ParkReport;
use crate::ports::git::Worktree;
use crate::ports::github::RunAttempt;
use crate::ports::job_runner::{Description, Diagnosis, JobKind};
use crate::store::{Cause, Causes, EventRow, ReviewKind};
use crate::types::{CommitSha, FindingId, IssueNumber, JobId, PrNumber, ReviewId, TicketId, Tier};

/// A step that finishes appends `<step>.done`. A name this build does not know
/// reads as [`Event::Other`], which the fold skips but for the no-progress
/// rule, so other modules can add events to a ticket's record without breaking
/// the conductor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "payload")]
pub enum Event {
    #[serde(rename = "claim.done")]
    Claimed { holder: String, worktree: Worktree },
    /// The question pass ran; `questions` are the ones no doc answers. Empty
    /// passes straight through; otherwise the ticket parks until
    /// `questions.answered`. `description` is the pass's `DESCRIPTION:`
    /// line: a missing part sends the filer one note and parks nothing.
    /// `warning` says why a missing or malformed line was read as `ok`.
    #[serde(rename = "questions.done")]
    QuestionsAsked {
        job: JobId,
        questions: Vec<String>,
        #[serde(default)]
        description: Description,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
        /// The `job` node this was the result of. Absent in records from
        /// before job nodes were named, and when it is the default
        /// pipeline's node of its brief, which is what a record with none
        /// reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// Surveyor settled the question pass's questions.
    #[serde(rename = "questions.answered")]
    QuestionsAnswered { by: String },
    /// A role answered the question an author job ended with (a `question`
    /// park). The node that asked runs again, or `then`, an earlier job node
    /// of the ticket's pipeline, when the answer names one
    /// (`docs/design/pipeline.md`, section 2).
    #[serde(rename = "question.answered")]
    QuestionAnswered {
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        then: Option<String>,
    },
    /// The diagnosis ran; `report` is where its text is. `verdict` and its
    /// fields are absent on a record from before verdicts, which reads as
    /// a confirmed cause (`docs/design/review-rounds.md`, section 2a).
    #[serde(rename = "diagnose.done")]
    Diagnosed {
        job: JobId,
        report: String,
        #[serde(flatten)]
        verdict: Option<Diagnosis>,
        /// The `job` node this was the result of. Absent in records from
        /// before job nodes were named, and when it is the default
        /// pipeline's node of its brief, which is what a record with none
        /// reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// A role ran the diagnosis once more on the `diagnose` step's `deep`
    /// list, after a cause not found (`yard diagnose again`). Once per
    /// ticket.
    #[serde(rename = "diagnose.again")]
    DiagnoseAgain { by: String },
    /// A role ruled on a `cause_not_found` park that more evidence is
    /// needed (`yard ticket capture`): `capture` is the ticket filed for the
    /// change that collects it. The ticket waits on a `sighting` hold, then
    /// diagnoses again on the ordinary list (`docs/design/move.md`, 4a).
    #[serde(rename = "capture.filed")]
    CaptureFiled { capture: TicketId, by: String },
    /// A ticket closed `quiet` was opened again by a sighting on its issue:
    /// the close and its after-merge steps stand no more, and the ticket
    /// diagnoses again (`docs/design/move.md`, 4a).
    #[serde(rename = "ticket.reopened")]
    TicketReopened { by: String },
    /// The issue of a ticket `ticket.reopened` opened was reopened on GitHub.
    #[serde(rename = "issue.reopened")]
    IssueReopened { issue: IssueNumber },
    #[serde(rename = "build.done")]
    Built {
        job: JobId,
        commit: CommitSha,
        /// The `job` node this was the result of. Absent in records from
        /// before job nodes were named, and when it is the default
        /// pipeline's node of its brief, which is what a record with none
        /// reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// The local check passed on `commit`, the worktree's head when the
    /// check started; the head did not move while it ran.
    /// With `receipt`, no check ran: the receipt that check `job` left on
    /// the same tree answered it (pipeline.md section 5).
    #[serde(rename = "check.done")]
    Checked {
        job: JobId,
        commit: CommitSha,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<JobId>,
    },
    /// Check job `job` on `commit` failed on file size alone (t-702): yard
    /// runs its own raise of the ceilings next, in this pass. The event
    /// records the check job's end before the raise starts, so the raise is
    /// a job of its own. Nothing in the position changes: the raise's
    /// `check.ceilings_raised`, or the normal failed-check path, follows.
    #[serde(rename = "check.file_size_only")]
    CheckFileSizeOnly { job: JobId, commit: CommitSha },
    /// The local check on `from` failed on file size alone, within the
    /// 3,000-line stop, and yard raised the ceilings itself (t-702,
    /// `docs/design/pipeline.md` section 5): job `job` ran
    /// `yard/scripts/file-size-raise.sh`, which raised each grown file's
    /// entry under a new reason line and ran `file-size.sh` again, passing.
    /// The conductor committed the raise as `commit`, the head from here on.
    /// It is not a passed check: the failed check does not show the rest of
    /// it passed, so the check runs on `commit` in full.
    #[serde(rename = "check.ceilings_raised")]
    CeilingsRaised {
        job: JobId,
        from: CommitSha,
        commit: CommitSha,
    },
    /// The local check on `commit` failed in a way the lane can repair: a
    /// failed test the base does not share, or no test named. `tests` are the
    /// failed tests, `log` the check's full output. `running`: for a check
    /// killed at `check_timeout_secs`, the tests still running at the kill;
    /// absent for one that ended on its own. The job that made `commit` runs
    /// again next, once, to repair it.
    #[serde(rename = "check.failed")]
    CheckFailed {
        job: JobId,
        commit: CommitSha,
        tests: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        running: Option<Vec<String>>,
        log: String,
    },
    /// The `command` node `node` passed on `commit`: its command exited 0
    /// and left the worktree as it found it. With `receipt`, nothing ran:
    /// the receipt command `job` left on the same tree answered it
    /// (`docs/design/pipeline.md`, sections 1 and 5).
    #[serde(rename = "command.done")]
    CommandPassed {
        job: JobId,
        commit: CommitSha,
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<JobId>,
    },
    /// The `command` node `node` failed on `commit`: its command exited
    /// other than 0, or changed or added `files` in the worktree. `log` is
    /// its output. The node's `fail` edge leads to the repair, which is
    /// sent the log as a failed check's.
    #[serde(rename = "command.failed")]
    CommandFailed {
        job: JobId,
        commit: CommitSha,
        node: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        log: String,
    },
    /// A role put the ticket at `node` of its pipeline (`yard ticket
    /// place`), under the decision `decision`: the walk starts there from
    /// now on. The merge guard still reads the head, so it makes no
    /// unreviewed head merge.
    #[serde(rename = "ticket.placed")]
    TicketPlaced {
        node: String,
        by: String,
        decision: String,
    },
    /// The check `job` on `commit` was lost: its supervisor ended with no
    /// exit, as when the service stops. The check runs again on `commit`, up
    /// to [`LOST_CHECKS`] times since the last `unparked`.
    ///
    /// `token_lost`: the check failed, but ran with a lane token its runner
    /// lost in a restart, so it had no base run. It runs again once as a new
    /// job with a fresh token, and does not count toward [`LOST_CHECKS`]
    /// (D-497-1).
    ///
    /// [`LOST_CHECKS`]: super::position::LOST_CHECKS
    #[serde(rename = "check.lost")]
    CheckLost {
        job: JobId,
        commit: CommitSha,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        token_lost: bool,
    },
    /// The repair job `job` made `commit`, the head from here on, not yet
    /// checked.
    #[serde(rename = "check.repaired")]
    CheckRepaired {
        job: JobId,
        commit: CommitSha,
        /// The `job` node this was the result of. Absent in records from
        /// before job nodes were named, and when it is the default
        /// pipeline's node of its brief, which is what a record with none
        /// reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// The repair job `job` sent back to repair the failed local check on
    /// `commit` left the head where it was. The check runs again on
    /// `commit` before anything parks: a pass goes on, and a failure parks
    /// `job_failed` with no second repair (parks.md section 3a).
    #[serde(rename = "check.unchanged")]
    CheckUnchanged { job: JobId, commit: CommitSha },
    /// The job sent back to repair the failed local check on `commit` ended
    /// `STATUS: BLOCKED main_red: <what>` while main was red: the failure is
    /// main's. The repair is not spent and no round counts; once main is
    /// green it is merged into the branch and the check runs again
    /// (`docs/design/order.md`, section 4).
    #[serde(rename = "check.main_red")]
    CheckMainRed {
        job: JobId,
        commit: CommitSha,
        what: String,
    },
    /// Before the check or the push, the worktree's head was `commit`, not
    /// the head the record gives: someone committed there by hand. `commit`
    /// is the head from here on, not yet checked.
    #[serde(rename = "worktree.moved")]
    WorktreeMoved { commit: CommitSha },
    /// The worktree recorded at `from` was not on this host under its
    /// roots, so the runner made `worktree` from the ticket's pushed branch
    /// or its saved head, at `commit` (worker.md section 7). Later steps use
    /// `worktree`.
    #[serde(rename = "worktree.rerooted")]
    WorktreeRerooted {
        from: std::path::PathBuf,
        worktree: Worktree,
        commit: CommitSha,
    },
    #[serde(rename = "push.done")]
    Pushed { commit: CommitSha },
    /// The push step rebuilt `replaced`, a head that rewrote `remote`, the
    /// head this ticket last pushed, as `commit`: `replaced`'s tree, message
    /// and author on top of `remote` (parks.md, "A rewritten pushed head").
    /// `push.done` for `commit` follows.
    #[serde(rename = "push.rebuilt")]
    PushRebuilt {
        replaced: CommitSha,
        remote: CommitSha,
        commit: CommitSha,
    },
    /// `by` adopted `commit`, a head pushed by hand after a `head_moved`
    /// park, with `note` saying why. `commit` is the PR's head on GitHub and
    /// descends from `from`, the last commit the record pushed, unless
    /// `rewritten`: then `yard adopt --rewritten` took a head that does not,
    /// and `abandoned` is `from`, the commit the rewrite left behind. It is
    /// the pushed head from here on, made by no job: the local check, the CI
    /// wait and the first review run on it again.
    #[serde(rename = "head.adopted")]
    HeadAdopted {
        from: CommitSha,
        commit: CommitSha,
        by: String,
        note: String,
        #[serde(default)]
        rewritten: bool,
        #[serde(default)]
        abandoned: Option<CommitSha>,
    },
    #[serde(rename = "open_pr.done")]
    PrOpened { pr: PrNumber },
    /// Yard marked the draft PR `pr` ready after its last review round.
    /// From here on its heads wait for `required_checks`, not
    /// `draft_checks`, a later push included.
    #[serde(rename = "pr.ready")]
    PrMarkedReady { pr: PrNumber },
    /// Marking `pr` ready failed on an error that may clear (a 5xx, a
    /// timeout, a rate limit), saying `message`. The next pass tries once
    /// more; a second failure parks `ready_failed`.
    #[serde(rename = "pr.ready_retry")]
    PrReadyRetry { pr: PrNumber, message: String },
    #[serde(rename = "wait_ci.done")]
    CiPassed { commit: CommitSha },
    /// GitHub accepted a rerun of the failed jobs on `commit`. `runs` are
    /// the Actions runs rerun and the attempt each is to show; `tests` are
    /// the failed tests the first attempt's logs named; `checks` are the
    /// failed checks it was asked for, so a brake that stops the ticket
    /// before the next read of CI can name them (t-847).
    #[serde(rename = "wait_ci.rerun")]
    RerunRequested {
        commit: CommitSha,
        tests: Vec<String>,
        #[serde(default)]
        checks: Vec<String>,
        #[serde(default)]
        runs: Vec<RunAttempt>,
    },
    /// CI failed on `commit` and the failure stood after wait_ci's rerun,
    /// its merge of main and its repair: `checks` are the failed checks
    /// main's own red does not name, the new failures a `fix_ci` job gets.
    /// `rerun_failed` says the flake rerun a `fix_ci` round asked failed too
    /// (`docs/design/ci-throughput.md`, section 3).
    #[serde(rename = "wait_ci.failed")]
    CiFailed {
        commit: CommitSha,
        checks: Vec<String>,
        #[serde(default)]
        rerun_failed: bool,
        /// For a repo with `ci_verdict`: each failing test the verdict did
        /// not forgive, by full identity.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        new: Vec<String>,
    },
    /// The `fix_ci` job `job` ended `blocked` with kind `flake` on `commit`,
    /// saying `what`: it could not make the failure happen locally and the
    /// log shows no cause in the change. Yard reruns the failed jobs once
    /// more; the round counts.
    #[serde(rename = "fix_ci.flake")]
    FlakeSuspected {
        job: JobId,
        commit: CommitSha,
        what: String,
    },
    /// Yard is about to ask GitHub to rerun the failed jobs on `commit` for
    /// a suspected flake (`declined` false), or GitHub answered it did not
    /// take the request (`declined` true). Written before the request, so a
    /// stop between GitHub taking it and `wait_ci.rerun` landing is seen on
    /// replay and the request is not sent twice.
    #[serde(rename = "fix_ci.rerun_asked")]
    FlakeRerunAsked {
        commit: CommitSha,
        #[serde(default)]
        declined: bool,
    },
    /// The `fix_ci` job `job` ended `blocked` with `kind` (any but
    /// `flake`): the ticket parks for its taker, and the round counts.
    #[serde(rename = "fix_ci.blocked")]
    FixCiBlocked { job: JobId, kind: String },
    /// Checks on `commit` failed after their rerun, or with no rerun, and
    /// the failure is not main's: yardd sends one CI fix round itself
    /// (repos.md, `rerun_failed_checks`). `checks` failed with an Actions
    /// log, `no_log` failed with none, `tests` are the failed tests the logs
    /// named, and `refused` is GitHub's reason when it refused the rerun.
    #[serde(rename = "ci_fix.sent")]
    CiFixSent {
        commit: CommitSha,
        checks: Vec<String>,
        tests: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        no_log: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refused: Option<String>,
    },
    /// Checks on `commit` failed and yardd sent no round for it (it parks
    /// `ci_failed`, or a brake stopped the round); `tests` are the failed
    /// tests the logs named. Only evidence for the shared-failure rule of
    /// other tickets: it changes nothing in the fold.
    #[serde(rename = "ci_failed.seen")]
    CiFailedSeen {
        commit: CommitSha,
        tests: Vec<String>,
    },
    /// The PR conflicted with main at the CI wait or the merge step, and
    /// merging main into the branch made `commit`, the new head.
    #[serde(rename = "wait_ci.merged_main")]
    MainMerged { commit: CommitSha },
    /// Merging `main` into the branch conflicted in `files` at the CI wait,
    /// the merge step or before a rerun. The merge is left in progress in
    /// the worktree and a fix job is sent to finish it, unless an open
    /// ticket ahead overlaps it: then [`Event::MergeOverlapWait`] instead.
    #[serde(rename = "merge.repair_started")]
    MergeRepairStarted {
        main: CommitSha,
        files: Vec<String>,
        /// The ticket's newest job when the repair started: only a fix job
        /// after it belongs to this repair, so an earlier attempt on the
        /// same main, parked and unparked, is not adopted.
        #[serde(default)]
        after_job: Option<JobId>,
    },
    /// Merging main conflicted in `files`, which the repo's `generated` does
    /// not match and which the pushed head of `behind`, an open ticket ahead
    /// of this one, also changes against main. No repair starts: the ticket
    /// waits for `behind` to merge, close or park, or for `[repos.<name>]
    /// overlap_wait_minutes` (conductor-holes.md section 4, "Overlap waits
    /// for the ticket ahead"). Which ticket is ahead is decided here, once.
    #[serde(rename = "merge.overlap_wait")]
    MergeOverlapWait {
        behind: TicketId,
        files: Vec<String>,
    },
    /// The last `merge.overlap_wait` ended, for `reason`: the merge of main
    /// that follows repairs as any conflict does.
    #[serde(rename = "merge.overlap_done")]
    MergeOverlapDone { reason: OverlapDone },
    /// The fix job `job` finished the merge of `main`: `commit`, a merge
    /// commit of the head before and `main` with no marker left in `files`,
    /// is the new head. The reviews before it still count: the review of
    /// the resolution `merge.resolved` asks for reads what the job wrote.
    #[serde(rename = "merge.repaired")]
    MergeRepaired {
        job: JobId,
        commit: CommitSha,
        main: CommitSha,
        files: Vec<String>,
    },
    /// `commit`, a merge of main, is not the merge git makes of its two
    /// parents: the merge conflicted in `conflicted`, and the merge commit's
    /// content differs from git's own merge in `differs`. `added` and
    /// `dropped` count the lines its remerge diff adds and removes, conflict
    /// markers and `merge_uncounted` files left out. With `full` unset, one
    /// review of the resolution runs before the merge step; set, it names
    /// the measure past which the code and behaviour reviews run again in
    /// its place.
    ///
    /// `merge_commit` is set when the head `commit` is not the merge itself
    /// (t-802): the repair job committed after its merge. `conflicted` and
    /// `differs` read the merge commit, and the counts add the diff from it
    /// to the head. Unset, `commit` is the merge.
    #[serde(rename = "merge.resolved")]
    MergeResolved {
        commit: CommitSha,
        conflicted: Vec<String>,
        differs: Vec<String>,
        #[serde(default)]
        added: u32,
        #[serde(default)]
        dropped: u32,
        #[serde(default)]
        full: Option<Full>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_commit: Option<CommitSha>,
        /// The job's commits after the merge, oldest first, so the PR note
        /// names them; empty when `commit` is the merge. Not yard's renumber
        /// commit, which `migration.renumbered` names.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        follow_ups: Vec<CommitSha>,
    },
    /// Yard renumbered the branch's migration `from` to `to`, both entry
    /// names in the repo's `migrations` directory, in `commit`: the merge of
    /// main recorded with it, amended, or, when the repair job committed
    /// after its merge, a commit of yard's on top of the job's (t-802).
    /// `from` took a version main's newest migration has or sorts after.
    /// `files` are the files whose references to it were updated. The
    /// reviews before it still count: only the version changed.
    #[serde(rename = "migration.renumbered")]
    MigrationRenumbered {
        commit: CommitSha,
        from: String,
        to: String,
        files: Vec<String>,
    },
    /// CI failed on the pushed head and main had commits the branch lacked,
    /// so main was merged before any rerun was asked, or a repair blocked by
    /// a red main (`check.main_red`) waited for main to be green and main
    /// was merged: `commit` is the new head. Unlike [`Event::MainMerged`] it keeps the lane's last build or
    /// fix as the head's job, with a check repair of its own.
    #[serde(rename = "wait_ci.merged_main_before_rerun")]
    MainMergedBeforeRerun { commit: CommitSha },
    /// `test` failed on `commit` and passed when rerun: in CI (`source`
    /// `ci`, `host` `ci`) or in the local check on the worker `host`
    /// (`source` `local`). A sighting written before these two fields was
    /// CI's.
    #[serde(rename = "flake.seen")]
    FlakeSeen {
        test: String,
        commit: CommitSha,
        #[serde(default = "ci")]
        host: String,
        #[serde(default = "ci")]
        source: String,
        /// The local check job that showed it, so a pass that reads the same
        /// job's result again does not count it twice, and one that reads
        /// another job's counts it. Absent for CI's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<JobId>,
    },
    /// A flake ticket was filed for `test`: it was seen a second time.
    #[serde(rename = "flake.filed")]
    FlakeFiled { test: String, ticket: TicketId },
    /// A host ticket was filed for `test`: it failed the local check on the
    /// branch and on the base while CI on the base was green.
    #[serde(rename = "host.filed")]
    HostFiled { test: String, ticket: TicketId },
    /// A ticket was filed for `finding`: a verify found it is about behaviour
    /// this change did not introduce, so it closed here.
    #[serde(rename = "finding.filed")]
    FindingFiled {
        finding: FindingId,
        ticket: TicketId,
    },
    /// `finding` closed as deferred, filed as the follow-up `ticket`: its
    /// ticket fixes a red main and the finding did not say the change
    /// leaves main red (order.md, Amendment 2026-12-12).
    #[serde(rename = "finding.deferred")]
    FindingDeferred {
        finding: FindingId,
        ticket: TicketId,
    },
    /// A ticket was filed for `text`: a verify saw a defect in code the fix
    /// did not touch. Filed once per text across every record.
    #[serde(rename = "sighting.filed")]
    SightingFiled { text: String, ticket: TicketId },
    #[serde(rename = "review.done")]
    Reviewed {
        job: JobId,
        review: ReviewId,
        commit: CommitSha,
        findings: Vec<FindingId>,
        /// Absent in records from before the behaviour review: `code`.
        #[serde(default)]
        kind: ReviewKind,
        /// One cause per entry of `findings`, in the same order. Absent in
        /// records from before finding causes.
        #[serde(default)]
        causes: Vec<Cause>,
        /// The `review` node this was the job of. Absent in records from
        /// before pipelines, and read as the default pipeline's node of
        /// `kind`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// A fix job ended. `commit` is the new head, or the head before when
    /// the fix changed no file (it refuted every finding). `report` is where
    /// the fix job's final text is: the verify is given it. `findings` are the
    /// ones the fix was sent; a later check repair is sent the same, though a
    /// verify has closed them since. Absent in older records: the open ones.
    /// `unclaimed` are those of `findings` the report shows no
    /// `F-<id>: FIXED` line for: the verify is shown them first. Nothing
    /// parks on them. `evidence_notes` name each `EVIDENCE` block the report
    /// gave that was not kept as given: the verify is shown each beside its
    /// finding.
    #[serde(rename = "fix.done")]
    Fixed {
        job: JobId,
        commit: CommitSha,
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<FindingId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unclaimed: Vec<FindingId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        evidence_notes: Vec<EvidenceNote>,
        /// The fix's claim on each finding it named in its form's `claims`:
        /// `fixed`, `not_a_defect` or `cannot`, and its line. Absent on a
        /// record from before forms, whose claims are lines in `report`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        claims: Vec<(FindingId, String)>,
        /// The `job` node this was the result of. Absent in records from
        /// before job nodes were named, and when it is the default
        /// pipeline's node of its brief, which is what a record with none
        /// reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// A fix job's `EVIDENCE` block for `finding`: what it measured or
    /// found, at most 20 lines. Appended with the job's `fix.done`, whether
    /// or not it made a commit; the latest per finding goes in the PR body
    /// and beside the finding in the verify brief.
    #[serde(rename = "finding.evidence")]
    FindingEvidence {
        job: JobId,
        finding: FindingId,
        text: String,
    },
    /// A sign the pipeline is going round in a circle, recorded for a reader
    /// and read by no step. `smell` `why_not_quoted` (t-292): fix job `job`
    /// answered `finding`, which a verify kept open with the reason `why`,
    /// as not fixed or already fixed, with the claim line `line`, which
    /// quotes none of `why` (D-292-1). Appended with the job's `fix.done`.
    #[serde(rename = "pipeline.smell")]
    PipelineSmell {
        job: JobId,
        finding: FindingId,
        smell: String,
        line: String,
        why: String,
    },
    #[serde(rename = "verify.done")]
    Verified {
        job: JobId,
        commit: CommitSha,
        open: Vec<FindingId>,
        /// Of `open`, the `UNDECIDED` findings held for surveyor.
        #[serde(default)]
        surveyor: Vec<FindingId>,
        /// Each cause this verify set: those it changed, `older` for each
        /// pre-existing finding and `regression` for each it added. Absent
        /// when it set none.
        #[serde(default, skip_serializing_if = "Causes::is_empty")]
        causes: Causes,
        /// The host reading the verify's runner took when the verify gave a
        /// finding the cause `environment`; the `environment` park shows it.
        /// Absent otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<String>,
        /// Of `open`, the findings the verify kept open with no line quoted
        /// from `commit` that still shows them (D-203-1). The first verify of
        /// a fix that has one is not counted toward `finding_stuck`: the
        /// verify runs again. Absent when none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unquoted: Vec<FindingId>,
        /// Of `open`, each finding the verify gave the cause `environment`,
        /// with the command that failed and its last error line; the
        /// `environment` park shows it (t-819). Absent when none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<(FindingId, String)>,
        /// Of `open`, the findings the verify gave the cause `environment`
        /// with no failed command: the cause was dropped, so each keeps its
        /// earlier cause and goes to a fix, and this verify does not count
        /// it toward `finding_stuck` (D-819-1). Absent when none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refused: Vec<FindingId>,
        /// The `review` node whose findings this verify judged. Absent in
        /// records from before pipelines, and read as the default
        /// pipeline's first review node.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
        /// What the verify's form gave that was ignored: a `titles` key that
        /// names no pre-existing finding and no `elsewhere` string, and a
        /// pre-existing finding or `elsewhere` string not found on main as
        /// cited, with the `elsewhere` text, so no ticket was filed (t-506).
        /// Absent when nothing was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    /// A role settled open findings, held for surveyor or not; they are
    /// closed.
    #[serde(rename = "findings.settled")]
    FindingsSettled {
        findings: Vec<FindingId>,
        by: String,
        /// `disputed`: a settle closes a finding with no fix. Absent on
        /// records from before finding causes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<Cause>,
    },
    /// A role corrected the cause of open findings (`yard finding cause`,
    /// review-rounds.md section 1d): each takes `cause` from then on.
    /// `ruling` names the decision that holds the reason.
    #[serde(rename = "findings.cause_set")]
    FindingsCauseSet {
        findings: Vec<FindingId>,
        cause: Cause,
        by: String,
        ruling: String,
    },
    #[serde(rename = "merge.done")]
    Merged { pr: PrNumber, commit: CommitSha },
    /// GitHub refused to merge the PR at `commit` as it stands (405), saying
    /// `message`. `count` is how many refusals the record shows, this one
    /// included, since the last `merge_refused` park.
    #[serde(rename = "merge.refused")]
    MergeRefused {
        commit: CommitSha,
        message: String,
        count: u32,
    },
    /// The repo's `merge_check` failed at the merge step on `commit`, the
    /// pushed head merged with the base branch's `base` (`None` when the
    /// branch already held the base's head). `output` is the tail of its
    /// log, as a failed check's repair is given. A failed check on the merge
    /// with main: a `check.failed` or a park follows.
    #[serde(rename = "merge_check.failed")]
    MergeCheckFailed {
        commit: CommitSha,
        base: Option<CommitSha>,
        output: String,
    },
    /// Close the ticket with no merge: won't-do, duplicate, split, a cause
    /// that changed, an abandoned lane. Appended by whoever decides it; the
    /// conductor then runs the after-merge step with `reason` as the
    /// resolution.
    #[serde(rename = "close.requested")]
    CloseRequested { reason: String, by: String },
    /// After a close request, first sub-step: the PR is closed. Written when
    /// it was closed here, or found closed or merged already: the comment is
    /// posted only when this closes it.
    #[serde(rename = "after_merge.pr_closed")]
    PrClosed { pr: PrNumber },
    /// After merge, the resolution note is on the issue.
    #[serde(rename = "after_merge.noted")]
    ResolutionNoted { issue: IssueNumber },
    /// After merge, second sub-step: the issue is closed.
    #[serde(rename = "after_merge.issue_closed")]
    IssueClosed { issue: IssueNumber },
    /// After merge, third sub-step: the worktree and its build output are gone.
    #[serde(rename = "after_merge.worktree_removed")]
    WorktreeRemoved { path: std::path::PathBuf },
    /// After merge, before the branch's delete removes its wip ref: that ref
    /// held a save the pushed head lacks. Recorded with the ticket's note, so
    /// a retry after the delete still has the commit and notes nothing twice.
    #[serde(rename = "after_merge.save_unused")]
    SaveUnused { commit: CommitSha },
    /// After merge, the remote lane branch is gone.
    #[serde(rename = "after_merge.branch_deleted")]
    BranchDeleted { branch: String },
    #[serde(rename = "after_merge.done")]
    AfterMerge { unblocked: Vec<TicketId> },
    /// The conductor found the diff touches a deep path and raised the
    /// ticket's review tier to `to`, the first time the diff does. It holds
    /// for the rest of the ticket; the effective tier is the higher of the set
    /// tier and this raise.
    #[serde(rename = "tier.raised")]
    TierRaised { to: Tier, paths: Vec<String> },
    /// The conductor found the pushed head `head` touches the repo's
    /// `second_review` prefixes (`paths`) or files that change what a
    /// required check does (`check`): the merge waits for a review by a
    /// third model family or for the role's approval, and with `check` for
    /// the approval alone (move.md, "A second review for named paths").
    #[serde(rename = "second_review.due")]
    SecondReviewDue {
        head: CommitSha,
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        check: Vec<String>,
        /// The repo's `second_review.role` when the head was found due. An
        /// approval by another role does not stand in for the review.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        role: String,
    },
    /// `role` approved the head `head` for merge (`yard approve`). It counts
    /// only while `head` is the head being merged and `role` is the repo's
    /// `second_review.role`.
    #[serde(rename = "second_review.approved")]
    SecondReviewApproved { role: String, head: CommitSha },
    /// The `kind` job `job` failed without reaching a model, as `rule` shows,
    /// and the conductor starts it once more. `commit` is the head when it
    /// ran, absent before the build: one retry per kind and commit.
    #[serde(rename = "job.retried")]
    JobRetried {
        job: JobId,
        kind: JobKind,
        rule: String,
        #[serde(default)]
        commit: Option<CommitSha>,
    },
    /// The start of a job that picks no model (a check): `revision` is the
    /// ticket revision its brief was built from, read in the transaction that
    /// appends this.
    #[serde(rename = "job.started")]
    JobStarted { job: JobId, revision: i64 },
    /// The check `job` holds build slot `slot`, numbered from 1, and runs
    /// in that slot's checkout (repos.md section 3). Appended once the check
    /// has started, after its `job.started`.
    #[serde(rename = "check.started")]
    CheckStarted { job: JobId, slot: u32 },
    /// The entry the job `job` starts on, and each entry of its list passed
    /// over before it with why (`docs/design/models.md`, section 3): the
    /// job's start. `revision` is the ticket revision its brief was built
    /// from, read in the transaction that appends this; absent before it was
    /// recorded.
    #[serde(rename = "job.model_picked")]
    JobModelPicked {
        job: JobId,
        model: String,
        provider: String,
        #[serde(default)]
        skipped: Vec<Skipped>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<i64>,
        /// Every entry of the list the pick walked, effort left out: what
        /// `yard diagnose again` compares the `deep` list with. Absent from
        /// a record from before it was kept.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        list: Vec<Listed>,
        /// The session the job runs in (`docs/design/pipeline.md`, section
        /// 4): `resumed`, the lane's author session; `new`, a new author
        /// session; `fresh`, one that ends with the job. Absent from a
        /// record from before it was kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// Why a `continue` node started a new session: `first`, `model`,
        /// `harness`, `worktree`, `refused` or `reset`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// The role whose `yard unpark --model` pinned the step to this
        /// entry (models.md, section 3); absent for a pick over the list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chosen_by: Option<String>,
    },
    /// `yard job stop` stopped the job `job`, which had not ended: when it
    /// ends, failed or not, the conductor parks with `stopped` and no retry
    /// or check repair. Appended by `by`, not the conductor, with `why` and
    /// what the worktree held just before the stop: its `head` and the
    /// paths of its `uncommitted` files. A close's own stop has `why`
    /// `ticket closed`. Records from before ticket 17 carry none of these.
    #[serde(rename = "job.stopped")]
    JobStopped {
        job: JobId,
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<CommitSha>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uncommitted: Vec<String>,
    },
    /// `yard job end`: the job `job` recorded `outcome` with its form, the
    /// handoff `handoff` (`docs/design/pipeline.md`, section 2). Appended by
    /// the lane while the job runs, not by the conductor.
    #[serde(rename = "job.ended")]
    JobEnded {
        job: JobId,
        outcome: String,
        handoff: i64,
    },
    /// A close with no merge saved the worktree as it stood, uncommitted
    /// files included, as `commit` under `reference` on the remote, before
    /// anything was removed. `yardd` deletes the ref 30 days on.
    #[serde(rename = "close.saved")]
    CloseSaved {
        reference: String,
        commit: CommitSha,
    },
    /// `yardd` deleted the ref a close saved the work under, 30 days on.
    #[serde(rename = "close.saved_deleted")]
    CloseSavedDeleted { reference: String },
    /// The conductor stopped. This is a record, not a state: the next pass
    /// derives the same step and tries it again.
    #[serde(rename = "parked")]
    Parked(ParkReport),
    /// A role has seen the round alert; the stop at round 6 no longer applies.
    #[serde(rename = "rounds.acknowledged")]
    RoundsAcknowledged { by: String },
    /// A role let a parked ticket go on (`yard unpark`, `yard answer`).
    /// `ruling` names the role decision that came with it: the unpark's own
    /// ruling, or a decision recorded since the park it releases.
    /// `findings` are the open `spec_gap` findings a ruling answers: none
    /// parks the ticket again. `not_a_gap` says the ruling pointed at a
    /// document that already settled them (`yard unpark --not-a-gap`), and
    /// `causes` holds the cause it gave each: `implementation`
    /// (review-rounds.md, section 1f).
    #[serde(rename = "unparked")]
    Unparked {
        #[serde(default)]
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ruling: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<FindingId>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        not_a_gap: bool,
        #[serde(default, skip_serializing_if = "Causes::is_empty")]
        causes: Causes,
        /// `yard unpark --ci-job` on a `no_ci_job` park: the CI job that
        /// proves the fix from then on (review-rounds.md, section 2c).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ci_job: Option<String>,
        /// `yard unpark --waive-proof` on a `no_ci_job` park: the fix may
        /// merge with no CI job proving it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        waive_proof: bool,
        /// `yard unpark --recheck` on a `job_failed` park at the check step:
        /// the host, not the change, failed the check, so it runs again
        /// before any repair. A pass goes on; a failure goes to the repair
        /// (parks.md section 3a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recheck: bool,
    },
    /// A name this build does not know, with its stored payload.
    #[serde(skip)]
    Other { name: String, payload: Value },
    /// Tells an unknown name apart in [`Event::from_row`]; never returned.
    #[doc(hidden)]
    #[serde(other)]
    Unknown,
}

/// An entry of the list a pick walked: its model, effort left out, and the
/// provider it draws on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub model: String,
    pub provider: String,
}

/// Why an overlap wait ended (`merge.overlap_done`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapDone {
    /// The ticket ahead merged.
    Merged,
    /// The ticket ahead closed without merging.
    Closed,
    /// The ticket ahead parked.
    Parked,
    /// `overlap_wait_minutes` passed with the ticket ahead still open.
    Timeout,
}

impl OverlapDone {
    pub fn name(self) -> &'static str {
        match self {
            OverlapDone::Merged => "merged",
            OverlapDone::Closed => "closed",
            OverlapDone::Parked => "parked",
            OverlapDone::Timeout => "timeout",
        }
    }
}

/// An entry a pick passed over, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub model: String,
    pub why: String,
}

/// The node an event is of and the outcome it records, as stored beside its
/// payload (`docs/design/pipeline.md`, "How the position is derived").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub node: String,
    pub outcome: &'static str,
}

/// The default pipeline's `review` node that runs `kind`: the code review
/// also stands for a merge resolution's review and a verify.
pub fn default_review_node(kind: ReviewKind) -> &'static str {
    match kind {
        ReviewKind::Behaviour => "behaviour_review",
        ReviewKind::Code | ReviewKind::Verify | ReviewKind::Merge => "code_review",
    }
}

impl Event {
    /// The default pipeline's `job` node this event is the result of, by
    /// its brief; `None` for an event no job node writes.
    pub fn default_job_node(&self) -> Option<&'static str> {
        match self {
            Event::QuestionsAsked { .. } => Some("questions"),
            Event::Diagnosed { .. } => Some("diagnose"),
            Event::Built { .. } => Some("build"),
            Event::CheckRepaired { .. } => Some("repair"),
            Event::Fixed { .. } => Some("fix"),
            _ => None,
        }
    }

    /// The default pipeline's node this event is of, and the outcome its
    /// name implies; `None` for an event no node writes as its result. A
    /// stored event with no `node` reads as this.
    pub fn mark(&self) -> Option<Mark> {
        let mark = |node: &str, outcome| {
            Some(Mark {
                node: node.to_string(),
                outcome,
            })
        };
        let judged = |open: bool| if open { "findings" } else { "approved" };
        match self {
            Event::QuestionsAsked { node, .. }
            | Event::Diagnosed { node, .. }
            | Event::Built { node, .. }
            | Event::CheckRepaired { node, .. }
            | Event::Fixed { node, .. } => mark(
                node.as_deref()
                    .unwrap_or_else(|| self.default_job_node().unwrap_or_default()),
                "done",
            ),
            Event::Checked { .. } => mark("check", "pass"),
            Event::CheckFailed { .. } => mark("check", "fail"),
            Event::Pushed { .. } | Event::PrOpened { .. } => mark("publish", "done"),
            Event::CiPassed { .. } => mark("wait_ci", "pass"),
            Event::Reviewed {
                kind,
                findings,
                node,
                ..
            } => mark(
                node.as_deref().unwrap_or(default_review_node(*kind)),
                judged(!findings.is_empty()),
            ),
            // A fix's verify is the job of the review node whose findings
            // it judged; with none named, the first.
            Event::Verified { open, node, .. } => mark(
                node.as_deref().unwrap_or("code_review"),
                judged(!open.is_empty()),
            ),
            Event::Merged { .. } => mark("merge", "merged"),
            Event::CommandPassed { node, .. } => mark(node, "pass"),
            Event::CommandFailed { node, .. } => mark(node, "fail"),
            _ => None,
        }
    }

    /// The event's name and its own fields as a payload.
    pub fn to_row(&self) -> Result<(String, Value), serde_json::Error> {
        if let Event::Other { name, payload } = self {
            return Ok((name.clone(), payload.clone()));
        }
        #[derive(Deserialize)]
        struct Parts {
            name: String,
            #[serde(default)]
            payload: Value,
        }
        let parts: Parts = serde_json::from_value(serde_json::to_value(self)?)?;
        Ok((parts.name, parts.payload))
    }

    /// The name and payload to append to the record: [`Event::to_row`],
    /// with a node's event carrying its `node` and `outcome`.
    pub fn to_record(&self) -> Result<(String, Value), serde_json::Error> {
        let (name, mut payload) = self.to_row()?;
        if let (Some(mark), Value::Object(fields)) = (self.mark(), &mut payload) {
            fields.insert("node".to_string(), json!(mark.node));
            fields.insert("outcome".to_string(), json!(mark.outcome));
        }
        Ok((name, payload))
    }

    /// Read a stored event. Fails when a known name has a payload this build
    /// cannot read. A node's event whose stored `outcome` is not the one its
    /// name implies reads as [`Event::Other`]: a run that ended `question`
    /// or `blocked` did not do the node's work, and is no round.
    pub fn from_row(row: &EventRow) -> Result<Event, serde_json::Error> {
        // `Unknown` carries no payload, so an unknown name is told by the name alone.
        if let Ok(Event::Unknown) = serde_json::from_value(json!({ "name": row.name })) {
            return Ok(Event::Other {
                name: row.name.clone(),
                payload: row.payload.clone(),
            });
        }
        let mut payload = row.payload.clone();
        let outcome = match &mut payload {
            Value::Object(fields) => {
                // A job's, a review's, a verify's and a command's `node` is
                // a field of the event, as is a placement's.
                if !matches!(
                    row.name.as_str(),
                    "questions.done"
                        | "diagnose.done"
                        | "build.done"
                        | "check.repaired"
                        | "fix.done"
                        | "review.done"
                        | "verify.done"
                        | "command.done"
                        | "command.failed"
                        | "ticket.placed"
                ) {
                    fields.remove("node");
                }
                // `job.ended` carries its own `outcome` as a field.
                match row.name.as_str() {
                    "job.ended" => None,
                    _ => fields.remove("outcome"),
                }
            }
            _ => None,
        };
        let mut event: Event =
            serde_json::from_value(json!({ "name": row.name, "payload": payload }))?;
        // The default pipeline's node is what a record with none reads as.
        match &mut event {
            Event::Reviewed { kind, node, .. }
                if node.as_deref() == Some(default_review_node(*kind)) =>
            {
                *node = None;
            }
            Event::Verified { node, .. } if node.as_deref() == Some("code_review") => *node = None,
            _ => {
                let default = event.default_job_node();
                if let Event::QuestionsAsked { node, .. }
                | Event::Diagnosed { node, .. }
                | Event::Built { node, .. }
                | Event::CheckRepaired { node, .. }
                | Event::Fixed { node, .. } = &mut event
                    && node.as_deref() == default
                {
                    *node = None;
                }
            }
        }
        match (outcome, event.mark()) {
            (Some(stored), Some(mark)) if stored != json!(mark.outcome) => Ok(Event::Other {
                name: row.name.clone(),
                payload: row.payload.clone(),
            }),
            _ => Ok(event),
        }
    }
}

/// A ticket in `wait_ci` parked so a red main's fix takes its lane:
/// `{by, for}` (ci-throughput.md, section 6).
pub const TICKET_EVICTED: &str = "ticket.evicted";
/// A run of this ticket's PR cancelled to free a runner for a red main's
/// fix: `{run, attempt, for}`. The run gives no verdict until requeued.
pub const CI_CANCELLED_FOR_FIX: &str = "ci.cancelled_for_fix";
/// A run cancelled for a fix, started again: `{run, attempt, for}`.
pub const CI_REQUEUED: &str = "ci.requeued";

/// Whether `name` is one of yardd's notes on a red main's fix going first.
/// They are yardd's, not the ticket's: they neither join nor break a run.
pub fn is_fix_first_note(name: &str) -> bool {
    [TICKET_EVICTED, CI_CANCELLED_FOR_FIX, CI_REQUEUED].contains(&name)
}

/// The host and source of a sighting CI made, and of one recorded before
/// `flake.seen` named either.
fn ci() -> String {
    "ci".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conductor::{ParkReason, Step};
    use crate::types::Timestamp;

    fn row(name: &str, payload: Value) -> EventRow {
        EventRow {
            seq: 1,
            ticket: TicketId(1),
            name: name.to_string(),
            payload,
            at: Timestamp(0),
        }
    }

    #[test]
    fn an_event_is_stored_as_its_name_and_a_payload_object() {
        let event = Event::Fixed {
            job: JobId(7),
            commit: CommitSha("c2".to_string()),
            round: 1,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            evidence_notes: Vec::new(),
            claims: Vec::new(),
            node: None,
        };
        let (name, payload) = event.to_row().unwrap();
        assert_eq!(name, "fix.done");
        assert_eq!(payload, json!({"job": 7, "commit": "c2", "round": 1}));
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), event);
        let (name, payload) = event.to_record().unwrap();
        assert_eq!(
            payload,
            json!({"job": 7, "commit": "c2", "round": 1, "node": "fix", "outcome": "done"})
        );
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), event);
    }

    /// A CI failure and a suspected flake are stored and read back; a
    /// failure written without `rerun_failed` reads as a first failure.
    #[test]
    fn a_ci_failure_and_a_suspected_flake_round_trip() {
        let failed = Event::CiFailed {
            commit: CommitSha("c1".to_string()),
            checks: vec!["test".to_string()],
            rerun_failed: true,
            new: vec!["t::a".to_string()],
        };
        let (name, payload) = failed.to_row().unwrap();
        assert_eq!(name, "wait_ci.failed");
        assert_eq!(
            payload,
            json!({"commit": "c1", "checks": ["test"], "rerun_failed": true, "new": ["t::a"]})
        );
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), failed);
        let first = row("wait_ci.failed", json!({"commit": "c1", "checks": []}));
        assert!(matches!(
            Event::from_row(&first).unwrap(),
            Event::CiFailed {
                rerun_failed: false,
                ..
            }
        ));
        let flake = Event::FlakeSuspected {
            job: JobId(4),
            commit: CommitSha("c1".to_string()),
            what: "passed 20 local runs".to_string(),
        };
        let (name, payload) = flake.to_row().unwrap();
        assert_eq!(name, "fix_ci.flake");
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), flake);
    }

    #[test]
    fn a_node_event_without_node_and_outcome_reads_as_the_default_node_s() {
        let old = row("fix.done", json!({"job": 7, "commit": "c2", "round": 1}));
        let event = Event::from_row(&old).unwrap();
        assert!(matches!(event, Event::Fixed { round: 1, .. }), "{event:?}");
        let mark = event.mark().unwrap();
        assert_eq!((mark.node.as_str(), mark.outcome), ("fix", "done"));
        // An event no node writes as its result carries neither.
        let (_, payload) = Event::RoundsAcknowledged {
            by: "flywheel".to_string(),
        }
        .to_record()
        .unwrap();
        assert_eq!(payload, json!({"by": "flywheel"}));
    }

    #[test]
    fn a_node_event_whose_outcome_is_not_its_work_is_no_such_event() {
        let asked = row(
            "fix.done",
            json!({"job": 7, "commit": "c2", "round": 1, "node": "fix", "outcome": "question"}),
        );
        assert!(matches!(
            Event::from_row(&asked).unwrap(),
            Event::Other { .. }
        ));
        let review = Event::Reviewed {
            node: None,
            job: JobId(3),
            review: ReviewId(1),
            commit: CommitSha("c1".to_string()),
            findings: vec![FindingId(4)],
            kind: ReviewKind::Behaviour,
            causes: Vec::new(),
        };
        let (name, payload) = review.to_record().unwrap();
        assert_eq!(payload["node"], "behaviour_review");
        assert_eq!(payload["outcome"], "findings");
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), review);
    }

    #[test]
    fn a_verify_is_recorded_under_the_node_whose_findings_it_judged() {
        let verify = Event::Verified {
            job: JobId(5),
            commit: CommitSha("c2".to_string()),
            open: Vec::new(),
            surveyor: Vec::new(),
            causes: Causes::default(),
            reading: None,
            unquoted: Vec::new(),
            node: Some("behaviour_review".to_string()),
            warning: None,
            failed: Vec::new(),
            refused: Vec::new(),
        };
        let (name, payload) = verify.to_record().unwrap();
        assert_eq!(payload["node"], "behaviour_review");
        assert_eq!(payload["outcome"], "approved");
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), verify);
        // One with no node is the first review node's, as before.
        let old = row("verify.done", json!({"job": 5, "commit": "c2", "open": []}));
        let event = Event::from_row(&old).unwrap();
        assert_eq!(event.mark().unwrap().node, "code_review");
    }

    #[test]
    fn a_park_report_is_the_parked_payload() {
        let event = Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::CiFailed,
            seen: "failed checks: ci".to_string(),
            logs: vec!["logs/job-1.log".to_string()],
        });
        let (name, payload) = event.to_row().unwrap();
        assert_eq!(name, "parked");
        assert_eq!(
            payload,
            json!({
                "step": "wait_ci",
                "reason": "ci_failed",
                "seen": "failed checks: ci",
                "logs": ["logs/job-1.log"],
            })
        );
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), event);
    }

    #[test]
    fn an_unknown_name_keeps_its_row_and_a_bad_payload_is_an_error() {
        let unknown = row("board.posted", json!({"thread": 3}));
        let other = Event::Other {
            name: "board.posted".to_string(),
            payload: json!({"thread": 3}),
        };
        assert_eq!(Event::from_row(&unknown).unwrap(), other);
        assert_eq!(
            other.to_row().unwrap(),
            ("board.posted".to_string(), json!({"thread": 3}))
        );
        assert!(Event::from_row(&row("push.done", json!({"commit": 5}))).is_err());
    }

    #[test]
    fn an_unpark_reads_with_or_without_who() {
        let by = Event::from_row(&row("unparked", json!({"by": "flywheel"}))).unwrap();
        assert_eq!(
            by,
            Event::Unparked {
                by: "flywheel".to_string(),
                ruling: None,
                findings: Vec::new(),
                not_a_gap: false,
                causes: Causes::new(),
                ci_job: None,
                waive_proof: false,
                recheck: false,
            }
        );
        let bare = Event::from_row(&row("unparked", json!({}))).unwrap();
        assert_eq!(
            bare,
            Event::Unparked {
                by: String::new(),
                ruling: None,
                findings: Vec::new(),
                not_a_gap: false,
                causes: Causes::new(),
                ci_job: None,
                waive_proof: false,
                recheck: false,
            }
        );
    }
}
