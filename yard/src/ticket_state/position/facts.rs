//! The facts a ticket's event record folds into.

use super::super::event::{Event, MainRedSnapshot};
use super::super::evidence::Note as EvidenceNote;
use super::super::measure::Full;
use super::super::step::{ParkReason, ParkReport, Step};
use crate::ports::git::Worktree;
use crate::ports::github::RunAttempt;
use crate::ports::job_runner::{Diagnosis, JobKind};
use crate::ticket_state::values::{Cause, ReviewKind};
use crate::types::{CommitSha, FindingId, JobId, PrNumber, Tier};

/// What failed in a local check that names nothing.
pub(crate) const UNNAMED_CHECK: &str = "check";

/// A run `ci.cancelled_for_fix` records. The cancel endpoint takes only the
/// run, so GitHub may have cancelled a later attempt than `attempt`: a
/// later attempt that ended `cancelled` is that cancel too (t-913).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CancelledRun {
    pub(crate) run: i64,
    /// The attempt yard cancelled, read from the run when it cancelled.
    /// `None` in an event written without it: then any attempt of the run
    /// that ended `cancelled` is no verdict.
    #[serde(default)]
    pub(crate) attempt: Option<u32>,
}

impl CancelledRun {
    /// A failed check of `run` with `conclusion` gives no verdict: an
    /// attempt before or at the one cancelled is still showing, or a later
    /// attempt ended `cancelled`. A later attempt that
    /// failed on its own is a real failure.
    pub(crate) fn hides(&self, run: RunAttempt, conclusion: Option<&str>) -> bool {
        if run.run != self.run {
            return false;
        }
        let cancelled = conclusion == Some("cancelled");
        match self.attempt {
            Some(attempt) => run.attempt <= attempt || cancelled,
            None => cancelled,
        }
    }
}

/// What the event record says, folded into one value. The store keeps it: see
/// `kept.rs` for what a new field or a changed one needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Facts {
    /// Failed history comparisons for this head, in consecutive attempts.
    pub ci_history_failures: Option<(CommitSha, u32, crate::types::RunId)>,
    /// The parks members of a `group` node recorded (`member.parked`) since
    /// the last unpark or placement, one per member.
    pub member_parks: Vec<MemberPark>,
    /// The review trust counter, read with the events (identities.md, the
    /// amendment of 2026-12-06): an act that posts `yard/review` or merges
    /// reads it again under the review gate and does neither if it moved.
    /// Set by the pass, not by the fold.
    #[serde(skip)]
    pub(crate) review_epoch: i64,
    pub worktree: Option<Worktree>,
    /// The question pass ran.
    pub(crate) questions_asked: bool,
    /// The questions it found; none means it passed straight through.
    pub questions: Vec<String>,
    /// Surveyor settled the questions.
    pub questions_answered: bool,
    /// Where the diagnosis report is.
    pub(crate) diagnosis: Option<String>,
    /// The last diagnosis's verdict; `None` for a record from before
    /// verdicts, which reads as a confirmed cause.
    pub(crate) verdict: Option<Diagnosis>,
    /// A build has completed since the most recent diagnosis.
    pub(crate) diagnosis_built: bool,
    /// An `unparked` with a ruling came after the last diagnosis: a role
    /// gave the cause, and the build goes on with it.
    pub(crate) cause_ruled: bool,
    /// The record holds a `diagnose.again`: the diagnosis that follows it
    /// runs on the `diagnose` step's `deep` list, and no role may ask again.
    pub(crate) diagnosed_again: bool,
    /// The next diagnosis runs on the `deep` list: a `diagnose.again` came
    /// after the last `capture.filed` and `ticket.reopened`.
    pub(crate) diagnose_deep: bool,
    /// The capture tickets a role filed on the ticket's `cause_not_found`
    /// parks (`yard ticket capture`), oldest first.
    pub(crate) captures: Vec<crate::types::TicketId>,
    /// Every cause a diagnosis that found none ruled out, oldest first,
    /// each once: the next diagnosis's brief carries them.
    pub(crate) ruled_out: Vec<String>,
    /// A sighting opened the ticket again after a `quiet` close.
    pub(crate) reopened: bool,
    /// The last diagnosis confirmed a cause that fails only where the local
    /// check does not run (`local: false`), and no role has waived its
    /// proof since: the fix merges only once a CI job proves it.
    pub(crate) proof_needed: bool,
    /// The CI job that proves the fix: the diagnosis's `ci_job`, or the one
    /// a role named with `yard unpark --ci-job` since.
    pub(crate) ci_job: Option<String>,
    /// The last diagnosis named a host whose local check proves the fix,
    /// and the ticket could not be marked for it: why, as the `no_ci_job`
    /// park at `diagnose` says it (review-rounds.md, section 2c).
    pub(crate) host_refused: Option<String>,
    /// The host the last diagnosis named and the ticket was marked for: its
    /// local check is the proof, so the check runs only while the ticket is
    /// still marked for it (review-rounds.md, section 2c). A role's
    /// `--ci-job` or `--waive-proof` ends it.
    pub(crate) proof_host: Option<String>,
    /// The newest commit on the branch: the build's, then each fix's or
    /// main merge's.
    pub head: Option<CommitSha>,
    /// The commit the local check last passed on.
    pub(crate) checked: Option<CommitSha>,
    /// The kind of job that made the head, a build or a fix; `None` for a
    /// head no job made (a commit by hand, a merge of main).
    pub head_job: Option<JobKind>,
    /// The head's build or fix round has used its one check repair.
    pub repaired: bool,
    /// The local check failed on the head and a repair job is due.
    pub check_failed: Option<CheckFailed>,
    /// The failure, with its `command` node when it was a command's, that
    /// a placement at `check` dropped while the ticket was parked: a ruled
    /// unpark of that park puts it back, so its repair starts (t-1463).
    pub(crate) placed_over: Option<(CheckFailed, Option<String>)>,
    /// The tests the last failed check named, failed or still running at
    /// its timeout, kept until a check passes: the next check runs them
    /// first (ci-throughput.md section 5, "Order of tests").
    pub(crate) failed_last: Vec<String>,
    /// The commit whose check repair ended blocked by a red main
    /// (`check.main_red`): once main is green it is merged in and the check
    /// runs again.
    pub(crate) check_main_red: Option<CommitSha>,
    /// The tests and main's checks that wait is for (`check.main_red`).
    pub main_red_tests: Vec<String>,
    pub main_red_checks: Vec<String>,
    pub(crate) main_red_snapshot: Option<MainRedSnapshot>,
    /// The commits a check was lost on in a row: one entry per loss, cleared by
    /// an `unparked`, a new head and any check result that is not a loss.
    pub(crate) lost: Vec<CommitSha>,
    /// The commits a check lost its lane token on in a row (`check.lost`
    /// with `token_lost`), cleared as `lost` is.
    pub(crate) token_lost: Vec<CommitSha>,
    /// The commit last pushed.
    pub pushed: Option<CommitSha>,
    /// Every commit the record shows pushed, oldest first.
    pub(crate) pushed_all: Vec<CommitSha>,
    /// The heads of the merges sent and not resolved, oldest first, one for
    /// each request (`merge.sent`): any of them may still land, so nothing
    /// may add commits to the branch until its head has moved.
    pub(crate) merges_sent: Vec<CommitSha>,
    /// The head is being moved past `merges_sent` (`merge.head_moving`):
    /// this comes before any other step.
    pub(crate) head_moving: bool,
    pub pr: Option<PrNumber>,
    /// The commit CI was last asked to rerun failed jobs on.
    pub rerun: Option<CommitSha>,
    /// The failed tests that rerun's first attempt named.
    pub rerun_tests: Vec<String>,
    /// The pushed head CI failed on that wait_ci merged main onto, with what
    /// failed there (`wait_ci.merged_main_before_rerun`'s `failed`): a
    /// failure on a later head naming one of them again is a repeat, sent to
    /// the fix with no second merge of main or rerun (t-1104). Cleared by a
    /// build, a fix, a pass of CI, and a merge of main by wait_ci that names
    /// no failure. A repaired merge that names no failure keeps it (t-1587).
    pub(crate) ci_merged_failure: Option<(CommitSha, Vec<String>)>,
    /// The head made by an ordinary merge of main, if it is still the head.
    pub(crate) main_merged_head: Option<CommitSha>,
    /// The merge of main a failed local check made, with what failed in
    /// that check on the head merged onto
    /// (`wait_ci.merged_main_before_rerun`'s `check_failed`): a local check
    /// on that merge failing on one of them again is a repeat, sent to the
    /// repair with no second merge of main (t-1226). Replaced by the next
    /// merge of main before a rerun; it names the merge, so it is read only
    /// while that merge is the checked head.
    pub(crate) check_merged_failure: Option<(CommitSha, Vec<String>)>,
    /// How many local check failures in a row named nothing (t-1531): each
    /// that a merge of main was made for. A pass, a repair or a named
    /// failure starts the count again; a timeout leaves it.
    pub(crate) unnamed_checks: u32,
    /// The failed checks that rerun was asked for.
    pub(crate) rerun_checks: Vec<String>,
    /// The Actions runs rerun on that commit, each with the attempt asked for.
    pub rerun_runs: Vec<RunAttempt>,
    /// The Actions runs cancelled for a red main's fix, each at the attempt
    /// cancelled: a failure before that attempt, or a `cancelled` one at it or
    /// later, is no verdict, and the requeue makes the next
    /// (ci-throughput.md, section 6).
    pub(crate) cancelled_runs: Vec<CancelledRun>,
    /// The PR runs found `cancelled` whose one rerun was asked for since the
    /// last unpark, each at the attempt that was cancelled.
    pub(crate) cancelled_reruns: Vec<RunAttempt>,
    /// The commit CI was last seen green on.
    pub ci_passed: Option<CommitSha>,
    /// The kinds of review recorded: the first review is done once both the
    /// code (Standards and Spec) and the behaviour review are.
    pub reviewed: Vec<ReviewKind>,
    /// A conflict repair reset the reviews: those recorded now repeat them,
    /// until a later reset finds both kinds recorded.
    pub(crate) repeat_due: bool,
    /// Per review kind recorded since the reviews were last reset, whether
    /// it was such a repeat and had no blocking finding.
    pub(crate) clean_repeats: Vec<(ReviewKind, bool)>,
    /// The `review` nodes recorded as done, by name: one entry per review of
    /// a code or behaviour kind, the node it names or the default
    /// pipeline's of that kind.
    pub(crate) reviewed_nodes: Vec<String>,
    /// Every placement on record, with the reviews ended since: a review a
    /// placement covers has not read the head until it ends again
    /// (`Pipeline::has_read`).
    pub(crate) placed_reviews: Vec<PlacedReview>,
    /// How many `ticket.placed` this record holds, a reopened ticket's
    /// earlier ones included: the merge begins only while the store holds no
    /// more (`Store::begin_merge`).
    pub(crate) placements: u32,
    /// The `review` node each finding was raised under, with a verify's new
    /// findings under the node it was the job of.
    pub(crate) raised_under: Vec<(String, FindingId)>,
    /// The newest review of each kind and node (review-rounds.md, 1i).
    pub(crate) last_reviews: Vec<super::super::supersede::LastReview>,
    pub open_findings: Vec<FindingId>,
    /// Of the open findings, the `UNDECIDED` ones the last verify held for
    /// surveyor. The merge waits on them.
    pub surveyor: Vec<FindingId>,
    /// The head before the last fix: the fix diff is from here to `head`.
    pub(crate) fix_base: Option<CommitSha>,
    /// Where the last fix job's report is.
    pub(crate) fix_report: Option<String>,
    /// The findings the last fix was sent, when its record names them.
    pub(crate) fix_findings: Vec<FindingId>,
    /// Of those, the ones the last fix's report claims no fix for.
    pub(crate) fix_unclaimed: Vec<FindingId>,
    /// The notes on the last fix's `EVIDENCE` blocks.
    pub(crate) fix_evidence_notes: Vec<EvidenceNote>,
    /// The last fix's claims from its form: each finding it named, with
    /// its claim and line. Empty for a fix recorded before forms.
    pub(crate) fix_claims: Vec<(FindingId, String)>,
    /// The earlier job node a role's answer to a `question` park sent the
    /// ticket back to (`yard answer --then`): it runs again before the walk
    /// goes on, until a job of it ends done.
    pub(crate) sent_back: Option<String>,
    /// Each finding's latest evidence, with the fix job that gave it, in
    /// the order the findings first got one.
    pub(crate) evidence: Vec<(FindingId, JobId, String)>,
    /// The latest free evidence a fix gave, keyed by no finding, with the
    /// fix job that gave it (t-1237).
    pub(crate) free_evidence: Option<(JobId, String)>,
    /// Each finding's cause, from the last `review.done` or `verify.done`
    /// that set it. A finding with none reads as `implementation`.
    pub(crate) causes: Vec<(FindingId, Cause)>,
    /// The findings an `unparked` ruling answered as `spec_gap`: they park
    /// the ticket no more.
    pub(crate) ruled: Vec<FindingId>,
    /// Of `ruled`, the findings a ruling on a `spec_gap` park named: decided,
    /// so no verify holds them for surveyor again (t-616).
    pub(crate) gap_ruled: Vec<FindingId>,
    /// The last verify's job, and the host reading its runner took when it
    /// gave a finding the cause `environment`.
    pub(crate) verify_job: Option<JobId>,
    pub(crate) verify_reading: Option<String>,
    /// The last verify's failed command and last error line, by each
    /// finding it gave the cause `environment` (t-819).
    pub(crate) verify_failed: Vec<(FindingId, String)>,
    /// The findings the last verify added to `left_open`: an unpark of an
    /// `environment` park undoes those and no other count (t-819).
    pub(crate) verify_counted: Vec<FindingId>,
    /// The findings surveyor settled. Settlement is final: a verify that
    /// names one, before or after, does not open it again.
    pub(crate) settled: Vec<FindingId>,
    /// A fix was made since the findings were last judged.
    /// Never set with no `fix_base`: a verify needs one (t-1696).
    pub(crate) fix_unverified: bool,
    /// Findings a review raised while a fix waited on its verify, not yet
    /// sent to a fix: that verify does not judge them (pipeline.md section
    /// 1, "Groups").
    pub beside: Vec<FindingId>,
    /// The CI fixes among what the verify owed at `fix_base` reads. It
    /// lasts as long as that base does, and means nothing while
    /// `fix_unverified` is not set.
    pub(crate) ci_fix_verify: Option<CiFixVerify>,
    /// Each finding the last verify left open, with how many verifies in a
    /// row have left it open, counted from the verify that added it. An
    /// `unparked` after a `finding_stuck` park starts the counts again.
    pub(crate) left_open: Vec<(FindingId, u32)>,
    /// The findings the last verify of the fix kept open with no quoted
    /// line (D-203-1): that verify was not counted, and the next verify of
    /// the same fix is its retry, which counts as any verify does. Cleared
    /// by that retry and by a fix.
    pub(crate) unquoted: Vec<FindingId>,
    pub fixes: u32,
    /// The check-only fixes in a row (`check.fixed`) of a group's failed
    /// check, since a check passed, a fix that is a round, or an unpark.
    pub(crate) check_fixes: u32,
    /// The reason of the last park when it was one that ends a count (a
    /// merge refusal or a stuck finding), until an unpark releases it.
    pub(crate) held_park: Option<ParkReason>,
    /// A `finding_stuck`, `round_limit`, `ci_failed` or `surveyor` park
    /// released by an unpark with a ruling, and no fix since: one fix round
    /// runs before either brake parks again, and after `ci_failed` it runs
    /// in place of the rerun. Cleared by the fix, or by CI passing.
    pub(crate) fix_owed: Option<ParkReason>,
    /// Yardd sent its one CI fix round (`ci_fix.sent`) since CI last
    /// passed: a check that fails again parks `ci_failed`. Cleared by CI
    /// passing.
    pub(crate) ci_fix_sent: bool,
    /// The `ci_fix.sent` the next fix answers. Cleared by the fix or an
    /// unpark: a ruling's fix gets the ruling's brief.
    pub(crate) ci_fix: Option<CiFix>,
    /// How many times GitHub refused the merge since the last
    /// `merge_refused` park.
    pub merge_refusals: u32,
    /// Yard marked the draft PR ready (`pr.ready`): heads wait for
    /// `required_checks` from here on.
    pub(crate) marked_ready: bool,
    /// Marking the PR ready failed once on an error that may clear, since
    /// the last `pr.ready` or `unparked`.
    pub(crate) ready_retried: bool,
    /// The pushed commit and GitHub's message of the last refusal.
    pub(crate) refused: Option<(CommitSha, String)>,
    /// A build's preflight refreshed main; this head is not a build result.
    pub(crate) build_refresh_pending: bool,
    /// A merge of main that conflicted and was sent to a fix job, not yet
    /// repaired or parked: the next pass waits on or judges that job.
    pub merge_repair: Option<MergeRepair>,
    /// Every merge of main a fix job finished, oldest first, with the
    /// measure of its resolution. There is no cap: every conflict is sent to
    /// a repair, once no overlapping ticket ahead holds it.
    pub(crate) repairs: Vec<Repaired>,
    /// The head is a merge of main a fix job finished: the repair named.
    pub(crate) repaired_merge: Option<MergeRepair>,
    /// The head is a merge of main, clean or repaired, that has its one
    /// repair of a failed check (D-241-1): the lane's last build or fix goes
    /// back once, with the failed log, whatever the base shows.
    pub(crate) merge_grant: bool,
    /// The newest check job marked `check.direct`.
    pub(crate) check_direct: Option<JobId>,
    /// The newest check job whose failure goes straight to the fix
    /// (`check.to_fix`).
    pub(crate) check_to_fix: Option<JobId>,
    /// The merges of main git does not reproduce whose resolution no review
    /// has read yet, oldest first: the merge step waits on one review of them
    /// all. A later merge adds to the list; it never replaces an earlier one.
    pub(crate) resolution: Vec<MergeResolved>,
    pub(crate) acknowledged: bool,
    /// The fixes done when the last `rounds.acknowledged` was recorded: the
    /// round it admits from is the one after them. A limit's `per_unpark`
    /// counts from there.
    pub(crate) acknowledged_fixes: Option<u32>,
    pub merged: bool,
    /// The merge commit, when the conductor merged.
    pub(crate) merge_commit: Option<CommitSha>,
    /// Why the ticket is to close with no merge, when someone asked.
    pub(crate) close_reason: Option<String>,
    /// Who asked last for the close with no merge.
    pub(crate) closed_by: Option<String>,
    pub noted: bool,
    pub issue_closed: bool,
    pub worktree_removed: bool,
    /// The hosts whose worktrees of the ticket the close removed besides
    /// its own host's, where a host check ran (`after_merge.check_worktree_removed`).
    pub(crate) check_worktrees_removed: Vec<String>,
    pub pr_closed: bool,
    pub branch_deleted: bool,
    /// The unused save the close found and noted, before its delete of the
    /// wip ref (`after_merge.save_unused`).
    pub(crate) save_unused: bool,
    pub(crate) finished: bool,
    /// The tier the conductor raised the ticket to, when the diff first
    /// touched a deep path. See [`Facts::tier`].
    pub raised: Option<Tier>,
    /// The newest `second_review.due`: the pushed head it found, the
    /// `second_review` paths its diff touches, and the files that change
    /// what a required check does.
    pub(crate) second_review: Option<SecondReviewDue>,
    /// Each `second_review.approved`, and each `second_review.carried` as an
    /// approval of the head it carried to: the role and the head.
    pub(crate) approvals: Vec<(String, CommitSha)>,
    /// The newest event that counts toward `limits.no_progress`, and how many
    /// times in a row the record shows it. Every event counts, known to the
    /// fold or not, but `parked` and `job.model_picked`, which neither join
    /// nor break the run, and `unparked`, which ends it. A `fix.done` repeats
    /// the one before when its head and claims are the same, whatever its job
    /// and round; in a run of fixes the verifies, reviews and what a fix
    /// appends with its end neither join nor break it (t-803).
    #[serde(with = "super::kept::counted_event")]
    pub(crate) repeated: Option<(Event, u32)>,
    /// The head the newest check results ran on, and how many results in a
    /// row it has, with no event between but wip saves and job bookkeeping:
    /// a pass that ended without moving the head (t-762). `unparked` ends it,
    /// as any other event does.
    pub(crate) same_head_checks: Option<(CommitSha, u32)>,
    /// The model jobs started once more because they never reached a model:
    /// each kind, the head it ran on, and the rule that matched.
    pub(crate) retried: Vec<(JobKind, Option<CommitSha>, String)>,
    /// The jobs `yard job stop` stopped, and who stopped each.
    pub(crate) stopped: Vec<(JobId, String)>,
    /// The record's last event, but for those a role or the CLI adds (a tier
    /// set, a settle, an answer, a stop, a close request), is `unparked`: the
    /// pass reads the worktree's head before anything else.
    pub(crate) unparked: bool,
    /// Who stopped a job last, when no park or unpark has followed: the
    /// ticket parks next, whatever its job's end recorded meanwhile.
    pub(crate) stop_pending: Option<String>,
    /// The unpark of such a park dropped the failure and no check has ended
    /// since: a failure of that rerun parks, whatever the base shows.
    pub(crate) rerun_unchanged: bool,
    /// The ruling an `unparked` gave on a park a repair answers: a
    /// check-step `job_failed` park whose check failed, a `merge_conflict`
    /// park past the claim, or a `surveyor` park. The repair or fix job it
    /// starts names that park and the ruling in its brief. Cleared by the
    /// next park or by what ends the repair.
    pub(crate) answering: Option<String>,
    /// A ruling released a `merge_conflict` park past the claim: current
    /// main is merged on top of the branch as it stands, and a conflict goes
    /// to the merge repair, before anything else runs.
    pub(crate) merge_owed: bool,
    /// The failed check the last park reported, for a ruling's repair to
    /// answer: a check-step `job_failed` park whose check ran and failed
    /// (a repair that changed nothing, or a rerun that failed again), or a
    /// `merge_conflict` park of a repaired merge that failed its check.
    /// A lost or no-result check is none.
    pub(crate) parked_failure: Option<CheckFailed>,
    /// A check-step `job_failed` park with no recorded failure (the check
    /// failed again after its repair, or ran to no result): its log on the
    /// head, which only a ruling uses. A ruling always reaches a model job,
    /// so it starts the repair with this as the failure (t-912).
    pub(crate) parked_unrecorded: Option<CheckFailed>,
    /// The failure a plain unpark dropped to rerun the check; the rerun's
    /// failure parks with its log, so a later ruling can start the repair.
    pub(crate) rerun_failure: Option<CheckFailed>,
    /// `yard unpark --recheck` released an eligible check-step park and
    /// no check has ended since: the check runs again, and a failure goes to
    /// the repair, as a first failure does (parks.md section 3a).
    pub(crate) recheck: bool,
    /// The repair job sent back to repair the failed check, or the fix job a
    /// group's failed check was sent to, left the head where it was (`check.unchanged`), and no check has ended since: the
    /// check runs again, and a failure parks `job_failed` saying the repair
    /// changed nothing, with no second repair.
    pub(crate) repair_unchanged: Option<JobKind>,
    /// With `merge_owed`: the failed check on the head the ruled park
    /// reported. Main already in the branch sends it to the check repair.
    pub(crate) owed_failure: Option<CheckFailed>,
    /// The head a ruling's merge of main left as it was (main already in the
    /// branch) and whose check then passed, until the next unpark. GitHub's
    /// conflict read of that head is waited on, not parked on (D-244-1).
    pub(crate) ruled_check: Option<CommitSha>,
    /// An unpark released a `workflow_edit` park a close's save opened, and
    /// no park has followed: the save is pushed with no compare, since the
    /// taker pushed the change to the saved ref (parks.md section 3b).
    pub(crate) close_save_released: bool,
    /// Each `command` node's passes, by node, with the commit each passed
    /// on: the node is done only on the head.
    pub(crate) commands: Vec<CommandPass>,
    /// How many of `commands` came before the last fix: a command with no
    /// receipt does not count those, since a fix that changed no file
    /// leaves the head as it was and the walk's laps are not kept.
    pub(crate) command_fixes: u32,
    /// A fix ended and no check has passed since: a `group`'s check runs
    /// again after it, on a head the fix left as it was too.
    pub(crate) check_before_fix: bool,
    /// The `command` node whose failure `check_failed` holds; `None` when it
    /// is the check's own.
    pub(crate) command_failed: Option<String>,
    /// The node a role last put the ticket at (`yard ticket place`): the
    /// walk starts there.
    pub(crate) placed: Option<String>,
    /// The decision the last placement was made under: a job the placement
    /// runs is told it (t-1037).
    pub(crate) placed_decision: Option<String>,
    /// A build ended since the last placement: a walk placed at a build
    /// node runs the build until then, whatever the head (t-1037).
    pub(crate) placed_built: bool,
    /// A repair (or a repair that changed nothing) ended since the last
    /// placement: a walk placed at a repair node finds it done.
    pub(crate) placed_repaired: bool,
    /// A fix ended since the last placement: a walk placed at a fix node
    /// finds it done (t-898).
    pub(crate) placed_fixed: bool,
    /// The ticket's newest job at the last placement
    /// (`ticket.placed`, `after_job`).
    pub(crate) placed_after: Option<JobId>,
    /// The last failed check on record, on whatever head: a repair placed on
    /// an unchecked head is told of it. A failed command is not one (t-1534).
    pub(crate) last_check_failed: Option<CheckFailed>,
    /// The unparks of a park at a `park` node since the last placement: each releases one `park` node of the walk.
    pub(crate) park_releases: u32,
    /// The last event that is a node's result since the last placement:
    /// what tells a node that went with a pipeline change.
    #[serde(with = "super::kept::event")]
    pub(crate) last_done: Option<Event>,
    /// How many times each node's work ended, for a node's `limit`: a job
    /// node by its brief's name (`build`, `diagnose`, `questions`, `plan`,
    /// `plan-verify`), a
    /// `command` node by its own name, counted when its command passed or failed.
    pub(crate) node_runs: std::collections::BTreeMap<String, u32>,
    /// Each plan verify's verdict, in order, `true` for `done`: the k-th
    /// visit of a `plan_verify` node is the k-th (`docs/design/pipeline.md`,
    /// section 1).
    pub(crate) plan_verdicts: Vec<(bool, u32)>,
    /// The plans and plan verifies on record at the last placement: a walk
    /// placed at a `plan` or `plan_verify` node counts results after them,
    /// so an old plan or verdict does not answer the new visit.
    pub(crate) placed_plan_base: (u32, usize),
    /// The newest plan a `plan.done` gave, which the plan verify and the
    /// build read.
    pub(crate) plan: Option<String>,
    /// The findings of the newest `plan_verify.done`: the next plan job
    /// revises the plan with them. Empty once it passed.
    pub(crate) plan_findings: Vec<String>,
    /// The checks that ended on the head since the last unpark or
    /// placement, in order, `true` for a pass: each visit of a `check` node
    /// in a cycle is the outcome of its own.
    pub(crate) check_results: Vec<bool>,
    /// The CI failure a `fix_ci` job answers: one that stood on its commit
    /// after wait_ci's own rerun, its merge of main and its repair
    /// (`wait_ci.failed`). Cleared when CI passes, a rerun is asked on its
    /// commit, or a `fix_ci` job ends.
    pub(crate) ci_failure: Option<CiFailure>,
    /// The `fix_ci` rounds so far: each `fix_ci` job that ended done, and
    /// each that ended `blocked` with kind `flake` (ci-throughput.md,
    /// section 3). Its node's `limit` counts these.
    pub fix_ci_rounds: u32,
    /// The commit a `fix_ci` job's suspected flake had its failed jobs
    /// rerun on: a failure that stands there again is the rerun's.
    pub(crate) flake_rerun: Option<CommitSha>,
    /// A flake rerun found no failed Actions runs; a live failure on this
    /// commit must park rather than return to another flake round.
    pub(crate) flake_no_runs: Option<CommitSha>,
    /// The commit a `fix_ci` job suspected a flake on whose rerun GitHub
    /// has not yet taken: the next pass asks again, with no new fix job.
    pub(crate) flake_owed: Option<CommitSha>,
    /// The commit GitHub was asked to rerun for a suspected flake, with no
    /// answer recorded: the request may have been taken, so it is not sent
    /// again.
    pub(crate) flake_asked: Option<CommitSha>,
    /// The runs that ask named, each at the attempt it was on before it.
    pub(crate) flake_asked_runs: Vec<RunAttempt>,
}

/// The check repairs and CI fixes no review has read: jobs that changed
/// a head at least one review had read (t-1774, t-2764).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CiFixVerify {
    /// The head before the first of them: their lines, and any repair of
    /// theirs, are the diff from here to the head.
    pub(crate) from: CommitSha,
    /// No other fix waits on the same verify.
    pub(crate) alone: bool,
    /// At least one CI fix is included and must be verified before push.
    pub(crate) has_ci_fix: bool,
    /// Each fix's job, with the failed checks it answered.
    pub(crate) fixes: Vec<(JobId, Vec<String>)>,
}

/// A CI failure that stood on `commit` after wait_ci's own rerun.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CiFailure {
    pub(crate) commit: CommitSha,
    /// The failed checks main's own red does not name: the new failures.
    pub(crate) checks: Vec<String>,
    /// The flake rerun the last `fix_ci` round asked failed too.
    pub(crate) rerun_failed: bool,
    /// The failing tests the `ci_verdict` did not forgive, each by full
    /// identity; empty for a repo with no verdict.
    pub(crate) new: Vec<String>,
    /// The entries of `new` that name a job and no test.
    pub(crate) jobs: Vec<String>,
    /// Test identities excluded from flake counts because their build failed.
    pub(crate) build_failed: Vec<String>,
}

/// The end of the `seen` of the `merge_conflict` park of a repaired merge
/// that failed the local check.
pub(crate) const REPAIRED_MERGE_FAILED: &str = "the repaired merge fails the local check";

impl Facts {
    /// Whether a CI failure that stood after wait_ci's own rerun is
    /// recorded on `head` (`wait_ci.failed`).
    pub(crate) fn ci_failed_on(&self, head: Option<&CommitSha>) -> bool {
        head.is_some() && self.ci_failure.as_ref().map(|failure| &failure.commit) == head
    }

    /// What a brake says yardd was about to do, in the one wording: a CI fix
    /// round for the failed checks (D-847-1). With `live` checks, the ones
    /// just read from CI, it names them. With none (the admission brake,
    /// which reads no CI) it applies only at wait_ci with a failed rerun
    /// recorded on the head and no round sent, and names the checks that
    /// rerun was asked for.
    pub(crate) fn ci_fix_note(&self, live: &[&str]) -> Option<String> {
        let named: Vec<&str> = match live.is_empty() {
            false => live.to_vec(),
            true => {
                let head = self.pushed.as_ref()?;
                if self.rerun.as_ref() != Some(head)
                    || self.ci_passed.as_ref() == Some(head)
                    || self.ci_fix_sent
                {
                    return None;
                }
                self.rerun_checks.iter().map(String::as_str).collect()
            }
        };
        (!named.is_empty()).then(|| {
            format!(
                "(was about to send a CI fix round for {})",
                named.join(", ")
            )
        })
    }

    /// The merge a ruling owed is settled: it was made, or the check ran.
    pub(super) fn settle_owed(&mut self) {
        self.merge_owed = false;
        self.owed_failure = None;
    }

    /// A placement at `check`: the failure left standing, its repair and
    /// the repair an earlier ruling owed are dropped. The repair limits stay
    /// (`repaired`, `repair_unchanged`, `rerun_unchanged`), and so does the
    /// ruling of a fix round still to run.
    pub(super) fn drop_owed_repair(&mut self) {
        self.check_failed = None;
        self.command_failed = None;
        self.recheck = false;
        self.settle_owed();
        if !matches!(
            self.fix_owed,
            Some(ParkReason::Surveyor | ParkReason::WorkflowEdit)
        ) {
            self.answering = None;
        }
    }

    /// What a ruling's repair answers on a check-step `job_failed` park
    /// whose failure no record holds: the park's first log, on the head.
    pub(super) fn parked_unrecorded_of(&self, report: &ParkReport) -> Option<CheckFailed> {
        if report.step != Step::Check || report.reason != ParkReason::JobFailed {
            return None;
        }
        Some(CheckFailed {
            job: JobId(0),
            commit: self.head.clone()?,
            tests: Vec::new(),
            running: None,
            log: report.logs.first().cloned().unwrap_or_default(),
            compared: None,
        })
    }

    /// The failed check `report` reports, when it reports one that ran and
    /// failed on the head (a lost or no-result check is none): the check
    /// repair's own park, which names the failed check's log; a rerun that
    /// failed again, which names its own log and the earlier one; and the
    /// park of a repaired merge that failed its check.
    pub(super) fn parked_failure_of(&self, report: &ParkReport) -> Option<CheckFailed> {
        if report.step != Step::Check {
            return None;
        }
        let named = |failure: &CheckFailed| report.logs.contains(&failure.log);
        match report.reason {
            ParkReason::JobFailed => {
                let known = [&self.check_failed, &self.owed_failure];
                if let Some(failure) = known.into_iter().flatten().find(|f| named(f)) {
                    return Some(failure.clone());
                }
                let rerun = self.rerun_failure.as_ref().filter(|f| named(f));
                rerun
                    .zip(report.logs.first())
                    .map(|(failure, log)| CheckFailed {
                        log: log.clone(),
                        ..failure.clone()
                    })
            }
            ParkReason::MergeConflict if report.seen.ends_with(REPAIRED_MERGE_FAILED) => {
                Some(CheckFailed {
                    job: JobId(0),
                    commit: self.head.clone()?,
                    tests: Vec::new(),
                    running: None,
                    log: report.logs.first()?.clone(),
                    compared: None,
                })
            }
            _ => None,
        }
    }
}

/// A failed local check waiting on its repair job.
/// The automatic CI fix round's subject, from its `ci_fix.sent`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CiFix {
    /// The head whose checks failed.
    pub(crate) commit: CommitSha,
    /// The failed Actions jobs, each with a log.
    pub(crate) checks: Vec<String>,
    /// The failed tests their logs named.
    pub(crate) tests: Vec<String>,
    /// The failed checks with no log.
    pub(crate) no_log: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckFailed {
    /// The check job that failed. A repair job started for this failure has a
    /// later id.
    pub(crate) job: JobId,
    pub(crate) commit: CommitSha,
    pub(crate) tests: Vec<String>,
    /// For a check killed at its timeout, the tests still running then.
    pub(crate) running: Option<Vec<String>>,
    pub(crate) log: String,
    /// For a group's check, what its record says of main (`check.compared`).
    pub(crate) compared: Option<Compared>,
}

impl CheckFailed {
    /// The failure as a ruling sends it to a fix: nothing is left to judge.
    pub(super) fn ruled(mut self) -> Self {
        if let Some(compared) = &mut self.compared {
            compared.ruled = true;
        }
        self
    }
}

impl Compared {
    /// Whether the failure goes to a fix: main does not have all of it, or a
    /// ruling sends it.
    pub(crate) fn to_fix(&self) -> bool {
        !self.mains || self.ruled
    }
}

/// A group's failed check beside main (`check.compared`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Compared {
    pub(crate) failures: Vec<String>,
    pub(crate) exit: String,
    pub(crate) failed_on_base: Vec<String>,
    pub(crate) base_timed_out: bool,
    /// Main has every one of the failures.
    pub(crate) mains: bool,
    /// A ruling sends this failure to a fix, whatever main fails.
    pub(crate) ruled: bool,
}

/// How many lost checks on one head are run again before the next loss
/// parks.
pub(crate) const LOST_CHECKS: usize = 2;

/// A conflicting merge of main sent to a fix job.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MergeRepair {
    /// The main commit merged.
    pub main: CommitSha,
    /// The files that conflicted.
    pub files: Vec<String>,
    /// The fix job, once it finished the merge.
    pub(crate) job: Option<JobId>,
    /// The ticket's newest job when the repair started; see
    /// [`Event::MergeRepairStarted`].
    pub(crate) after_job: Option<JobId>,
    /// What failed in CI when this merge began; see
    /// [`Event::MergeRepairStarted`].
    pub(crate) failed: Vec<String>,
    /// Local check failures for which this merge was attempted.
    pub(crate) check_failed: Vec<String>,
    /// The worktree was made again after the repair started. The new one is
    /// clean on the last real commit, with no merge in progress, so main is
    /// merged again before a new job starts.
    pub(crate) rerooted: bool,
}

/// A merge of main a fix job finished (`merge.repaired`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Repaired {
    pub(crate) main: CommitSha,
    pub(crate) files: Vec<String>,
    pub(crate) commit: CommitSha,
    /// The measure that reset the reviews, from its `merge.resolved`; `None`
    /// when one `merge` review reads the resolution.
    pub(crate) full: Option<Full>,
    /// The measure whose full repeat was skipped (`merge_skip_repeat`).
    pub(crate) skipped: Option<Full>,
    /// The merge commit, from its `merge.resolved`, when the job committed
    /// after it (t-802); `None` when `commit` is the merge.
    pub(crate) merge_commit: Option<CommitSha>,
    /// The job's commits after the merge, from its `merge.resolved`.
    pub(crate) follow_ups: Vec<CommitSha>,
}

/// A merge of main whose resolution is to be reviewed (`merge.resolved`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MergeResolved {
    pub(crate) commit: CommitSha,
    pub(crate) conflicted: Vec<String>,
    pub(crate) differs: Vec<String>,
    /// The merge commit when the head `commit` has the job's commits after
    /// it (t-802); `None` when `commit` is the merge.
    pub(crate) merge_commit: Option<CommitSha>,
}

/// How many verifies in a row that leave a finding open park the ticket with
/// `finding_stuck`.
pub(crate) const STUCK: u32 = 2;

/// What a `second_review.due` found of a pushed head.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SecondReviewDue {
    pub(crate) head: CommitSha,
    pub(crate) paths: Vec<String>,
    pub(crate) check: Vec<String>,
    /// The repo's `second_review.role` when it was found: only its approval
    /// of the head counts.
    pub(crate) role: String,
}

/// A command node's passes on one commit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CommandPass {
    pub(crate) node: String,
    pub(crate) commit: CommitSha,
    pub(crate) passes: u32,
    /// The [`Facts::command_fixes`] of the newest pass, and the passes made
    /// at it.
    pub(crate) fix: u32,
    pub(crate) since: u32,
}

/// One `ticket.placed` and the reviews that answer it. Placements add up: a
/// later one drops no review an earlier one is still owed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PlacedReview {
    /// The node the ticket was placed at.
    pub(crate) node: String,
    /// The decision it was placed under.
    pub(crate) decision: String,
    /// The ticket's newest job at the placement: a review begun by it does
    /// not answer the placement.
    pub(crate) after: Option<JobId>,
    /// The `review` nodes whose review began and ended after the placement,
    /// while the head they read stands.
    pub(crate) read: Vec<String>,
}

/// One `member.parked`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemberPark {
    pub node: String,
    pub head: CommitSha,
    pub park: ParkReport,
}
