//! The conductor's events: the names it appends to a ticket's record and the
//! payload each carries. Each variant's doc comment is its event's
//! definition; an event appended outside this enum is defined at the
//! constant or call that names it. The rules every event shares (what each
//! carries, what a node's event adds, the `reason` values) are in the
//! Events section of `docs/contracts.md`.
//!
//! Edit it for: a new event or a new payload field, additions only (an old
//! record must still read), documented on its variant.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::evidence::Note as EvidenceNote;
use super::measure::Full;
use super::step::{ParkReport, Step};
use crate::ports::git::Worktree;
use crate::ports::github::RunAttempt;
use crate::ports::job_runner::{Description, Diagnosis, JobKind};
use crate::ticket_state::values::{Cause, Causes, EventRow, ReviewKind};
use crate::types::{CommitSha, FindingId, IssueNumber, JobId, PrNumber, ReviewId, TicketId, Tier};

/// The main head and finished results seen when a local check began waiting.
/// Run attempts distinguish a completed rerun from the earlier result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainRedSnapshot {
    pub head: Option<CommitSha>,
    /// Whether main was green when the wait began; older snapshots read as
    /// not green, so a green read can release them once.
    #[serde(default)]
    pub green: bool,
    pub runs: Vec<(CommitSha, Option<i64>, Vec<RunAttempt>)>,
}

/// A step that finishes appends `<step>.done`. A name this build does not know
/// reads as [`Event::Other`], which the fold skips but for the no-progress
/// rule, so other modules can add events to a ticket's record without breaking
/// the conductor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "payload")]
pub enum Event {
    /// The Claim step took the ticket: `holder` is the claim's holder and
    /// `worktree` the lane's worktree (`path`, `branch`).
    #[serde(rename = "claim.done")]
    Claimed { holder: String, worktree: Worktree },
    /// The question pass ran at claim; `questions` are the ones no doc answers.
    /// Empty passes straight through; otherwise the ticket parks with
    /// `questions` until `questions.answered`. `description` is the pass's
    /// `DESCRIPTION:` line, `ok`, `problem`, `after` or `problem,after` (`ok`
    /// on a record from before it): a missing part writes one `note` post from
    /// `yardd` to the filer in the same transaction and parks nothing.
    /// `warning`, present only when the line was missing or malformed, says why
    /// it was read as `ok`.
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
    /// Surveyor settled the question pass's questions (its answers are
    /// decisions on the ticket); the lane goes on. `yard answer` appends it
    /// with `unparked`, after recording the answer as a `role` decision, in one
    /// transaction.
    #[serde(rename = "questions.answered")]
    QuestionsAnswered { by: String },
    /// A role answered the question an author job ended with (a `question`
    /// park). `yard answer` appends it with `unparked`, after recording the
    /// answer as a `role` decision, in one transaction. The node that asked
    /// runs again; with `then` (absent when not given), that earlier `job` node
    /// of the ticket's pipeline runs again first, whatever its rule says, until
    /// a job of it ends done (`docs/design/pipeline.md`, section 2).
    #[serde(rename = "question.answered")]
    QuestionAnswered {
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        then: Option<String>,
    },
    /// The diagnosis ran. `report` is where the job's text is; it is not read.
    /// The rest is the verdict of the diagnosis's form (`yard job end`,
    /// `docs/design/pipeline.md` section 3): `verdict` (`confirmed` or
    /// `not_found`); for `confirmed`, `file`, `line`, `test` and `command` (at
    /// least one of the two), `local` and `ci_job`, and `written` (`true`,
    /// absent otherwise) and `test_patch` when the diagnosis wrote its test;
    /// for `not_found`, `ruled_out` (never empty). Each is absent where the
    /// verdict has none. A record with no `verdict` (from before verdicts)
    /// reads as `confirmed` (`docs/design/review-rounds.md`, section 2a).
    ///
    /// `test_patch` is the worktree's diff against its head, untracked files
    /// included through `git add -N`, which the conductor reads after the job;
    /// an empty diff or one over 200 lines parks `job_failed`, and the diagnose
    /// job's `wip.saved` carries the test to `refs/yard/wip/<branch>`
    /// (review-rounds.md, section 2e).
    ///
    /// `yard job end` refuses, naming the field, a confirmed verdict with no
    /// `cause`, `file`, `line`, `reproduce.local` or neither `reproduce.test`
    /// nor `reproduce.command`, a `reproduce.written` other than `true`, or a
    /// `written` one with no `test` or a non-null `command`, and a not-found
    /// one with an empty `ruled_out`. A build after a confirmed verdict is told
    /// the file, line and reproduction and that the reproduction must pass
    /// (review-rounds.md, section 2a), and the `test_patch` with "The diagnosis
    /// wrote this test and saw it fail. Keep it and make it pass; do not weaken
    /// it." (section 2e), after the conductor commits that patch by itself, then
    /// the form's `symptoms`, `cause`, `ruled_out` and
    /// `rejected`.
    #[serde(rename = "diagnose.done")]
    Diagnosed {
        job: JobId,
        report: String,
        #[serde(flatten)]
        verdict: Option<Diagnosis>,
        /// Why the host the verdict names was not marked for the ticket:
        /// `yard ticket mark`'s refusal, or a hand mark naming another
        /// host. The ticket parks `no_ci_job` at `diagnose` with it
        /// (review-rounds.md, section 2c). Absent when it was marked, or
        /// names no host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_refused: Option<String>,
        /// The `job` node this was the result of. Absent in records from
        /// before job nodes were named, and when it is the default
        /// pipeline's node of its brief, which is what a record with none
        /// reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// `yard diagnose again <ticket> --by <role>`, appended with `unparked` in
    /// one transaction, released a `cause_not_found` park: the diagnosis runs
    /// once more, on the `deep` list of `[models.diagnose]`. Once per ticket.
    /// Refused, writing nothing, when the last record is not a
    /// `cause_not_found` park, when the record holds a `diagnose.again`
    /// already, or when the `deep` list is the list the first diagnosis ran on,
    /// read from its `job.model_picked` and compared by model and provider with
    /// effort left out. Only admin and the roles may run it.
    #[serde(rename = "diagnose.again")]
    DiagnoseAgain { by: String },
    /// A role ruled on a `cause_not_found` park that more evidence is needed:
    /// `yard ticket capture <ticket> --title <text> --body-file <path> --by
    /// <role>` filed `capture`, an internal `task` ticket in the parent's repo
    /// at tier `normal` whose body yardd ends with the parent's id,
    /// `Refs #<issue>` and the parent's `ruled_out` list, and set the parent's
    /// `sighting` hold; appended with `unparked` in one transaction. It
    /// releases the park: once the hold ends, the diagnosis runs again on the
    /// list the first one used, its brief naming each capture and its PR and
    /// what was ruled out. Refused, writing nothing, unless the parent's open
    /// park is `cause_not_found`, or with a blank title or body; it does not
    /// use up `diagnose.again`; only admin and the roles may run it. The
    /// capture's PR body says `Refs #<issue>` in place of `Closes`, so its
    /// merge closes no issue (`docs/design/move.md`, section 4a).
    #[serde(rename = "capture.filed")]
    CaptureFiled { capture: TicketId, by: String },
    /// A sighting opened a closed flake ticket again: a sighting comment on
    /// the issue of a ticket closed `quiet`, or yard recording the test fail
    /// again, as a pass or a failure of its rerun, after the flake ticket of
    /// the same repo closed for any reason (D-1213-1).
    /// The close, any merged fix and its after-merge steps stand no more.
    /// The record continues, the position goes to `diagnose` with no hold
    /// and no park, and the diagnose brief carries the earlier `ruled_out`.
    /// Nothing earlier is cleared. Yard's own reopening also carries `test`,
    /// `on` (the ticket it failed on), the close's `reason` and `fix` (the
    /// PR merged before the close, or `null`); the fold reads only `by`
    /// (`docs/design/move.md`, 4a).
    #[serde(rename = "ticket.reopened")]
    TicketReopened { by: String },
    /// The poll opened the issue of a ticket `ticket.reopened` opened again on
    /// GitHub, or found it open.
    #[serde(rename = "issue.reopened")]
    IssueReopened { issue: IssueNumber },
    /// The build job `job` ended done, leaving `commit` as the head.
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
    /// The plan job `job` ended done: its form's `plan` is the ticket's plan,
    /// posted on the ticket, and the plan verify and the build read the
    /// newest (`docs/design/pipeline.md`, section 1).
    #[serde(rename = "plan.done")]
    Planned {
        job: JobId,
        /// The plan, as its form gave it.
        #[serde(default)]
        plan: String,
        /// The `job` node this was the result of. Absent when it is the
        /// `plan` node, which is what a record with none reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// The plan verify job `job` read the newest plan against the ticket and
    /// the docs, on a family other than the planner's: no `findings` passes
    /// it (outcome `done`), any sends it back to the plan node (outcome
    /// `findings`), whose next job revises the plan with them.
    #[serde(rename = "plan_verify.done")]
    PlanVerified {
        job: JobId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<String>,
        /// The `job` node this was the result of. Absent when it is the
        /// `plan_verify` node, which is what a record with none reads as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// The local check passed on `commit`, the worktree's head when the check
    /// started; a check whose head moved while it ran is not recorded. With
    /// `receipt`, no check ran: the receipt (`check_receipts`) that check job
    /// `receipt` left on the same tree answered it (pipeline.md section 5).
    #[serde(rename = "check.done")]
    Checked {
        job: JobId,
        commit: CommitSha,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<JobId>,
    },
    /// Read only, never written since t-1051 (size never gates): check job
    /// `job` on `commit` failed on file size alone and yard raised the
    /// ceilings next (t-702).
    #[serde(rename = "check.file_size_only")]
    CheckFileSizeOnly { job: JobId, commit: CommitSha },
    /// Read only, never written since t-1051 (size never gates): the local
    /// check on `from` failed on file size alone and yard's raise of the
    /// ceilings, job `job`, was committed as `commit`, the head from then
    /// on. It is not a passed check: the check ran on `commit` in full.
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
    /// again next, once, to repair it; when no build or fix job made `commit`,
    /// the ticket parks with `job_failed` right after it, and a ruling on that
    /// park starts a fix job carrying it (t-711).
    #[serde(rename = "check.failed")]
    CheckFailed {
        job: JobId,
        commit: CommitSha,
        tests: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        running: Option<Vec<String>>,
        log: String,
        /// The failure has a name (a test, a scan, a formatter diff, a lint
        /// or a compiler error), which starts the count of unnamed failures
        /// in a row again (pipeline.md, section 5).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        named: bool,
    },
    /// What the failed check of a `group` node's member (`check.failed`, on
    /// `commit`, just before it and written with it) says beside its failed
    /// tests, for the step that judges it once every member has ended
    /// (`docs/design/pipeline.md`, "Groups"): `failures`, all it names (a
    /// test, `format:<file>`, `lint:<lint>`, `scan:<name>`), `exit`, how it
    /// ended, `failed_on_base`, the tests main's head as last fetched fails
    /// too, and `base_timed_out`, that main's run was killed at its timeout.
    /// `mains`: main has every one of the failures, so none goes to a fix.
    #[serde(rename = "check.compared")]
    CheckCompared {
        job: JobId,
        commit: CommitSha,
        failures: Vec<String>,
        exit: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed_on_base: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        base_timed_out: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mains: bool,
    },
    /// The fix job `job`, sent a group's failed check and no finding (a
    /// check-only fix), ended with `commit` as the head. It is no round: it
    /// moves no round count. The second in a row whose check fails parks the
    /// ticket `job_failed`. A `commit` that is the head it started from means
    /// it changed nothing: the check runs once more, and a failure parks
    /// (parks.md section 3a).
    #[serde(rename = "check.fixed")]
    CheckFixed {
        job: JobId,
        commit: CommitSha,
        report: Option<String>,
        /// The `job` node this was the result of, as `fix.done` names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// The `command` node `node` passed on `commit`, the head when it started:
    /// its command (run as the check is, through the build slot with
    /// `check_env`, under its own `timeout_secs` when it sets one) exited 0 and
    /// left the worktree as it found it. Its `outcome` is `pass`. With
    /// `receipt`, for a node with `receipt = true`, nothing ran: the receipt
    /// command `receipt` left on the same tree answered it. The node is done
    /// only on the head: a later commit runs it again, whatever its tree,
    /// unless a receipt answers it (`docs/design/pipeline.md`, sections 1
    /// and 5).
    #[serde(rename = "command.done")]
    CommandPassed {
        job: JobId,
        commit: CommitSha,
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<JobId>,
    },
    /// The `command` node `node` failed on `commit`: its command exited other
    /// than 0, or changed or added `files` (absent when none) in the worktree,
    /// which a command must leave as it found it. `log` is its output. Its
    /// `outcome` is `fail`, and the node's `fail` edge leads to the repair: the
    /// job that made the head is sent back with `log`, as for a failed check,
    /// once per head. A run lost as a check is lost is `check.lost`; a failure
    /// on a head no job made, or after the head's repair, parks `job_failed` at
    /// `command`.
    #[serde(rename = "command.failed")]
    CommandFailed {
        job: JobId,
        commit: CommitSha,
        node: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        log: String,
    },
    /// A role put the ticket at `node` of its pipeline (`yard ticket place
    /// <ticket> <node> --decision <id>`), under the decision `decision`
    /// recorded on the ticket: the walk starts there from now on. The merge
    /// guard still reads the head, so it makes no unreviewed head merge. When
    /// the open park is `pipeline_changed` the same transaction appends
    /// `unparked` by `by` (`docs/design/pipeline.md`, "How the position is
    /// derived"). At the node `check` it also drops the failed check standing
    /// before it, so the check runs next (t-1463). At a `review` node or a
    /// group, that review (the group's reviews) and each code or behaviour
    /// review after it have not read the head until they end again (t-1773).
    /// Never written while the merge call is under way. A placement at a step
    /// that writes code also writes [`Event::CheckSuperseded`] for each check
    /// that has not ended.
    ///
    /// `after_job`: the ticket's newest job when it was placed. A job up to it
    /// is never taken for the repair (t-1534) or the review (t-1773) the
    /// placement asks for. An older placement has none: for a repair, the jobs
    /// started up to its time count instead.
    #[serde(rename = "ticket.placed")]
    TicketPlaced {
        node: String,
        by: String,
        decision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_job: Option<JobId>,
    },
    /// The check `job` on `commit` was lost: its supervisor ended with no exit,
    /// as when the service stops; it exited 75; or a signal other than yard's
    /// timeout killed it. The check runs again on `commit` with no repair, up
    /// to [`LOST_CHECKS`] times in a row on one head since the last `unparked`;
    /// the next loss parks with `environment`.
    ///
    /// `token_lost`: the check failed, but ran with a lane token its runner
    /// lost in a restart, and could be given no new one, so it had no base
    /// run (t-2330). It runs again once as a new job with a fresh token, and
    /// does not count toward [`LOST_CHECKS`]; a second such loss in a row on
    /// the head parks with `job_failed` (D-497-1).
    ///
    /// [`LOST_CHECKS`]: super::position::LOST_CHECKS
    #[serde(rename = "check.lost")]
    CheckLost {
        job: JobId,
        commit: CommitSha,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        token_lost: bool,
    },
    /// A qualifying local-only failure on a clean merge of main may send the
    /// last author back once, even though the merge itself made the head.
    #[serde(rename = "check.merge_repair_granted")]
    CheckMergeRepairGranted { commit: CommitSha },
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
    /// The check job `job` started with the repo's `fix_before_full_check`
    /// on: that rule judges its failure, whatever the switch says by then. A
    /// check with none finishes under the old rule.
    #[serde(rename = "check.direct")]
    CheckDirect { job: JobId },
    /// The check job `job`, marked `check.direct`, failed with a failure that
    /// is this branch's: a merge of main made for it keeps the failure, moved
    /// to the merge commit, so the fix job starts with no full check first.
    #[serde(rename = "check.to_fix")]
    CheckToFix { job: JobId },
    /// The fix job `job`, sent such a failure, changed nothing: what failed
    /// passed when it ran it again, the log named it, and CI covers the whole
    /// check on this host. It stands as the check's pass on `commit`; no full
    /// check runs.
    #[serde(rename = "check.rerun_passed")]
    CheckRerunPassed { job: JobId, commit: CommitSha },
    /// The job sent back to repair the failed local check on `commit`, started
    /// while main was red, ended `blocked` with kind `main_red` and `details`
    /// `what` (`STATUS: BLOCKED main_red: <what>`): the failure is main's. It
    /// clears the failure; the repair is not spent and no round counts. The
    /// ticket waits `main_red` while main is red, then main is merged in
    /// (`wait_ci.merged_main_before_rerun`) and the check runs on the merge
    /// (`docs/design/order.md`, section 4). Written with the job's end (t-147).
    #[serde(rename = "check.main_red")]
    CheckMainRed {
        job: JobId,
        commit: CommitSha,
        what: String,
        /// The tests the failed check named: what the ticket waits for main
        /// to pass where a red main holds no merge.
        #[serde(default)]
        tests: Vec<String>,
        /// The checks main's finished runs failed those tests in, or all
        /// they failed when no log named one. Empty where the head decides.
        #[serde(default)]
        checks: Vec<String>,
        /// Main and its finished results at the start of this wait. Absent
        /// for older records and where main's head decides the wait.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<MainRedSnapshot>,
    },
    /// A build's preflight records the clean merge, or its starting head
    /// before a conflicted merge repair. This is not a build result.
    #[serde(rename = "build.main_refreshed")]
    BuildMainRefreshed { commit: CommitSha },
    /// Before the check or the push, the worktree's head was `commit`, not the
    /// head the record gives, or a check placement had no recorded head. Or,
    /// at the merge-main step, a new head that is not a merge of main. The fold takes
    /// `commit` as the head, not yet checked, and, unless a fix waits on its
    /// verify, forgets the reviews: both run again on it.
    #[serde(rename = "worktree.moved")]
    WorktreeMoved { commit: CommitSha },
    /// Before a step that uses the worktree, once a pass, the worktree recorded
    /// at `from` was not on the ticket's host under its roots, so the runner
    /// made `worktree` from the ticket's pushed branch or the head saved under
    /// its wip ref, whichever descends from the other, at `commit` (worker.md
    /// section 7). From a save the worktree is clean at the save's parent; the
    /// save is laid over at the start of the next build, fix, diagnose,
    /// questions or repair job (parks.md section 3, D-747-1). The fold takes
    /// `worktree` as the ticket's worktree for later steps; a `commit` other
    /// than the recorded head follows as `worktree.moved`. With neither ref on
    /// the remote the ticket parks `job_failed` and nothing is appended.
    #[serde(rename = "worktree.rerooted")]
    WorktreeRerooted {
        from: std::path::PathBuf,
        worktree: Worktree,
        commit: CommitSha,
    },
    /// The push step pushed `commit` to the lane's branch.
    #[serde(rename = "push.done")]
    Pushed { commit: CommitSha },
    /// The push step rebuilt `replaced`, the head the job left, which rewrote
    /// `remote`, the remote branch's head and the commit this ticket last
    /// pushed, as `commit`: `replaced`'s tree, message and author on top of
    /// `remote`, written with `git commit-tree`. When `replaced` and the remote
    /// head have the same first parent, its parents are the remote head then
    /// `replaced`, whoever pushed the remote head. The worktree's branch is
    /// moved to it after this record (`Git::move_branch`). Appended at `push`,
    /// after the push of `commit` and before the `push.done` for it. The check
    /// and a command's pass on `replaced` hold for `commit`, which has its
    /// tree. Any other remote head that is not the ticket's last push and that
    /// the head does not hold parks `head_moved` at `push` and nothing is
    /// pushed (parks.md, "A rewritten pushed head").
    #[serde(rename = "push.rebuilt")]
    PushRebuilt {
        replaced: CommitSha,
        remote: CommitSha,
        commit: CommitSha,
    },
    /// `yard adopt` by `by` took `commit`, a head pushed by hand, as the pushed
    /// head after a `head_moved` park, with `note` saying why. `from` is the
    /// last commit the record pushed. `rewritten` is true when `commit` does
    /// not descend from `from` (taken with `yard adopt --rewritten`), false
    /// when it does, with or without the flag; `abandoned` is `from` when
    /// `rewritten` is true, the commit the rewrite left behind, else null. A
    /// record written before t-639 has neither, read as false and null. The
    /// console's Activity shows a rewritten adoption as `Adopted a rewritten
    /// branch at <commit>; <old> abandoned`.
    ///
    /// The fold takes `commit` as head and pushed commit, made by no job, not
    /// checked and not reviewed: the local check, the CI wait (a CI pass
    /// recorded earlier on the same commit does not count) and the first review
    /// (both kinds) run on it again. A fix that waited on its verify waits no
    /// more: open findings go to a fresh fix and its own verify. Appended with
    /// `unparked` in one transaction.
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
    /// The pull request `pr` is open. With `[repos.<name>.pull_requests] draft`
    /// set the PR opens as a draft carrying that table's `labels`; a PR already
    /// open for the branch gets the labels and is never made a draft again.
    #[serde(rename = "open_pr.done")]
    PrOpened { pr: PrNumber },
    /// Yard marked the draft PR `pr` ready at the merge step, after its last
    /// review round (move.md, "Draft pull requests"). From here on every head,
    /// a later push included, waits for `required_checks`, not `draft_checks`;
    /// it begins a wait on checks as `open_pr.done` does.
    #[serde(rename = "pr.ready")]
    PrMarkedReady { pr: PrNumber },
    /// Marking `pr` ready failed on an error that may clear (a 5xx, a timeout,
    /// a rate limit), saying `message`. The pass waits and the next tries once
    /// more; a second such failure, or a refusal, parks `ready_failed`. An
    /// `unparked` starts the count again.
    #[serde(rename = "pr.ready_retry")]
    PrReadyRetry { pr: PrNumber, message: String },
    /// Every check passed on `commit`.
    #[serde(rename = "wait_ci.done")]
    CiPassed { commit: CommitSha },
    /// GitHub accepted a rerun of the failed jobs on `commit`. `runs` are the
    /// Actions runs rerun, each `{run, attempt}` with the attempt asked for;
    /// `tests` are the failed tests the first attempt's logs named; `checks`
    /// are the failed checks it was asked for (none for a rerun found past by
    /// `GitHub::past_reruns`), so a brake that stops the ticket before the next
    /// read of CI can name them in its note (t-847). A later `wait_ci.rerun` on
    /// the same commit adds its runs and tests.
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
        /// The entries of `new` that name a job and no test (the verdict's
        /// `Failures::other`), which the failure groups count on no ticket
        /// (t-1720).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        jobs: Vec<String>,
        /// Test identities whose captured output reports a failed build;
        /// retained in `new` or `tests` for the fix, but never counted as flakes.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        build_failed: Vec<String>,
        /// For a repo without `ci_verdict`: each test the logs of the failed
        /// `checks` name, each match of `fix_first_pattern` in them, and
        /// `job:<workflow>/<job>` for a check whose log names none. Only the failure groups read it (t-1213); `new` is
        /// what the fix brief tells the job.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tests: Vec<String>,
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
    /// replay and the request is not sent twice. `requested` are the failed
    /// Actions runs asked of, each `{run, attempt}` at the attempt it was on
    /// before the request (t-994): on replay a run past that attempt took
    /// it, and one still on it did not. An ask recorded without them,
    /// including one an earlier version wrote with a `runs` list (the runs
    /// past their first attempt, not the runs asked of), is read as no
    /// baseline and parks.
    #[serde(rename = "fix_ci.rerun_asked")]
    FlakeRerunAsked {
        commit: CommitSha,
        #[serde(default)]
        declined: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        requested: Vec<RunAttempt>,
    },
    /// No Actions run failed when an owed flake rerun was due on `commit`.
    /// The earlier failure and obligation are cleared, but CI must be read
    /// again; a still-failing check parks rather than starting another fix.
    #[serde(rename = "fix_ci.rerun_unavailable")]
    FlakeRerunUnavailable { commit: CommitSha },
    /// The `fix_ci` job `job` ended `blocked` with `kind` (any but
    /// `flake`): the ticket parks for its taker, and the round counts.
    #[serde(rename = "fix_ci.blocked")]
    FixCiBlocked { job: JobId, kind: String },
    /// Checks on `commit` failed after their rerun, or with no rerun asked, and
    /// the failure is not main's: yardd sends one CI fix round itself
    /// (repos.md, `rerun_failed_checks`). `checks` are the failed Actions jobs
    /// with a log, `no_log` the failed checks without one, `tests` the failing
    /// tests the logs named and what `fix_first_pattern` matched in them, and `refused` is GitHub's reason when it refused
    /// the rerun. The next fix job is that round; a `wait_ci.done` ends it
    /// (t-847).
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
    /// Checks on `commit` failed and the ticket parked `ci_failed` with no
    /// round sent (a round's head failing again, a shared failure, a brake);
    /// `tests` are the failed tests the logs named. Evidence only: it changes
    /// nothing in the fold. Another ticket's shared-failure check reads it with
    /// `wait_ci.rerun` and `ci_fix.sent` (t-847).
    #[serde(rename = "ci_failed.seen")]
    CiFailedSeen {
        commit: CommitSha,
        tests: Vec<String>,
    },
    /// A shared-failure history comparison failed on `commit`, or succeeded
    /// after failures (`count` zero). `run` identifies the pass that recorded
    /// it, so an intervening pass breaks the streak. Survives restarts until
    /// unpark or success.
    #[serde(rename = "ci.history_read")]
    CiHistoryRead {
        commit: CommitSha,
        count: u32,
        run: crate::types::RunId,
    },
    /// The PR conflicted with main at the CI wait or the merge step, and
    /// merging main into the branch made `commit`, the new head.
    ///
    /// `carried`: the merge was clean, git made it onto the pushed head the
    /// local check passed on, and the repo's `ci_covers_check_on` names the
    /// ticket's host, so that pass stands for `commit` and no local check
    /// runs; CI still checks it (pipeline.md, `wait_ci`). False in records
    /// from before it.
    #[serde(rename = "wait_ci.merged_main")]
    MainMerged {
        commit: CommitSha,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        carried: bool,
    },
    /// A clean first-push workflow merge carries a passed local check from
    /// `before` to `commit`; CI still checks the resulting PR head.
    #[serde(rename = "workflow_merge.check_carried")]
    WorkflowCheckCarried {
        before: CommitSha,
        commit: CommitSha,
    },
    /// Merging main commit `main` into the branch conflicted in `files` at the
    /// CI wait, the merge step or before a rerun after a failed check. The
    /// merge is left in progress in the worktree and a fix job is sent to
    /// finish it, unless an open ticket ahead overlaps it: then
    /// [`Event::MergeOverlapWait`] instead.
    #[serde(rename = "merge.repair_started")]
    MergeRepairStarted {
        main: CommitSha,
        files: Vec<String>,
        /// The ticket's newest job when the repair started: only a fix job
        /// after it belongs to this repair, so an earlier attempt on the
        /// same main, parked and unparked, is not adopted.
        #[serde(default)]
        after_job: Option<JobId>,
        /// What failed in CI on the head when CI's failure is why main was
        /// merged, as `wait_ci.merged_main_before_rerun`'s `failed` has it
        /// (t-1104); the repaired merge (`merge.repaired`) carries it on.
        /// Empty otherwise, and in records from before it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<String>,
        /// Local check failures for which this merge was attempted.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        check_failed: Vec<String>,
    },
    /// Merging main conflicted in `files`, which the repo's `generated` does
    /// not match and which the pushed head of `behind`, an open ticket ahead of
    /// this one, also changes against main. The merge was dropped and no repair
    /// starts: the ticket waits with cause `overlap` for `behind` to merge,
    /// close or park, or for `[repos.<name>] overlap_wait_minutes`, until
    /// `merge.overlap_done` (conductor-holes.md section 4, "Overlap waits for
    /// the ticket ahead"; t-948). Which ticket is ahead is decided here, once.
    #[serde(rename = "merge.overlap_wait")]
    MergeOverlapWait {
        behind: TicketId,
        files: Vec<String>,
    },
    /// The last `merge.overlap_wait` ended, for `reason`: `merged`, `closed` or
    /// `parked` when its ticket ahead did so, `timeout` when `[repos.<name>]
    /// overlap_wait_minutes` passed. Whatever the reason, the merge of main
    /// that follows repairs as any conflict does; one that conflicts again
    /// after its repair started is judged afresh.
    #[serde(rename = "merge.overlap_done")]
    MergeOverlapDone { reason: OverlapDone },
    /// The fix job `job` finished the merge as `commit`: a merge commit of the
    /// head before and `main`, followed by single-parent commits or merges of
    /// current main, with no conflict marker left in `files`. `main` is the
    /// newest main commit merged, which may be later than
    /// the one `merge.repair_started` names. `commit` is the head from here on,
    /// not yet checked. `merge.resolved` is appended with it: under its
    /// measures the reviews recorded before it still count and the resolution
    /// gets one review of its own; past one, the code and behaviour reviews run
    /// again.
    #[serde(rename = "merge.repaired")]
    MergeRepaired {
        job: JobId,
        commit: CommitSha,
        main: CommitSha,
        files: Vec<String>,
    },
    /// `commit`, a merge of main just recorded as the head
    /// (`wait_ci.merged_main`, `wait_ci.merged_main_before_rerun` or
    /// `merge.repaired`, in the same transaction), is not the merge git makes
    /// of its two parents: `git merge-tree --write-tree` of them conflicted in
    /// `conflicted`, and the merge commit's tree differs from the tree it gives
    /// in `differs`. The reviews recorded before it still count; one review of
    /// the resolution (`ReviewKind` `merge`) runs before the merge step. A
    /// `merge.resolved` recorded while an earlier one is still unreviewed adds
    /// to it: that one review reads every unreviewed resolution, each in its
    /// own section.
    ///
    /// `added` and `dropped` count the lines `git show --remerge-diff` of
    /// `commit` adds and removes, conflict-marker lines and files matching
    /// `merge_uncounted` left out. `full` names the measure past which the
    /// resolution was (`unconflicted`, `added`, `dropped`, `binary` or
    /// `always_full`, or `multiple_merges` when the repair merged main more
    /// than once), or is null; when set, the code and behaviour reviews run
    /// again on `commit` and no `merge` review runs. All three are 0, 0 and
    /// null in records from before them.
    ///
    /// `merge_commit` is set when the repair job committed after its merge
    /// (t-802): `commit` is then the head and `merge_commit` the merge;
    /// `conflicted`, `differs` and the remerge-diff counts read the merge
    /// commit. For a single merge, `added` and `dropped` also count `git diff
    /// <merge_commit> <head>` (before any renumber commit) under the same
    /// rules, which is never `unconflicted`. Multiple merges instead force full
    /// reviews without counting later main's changes as the job's text.
    /// `follow_ups` names those commits, and the merge
    /// review and the PR note read them from it. A merge git makes clean (a
    /// later main removed the conflict) has no resolution diff, but commits
    /// after it are measured and recorded the same way, with `conflicted` and
    /// `differs` empty. Unset, `commit` is the merge.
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
        /// The measure past which a conflict repair was, when the repo's
        /// `merge_skip_repeat` sent it to the `merge` review alone after a
        /// clean repeat review; `full` is then null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skipped: Option<Full>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_commit: Option<CommitSha>,
        /// The job's commits after the merge, oldest first, so the PR note
        /// names them; empty when `commit` is the merge. Not yard's renumber
        /// commit, which `migration.renumbered` names.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        follow_ups: Vec<CommitSha>,
    },
    /// Yard renamed the branch's migration `from` to `to`, both entry names in
    /// the repo's `migrations` directory, in `commit`: the merge of main
    /// recorded as the head in the same transaction (`wait_ci.merged_main`,
    /// `wait_ci.merged_main_before_rerun` or `merge.repaired`), amended, or,
    /// when the repair job committed after its merge, one commit of yardd's on
    /// top of the job's (t-802). `from` took a version main's newest migration
    /// has or sorts after. `files` are the files whose references to it were
    /// updated (t-542). The reviews before it still count: only the version
    /// changed.
    #[serde(rename = "migration.renumbered")]
    MigrationRenumbered {
        commit: CommitSha,
        from: String,
        to: String,
        files: Vec<String>,
    },
    /// CI failed on the pushed head while main had commits the branch lacked,
    /// so main was merged before any rerun was asked, or a repair blocked by a
    /// red main (`check.main_red`) waited for main to be green and main was
    /// merged: `commit` is the new head. Unlike [`Event::MainMerged`] it keeps
    /// the lane's last build or fix as the head's job, with one check repair of
    /// its own, separate from the round's. A changed repair after any review
    /// is read by one scoped verify, preserving those readings; a pending
    /// verify includes the repair in its existing diff (t-2764).
    /// `failed` names what failed in CI on the head merged onto, each a test
    /// or `job:<check>` for a failed check whose log names no test, when CI's
    /// failure was the reason: a failure on `commit` that names one of them
    /// again goes to the fix, with no second merge of main (t-1104).
    /// `check_failed` names what failed in the local check on the head
    /// merged onto, when that check's failure was the reason: each failed
    /// test, `format:<file>` or `lint:<lint>`, else `check` or `timeout`. A
    /// local check on `commit` that fails on one of them again goes to the
    /// repair, with no second merge of main (t-1226).
    /// `carried` is as [`Event::MainMerged`]'s; here CI had failed, so it
    /// also needs `skip_check_after_ci_failed`.
    #[serde(rename = "wait_ci.merged_main_before_rerun")]
    MainMergedBeforeRerun {
        commit: CommitSha,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        check_failed: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        carried: bool,
    },
    /// `test` failed on `commit` and passed when rerun: in CI (`source` and
    /// `host` both `ci`) or in the local check on the conductor's `host`
    /// (`source` `local`, with `job`). A sighting with neither `host` nor
    /// `source` is CI's. `test` is a test's name, `job:<workflow>/<job>` for a
    /// failed CI job whose log names no test or could not be had, or
    /// `check:<owner>/<repo>` for a local check whose first run read no failed
    /// test and whose whole-check rerun passed.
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
    /// A flake ticket `ticket` was filed for `test`: it was seen a second time.
    /// `from` is present only on a close into another ticket: flake ticket
    /// `from` closed into `ticket` (`yard ticket close --into`), which tracks
    /// `test` from then on.
    #[serde(rename = "flake.filed")]
    FlakeFiled { test: String, ticket: TicketId },
    /// A host ticket was filed for `test`: it failed the local check on the
    /// branch and on the base while CI on the base was green.
    #[serde(rename = "host.filed")]
    HostFiled { test: String, ticket: TicketId },
    /// A verify judged `finding` older than this change: it is about behaviour
    /// this change did not introduce, so it closed here and `ticket` was filed
    /// for it.
    #[serde(rename = "finding.filed")]
    FindingFiled {
        finding: FindingId,
        ticket: TicketId,
    },
    /// `finding` closed as `deferred`, filed as the follow-up `ticket` with the
    /// parent's milestone: its ticket fixes a red main and the finding was not
    /// marked `blocks_main`, so it did not say the change leaves main red
    /// (order.md, "The fix of a red main goes first for a build slot",
    /// Amendment 2026-12-12).
    #[serde(rename = "finding.deferred")]
    FindingDeferred {
        finding: FindingId,
        ticket: TicketId,
    },
    /// The verify job `job` on `commit` waits for a build slot, so it has
    /// no `verify.done` and runs again; `findings` are the new and branch
    /// findings it raised, open and sent to that next verify. `node` is the
    /// `review` node the verify is the job of.
    #[serde(rename = "verify.findings_kept")]
    VerifyFindingsKept {
        job: JobId,
        commit: CommitSha,
        findings: Vec<FindingId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// A verify saw the defect `text` in code the fix did not touch, and
    /// `ticket` was filed for it. Filed once per `text` across every record; it
    /// joins no round.
    #[serde(rename = "sighting.filed")]
    SightingFiled { text: String, ticket: TicketId },
    /// The review job `job` recorded review `review` on `commit`. `findings`
    /// are the ids of the blocking findings: empty means approved, a review
    /// with only notes too (notes are rows, never ids here). `kind` is `code`
    /// for Standards and Spec, `behaviour`, or `merge` for the review of a
    /// `merge.resolved` resolution. `causes` holds one of `implementation`,
    /// `spec_gap` or `test_gap` per id of `findings`. The first review is done
    /// once both `code` and `behaviour` are recorded; a `merge` review ends the
    /// wait `merge.resolved` started.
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
    /// A fix job ended. `commit` is the new head, or the head before when the
    /// fix changed no file (it refuted every finding). `round` is the fix
    /// round. `report` is where the fix job's final text is (absent in older
    /// records): the verify is given it, nothing else reads it. `findings` are
    /// the ids of the findings the fix was sent; a later check repair is sent
    /// the same, though a verify has closed them since. Absent in older
    /// records: the open ones.
    ///
    /// `claims` holds each finding the fix's form names, as `[id, "<claim>:
    /// <line>"]`, absent when empty. `unclaimed` are those of `findings` the
    /// form gives no `fixed` claim for (on a record from before forms, no
    /// `F-<id>: FIXED` line), absent when empty: the verify brief lists them
    /// first, each with its claim. Nothing parks on them. `evidence_notes` name
    /// each entry of the form's `evidence` not kept as given, as `finding` and
    /// `case`: `not_sent`, a finding the job was not sent, which is ignored.
    /// Absent when empty. Records from before forms also hold `repeated`, `cut`
    /// and `empty`, from the `EVIDENCE` blocks of the fix's text. The verify
    /// brief shows each beside its finding, and under `## Evidence notes` when
    /// the finding is not an open one.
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
    /// The `evidence` a fix job's form gives for `finding`, one it was sent:
    /// what it measured or found, at most 20 lines (`yard job end` refuses
    /// more). Appended in one transaction with the job's `fix.done`, whether or
    /// not it made a commit. The latest per finding is listed in the PR body
    /// under `## Evidence` and shown beside the finding in the verify brief.
    #[serde(rename = "finding.evidence")]
    FindingEvidence {
        job: JobId,
        finding: FindingId,
        text: String,
    },
    /// The free `evidence` a fix job's form gives as one text, keyed by no
    /// finding: a fix a placement sent with no open finding has no `F-<id>`
    /// to key it by (t-1237). At most 20 lines. Appended in one transaction
    /// with the job's `fix.done`, commit or none. The latest is listed in the
    /// PR body under `## Evidence` and shown in the next verify brief.
    #[serde(rename = "fix.evidence")]
    FixEvidence { job: JobId, text: String },
    /// A sign the pipeline is going round in a circle, recorded for a reader
    /// and read by no step. `smell` `why_not_quoted` (t-292, D-292-1): fix job
    /// `job` was sent `finding` with the latest verify's quote under it (the
    /// fix brief shows that verify's `quotes[id]` file, line and `why` as
    /// written), and its form's claim for it, `line`, answers it as not fixed
    /// (a claim other than `fixed`) or already fixed (a line holding `already`)
    /// without quoting `why`. A line quotes `why` when it holds a run of at
    /// least 40 characters of it word for word, or all of it when it is
    /// shorter, compared with case ignored, each run of whitespace one space
    /// and a `>` opening a line dropped. Appended with the job's `fix.done`.
    #[serde(rename = "pipeline.smell")]
    PipelineSmell {
        job: JobId,
        finding: FindingId,
        smell: String,
        line: String,
        why: String,
    },
    /// The verify job `job` judged the open findings on `commit`. `open` are
    /// all finding ids still open, including findings not sent to this verify
    /// and any the verify added. `surveyor`
    /// are those of `open` held `UNDECIDED` for surveyor, whose proposed doc
    /// line changes what a user sees; empty when absent. `causes` maps finding
    /// id to cause for every finding whose cause the verify set: each it
    /// changed, `older` for each id of `preexisting`, `regression` for each it
    /// added; a cause for a finding the store already shows closed is dropped.
    /// `reading` is memory, swap and disk as the host that ran the verify read
    /// them when it ended. `unquoted`: a finding counts as quoted when the form
    /// gave a `quotes` entry for it with a non-empty `why` and the file it
    /// names at `commit` holds a line equal to the quoted `line`, both trimmed
    /// of whitespace at both ends; a finding held for surveyor or whose cause
    /// is `environment` needs none. `failed` pairs each such finding with its
    /// failed command and last error line, as "`<command>`: <error>". A
    /// `refused` finding drops its `failed` entry too, and one whose earlier
    /// cause is `environment` with no command is given `implementation` in
    /// `causes`.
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
        /// Of `open`, findings another review raised that this verify was not sent.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unsent: Vec<FindingId>,
        /// The `review` node whose findings this verify judged. Absent in
        /// records from before pipelines, and read as the default
        /// pipeline's first review node.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
        /// What the verify's form gave that was ignored: a `titles` key that
        /// names no pre-existing finding and no `elsewhere` string, and a
        /// pre-existing finding or `elsewhere` string not found on main as
        /// cited or on code the merge-base lacks (that finding is in `open`,
        /// t-1024, as is the `elsewhere` string's new finding with the cause
        /// `branch`, t-1034), with the `elsewhere` text: no ticket filed.
        /// Else absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    /// A role settled open findings, held for surveyor or not: written by
    /// `Store::settle_findings` with closing them and setting each one's
    /// `findings.cause` to `disputed`, which nothing changes after. `yard
    /// settle` also records the ruling as a `role` decision in that
    /// transaction, and keeps its text as `ruling`.
    #[serde(rename = "findings.settled")]
    FindingsSettled {
        findings: Vec<FindingId>,
        by: String,
        /// `disputed`: a settle closes a finding with no fix. Absent on
        /// records from before finding causes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<Cause>,
        /// The reason the findings were settled, as given with `yard settle
        /// --ruling` (console-api.md, "A ruling"); drawn on the settle's
        /// Activity line. Absent on records from before t-1036 and on an
        /// owner's or admin's settle that gave none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ruling: Option<String>,
    },
    /// A role corrected the cause a verify gave open findings of one ticket
    /// (`yard finding cause`, review-rounds.md section 1d): each takes `cause`
    /// from then on, written by `Store::set_finding_causes` to each one's
    /// `findings.cause`. `ruling` names the decision that holds the reason.
    /// When the ticket's open park is `environment` and no open finding has
    /// that cause after it, `unparked` with that `ruling` follows in the same
    /// transaction.
    #[serde(rename = "findings.cause_set")]
    FindingsCauseSet {
        findings: Vec<FindingId>,
        cause: Cause,
        by: String,
        ruling: String,
    },
    /// The PR `pr` merged; `commit` is the merge commit.
    #[serde(rename = "merge.done")]
    Merged { pr: PrNumber, commit: CommitSha },
    /// Yard is about to ask GitHub to merge `pr` at `head`: recorded before
    /// every send, so whoever holds the ticket next knows a request is out.
    /// It is unresolved until its own answer is recorded (`merge.done`, or
    /// `merge.answered`), the PR reads merged or closed, or a new head is
    /// recorded (`merge.head_moved`, `head.adopted`). An open PR at `head`
    /// and a later request's answer leave it unresolved (code-hosts.md
    /// section 1, "An answer that never comes"; t-1847).
    #[serde(rename = "merge.sent")]
    MergeSent { pr: PrNumber, head: CommitSha },
    /// The newest `merge.sent` for `pr` at `head` did not merge, and cannot:
    /// GitHub refused it, or it was never sent. Settles that one request and
    /// no earlier one. A refusal's own event (`merge.refused`, a park)
    /// follows it.
    #[serde(rename = "merge.answered")]
    MergeAnswered { pr: PrNumber, head: CommitSha },
    /// Work that can add commits is due while a merge at `head` is
    /// unresolved: yard pushes an empty commit onto `head` before anything
    /// else. Recorded before the push, so a pass that dies or gets no answer
    /// is finished by the next.
    #[serde(rename = "merge.head_moving")]
    MergeHeadMoving { pr: PrNumber, head: CommitSha },
    /// `pr` read open at `commit`, the empty commit pushed onto `from`: no
    /// merge sent at `from` can land. `commit` is the pushed head now, not
    /// checked and not reviewed.
    #[serde(rename = "merge.head_moved")]
    MergeHeadMoved {
        pr: PrNumber,
        from: CommitSha,
        commit: CommitSha,
    },
    /// GitHub refused to merge the PR at `commit` as it stands (405), saying
    /// `message`. The pass ends as a wait at the merge step and the next reads
    /// the PR again. When that read says the branch is behind its base
    /// (`mergeable_state` `behind`) and the refusal was on the pushed commit,
    /// main is merged as for a conflict. `count` is how many refusals the
    /// record shows, this one included, since the last `merge_refused` park;
    /// the fifth parks with `merge_refused` (#172), and the park holds until
    /// its unpark, which starts the fold's count again (#89).
    #[serde(rename = "merge.refused")]
    MergeRefused {
        commit: CommitSha,
        message: String,
        count: u32,
    },
    /// The repo's `merge_check` failed at the merge step on `commit`, the
    /// pushed head merged with the base branch's `base` as fetched then (`None`
    /// when the branch already held the base's head, and `commit` is the pushed
    /// head). `output` is the last 200 lines of its log, as a failed check's
    /// repair is given. A failed check on the merge with main: a `check.failed`
    /// (or a `job_failed` park) follows it in the same transaction, and a merge
    /// it made goes in before it as `wait_ci.merged_main_before_rerun`.
    #[serde(rename = "merge_check.failed")]
    MergeCheckFailed {
        commit: CommitSha,
        base: Option<CommitSha>,
        output: String,
    },
    /// Close the ticket with no merge: won't-do, duplicate, split, a cause that
    /// changed, an abandoned lane; `quiet`, by `yardd`, for a `sighting` hold
    /// that lasted the repo's `quiet_close`; `already_on_main: ...`, by
    /// `yardd`, for a branch whose diff against main is empty, naming main's
    /// commit that carries the change when one is found (pipeline.md, "Already
    /// on main"). `into`, present only from `yard
    /// ticket close --into`, is the open ticket of the same repo that covers it
    /// (identities.md, `ticket close`). Appended by whoever decides it, or by
    /// `yard ticket close`, which also drops any live claim in the same
    /// transaction and, on a ticket with nothing on a host or GitHub to save or
    /// close, closes it there (the sync notes and closes its issue,
    /// `note_owed`), ending in `after_merge.done` (identities.md, D-830-1).
    /// Otherwise the conductor then runs the after-merge step with `reason` as
    /// the resolution. `yardd` launches it even while the ticket has open
    /// blockers.
    #[serde(rename = "close.requested")]
    CloseRequested { reason: String, by: String },
    /// A questions job ended with a split (pipeline.md, "Splitting a big
    /// ticket"): `slices` were filed in order, each blocked by the one
    /// before, and `parent` closes. Recorded on the parent and on each
    /// slice; a ticket listed in `slices` is a slice, which no questions
    /// job splits again. `estimate` is the job's estimate of the lines.
    #[serde(rename = "ticket.split")]
    TicketSplit {
        parent: TicketId,
        slices: Vec<TicketId>,
        estimate: u32,
    },
    /// The park's taker ruled at a `too_big` park that the ticket stays
    /// whole, saying why in `ruling`: the size backstop passes it from here
    /// on. Appended with the `unparked` that releases the park.
    #[serde(rename = "ticket.whole")]
    TicketWhole { by: String, ruling: String },
    /// After a close request, first sub-step: the PR `pr` is closed, by this
    /// pass with a comment naming the reason, or found closed without a merge
    /// (no comment). A PR merged by hand makes the ticket merged, so this is
    /// not written.
    #[serde(rename = "after_merge.pr_closed")]
    PrClosed { pr: PrNumber },
    /// After merge, the resolution note is on the issue `issue`.
    #[serde(rename = "after_merge.noted")]
    ResolutionNoted { issue: IssueNumber },
    /// After merge, second sub-step: the issue `issue` is closed. Not appended
    /// when the repo's `close_issue` leaves the issue open (repos.md
    /// section 2).
    #[serde(rename = "after_merge.issue_closed")]
    IssueClosed { issue: IssueNumber },
    /// After merge, third sub-step: the worktree at `path` and its build output
    /// are gone.
    #[serde(rename = "after_merge.worktree_removed")]
    WorktreeRemoved { path: std::path::PathBuf },
    /// A host check is about to make its `<ticket>-check` scratch checkout on
    /// `host`: recorded before it runs, so a check that never passes still
    /// leaves the host named for the close and the sweeps to clean (repos.md
    /// section 2, t-1065).
    #[serde(rename = "host_check.worktree_made")]
    CheckWorktreeMade { host: String },
    /// A host check of `step` on `commit` started on `host`, connected and
    /// accepted, and lost it before it ended. The pass waits on the host; a
    /// second in a row parks `environment` (parks.md section 1, t-1471).
    /// `job` is the ticket's latest check job then: one found gone later is
    /// this same loss.
    #[serde(rename = "host_check.lost")]
    HostCheckLost {
        step: Step,
        commit: CommitSha,
        host: String,
        job: Option<JobId>,
    },
    /// A host check of `step` ran to its end on `host` after a
    /// `host_check.lost` there, which counts no more. A loss on another host
    /// still counts.
    #[serde(rename = "host_check.completed")]
    HostCheckCompleted { step: Step, host: String },
    /// The host check `check` on `host` failed on `commit`: written with the
    /// `check.failed` of its job `job`, in one write. A first one sends the
    /// fix to the ticket's own host; a later one of the same `check`, with a
    /// build or fix job done in between, marks the ticket for `host`. An
    /// unpark with a ruling starts the count again.
    #[serde(rename = "host_check.failed")]
    HostCheckFailed {
        job: JobId,
        commit: CommitSha,
        check: String,
        host: String,
    },
    /// After merge or close, beside the worktree's removal: the ticket's
    /// worktrees on `host`, where one of the repo's `host_checks` ran for it,
    /// are gone, its `<ticket>-check` scratch checkout with them (repos.md
    /// section 2, t-1065). Appended by the close, or by the sweep at the
    /// host's next registration, or yardd's next start for a host it runs
    /// in-process, when the host did not answer at the close.
    #[serde(rename = "after_merge.check_worktree_removed")]
    CheckWorktreeRemoved { host: String },
    /// After merge, before the branch's delete removes its wip ref: that ref
    /// held a save commit, `commit`, the last pushed head does not hold.
    /// Appended with a yardd `note` "Saved work <sha> was not used" to the
    /// filer in one transaction, before the wip ref is deleted, so a stop
    /// between the two cannot lose the note; a retry after the delete that
    /// finds it skips the lookup and notes nothing twice (parks.md section 3,
    /// D-747-1). A failed lookup is an error and the ref stays. Like
    /// `after_merge.branch_deleted`, an annotation.
    #[serde(rename = "after_merge.save_unused")]
    SaveUnused { commit: CommitSha },
    /// After merge, the remote lane branch `branch` is gone (already gone is
    /// success).
    #[serde(rename = "after_merge.branch_deleted")]
    BranchDeleted { branch: String },
    /// After merge is finished; `unblocked` are the ids of the tickets it
    /// unblocked.
    #[serde(rename = "after_merge.done")]
    AfterMerge { unblocked: Vec<TicketId> },
    /// The conductor found the branch's diff under a deep path of the repo,
    /// `paths`, and raised the ticket's review tier to `to` (`deep`). Written
    /// once, the first time a job launches with the diff in place. It holds for
    /// the rest of the ticket; the effective tier is the higher of the set tier
    /// and this raise.
    #[serde(rename = "tier.raised")]
    TierRaised { to: Tier, paths: Vec<String> },
    /// The merge step found the pushed head `head`'s diff touches the repo's
    /// `second_review` prefixes (`paths`, the files under them) or files that
    /// change what a required check does (`check`, absent when empty)
    /// (`docs/design/move.md`, "A second review for named paths"). Written when
    /// a merge first finds a head so, and again when the head, what it touches
    /// or the repo's `role` changes. With `paths` alone and no approval of
    /// `head` by `role`, the `second_review` node runs a code review by a model
    /// family none of the ticket's build, fix and first review (`code_review`,
    /// `behaviour_review`) jobs used, a first review attempt that failed
    /// included; its `review.done` names `node` `second_review`, and its
    /// findings go through the usual fix rounds, verified as that node's. With
    /// `check`, only an approval lets the head merge.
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
    /// `role` approved the head `head` for merge (`yard approve` by the repo's
    /// `second_review.role`). It counts only while `head` is the head being
    /// merged and `role` is the repo's current `second_review.role`: a new head
    /// needs a new approval, unless it carries (`second_review.carried`). It
    /// is an annotation: it leaves a park the ticket's last record. Not a
    /// conductor event.
    #[serde(rename = "second_review.approved")]
    SecondReviewApproved { role: String, head: CommitSha },
    /// The merge step carried `role`'s approval of `from` to the head being
    /// merged, `to` (move.md, "A second review for named paths"): every
    /// commit after `from` up to `to`, first parent, is a merge of main, and
    /// the diff of `to` against where it left main is byte-identical to that
    /// of `from`. It then counts as `role`'s approval of `to`.
    #[serde(rename = "second_review.carried")]
    SecondReviewCarried {
        role: String,
        from: CommitSha,
        to: CommitSha,
    },
    /// The model job `job` of `kind` failed without reaching a model, as `rule`
    /// shows, or is a build (not a check repair or a merge) that the runner
    /// read as succeeded, whatever its text says, with no `yard job end`
    /// recorded (`rule` `no_result`; a harness failure or a timeout follows the
    /// failed-job rules in contracts.md instead), and the conductor starts it
    /// once more; or it failed on its provider's limit (`rule` `quota`), and
    /// the conductor starts it on the next entry of its list; or its context
    /// filled up (`rule` `context_full`), and the conductor starts it once
    /// with reading limits, one such retry per step since the last unpark;
    /// or a build ended `blocked` of kind `other` with nothing changed
    /// (`rule` `gave_up`), and the build moves once to the next model.
    /// `commit` is the head it ran on, absent before the build: the other
    /// rules give one retry per kind and commit.
    #[serde(rename = "job.retried")]
    JobRetried {
        job: JobId,
        kind: JobKind,
        rule: String,
        #[serde(default)]
        commit: Option<CommitSha>,
        /// For a job that lost Fiber's hub: the id of the session it left
        /// behind, when the stop before the retry failed, so that session
        /// may still be running (`docs/design/parks.md`, section 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        may_still_run: Option<String>,
        /// Under `gave_up`: the entry the job ran on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Under `gave_up`: what the job said when it quit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// Under `gave_up`: the entry the build moves to; none when the
        /// others are out for now and the ticket waits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// The start of a job that picks no model (a check): `revision` is the
    /// ticket revision its brief was built from, read in the transaction that
    /// appends this, as for `job.model_picked`. A job left with inputs written
    /// for another revision than the one it would start on, by a pass that died
    /// before its supervisor took them, is stopped and ended as failed, and
    /// another job takes its place; neither start event names a revision the
    /// job's inputs do not hold. It neither joins nor breaks a no-progress run.
    #[serde(rename = "job.started")]
    JobStarted { job: JobId, revision: i64 },
    /// The check `job` holds build slot `slot`, numbered from 1, and runs in
    /// that slot's checkout (repos.md section 3). Appended once the check has
    /// started, after its `job.started`. A restart that finds the check running
    /// keeps it on that slot number. It neither joins nor breaks a no-progress
    /// run.
    #[serde(rename = "check.started")]
    CheckStarted { job: JobId, slot: u32 },
    /// Member `member` of a `group` node parked on `head`, the park being `park`
    /// (its fields are the payload's own, as `parked` has them). The ticket is
    /// not parked by it: the other members run on, and the `parked` written
    /// once all have ended names every member parked. It holds while `head`
    /// is the head, until an unpark or a placement (parks.md section 1b). It
    /// neither joins nor breaks a no-progress run.
    #[serde(rename = "member.parked")]
    MemberParked {
        member: String,
        head: CommitSha,
        #[serde(flatten)]
        park: ParkReport,
    },
    /// The check job `job` had not ended when the ticket was placed at a step
    /// that writes code (`build`, `fix`, `repair`), so its commit is about to
    /// be replaced (t-1964). Written in the placement's transaction. The job
    /// takes no build slot, is stopped if it runs, and its end is not read:
    /// it parks nothing, spends no retry and is no failed check.
    #[serde(rename = "check.superseded")]
    CheckSuperseded { job: JobId },
    /// The entry (`model`, `provider`) the model job `job` starts on, picked
    /// from its step's list at the ticket's tier when it starts, and in
    /// `skipped` each entry passed over before it with `why`
    /// (`docs/design/models.md`, section 3). `revision` is the ticket revision
    /// the job's brief was built from; absent on a record from before it. With
    /// `session` `new`, `why` says why the lane's session could not be resumed:
    /// `model` (the job runs on another model), `harness` (another harness),
    /// `host`, `worktree` (its path changed), `refused` (the runner cannot
    /// resume it: its session file is gone), `reset` (`yard session reset`),
    /// `cut` (the retry of a cut-short job) or `size` (past its harness's
    /// cache TTL with a transcript over `[jobs] resume_max_tokens`,
    /// `docs/design/pipeline.md` section 4, "The session-age rule"); no `why`
    /// for the lane's first.
    /// A `fresh` session is every review and verify, and the question pass.
    ///
    /// Appended before the job starts; it neither joins nor breaks a
    /// no-progress run. It is the job's start: the conductor reads the ticket's
    /// revision in the transaction that appends it, and when an edit came after
    /// the brief was built, builds the brief again from the new text, keeping
    /// what followed the old, before the job runs.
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
        /// The usable entries marked equal whose paces the pick compared,
        /// the one taken included, in list order (models.md, section 3).
        /// Absent when it compared none. An entry both here and in `skipped`
        /// was passed over on its pace alone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paces: Vec<Paced>,
        /// The session the job runs in (`docs/design/pipeline.md`, section
        /// 4): `resumed`, the lane's author session; `new`, a new author
        /// session; `fresh`, one that ends with the job. Absent from a
        /// record from before it was kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// Why a `continue` node started a new session: `first`, `model`,
        /// `harness`, `worktree`, `refused`, `reset` or `context` (the retry
        /// of a job whose context filled up; a `fresh` node's retry too).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// The role whose `yard unpark --model` pinned the step to this
        /// entry (models.md, section 3); absent for a pick over the list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chosen_by: Option<String>,
        /// Under `[models] review_family = "prefer_different"`, a review,
        /// behaviour, verify or plan verify job, a second review included,
        /// picked on a family that wrote what it reads (the planner's, for a
        /// plan verify). Left out when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        author_family: bool,
    },
    /// `yard job stop --why` (or `job cancel`) stopped the job `job`, which had
    /// not ended. `head` and `uncommitted` are the worktree's head and the
    /// paths of its uncommitted files, read before the stop (absent and empty
    /// when it has no worktree; records from before ticket 17 carry none of
    /// these). Appended by yardd before the stop, not by the conductor, which
    /// sends the role that takes the `stopped` park (flywheel unless a `parks`
    /// list holds `stopped`) a `report` with `why` unless that role stopped it.
    /// A close's own stop records `why` `ticket closed` and sends no report; it
    /// appends the event before it stops the job, and not again for a job that
    /// already has one. A worktree that cannot be read (as against one that is
    /// absent) stops nothing: the command fails and names the error.
    ///
    /// When that job ends, failed or not, the conductor parks with `stopped`
    /// for that role (`seen`: the job was stopped by `by`), with no retry and
    /// no check repair; and a `job.stopped` with no `parked` or `unparked`
    /// after it parks the next position, so a stop that lands while the job's
    /// end is being written still parks (#181). A job that ended before its
    /// stop began ended by itself: it is not recorded as stopped, and the
    /// command names it and exits non-zero. A job that ends after the stop
    /// began is taken as ended by it and is recorded, even when the conductor
    /// has already recorded its end.
    ///
    /// `yard job stop` and `yard lane stop` each record `job.stopped` once per
    /// job: a job an earlier `job.stopped` names that the store never ended is
    /// ended lost (D-883-1) with no second event, and a ticket with no job
    /// running whose newest job an earlier stop stopped has nothing to stop,
    /// which succeeds with a note (t-888). They send that role the `report`
    /// with the headline yard builds (console-api.md, Headlines), and print
    /// that the job was stopped. A failure to post that report after the stop
    /// is recorded is printed as a warning and the command exits 0, never an
    /// error that invites a retry, which would record the stop again.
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
    /// The running job `job` ran `yard job end <outcome> --form <file>`
    /// (`docs/design/pipeline.md`, section 2), and its form, checked against
    /// its node's form (section 3) and leak-scanned, is the `handoffs` row
    /// `handoff`. Appended with the row in one transaction by
    /// `Store::end_job_with_form`, while the job runs, not by the conductor. It
    /// refuses, writing nothing, a token minted for another job or for none
    /// (the token's scope names its job's key), a job of another lane's ticket,
    /// a job that has ended without a recorded handoff, and a form with a
    /// fault, one line per fault naming its field. An identical repeat for the
    /// same job, outcome and leak-scanned JSON form returns the recorded
    /// handoff without appending an event; a different outcome or form is
    /// refused. Only the lane running the job, or a review or verify by the
    /// reviewer job's token minted for it, may run it.
    ///
    /// The `--form` file must sit outside the job's worktree (yard sets
    /// `YARD_WORKTREE` in a model job's environment), normally under `$TMPDIR`
    /// with every other scratch file the job writes, and `yard job end`
    /// refuses, before asking `yardd`, a path that resolves inside that
    /// worktree wherever the command runs, symlinks and `..` included, naming
    /// the path as given and as resolved (`src/cli/form_path.rs`); a job with
    /// no worktree is not checked.
    ///
    /// A review's form gives `findings`, a list of `{text, cause}`; a verify's
    /// names every open finding of the ticket, which is what it was sent, as
    /// `open` or `closed`, with optional `new` (each a text, or `{text,
    /// blocks_main}` on a red main's fix), `surveyor`, `preexisting`, `causes`,
    /// `elsewhere`, `quotes` and `titles` (the title of each ticket filed, by
    /// finding id or `elsewhere:<index>`; one missing, empty or over 80
    /// characters falls back to a title cut from the finding's text, and a key
    /// naming no pre-existing finding or `elsewhere` string is ignored and
    /// recorded as `warning` on `verify.done`, `docs/design/descriptions.md`
    /// section 6); each ends `approved` when it leaves nothing open and
    /// `findings` otherwise, and a form that breaks the rules the `yard-review`
    /// and `yard-verify` blocks had is refused naming its field
    /// (`src/store/reviewer_forms.rs`). It neither joins nor breaks a
    /// no-progress run.
    #[serde(rename = "job.ended")]
    JobEnded {
        job: JobId,
        outcome: String,
        handoff: i64,
    },
    /// A close of a ticket that had not merged saved the worktree as `commit`
    /// under `reference` (`refs/yard/closed/<ticket>`) on the remote: it
    /// committed the worktree, uncommitted and untracked files included and
    /// ignored ones left out, through a temporary index without moving the
    /// branch, the index or any file, and pushed it. Appended before the PR is
    /// closed and before anything is removed, and again on every try while the
    /// worktree is there, so the ref holds the worktree as the last try found
    /// it; a PR GitHub shows merged outside yardd has its work on main and
    /// saves nothing. `yardd` deletes the ref 30 days on. When the commit or
    /// the push fails, nothing is closed or removed and the ticket parks
    /// `job_failed` for the closer. A ticket with no worktree has nothing to
    /// save. `yard ticket show` prints the ref.
    ///
    /// Before the push, the push step's compare runs on the commit to be saved,
    /// against the remote branch's head and the base branch: a workflow change
    /// is not pushed, `close.held` is recorded and the ticket parks
    /// `workflow_edit` at `after_merge` for that reason's taker, `seen` naming
    /// the ref, the commit and the paths, the close request standing; a save
    /// GitHub refuses for want of `workflows` parks the same way, with GitHub's
    /// message in `seen`. A `yard unpark` of that park keeps the close and
    /// saves again with no compare (the taker pushed the change to the ref with
    /// a `workflows` token): an accepted save appends `close.saved` and the
    /// close goes on, a refused one parks again with the refusal. `yard
    /// unpark --ruling` on it is refused and the park stays. Another `ticket
    /// close` tries the close again; `yard unpark` ends the request instead, so
    /// the stopped job's step runs again and a later `ticket close` asks anew.
    #[serde(rename = "close.saved")]
    CloseSaved {
        reference: String,
        commit: CommitSha,
    },
    /// `yardd` deleted `reference`, the ref a close saved the work under, 30
    /// days after the close (`after_merge.done`), not after the save.
    #[serde(rename = "close.saved_deleted")]
    CloseSavedDeleted { reference: String },
    /// The conductor stopped. This is a record, not a state: the next pass
    /// derives the same step and tries it again. `step`, `reason`, `seen` and
    /// `logs` say where and why; `for` is the taker. The store call that
    /// appends `parked` or `spend.stopped` sets `for`, and the `spend.stopped`
    /// payload gains it too: the role whose `[roles.<name>] parks` lists the
    /// reason, else the default table of `docs/design/parks.md` section 2
    /// (`questions` and `spec_gap` to the ticket's `filed_by` when it is a
    /// configured role, else surveyor; `workflow_edit` to the first role in
    /// config order holding the `workflows` grant, else `owner`). A second park
    /// with the same reason while the park's topic is open keeps the topic and
    /// its taker as `for`; a different reason recomputes it. A `stopped` park
    /// after a role's `yard job stop` or `yard lane stop` also carries
    /// `stopped_by`, that role, and starts no run of it (parks.md section 2,
    /// "A role's own stop").
    #[serde(rename = "parked")]
    Parked(ParkReport),
    /// A role (`by`) has seen the round alert (`yard ack`, to acknowledge
    /// before round 6 is reached); the stop at round 6 no longer applies. `yard
    /// unpark` of a `round_limit` park appends it first, `by` the unparking
    /// actor, owner included. Under a fix limit's `per_unpark` it admits
    /// that many rounds from the next one, and never one past `max_round`,
    /// where an ack or unpark is refused (pipeline.md section 1).
    #[serde(rename = "rounds.acknowledged")]
    RoundsAcknowledged { by: String },
    /// A role (`by`) let a parked ticket go on: `yard unpark` (with or without
    /// `--ruling` or `--override`) or `yard answer`. `ruling`, absent when
    /// none, names the role decision that came with it: the unpark's
    /// `--ruling`, its `--override --decision`, or the newest decision recorded
    /// since the park it releases (#274). `findings`, absent when none: with a
    /// `ruling` given on the unpark, the open `spec_gap` findings no earlier
    /// `unparked` named, which the ruling answers: they park the ticket no more
    /// (review-rounds.md, section 1d). `not_a_gap`, absent when false, says the
    /// ruling pointed at a document that already settled them (`yard
    /// unpark --not-a-gap`), and `causes`, absent when none, holds the cause it
    /// gave each: `implementation`, which the fold takes as the finding's cause
    /// (section 1f). `waive_proof` clears the proof for the ticket. With
    /// `recheck`, a failure goes to the repair with the `ruling` when there is
    /// one.
    ///
    /// `override` {`decision`, `command`, `text`, `decided_by`, `ratified_by`},
    /// on an override that is not `--ran`: the next job's brief tells it to run
    /// `command` once, word for word, and a `denied` park its job writes for
    /// the same command carries `refused_twice: true`.
    ///
    /// `yardd` launches a ticket with a `parked` or `spend.stopped` record only
    /// once this or `close.requested` follows the last of them; any other
    /// record after it (`tier.set`, `rounds.acknowledged`, `findings.settled`)
    /// leaves the ticket stopped.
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
        /// `yard unpark --recheck` on a check-step `job_failed` park, or a
        /// `host_fit` park there with a failed check on the head: the host,
        /// not the change, failed the check, so it runs again
        /// before any repair. A pass goes on; a failure goes to the repair
        /// (parks.md section 3a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recheck: bool,
        /// `yard unpark --why`: the reason, shown on the ticket's Activity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// The sha of a held workflow commit pushed by hand
        /// (identities.md section 5), shown on the ticket's Activity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pushed: Option<String>,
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
    pub(crate) model: String,
    pub(crate) provider: String,
}

/// An entry a pick compared with its equals: the entry as `<model>[:<effort>]`
/// and its subscription's pace in hundredths, so 110 is 1.1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paced {
    pub(crate) model: String,
    pub(crate) pace_pct: i64,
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
    pub(crate) fn name(self) -> &'static str {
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
    pub(crate) model: String,
    pub(crate) why: String,
}

/// The node an event is of and the outcome it records, as stored beside its
/// payload (`docs/design/pipeline.md`, "How the position is derived").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) node: String,
    pub(crate) outcome: &'static str,
}

/// The default pipeline's `review` node that runs `kind`: the code review
/// also stands for a merge resolution's review and a verify.
pub fn default_review_node(kind: ReviewKind) -> &'static str {
    match kind {
        ReviewKind::Behaviour => "behaviour_review",
        ReviewKind::Code | ReviewKind::Verify | ReviewKind::Merge => "code_review",
    }
}

/// Whether an `unparked`'s `ruling` names a decision (`D-<ticket>-<n>`)
/// and so is one the fold acts on, or is a role's plain reason.
pub fn names_decision(ruling: &str) -> bool {
    let mut parts = ruling.split('-');
    let digits = |part: Option<&str>| {
        part.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    parts.next() == Some("D")
        && digits(parts.next())
        && digits(parts.next())
        && parts.next().is_none()
}

impl Event {
    /// The default pipeline's `job` node this event is the result of, by
    /// its brief; `None` for an event no job node writes.
    pub(crate) fn default_job_node(&self) -> Option<&'static str> {
        match self {
            Event::QuestionsAsked { .. } => Some("questions"),
            Event::Diagnosed { .. } => Some("diagnose"),
            Event::Built { .. } => Some("build"),
            Event::CheckRepaired { .. } => Some("repair"),
            Event::Fixed { .. } | Event::CheckFixed { .. } => Some("fix"),
            Event::Planned { .. } => Some("plan"),
            Event::PlanVerified { .. } => Some("plan_verify"),
            _ => None,
        }
    }

    /// The default pipeline's node this event is of, and the outcome its
    /// name implies; `None` for an event no node writes as its result. A
    /// stored event with no `node` reads as this.
    pub(crate) fn mark(&self) -> Option<Mark> {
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
            | Event::Fixed { node, .. }
            | Event::CheckFixed { node, .. }
            | Event::Planned { node, .. } => mark(
                node.as_deref()
                    .unwrap_or_else(|| self.default_job_node().unwrap_or_default()),
                "done",
            ),
            Event::PlanVerified { findings, node, .. } => mark(
                node.as_deref().unwrap_or("plan_verify"),
                if findings.is_empty() {
                    "done"
                } else {
                    "findings"
                },
            ),
            Event::Checked { .. } | Event::CheckRerunPassed { .. } => mark("check", "pass"),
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
                        | "check.fixed"
                        | "fix.done"
                        | "plan.done"
                        | "plan_verify.done"
                        | "review.done"
                        | "verify.done"
                        | "verify.findings_kept"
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
        // An older `unparked` kept a bare unpark's reason as `why`; it reads
        // as the `ruling` (console-api.md, "A ruling"), with no migration.
        if let Event::Unparked { ruling, why, .. } = &mut event
            && ruling.is_none()
        {
            *ruling = why.take();
        }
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
                | Event::Fixed { node, .. }
                | Event::CheckFixed { node, .. }
                | Event::Planned { node, .. }
                | Event::PlanVerified { node, .. } = &mut event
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

/// A ticket in `wait_ci` parked so a red main's fix takes its lane: `{by,
/// for}`, `by` `yardd` and `for` the fix's ticket id (ci-throughput.md, section
/// 6; order.md section 3). The dispatcher appends it in the same transaction as
/// the `evicted` park. Not folded into the position. The dispatcher unparks it
/// with `unparked` when a lane frees on its host or the fix merges or closes.
pub const TICKET_EVICTED: &str = "ticket.evicted";
/// A run of this ticket's PR cancelled to free a runner for a red main's fix
/// (order.md section 4): `{run, attempt, for, saved_secs}`. `attempt` is the
/// attempt yard cancelled, read from the run when it cancels; `for` the fix's
/// ticket id; `saved_secs` its workflow's median less the time it had run, or
/// null (measure 8 of ci-throughput.md section 7). The run gives no verdict
/// until requeued: the position folds it, so a failure of that run before that
/// attempt, or one at that attempt or later that ended `cancelled`, is no
/// verdict, and the ticket waits on it as on a rerun's old attempt. GitHub
/// cancels a run's current attempt, not a named one, so a later attempt ended
/// `cancelled` is read as this cancel; a later attempt that failed is judged
/// (t-913, D-913-1). An event without `attempt` makes any attempt of the run
/// that ended `cancelled` no verdict.
pub const CI_CANCELLED_FOR_FIX: &str = "ci.cancelled_for_fix";
/// A run cancelled for a fix, either started again or no longer owed:
/// `{run, attempt, for, reason?}`. `reason` says why no rerun was asked
/// when the run is no longer on the PR head or the cancel was refused. A
/// refused cancel removes no-verdict protection for that attempt.
pub const CI_REQUEUED: &str = "ci.requeued";

/// The one rerun yard asked of a PR run that ended `cancelled`: `{run,
/// attempt}`, the attempt that was cancelled. Written before the request. The
/// run ended `cancelled` on a later attempt parks the ticket; an unpark
/// forgets the record.
pub const CI_CANCELLED_RERUN: &str = "ci.cancelled_rerun";

/// Whether `name` is one of yardd's notes on a red main's fix going first, or
/// on the rerun of a cancelled run.
/// They are yardd's, not the ticket's: they neither join nor break a run.
pub fn is_fix_first_note(name: &str) -> bool {
    [
        TICKET_EVICTED,
        CI_CANCELLED_FOR_FIX,
        CI_REQUEUED,
        CI_CANCELLED_RERUN,
    ]
    .contains(&name)
}

/// The host and source of a sighting CI made, and of one recorded before
/// `flake.seen` named either.
fn ci() -> String {
    "ci".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket_state::step::{ParkReason, Step};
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
            jobs: Vec::new(),
            build_failed: Vec::new(),
            tests: Vec::new(),
        };
        let (name, payload) = failed.to_row().unwrap();
        assert_eq!(name, "wait_ci.failed");
        assert_eq!(
            payload,
            json!({"commit": "c1", "checks": ["test"], "rerun_failed": true, "new": ["t::a"]})
        );
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), failed);
        let logged = Event::CiFailed {
            commit: CommitSha("c1".to_string()),
            checks: vec!["test".to_string()],
            rerun_failed: false,
            new: Vec::new(),
            jobs: Vec::new(),
            build_failed: Vec::new(),
            tests: vec!["t::a".to_string(), "job:ci/lint".to_string()],
        };
        let (_, payload) = logged.to_row().unwrap();
        assert_eq!(payload["tests"], json!(["t::a", "job:ci/lint"]));
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), logged);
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
            unsent: Vec::new(),
        };
        let (name, payload) = verify.to_record().unwrap();
        assert_eq!(payload["node"], "behaviour_review");
        assert_eq!(payload["outcome"], "approved");
        assert!(payload.get("unsent").is_none());
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), verify);
        // One with no node is the first review node's, as before.
        let old = row("verify.done", json!({"job": 5, "commit": "c2", "open": []}));
        let event = Event::from_row(&old).unwrap();
        assert_eq!(event.mark().unwrap().node, "code_review");
        assert!(matches!(event, Event::Verified { unsent, .. } if unsent.is_empty()));
        let mut scoped = verify;
        if let Event::Verified { open, unsent, .. } = &mut scoped {
            open.push(FindingId(9));
            unsent.push(FindingId(9));
        }
        let (name, payload) = scoped.to_record().unwrap();
        assert_eq!(payload["unsent"], json!([9]));
        assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), scoped);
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
                why: None,
                pushed: None,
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
                why: None,
                pushed: None,
            }
        );
    }
}
