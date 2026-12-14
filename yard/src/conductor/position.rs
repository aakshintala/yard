//! Where a ticket is, worked out from its event record and one read of its PR.
//! Pure: no clock, no store, no network.

use super::event::{Event, default_review_node};
use super::evidence::Note as EvidenceNote;
use super::measure::Full;
use super::pipeline::Pipeline;
use super::rounds::Rounds;
use super::step::{ParkReason, ParkReport, Step, Wait};
use crate::config::Limits;
use crate::ports::git::Worktree;
use crate::ports::github::{Check, CheckState, PrRead, PrSnapshot, PrState, RunAttempt};
use crate::ports::job_runner::{Diagnosis, JobKind};
use crate::store::{Cause, ReviewKind, Ticket, TicketKind};
use crate::types::{CommitSha, FindingId, JobId, PrNumber, Tier};

/// What the event record says, folded into one value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The review trust counter, read with the events (identities.md, the
    /// amendment of 2026-12-06): an act that posts `yard/review` or merges
    /// reads it again under the review gate and does neither if it moved.
    /// Set by the pass, not by the fold.
    pub review_epoch: i64,
    pub worktree: Option<Worktree>,
    /// The question pass ran.
    pub questions_asked: bool,
    /// The questions it found; none means it passed straight through.
    pub questions: Vec<String>,
    /// Surveyor settled the questions.
    pub questions_answered: bool,
    /// Where the diagnosis report is.
    pub diagnosis: Option<String>,
    /// The last diagnosis's verdict; `None` for a record from before
    /// verdicts, which reads as a confirmed cause.
    pub verdict: Option<Diagnosis>,
    /// An `unparked` with a ruling came after the last diagnosis: a role
    /// gave the cause, and the build goes on with it.
    pub cause_ruled: bool,
    /// The record holds a `diagnose.again`: the diagnosis that follows it
    /// runs on the `diagnose` step's `deep` list, and no role may ask again.
    pub diagnosed_again: bool,
    /// The next diagnosis runs on the `deep` list: a `diagnose.again` came
    /// after the last `capture.filed` and `ticket.reopened`.
    pub diagnose_deep: bool,
    /// The capture tickets a role filed on the ticket's `cause_not_found`
    /// parks (`yard ticket capture`), oldest first.
    pub captures: Vec<crate::types::TicketId>,
    /// Every cause a diagnosis that found none ruled out, oldest first,
    /// each once: the next diagnosis's brief carries them.
    pub ruled_out: Vec<String>,
    /// A sighting opened the ticket again after a `quiet` close.
    pub reopened: bool,
    /// The last diagnosis confirmed a cause that fails only where the local
    /// check does not run (`local: false`), and no role has waived its
    /// proof since: the fix merges only once a CI job proves it.
    pub proof_needed: bool,
    /// The CI job that proves the fix: the diagnosis's `ci_job`, or the one
    /// a role named with `yard unpark --ci-job` since.
    pub ci_job: Option<String>,
    /// The newest commit on the branch: the build's, then each fix's or
    /// main merge's.
    pub head: Option<CommitSha>,
    /// The commit the local check last passed on.
    pub checked: Option<CommitSha>,
    /// The kind of job that made the head, a build or a fix; `None` for a
    /// head no job made (a commit by hand, a merge of main).
    pub head_job: Option<JobKind>,
    /// The head's build or fix round has used its one check repair.
    pub repaired: bool,
    /// The local check failed on the head and a repair job is due.
    pub check_failed: Option<CheckFailed>,
    /// The commit whose check repair ended blocked by a red main
    /// (`check.main_red`): once main is green it is merged in and the check
    /// runs again.
    pub check_main_red: Option<CommitSha>,
    /// The commits a check was lost on in a row: one entry per loss, cleared by
    /// an `unparked`, a new head and any check result that is not a loss.
    pub lost: Vec<CommitSha>,
    /// The commits a check lost its lane token on in a row (`check.lost`
    /// with `token_lost`), cleared as `lost` is.
    pub token_lost: Vec<CommitSha>,
    /// The commit last pushed.
    pub pushed: Option<CommitSha>,
    /// Every commit the record shows pushed, oldest first.
    pub pushed_all: Vec<CommitSha>,
    pub pr: Option<PrNumber>,
    /// The commit CI was last asked to rerun failed jobs on.
    pub rerun: Option<CommitSha>,
    /// The failed tests that rerun's first attempt named.
    pub rerun_tests: Vec<String>,
    /// The Actions runs rerun on that commit, each with the attempt asked for.
    pub rerun_runs: Vec<RunAttempt>,
    /// The commit CI was last seen green on.
    pub ci_passed: Option<CommitSha>,
    /// The kinds of review recorded: the first review is done once both the
    /// code (Standards and Spec) and the behaviour review are.
    pub reviewed: Vec<ReviewKind>,
    /// The `review` nodes recorded as done, by name: one entry per review of
    /// a code or behaviour kind, the node it names or the default
    /// pipeline's of that kind.
    pub reviewed_nodes: Vec<String>,
    /// The `review` node each finding was raised under, with a verify's new
    /// findings under the node it was the job of.
    pub raised_under: Vec<(String, FindingId)>,
    /// The newest review of each kind and node (review-rounds.md, 1i).
    pub last_reviews: Vec<super::supersede::LastReview>,
    pub open_findings: Vec<FindingId>,
    /// Of the open findings, the `UNDECIDED` ones the last verify held for
    /// surveyor. The merge waits on them.
    pub surveyor: Vec<FindingId>,
    /// The head before the last fix: the fix diff is from here to `head`.
    pub fix_base: Option<CommitSha>,
    /// Where the last fix job's report is.
    pub fix_report: Option<String>,
    /// The findings the last fix was sent, when its record names them.
    pub fix_findings: Vec<FindingId>,
    /// Of those, the ones the last fix's report claims no fix for.
    pub fix_unclaimed: Vec<FindingId>,
    /// The notes on the last fix's `EVIDENCE` blocks.
    pub fix_evidence_notes: Vec<EvidenceNote>,
    /// The last fix's claims from its form: each finding it named, with
    /// its claim and line. Empty for a fix recorded before forms.
    pub fix_claims: Vec<(FindingId, String)>,
    /// The earlier job node a role's answer to a `question` park sent the
    /// ticket back to (`yard answer --then`): it runs again before the walk
    /// goes on, until a job of it ends done.
    pub sent_back: Option<String>,
    /// Each finding's latest evidence, with the fix job that gave it, in
    /// the order the findings first got one.
    pub evidence: Vec<(FindingId, JobId, String)>,
    /// Each finding's cause, from the last `review.done` or `verify.done`
    /// that set it. A finding with none reads as `implementation`.
    pub causes: Vec<(FindingId, Cause)>,
    /// The findings an `unparked` ruling answered as `spec_gap`: they park
    /// the ticket no more.
    pub ruled: Vec<FindingId>,
    /// Of `ruled`, the findings a ruling on a `spec_gap` park named: decided,
    /// so no verify holds them for surveyor again (t-616).
    pub gap_ruled: Vec<FindingId>,
    /// The last verify's job, and the host reading its runner took when it
    /// gave a finding the cause `environment`.
    pub verify_job: Option<JobId>,
    pub verify_reading: Option<String>,
    /// The findings surveyor settled. Settlement is final: a verify that
    /// names one, before or after, does not open it again.
    pub settled: Vec<FindingId>,
    /// A fix was made since the findings were last judged.
    pub fix_unverified: bool,
    /// Each finding the last verify left open, with how many verifies in a
    /// row have left it open, counted from the verify that added it. An
    /// `unparked` after a `finding_stuck` park starts the counts again.
    pub left_open: Vec<(FindingId, u32)>,
    /// The findings the last verify of the fix kept open with no quoted
    /// line (D-203-1): that verify was not counted, and the next verify of
    /// the same fix is its retry, which counts as any verify does. Cleared
    /// by that retry and by a fix.
    pub unquoted: Vec<FindingId>,
    pub fixes: u32,
    /// The reason of the last park when it was one that ends a count (a
    /// merge refusal or a stuck finding), until an unpark releases it.
    pub held_park: Option<ParkReason>,
    /// A `finding_stuck`, `round_limit`, `ci_failed` or `surveyor` park
    /// released by an unpark with a ruling, and no fix since: one fix round
    /// runs before either brake parks again, and after `ci_failed` it runs
    /// in place of the rerun. Cleared by the fix, or by CI passing.
    pub fix_owed: Option<ParkReason>,
    /// How many times GitHub refused the merge since the last
    /// `merge_refused` park.
    pub merge_refusals: u32,
    /// Yard marked the draft PR ready (`pr.ready`): heads wait for
    /// `required_checks` from here on.
    pub marked_ready: bool,
    /// Marking the PR ready failed once on an error that may clear, since
    /// the last `pr.ready` or `unparked`.
    pub ready_retried: bool,
    /// The pushed commit and GitHub's message of the last refusal.
    pub refused: Option<(CommitSha, String)>,
    /// A merge of main that conflicted and was sent to a fix job, not yet
    /// repaired or parked: the next pass waits on or judges that job.
    pub merge_repair: Option<MergeRepair>,
    /// Every merge of main a fix job finished, oldest first, with the
    /// measure of its resolution. There is no cap: every conflict is sent to
    /// a repair.
    pub repairs: Vec<Repaired>,
    /// The head is a merge of main a fix job finished: the repair named.
    pub repaired_merge: Option<MergeRepair>,
    /// The head is a merge of main, clean or repaired, that has its one
    /// repair of a failed check (D-241-1): the lane's last build or fix goes
    /// back once, with the failed log, whatever the base shows.
    pub merge_grant: bool,
    /// The merges of main git does not reproduce whose resolution no review
    /// has read yet, oldest first: the merge step waits on one review of them
    /// all. A later merge adds to the list; it never replaces an earlier one.
    pub resolution: Vec<MergeResolved>,
    pub acknowledged: bool,
    pub merged: bool,
    /// The merge commit, when the conductor merged.
    pub merge_commit: Option<CommitSha>,
    /// Why the ticket is to close with no merge, when someone asked.
    pub close_reason: Option<String>,
    /// Who asked last for the close with no merge.
    pub closed_by: Option<String>,
    pub noted: bool,
    pub issue_closed: bool,
    pub worktree_removed: bool,
    pub pr_closed: bool,
    pub branch_deleted: bool,
    pub finished: bool,
    /// The tier the conductor raised the ticket to, when the diff first
    /// touched a deep path. See [`Facts::tier`].
    pub raised: Option<Tier>,
    /// The newest `second_review.due`: the pushed head it found, the
    /// `second_review` paths its diff touches, and the files that change
    /// what a required check does.
    pub second_review: Option<SecondReviewDue>,
    /// Each `second_review.approved`: the role and the head it approved.
    pub approvals: Vec<(String, CommitSha)>,
    /// The newest event that counts toward `limits.no_progress`, and how many
    /// times in a row the record shows it. Every event counts, known to the
    /// fold or not, but `parked` and `job.model_picked`, which neither join
    /// nor break the run, and `unparked`, which ends it.
    pub repeated: Option<(Event, u32)>,
    /// The model jobs started once more because they never reached a model:
    /// each kind, the head it ran on, and the rule that matched.
    pub retried: Vec<(JobKind, Option<CommitSha>, String)>,
    /// The jobs `yard job stop` stopped, and who stopped each.
    pub stopped: Vec<(JobId, String)>,
    /// The record's last event, but for those a role or the CLI adds (a tier
    /// set, a settle, an answer, a stop, a close request), is `unparked`: the
    /// pass reads the worktree's head before anything else.
    pub unparked: bool,
    /// Who stopped a job last, when no park or unpark has followed: the
    /// ticket parks next, whatever its job's end recorded meanwhile.
    pub stop_pending: Option<String>,
    /// The unpark of such a park dropped the failure and no check has ended
    /// since: a failure of that rerun parks, whatever the base shows.
    pub rerun_unchanged: bool,
    /// The ruling an `unparked` gave on a park a repair answers: a
    /// check-step `job_failed` park whose check failed, a `merge_conflict`
    /// park past the claim, or a `surveyor` park. The repair or fix job it
    /// starts names that park and the ruling in its brief. Cleared by the
    /// next park or by what ends the repair.
    pub answering: Option<String>,
    /// A ruling released a `merge_conflict` park past the claim: current
    /// main is merged on top of the branch as it stands, and a conflict goes
    /// to the merge repair, before anything else runs.
    pub merge_owed: bool,
    /// The failed check the last park reported, for a ruling's repair to
    /// answer: a check-step `job_failed` park whose check ran and failed
    /// (a repair that changed nothing, or a rerun that failed again), or a
    /// `merge_conflict` park of a repaired merge that failed its check.
    /// A lost or no-result check is none.
    pub parked_failure: Option<CheckFailed>,
    /// The failure a plain unpark dropped to rerun the check; the rerun's
    /// failure parks with its log, so a later ruling can start the repair.
    pub rerun_failure: Option<CheckFailed>,
    /// `yard unpark --recheck` released a check-step `job_failed` park and
    /// no check has ended since: the check runs again, and a failure goes to
    /// the repair, as a first failure does (parks.md section 3a).
    pub recheck: bool,
    /// The repair job sent back to repair the failed check left the head
    /// where it was (`check.unchanged`), and no check has ended since: the
    /// check runs again, and a failure parks `job_failed` saying the repair
    /// changed nothing, with no second repair.
    pub repair_unchanged: Option<JobKind>,
    /// With `merge_owed`: the failed check on the head the ruled park
    /// reported. Main already in the branch sends it to the check repair.
    pub owed_failure: Option<CheckFailed>,
    /// The head a ruling's merge of main left as it was (main already in the
    /// branch) and whose check then passed, until the next unpark. GitHub's
    /// conflict read of that head is waited on, not parked on (D-244-1).
    pub ruled_check: Option<CommitSha>,
    /// An unpark released a `workflow_edit` park a close's save opened, and
    /// no park has followed: the save is pushed with no compare, since the
    /// taker pushed the change to the saved ref (parks.md section 3b).
    pub close_save_released: bool,
    /// Each `command` node's passes, by node, with the commit each passed
    /// on: the node is done only on the head.
    pub commands: Vec<(String, CommitSha)>,
    /// How many of `commands` came before the last fix: a command with no
    /// receipt does not count those, since a fix that changed no file
    /// leaves the head as it was and the walk's laps are not kept.
    pub commands_before_fix: usize,
    /// The `command` node whose failure `check_failed` holds; `None` when it
    /// is the check's own.
    pub command_failed: Option<String>,
    /// The node a role last put the ticket at (`yard ticket place`): the
    /// walk starts there.
    pub placed: Option<String>,
    /// The unparks of a park at a `park` node since the last placement: each releases one `park` node of the walk.
    pub park_releases: u32,
    /// The last event that is a node's result since the last placement:
    /// what tells a node that went with a pipeline change.
    pub last_done: Option<Event>,
    /// How many times each node's work ended, for a node's `limit`: a job
    /// node by its brief's name (`build`, `diagnose`, `questions`), a
    /// `command` node by its own name, counted when its command passed or failed.
    pub node_runs: std::collections::BTreeMap<String, u32>,
    /// The checks that ended on the head since the last unpark or
    /// placement, in order, `true` for a pass: each visit of a `check` node
    /// in a cycle is the outcome of its own.
    pub check_results: Vec<bool>,
}

/// The end of the `seen` of the `merge_conflict` park of a repaired merge
/// that failed the local check.
pub const REPAIRED_MERGE_FAILED: &str = "the repaired merge fails the local check";

impl Facts {
    /// The merge a ruling owed is settled: it was made, or the check ran.
    fn settle_owed(&mut self) {
        self.merge_owed = false;
        self.owed_failure = None;
    }

    /// The failed check `report` reports, when it reports one that ran and
    /// failed on the head (a lost or no-result check is none): the check
    /// repair's own park, which names the failed check's log; a rerun that
    /// failed again, which names its own log and the earlier one; and the
    /// park of a repaired merge that failed its check.
    fn parked_failure_of(&self, report: &ParkReport) -> Option<CheckFailed> {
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
                })
            }
            _ => None,
        }
    }
}

/// A failed local check waiting on its repair job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFailed {
    /// The check job that failed. A repair job started for this failure has a
    /// later id.
    pub job: JobId,
    pub commit: CommitSha,
    pub tests: Vec<String>,
    /// For a check killed at its timeout, the tests still running then.
    pub running: Option<Vec<String>>,
    pub log: String,
}

/// How many lost checks on one head are run again before the next loss
/// parks.
pub const LOST_CHECKS: usize = 2;

/// A conflicting merge of main sent to a fix job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRepair {
    /// The main commit merged.
    pub main: CommitSha,
    /// The files that conflicted.
    pub files: Vec<String>,
    /// The fix job, once it finished the merge.
    pub job: Option<JobId>,
    /// The ticket's newest job when the repair started; see
    /// [`Event::MergeRepairStarted`].
    pub after_job: Option<JobId>,
}

/// A merge of main a fix job finished (`merge.repaired`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repaired {
    pub main: CommitSha,
    pub files: Vec<String>,
    pub commit: CommitSha,
    /// The measure that reset the reviews, from its `merge.resolved`; `None`
    /// when one `merge` review reads the resolution.
    pub full: Option<Full>,
}

/// A merge of main whose resolution is to be reviewed (`merge.resolved`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeResolved {
    pub commit: CommitSha,
    pub conflicted: Vec<String>,
    pub differs: Vec<String>,
}

/// How many verifies in a row that leave a finding open park the ticket with
/// `finding_stuck`.
pub const STUCK: u32 = 2;

/// What a `second_review.due` found of a pushed head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondReviewDue {
    pub head: CommitSha,
    pub paths: Vec<String>,
    pub check: Vec<String>,
    /// The repo's `second_review.role` when it was found: only its approval
    /// of the head counts.
    pub role: String,
}

impl Facts {
    /// Whether the `second_review` node runs: the merge found the head due a
    /// second review, not for a check change (which only `role`'s approval
    /// takes), and no approval of the head by the role the due head names is
    /// recorded: an approval by a role the repo no longer names does not
    /// count, so the review runs.
    pub fn second_review_runs(&self) -> bool {
        self.second_review.as_ref().is_some_and(|due| {
            Some(&due.head) == self.head.as_ref()
                && due.check.is_empty()
                && !self
                    .approvals
                    .iter()
                    .any(|(role, head)| *role == due.role && *head == due.head)
        })
    }

    /// The effective review tier: the set tier, or the conductor's raise when
    /// that is higher. A raise never lowers the tier.
    pub fn tier(&self, set: Tier) -> Tier {
        self.raised.map_or(set, |raised| raised.max(set))
    }

    /// Whether an answer sent the ticket back to the job node `node`, which
    /// has not ended done since (`yard answer --then`).
    pub fn rerunning(&self, node: &str) -> bool {
        self.sent_back.as_deref() == Some(node)
    }

    /// Whether the failure `check_failed` holds is on the head and is the
    /// check's (`node` `None`) or that `command` node's.
    pub fn failed_here(&self, node: Option<&str>) -> bool {
        self.check_failed
            .as_ref()
            .is_some_and(|failed| Some(&failed.commit) == self.head.as_ref())
            && self.command_failed.as_deref() == node
    }

    /// What the last diagnosis ruled out, when it found no cause and no
    /// role has ruled on it or run it again since: the ticket parks with
    /// `cause_not_found` (review-rounds.md, section 2b).
    pub fn cause_not_found(&self) -> Option<&[String]> {
        match &self.verdict {
            Some(Diagnosis::NotFound { ruled_out }) if !self.cause_ruled => Some(ruled_out),
            _ => None,
        }
    }

    /// The fix needs a CI job's proof and none is named: the ticket parks
    /// with `no_ci_job` at `diagnose` (review-rounds.md, section 2c).
    pub fn no_ci_job(&self) -> bool {
        self.proof_needed && self.ci_job.is_none()
    }

    /// The CI job whose `success` on the head proves the fix, when one must.
    pub fn proof_job(&self) -> Option<&str> {
        self.ci_job.as_deref().filter(|_| self.proof_needed)
    }

    /// The open findings whose cause is `spec_gap` that no ruling has
    /// answered: the fix waits on a ruling (review-rounds.md, section 1d).
    pub fn spec_gaps(&self) -> Vec<FindingId> {
        self.open_findings
            .iter()
            .copied()
            .filter(|id| !self.ruled.contains(id))
            .filter(|id| {
                self.causes
                    .iter()
                    .any(|(known, cause)| known == id && *cause == Cause::SpecGap)
            })
            .collect()
    }

    /// The open findings whose cause is `environment`: the host or a tool
    /// failed, not the change. No fix is sent them; the ticket parks for the
    /// tooling role, and its unpark runs the verify again (review-rounds.md,
    /// section 1d).
    pub fn environment_findings(&self) -> Vec<FindingId> {
        self.open_findings
            .iter()
            .copied()
            .filter(|id| {
                self.causes
                    .iter()
                    .any(|(known, cause)| known == id && *cause == Cause::Environment)
            })
            .collect()
    }

    /// No review has read the head: every `review` node runs again.
    fn clear_reviews(&mut self) {
        self.reviewed.clear();
        self.reviewed_nodes.clear();
    }

    /// Record `node` as the one that raised each of `findings` it has not
    /// already raised under another.
    fn raise(&mut self, node: &str, findings: &[FindingId]) {
        for id in findings {
            if !self.raised_under.iter().any(|(_, known)| known == id) {
                self.raised_under.push((node.to_string(), *id));
            }
        }
    }

    /// Record `cause` as `finding`'s current cause.
    fn set_cause(&mut self, finding: FindingId, cause: Cause) {
        match self.causes.iter_mut().find(|(known, _)| *known == finding) {
            Some(entry) => entry.1 = cause,
            None => self.causes.push((finding, cause)),
        }
    }

    /// The open findings [`STUCK`] verifies in a row have left open.
    pub fn stuck(&self) -> Vec<FindingId> {
        self.left_open
            .iter()
            .filter(|(id, count)| *count >= STUCK && self.open_findings.contains(id))
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn fold(events: &[Event]) -> Facts {
        let mut facts = Facts::default();
        // The run is kept by reference and cloned once, at the end.
        let mut repeated: Option<(&Event, u32)> = None;
        // The reason of the last park, until an unpark releases it.
        let mut last_park = None;
        // The step of that park.
        let mut park_step = None;
        // A park that came after a close request (the close could not save
        // the work): its unpark ends the request.
        let mut close_parked = false;
        for event in events {
            // The look at the worktree after an unpark is owed until a pass
            // acts: an event a role or the CLI records between (a tier, a
            // settle, a stop, an answer) does not pay it.
            facts.unparked = match event {
                Event::Unparked { .. } => true,
                Event::Other { .. }
                | Event::Unknown
                | Event::QuestionsAnswered { .. }
                | Event::QuestionAnswered { .. }
                | Event::FindingsSettled { .. }
                | Event::CloseRequested { .. }
                | Event::RoundsAcknowledged { .. }
                | Event::SecondReviewApproved { .. }
                | Event::JobStopped { .. }
                | Event::JobEnded { .. }
                | Event::TicketPlaced { .. } => facts.unparked,
                _ => false,
            };
            if event.mark().is_some() {
                facts.last_done = Some(event.clone());
            }
            let ran = match event {
                Event::Built { .. } => Some("build"),
                Event::Diagnosed { .. } => Some("diagnose"),
                Event::QuestionsAsked { .. } => Some("questions"),
                Event::CommandFailed { node, .. } | Event::CommandPassed { node, .. } => {
                    Some(node.as_str())
                }
                _ => None,
            };
            if let Some(ran) = ran {
                *facts.node_runs.entry(ran.to_string()).or_default() += 1;
            }
            let head = facts.head.clone();
            match event {
                // A pick comes before every model job, so it would break any run.
                // A wip save follows every job, so it would break any run too,
                // and so would the end a job records through `yard job end`.
                // A clear of the build output is yardd's, not the ticket's.
                // The review worker's receipts and the fence's notes are
                // yardd's too.
                Event::Other { name, .. }
                    if crate::store::is_wip(name)
                        || name == crate::store::BUILD_CLEARED
                        || crate::store::is_review_note(name) => {}
                Event::JobEnded { .. } => {}
                Event::Parked(_)
                | Event::JobModelPicked { .. }
                | Event::JobStarted { .. }
                | Event::CheckStarted { .. } => {
                    if matches!(event, Event::Parked(_)) {
                        facts.stop_pending = None;
                    }
                }
                Event::Unparked { .. } => {
                    repeated = None;
                    facts.stop_pending = None;
                }
                _ => match &mut repeated {
                    Some((last, count)) if *last == event => *count += 1,
                    _ => repeated = Some((event, 1)),
                },
            }
            // The node an answer sent the ticket back to is done again once
            // a job of it ends done.
            let done_node = match event {
                Event::QuestionsAsked { .. } => Some("questions"),
                Event::Diagnosed { .. } => Some("diagnose"),
                Event::Built { .. } => Some("build"),
                Event::Fixed { .. } => Some("fix"),
                _ => None,
            };
            if done_node.is_some() && facts.sent_back.as_deref() == done_node {
                facts.sent_back = None;
            }
            match event {
                Event::Claimed { worktree, .. } | Event::WorktreeRerooted { worktree, .. } => {
                    facts.worktree = Some(worktree.clone())
                }
                Event::QuestionsAsked { questions, .. } => {
                    facts.questions_asked = true;
                    facts.questions = questions.clone();
                }
                Event::QuestionsAnswered { .. } => facts.questions_answered = true,
                // A default answer runs the node that asked again: the step
                // of the question's park names it, so a head an earlier
                // send-back left standing cannot read the node as done.
                Event::QuestionAnswered { then, .. } => {
                    facts.sent_back = then.clone().or_else(|| match park_step {
                        Some(Step::Questions) => Some("questions".to_string()),
                        Some(Step::Diagnose) => Some("diagnose".to_string()),
                        Some(Step::Build) => Some("build".to_string()),
                        Some(Step::Fix) => Some("fix".to_string()),
                        _ => None,
                    })
                }
                Event::TierRaised { to, .. } => facts.raised = Some(*to),
                Event::SecondReviewDue {
                    head,
                    paths,
                    check,
                    role,
                } => {
                    facts.second_review = Some(SecondReviewDue {
                        head: head.clone(),
                        paths: paths.clone(),
                        check: check.clone(),
                        role: role.clone(),
                    });
                }
                Event::SecondReviewApproved { role, head } => {
                    facts.approvals.push((role.clone(), head.clone()));
                }
                Event::Diagnosed {
                    report, verdict, ..
                } => {
                    if let Some(Diagnosis::NotFound { ruled_out }) = verdict {
                        for cause in ruled_out {
                            if !facts.ruled_out.contains(cause) {
                                facts.ruled_out.push(cause.clone());
                            }
                        }
                    }
                    facts.diagnosis = Some(report.clone());
                    facts.verdict = verdict.clone();
                    facts.cause_ruled = false;
                    (facts.proof_needed, facts.ci_job) = match verdict {
                        Some(Diagnosis::Confirmed {
                            local: false,
                            ci_job,
                            ..
                        }) => (true, ci_job.clone()),
                        _ => (false, None),
                    };
                }
                // The diagnosis runs again: the one before it stands no more.
                Event::DiagnoseAgain { .. } => {
                    facts.diagnosis = None;
                    facts.verdict = None;
                    facts.cause_ruled = false;
                    facts.diagnosed_again = true;
                    facts.diagnose_deep = true;
                    facts.proof_needed = false;
                    facts.ci_job = None;
                }
                // A capture is a ruling that more evidence is needed: the
                // diagnosis runs again, on the ordinary list, once the next
                // sighting ends the hold the capture set.
                Event::CaptureFiled { capture, .. } => {
                    facts.diagnosis = None;
                    facts.verdict = None;
                    facts.cause_ruled = false;
                    facts.diagnose_deep = false;
                    facts.proof_needed = false;
                    facts.ci_job = None;
                    facts.captures.push(*capture);
                }
                // A quiet close undone: the ticket starts again at its claim
                // and diagnosis. What a role may do once stays done.
                Event::TicketReopened { .. } => {
                    facts = Facts {
                        questions_asked: facts.questions_asked,
                        questions: std::mem::take(&mut facts.questions),
                        questions_answered: facts.questions_answered,
                        diagnosed_again: facts.diagnosed_again,
                        captures: std::mem::take(&mut facts.captures),
                        ruled_out: std::mem::take(&mut facts.ruled_out),
                        raised: facts.raised,
                        acknowledged: facts.acknowledged,
                        fixes: facts.fixes,
                        reopened: true,
                        ..Facts::default()
                    };
                    last_park = None;
                    park_step = None;
                    close_parked = false;
                }
                Event::IssueReopened { .. } => {}
                Event::Built { commit, .. } => {
                    facts.answering = None;
                    facts.rerun_unchanged = false;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.head = Some(commit.clone());
                    facts.repaired_merge = None;
                    facts.merge_grant = false;
                    facts.head_job = Some(JobKind::Build);
                    facts.repaired = false;
                    facts.check_failed = None;
                }
                Event::CeilingsRaised { commit, .. } => {
                    // Yard's raise of the ceilings is the head from here on,
                    // and it is not a passed check: the check runs on it in
                    // full, since the failed one does not show that the rest
                    // of it passed (t-702). The head's job stays the one
                    // whose code it holds.
                    facts.head = Some(commit.clone());
                    facts.answering = None;
                    facts.rerun_unchanged = false;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.check_failed = None;
                }
                Event::Checked { commit, .. } => {
                    facts.answering = None;
                    if facts.merge_owed {
                        facts.ruled_check = Some(commit.clone());
                    }
                    facts.settle_owed();
                    facts.rerun_unchanged = false;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.checked = Some(commit.clone());
                    facts.check_failed = None;
                }
                Event::CheckFailed {
                    job,
                    commit,
                    tests,
                    running,
                    log,
                } => {
                    // A ruled check that failed goes to the repair the
                    // ruling asked for: `answering` stays until it ends.
                    // A failure on a head an earlier check passed on (a
                    // ruling's rerun, D-244-1) supersedes that pass.
                    if facts.checked.as_ref() == Some(commit) {
                        facts.checked = None;
                    }
                    facts.merge_owed = false;
                    facts.owed_failure = None;
                    facts.check_main_red = None;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.command_failed = None;
                    facts.check_failed = Some(CheckFailed {
                        job: *job,
                        commit: commit.clone(),
                        tests: tests.clone(),
                        running: running.clone(),
                        log: log.clone(),
                    });
                }
                Event::CommandPassed { commit, node, .. } => {
                    facts.commands.push((node.clone(), commit.clone()));
                    if facts.command_failed.as_ref() == Some(node) {
                        facts.check_failed = None;
                        facts.command_failed = None;
                    }
                }
                // Repaired as a failed check is: the repair is sent its log,
                // and its files named.
                Event::CommandFailed {
                    job,
                    commit,
                    node,
                    files,
                    log,
                } => {
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.command_failed = Some(node.clone());
                    let mut log = log.clone();
                    if !files.is_empty() {
                        log = format!(
                            "the command changed or added files, and must leave the worktree as \
                             it found it: {}\n{log}",
                            files.join(", ")
                        );
                    }
                    facts.check_failed = Some(CheckFailed {
                        job: *job,
                        commit: commit.clone(),
                        tests: Vec::new(),
                        running: None,
                        log,
                    });
                }
                Event::TicketPlaced { node, .. } => {
                    facts.placed = Some(node.clone());
                    facts.last_done = None;
                    // A placement starts the walk afresh: a command it
                    // reaches runs again.
                    facts.commands.clear();
                    facts.commands_before_fix = 0;
                    facts.park_releases = 0;
                }
                Event::CheckLost {
                    commit, token_lost, ..
                } => {
                    facts.check_main_red = None;
                    match token_lost {
                        true => facts.token_lost.push(commit.clone()),
                        false => facts.lost.push(commit.clone()),
                    }
                }
                // The repair is not spent: the check runs again once main
                // is green and merged in.
                Event::CheckMainRed { commit, .. } => {
                    facts.check_failed = None;
                    facts.check_main_red = Some(commit.clone());
                }
                // A repair that left the head as it was: the check runs
                // again on it, and a failure parks with no second repair.
                // The ruling, if one started it, was the repair's.
                Event::CheckUnchanged { .. } => {
                    facts.answering = None;
                    facts.settle_owed();
                    facts.repair_unchanged = Some(facts.head_job.unwrap_or(JobKind::Fix));
                    facts.rerun_failure = facts.check_failed.take();
                    facts.repaired = true;
                }
                // A repair of a repaired merge's check is that merge's one
                // grant: a failure after it parks as the merge's (D-241-1).
                Event::CheckRepaired { commit, .. } => {
                    facts.answering = None;
                    facts.settle_owed();
                    facts.rerun_unchanged = false;
                    facts.repair_unchanged = None;
                    facts.head = Some(commit.clone());
                    facts.repaired = true;
                    facts.check_failed = None;
                    // A repair after the findings were judged (on a merge
                    // of main before a rerun) is code no review read, so
                    // both run again, as after a commit by hand.
                    if !facts.fix_unverified {
                        facts.clear_reviews();
                    }
                }
                Event::WorktreeMoved { commit } => {
                    facts.settle_owed();
                    facts.rerun_unchanged = false;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.head = Some(commit.clone());
                    facts.repaired_merge = None;
                    facts.merge_grant = false;
                    facts.head_job = None;
                    facts.check_failed = None;
                    facts.checked = None;
                    // No review saw a commit by hand, so both run again. A
                    // fix waiting on its verify needs none: the verify's
                    // diff, from the fix base to the head, holds the move.
                    if !facts.fix_unverified {
                        facts.clear_reviews();
                    }
                }
                Event::Pushed { commit } => {
                    facts.pushed = Some(commit.clone());
                    facts.pushed_all.push(commit.clone());
                }
                // A head pushed by hand: pushed, not checked, made by no job,
                // and not reviewed, so the first review runs on it again. A
                // fix that waited on its verify waits no more: the reviews of
                // the adopted head replace it, and their findings go to a
                // fresh fix and its own verify.
                Event::HeadAdopted { commit, .. } => {
                    facts.fix_unverified = false;
                    facts.head = Some(commit.clone());
                    facts.head_job = None;
                    facts.check_failed = None;
                    facts.checked = None;
                    facts.ci_passed = None;
                    facts.pushed = Some(commit.clone());
                    facts.pushed_all.push(commit.clone());
                    facts.clear_reviews();
                }
                Event::PrOpened { pr } => facts.pr = Some(*pr),
                Event::PrMarkedReady { .. } => {
                    facts.marked_ready = true;
                    facts.ready_retried = false;
                }
                Event::PrReadyRetry { .. } => facts.ready_retried = true,
                Event::CiPassed { commit } => {
                    facts.ci_passed = Some(commit.clone());
                    if facts.fix_owed == Some(ParkReason::CiFailed) {
                        facts.fix_owed = None;
                    }
                }
                Event::MainMerged { commit } => {
                    facts.answering = None;
                    facts.settle_owed();
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.head = Some(commit.clone());
                    facts.repaired_merge = None;
                    facts.merge_grant = false;
                    facts.head_job = None;
                    facts.check_failed = None;
                }
                Event::MergeRepairStarted {
                    main,
                    files,
                    after_job,
                } => {
                    facts.settle_owed();
                    facts.merge_repair = Some(MergeRepair {
                        main: main.clone(),
                        files: files.clone(),
                        job: None,
                        after_job: *after_job,
                    });
                }
                // A model wrote this merge: its `merge.resolved` sends the
                // resolution to a review of its own (D-52-1).
                Event::MergeRepaired {
                    job,
                    commit,
                    main,
                    files,
                } => {
                    facts.answering = None;
                    facts.head = Some(commit.clone());
                    // The lane's last build or fix answers for the merged
                    // tree, with one repair of its own (D-241-1).
                    facts.head_job = Some(match facts.fixes {
                        0 => JobKind::Build,
                        _ => JobKind::Fix,
                    });
                    facts.repaired = false;
                    facts.check_failed = None;
                    facts.merge_repair = None;
                    facts.merge_grant = true;
                    facts.repaired_merge = Some(MergeRepair {
                        main: main.clone(),
                        files: files.clone(),
                        job: Some(*job),
                        after_job: None,
                    });
                    facts.repairs.push(Repaired {
                        main: main.clone(),
                        files: files.clone(),
                        commit: commit.clone(),
                        full: None,
                    });
                }
                // Under every measure the reviews stand and the resolution's
                // own review runs. Past one, the resolution is new code: the
                // code and behaviour reviews run again on the head, as after
                // a commit no review read, in place of the `merge` review.
                Event::MergeResolved {
                    commit,
                    conflicted,
                    differs,
                    full,
                    ..
                } => {
                    if let Some(repair) = facts.repairs.last_mut()
                        && &repair.commit == commit
                    {
                        repair.full = *full;
                    }
                    match full {
                        Some(_) => {
                            facts.clear_reviews();
                            facts.resolution.clear();
                        }
                        None => facts.resolution.push(MergeResolved {
                            commit: commit.clone(),
                            conflicted: conflicted.clone(),
                            differs: differs.clone(),
                        }),
                    }
                }
                // A CI failure's merge: the lane's last build or fix answers
                // for the merged tree, with one repair of its own.
                Event::MainMergedBeforeRerun { commit } => {
                    facts.answering = None;
                    facts.settle_owed();
                    facts.rerun_unchanged = false;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    facts.head = Some(commit.clone());
                    facts.repaired_merge = None;
                    facts.merge_grant = true;
                    facts.head_job = Some(match facts.fixes {
                        0 => JobKind::Build,
                        _ => JobKind::Fix,
                    });
                    facts.repaired = false;
                    facts.check_failed = None;
                }
                Event::RerunRequested {
                    commit,
                    tests,
                    runs,
                } => {
                    // A later rerun on the same commit adds the runs that
                    // failed after the first was asked for.
                    // A rerun at the merge step undoes the green: the CI
                    // wait runs again, and files the flakes when it passes.
                    if facts.ci_passed.as_ref() == Some(commit) {
                        facts.ci_passed = None;
                    }
                    if facts.rerun.as_ref() != Some(commit) {
                        facts.rerun = Some(commit.clone());
                        facts.rerun_tests.clear();
                        facts.rerun_runs.clear();
                    }
                    for test in tests {
                        if !facts.rerun_tests.contains(test) {
                            facts.rerun_tests.push(test.clone());
                        }
                    }
                    for run in runs {
                        facts.rerun_runs.retain(|known| known.run != run.run);
                        facts.rerun_runs.push(*run);
                    }
                }
                Event::Reviewed {
                    findings,
                    kind,
                    causes,
                    node,
                    commit,
                    ..
                } => {
                    if *kind == ReviewKind::Merge {
                        facts.resolution.clear();
                    }
                    for (id, cause) in findings.iter().zip(causes) {
                        facts.set_cause(*id, *cause);
                    }
                    let node = node.as_deref().unwrap_or(default_review_node(*kind));
                    facts.reviewed.push(*kind);
                    if matches!(kind, ReviewKind::Code | ReviewKind::Behaviour) {
                        facts.reviewed_nodes.push(node.to_string());
                    }
                    facts.raise(node, findings);
                    facts.supersede(*kind, node, commit, findings);
                    facts.open_findings.extend(findings.iter().copied());
                }
                Event::Fixed {
                    commit,
                    report,
                    findings,
                    unclaimed,
                    evidence_notes,
                    claims,
                    ..
                } => {
                    // A CI fix sent no findings: on a fix still waiting on its
                    // verify, that verify judges both, from the first fix's
                    // base and with its findings and report.
                    let first = !(facts.fix_unverified && findings.is_empty());
                    let before = facts.head.replace(commit.clone());
                    if first {
                        facts.fix_findings = findings.clone();
                        facts.fix_unclaimed = unclaimed.clone();
                        facts.fix_evidence_notes = evidence_notes.clone();
                        facts.fix_claims = claims.clone();
                        facts.fix_base = before;
                        facts.fix_report = report.clone();
                    }
                    facts.answering = None;
                    facts.rerun_unchanged = false;
                    // The fix a `workflow_edit` ruling started is no review
                    // round: no review asked for it (parks.md section 3b).
                    if facts.fix_owed != Some(ParkReason::WorkflowEdit) {
                        facts.fixes += 1;
                    }
                    facts.fix_owed = None;
                    facts.repaired_merge = None;
                    facts.merge_grant = false;
                    facts.head_job = Some(JobKind::Fix);
                    facts.repaired = false;
                    facts.check_failed = None;
                    facts.fix_unverified = true;
                    facts.unquoted.clear();
                    facts.commands_before_fix = facts.commands.len();
                }
                Event::FindingEvidence { job, finding, text } => {
                    match facts.evidence.iter_mut().find(|(of, ..)| of == finding) {
                        Some(entry) => *entry = (*finding, *job, text.clone()),
                        None => facts.evidence.push((*finding, *job, text.clone())),
                    }
                }
                Event::Verified {
                    job,
                    open,
                    surveyor,
                    causes,
                    reading,
                    unquoted,
                    node,
                    ..
                } => {
                    facts.raise(node.as_deref().unwrap_or("code_review"), open);
                    facts.verify_job = Some(*job);
                    facts.verify_reading = reading.clone();
                    for (id, cause) in causes {
                        facts.set_cause(*id, *cause);
                    }
                    let live = |ids: &[FindingId]| -> Vec<FindingId> {
                        let settled = &facts.settled;
                        ids.iter()
                            .copied()
                            .filter(|id| !settled.contains(id))
                            .collect()
                    };
                    facts.open_findings = live(open);
                    // A gap a `spec_gap` ruling decided is held for no
                    // surveyor again (t-616).
                    facts.surveyor = live(surveyor)
                        .into_iter()
                        .filter(|id| !facts.gap_ruled.contains(id))
                        .collect();
                    // A finding this verify kept open with no quoted line is
                    // unverified, for that finding alone: the fix is verified
                    // once more, and this verify does not count it toward
                    // `finding_stuck`. A finding already unquoted in the last
                    // verify of this fix has had that retry, so the retry
                    // counts for it as any verify does (D-203-1).
                    let retried = std::mem::take(&mut facts.unquoted);
                    let unquoted: Vec<FindingId> = live(unquoted)
                        .into_iter()
                        .filter(|id| facts.open_findings.contains(id) && !retried.contains(id))
                        .collect();
                    facts.left_open = facts
                        .open_findings
                        .iter()
                        .map(|id| {
                            let before = facts
                                .left_open
                                .iter()
                                .find(|(known, _)| known == id)
                                .map_or(0, |(_, count)| *count);
                            (*id, before + u32::from(!unquoted.contains(id)))
                        })
                        .collect();
                    facts.fix_unverified = !unquoted.is_empty();
                    facts.unquoted = unquoted;
                }
                // A deferred finding is closed for good, as a settled one
                // is: a later verify that names it does not open it again.
                Event::FindingDeferred { finding, .. } => {
                    facts.settled.push(*finding);
                    facts.open_findings.retain(|id| id != finding);
                    facts.surveyor.retain(|id| id != finding);
                    facts.left_open.retain(|(id, _)| id != finding);
                }
                Event::FindingsSettled { findings, .. } => {
                    facts.settled.extend(findings.iter().copied());
                    facts.open_findings.retain(|id| !findings.contains(id));
                    facts.surveyor.retain(|id| !findings.contains(id));
                    facts.left_open.retain(|(id, _)| !findings.contains(id));
                }
                Event::MergeRefused {
                    commit, message, ..
                } => {
                    facts.merge_refusals += 1;
                    facts.refused = Some((commit.clone(), message.clone()));
                }
                Event::Merged { commit, .. } => {
                    facts.merged = true;
                    facts.merge_commit = Some(commit.clone());
                }
                Event::CloseRequested { reason, by } => {
                    facts.close_reason.get_or_insert_with(|| reason.clone());
                    facts.closed_by = Some(by.clone());
                    close_parked = false;
                }
                Event::CloseSaved { .. } | Event::CloseSavedDeleted { .. } => {}
                Event::ResolutionNoted { .. } => facts.noted = true,
                Event::IssueClosed { .. } => facts.issue_closed = true,
                Event::WorktreeRemoved { .. } => facts.worktree_removed = true,
                Event::PrClosed { .. } => facts.pr_closed = true,
                Event::BranchDeleted { .. } => facts.branch_deleted = true,
                Event::AfterMerge { .. } => facts.finished = true,
                Event::RoundsAcknowledged { .. } => facts.acknowledged = true,
                Event::JobRetried {
                    kind, commit, rule, ..
                } => facts.retried.push((*kind, commit.clone(), rule.clone())),
                Event::JobModelPicked { .. }
                | Event::JobStarted { .. }
                | Event::CheckStarted { .. }
                // The raise that follows, or the failed-check path, moves
                // the position (t-702).
                | Event::CheckFileSizeOnly { .. }
                | Event::JobEnded { .. } => {}
                Event::JobStopped { job, by, .. } => {
                    facts.stopped.push((*job, by.clone()));
                    facts.stop_pending = Some(by.clone());
                }
                // A refusal or stuck finding park hands the branch to a role:
                // what happens after its unpark is not what the cap counts,
                // so the count starts again there. Until then the park
                // holds. A repair that parked is over; the next conflict
                // gets a repair of its own.
                Event::Parked(report) => {
                    let counted = [ParkReason::MergeRefused, ParkReason::FindingStuck];
                    facts.held_park = counted.contains(&report.reason).then_some(report.reason);
                    facts.parked_failure = facts.parked_failure_of(report);
                    last_park = Some(report.reason);
                    park_step = Some(report.step);
                    // A fix a surveyor ruling started that parks before
                    // `fix.done` is still that ruling's fix: the retry keeps
                    // the section naming the park and the ruling.
                    if facts.fix_owed != Some(ParkReason::Surveyor) {
                        facts.answering = None;
                    }
                    facts.settle_owed();
                    facts.close_save_released = false;
                    close_parked = facts.close_reason.is_some();
                    // So is one a blocked job ended: the repair's worktree
                    // is put back, and the unpark starts it anew.
                    let ends_repair = [
                        ParkReason::MergeConflict,
                        ParkReason::Environment,
                        ParkReason::Denied,
                    ];
                    if ends_repair.contains(&report.reason) {
                        facts.merge_repair = None;
                    }
                }
                Event::Unparked {
                    ruling,
                    findings,
                    causes,
                    ci_job,
                    waive_proof,
                    recheck,
                    ..
                } => {
                    facts.lost.clear();
                    facts.token_lost.clear();
                    // A role named the CI job that proves the fix, or
                    // waived the proof (review-rounds.md, section 2c).
                    if let Some(job) = ci_job {
                        facts.ci_job = Some(job.clone());
                    }
                    if *waive_proof {
                        facts.proof_needed = false;
                    }
                    // The repair of the host is done: the verify runs again
                    // on the same fix, in place of the one that ran on the
                    // broken host, so that one is not counted toward
                    // `finding_stuck`.
                    // Once only: a replacement verify that ended blocked
                    // wrote no verdict, so the next unpark has none to undo.
                    if last_park == Some(ParkReason::Environment)
                        && !facts.environment_findings().is_empty()
                        && !facts.fix_unverified
                    {
                        facts.fix_unverified = true;
                        facts.left_open.retain_mut(|(_, count)| {
                            *count -= 1;
                            *count > 0
                        });
                    }
                    if ruling.is_some() {
                        facts.ruled.extend(findings.iter().copied());
                        facts.cause_ruled = true;
                    }
                    // A ruling on a `spec_gap` park decides the gaps it
                    // names: a surveyor hold on one is answered too, so the
                    // fix step fixes it and asks for no second ruling
                    // (t-616).
                    if ruling.is_some() && last_park == Some(ParkReason::SpecGap) {
                        facts.gap_ruled.extend(findings.iter().copied());
                        facts.surveyor.retain(|id| !findings.contains(id));
                    }
                    // A `--not-a-gap` ruling gave its findings another cause.
                    for (finding, cause) in causes {
                        facts.set_cause(*finding, *cause);
                    }
                    // A close whose save holds a workflow change parked for
                    // a holder of `workflows`: the close goes on, and its
                    // save is tried again with no compare (parks.md 3b).
                    let close_save = last_park == Some(ParkReason::WorkflowEdit)
                        && park_step == Some(Step::AfterMerge);
                    facts.close_save_released = close_save;
                    if close_save {
                        close_parked = false;
                    }
                    // The close's job stays stopped and the next pass runs
                    // the ticket's step again; a later `ticket close` asks
                    // for the close anew.
                    if std::mem::take(&mut close_parked) && !facts.merged {
                        facts.close_reason = None;
                        facts.closed_by = None;
                    }
                    // A repair that changed nothing, or a rerun that failed
                    // again, is not started again: the check reruns, and a
                    // second failure parks. With a ruling the failure is
                    // kept, and the repair runs with the ruling in its
                    // brief (D-239-1).
                    let failure = facts.parked_failure.take();
                    let step = park_step.take();
                    if step == Some(Step::Park) {
                        facts.park_releases += 1;
                    }
                    let check_park = step == Some(Step::Check)
                        && last_park == Some(ParkReason::JobFailed)
                        && failure.is_some();
                    facts.settle_owed();
                    facts.ruled_check = None;
                    let surveyor_fix = (facts.fix_owed == Some(ParkReason::Surveyor))
                        .then(|| facts.answering.take())
                        .flatten();
                    facts.answering = None;
                    facts.recheck = false;
                    facts.repair_unchanged = None;
                    // `--recheck`: the host failed the check, not the
                    // change. The check runs again first; a failure goes to
                    // the repair, with the ruling when one was given.
                    let recheck = *recheck
                        && step == Some(Step::Check)
                        && last_park == Some(ParkReason::JobFailed);
                    match (ruling, check_park) {
                        _ if recheck => {
                            facts.check_failed = None;
                            facts.rerun_unchanged = false;
                            facts.recheck = true;
                            facts.answering = ruling.clone();
                        }
                        (None, true) => {
                            facts.check_failed = None;
                            facts.repaired = true;
                            facts.rerun_unchanged = true;
                            facts.rerun_failure = failure;
                        }
                        (Some(ruling), true) => {
                            facts.check_failed = failure;
                            facts.answering = Some(ruling.clone());
                        }
                        // A ruling on a `merge_conflict` park past the claim
                        // merges current main on top of the branch as it
                        // stands; a conflict goes to the merge repair, and
                        // main already in the branch to the check repair
                        // (D-239-1, D-239-2).
                        (Some(ruling), false)
                            if last_park == Some(ParkReason::MergeConflict)
                                && step.is_some_and(|step| step != Step::Claim) =>
                        {
                            facts.merge_owed = true;
                            facts.owed_failure = failure;
                            facts.answering = Some(ruling.clone());
                        }
                        // A ruling on a `workflow_edit` park with nothing
                        // pushed sends the change back: one fix job, with
                        // the ruling and the park's paths in its brief
                        // (parks.md section 3b). A push the release found
                        // recorded `push.done` before this, so the head is
                        // pushed and nothing is owed.
                        (Some(ruling), false)
                            if last_park == Some(ParkReason::WorkflowEdit)
                                && step == Some(Step::Push)
                                && facts.pushed != facts.head =>
                        {
                            facts.fix_owed = Some(ParkReason::WorkflowEdit);
                            facts.answering = Some(ruling.clone());
                        }
                        // A ruling on a `surveyor` park releases the held
                        // findings it names from the hold: one fix round
                        // runs, with the ruling in its brief (D-239-4). The
                        // `UNDECIDED:` ones it closed with `findings.settled`
                        // just before are not named, and buy no fix round
                        // (t-263).
                        (Some(ruling), false)
                            if last_park == Some(ParkReason::Surveyor) && !findings.is_empty() =>
                        {
                            facts.surveyor.retain(|id| !findings.contains(id));
                            facts.fix_owed = Some(ParkReason::Surveyor);
                            facts.answering = Some(ruling.clone());
                        }
                        _ => {}
                    }
                    let brakes = [
                        ParkReason::FindingStuck,
                        ParkReason::RoundLimit,
                        ParkReason::CiFailed,
                    ];
                    if let Some(reason) = last_park.take()
                        && ruling.is_some()
                        && brakes.contains(&reason)
                    {
                        facts.fix_owed = Some(reason);
                    }
                    // The surveyor ruling's fix, parked and unparked before
                    // it finished: still answering, unless a new ruling on
                    // another park took its place.
                    if facts.fix_owed == Some(ParkReason::Surveyor) && facts.answering.is_none() {
                        facts.answering = ruling.clone().or(surveyor_fix);
                    }
                    facts.ready_retried = false;
                    match facts.held_park.take() {
                        Some(ParkReason::MergeRefused) => facts.merge_refusals = 0,
                        Some(ParkReason::FindingStuck) => facts.left_open.clear(),
                        _ => {}
                    }
                }
                // The `check.failed` or park that follows it decides.
                Event::MergeCheckFailed { .. }
                // The merge recorded with it moved the head.
                | Event::MigrationRenumbered { .. }
                | Event::FlakeSeen { .. }
                | Event::FlakeFiled { .. }
                | Event::HostFiled { .. }
                | Event::FindingFiled { .. }
                | Event::SightingFiled { .. }
                // A smell is for a reader: no step reads it.
                | Event::PipelineSmell { .. }
                | Event::Other { .. }
                | Event::Unknown => {}
            }
            // The losses count in a row on one head: a new head, or a check
            // that ran to a result of its own, ends the streak.
            if facts.head != head
                || matches!(
                    event,
                    Event::Checked { .. }
                        | Event::CheckFailed { .. }
                        | Event::CheckMainRed { .. }
                        | Event::CommandPassed { .. }
                        | Event::CommandFailed { .. }
                )
            {
                facts.lost.clear();
                facts.token_lost.clear();
            }
            if facts.head != head
                || matches!(&event, Event::Unparked { .. } | Event::TicketPlaced { .. })
            {
                facts.check_results.clear();
            }
            match &event {
                Event::Checked { commit, .. } if Some(commit) == facts.head.as_ref() => {
                    facts.check_results.push(true);
                }
                Event::CheckFailed { commit, .. } if Some(commit) == facts.head.as_ref() => {
                    facts.check_results.push(false);
                }
                _ => {}
            }
            // A record the fold no longer holds (a head adopted again, a
            // failure dropped by an unpark) is not one.
            match facts.check_results.last() {
                Some(true) if facts.checked != facts.head => facts.check_results.clear(),
                Some(false) if !facts.failed_here(None) => facts.check_results.clear(),
                _ => {}
            }
        }
        facts.repeated = repeated.map(|(event, count)| (event.clone(), count));
        facts
    }
}

/// What the conductor does next with a ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Position {
    /// Run this step now.
    Run(Step),
    /// At this step with nothing to do until something outside changes.
    Wait { step: Step, on: Wait },
    /// Stop the ticket and write this report.
    Park(ParkReport),
    /// Merged and closed: nothing is left.
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub position: Position,
    pub rounds: Rounds,
}

/// What of a ticket, beside its record, decides where it is: its kind,
/// whether it is diagnosed first whatever its kind, and the fix rounds it
/// used before it came to yard, which count toward the round alert and limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub kind: TicketKind,
    pub diagnose_first: bool,
    pub rounds_before: u32,
    /// The pipeline the ticket runs: its repo's for its kind.
    pub pipeline: &'static Pipeline,
    /// The limits in force when the pass began: how many equal events
    /// and merge refusals park the ticket (`docs/design/settings.md`).
    pub limits: Limits,
}

impl Shape {
    /// Whether the ticket gets the diagnose step before its build.
    pub(crate) fn diagnoses(self) -> bool {
        self.kind == TicketKind::Bug || self.diagnose_first
    }

    /// The round the ticket is in: its rounds before yard and its fixes here.
    fn round(self, facts: &Facts) -> u32 {
        self.rounds_before + facts.fixes
    }

    /// The next round, about to start, under the limit of the pipeline's
    /// rounds node.
    fn starting(self, facts: &Facts) -> Rounds {
        self.pipeline
            .rounds_limit()
            .starting(self.round(facts) + 1, facts.acknowledged)
    }
}

impl From<TicketKind> for Shape {
    fn from(kind: TicketKind) -> Shape {
        Shape {
            kind,
            diagnose_first: false,
            rounds_before: 0,
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        }
    }
}

impl From<&Ticket> for Shape {
    fn from(ticket: &Ticket) -> Shape {
        Shape {
            kind: ticket.kind,
            diagnose_first: ticket.diagnose_first,
            rounds_before: ticket.rounds_before,
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        }
    }
}

impl Shape {
    /// The same ticket on `pipeline`.
    pub fn on(self, pipeline: &'static Pipeline) -> Shape {
        Shape { pipeline, ..self }
    }

    /// The same ticket under `limits`.
    pub fn under(self, limits: Limits) -> Shape {
        Shape { limits, ..self }
    }
}

/// The current position of a ticket: its event record plus a read of its PR.
/// Pass `None` for `pr` while no PR is open.
pub fn position(shape: Shape, events: &[Event], pr: Option<&PrRead>) -> Derived {
    place(shape, &Facts::fold(events), pr)
}

/// [`position`] for a caller that already folded the record.
pub fn place(shape: Shape, facts: &Facts, pr: Option<&PrRead>) -> Derived {
    let mut rounds = Rounds::during(shape.round(facts));
    let state = match pr {
        Some(PrRead::Ready(snapshot)) => Some(snapshot.state),
        _ => None,
    };
    let position = if facts.finished {
        Position::Finished
    } else if let Some((event, count)) = &facts.repeated
        && *count >= shape.limits.no_progress
    {
        let (name, payload) = event
            .to_row()
            .unwrap_or_else(|_| (format!("{event:?}"), serde_json::Value::Null));
        park(
            next_step(shape, facts),
            ParkReason::NoProgress,
            format!(
                "the last {} events are the same: {name} {payload}",
                shape.limits.no_progress
            ),
        )
    } else if facts.merged || state == Some(PrState::Merged) || facts.close_reason.is_some() {
        Position::Run(Step::AfterMerge)
    } else if let Some(node) = shape.pipeline.gone(facts) {
        park(
            next_step(shape, facts),
            ParkReason::PipelineChanged,
            format!(
                "the ticket's last node, {node}, is not in pipeline {}: a role puts it at a \
                 node with `yard ticket place`",
                shape.pipeline.name
            ),
        )
    } else if let Some(by) = &facts.stop_pending {
        park(
            next_step(shape, facts),
            ParkReason::Stopped,
            format!("a job was stopped by {by}"),
        )
    } else if let Some(PrRead::Moved { seen, pushed }) = pr {
        head_moved(next_step(shape, facts), seen, pushed)
    } else if facts.merge_repair.is_some() {
        // The merge is in progress in the worktree: wait on or judge its job,
        // whatever the PR shows.
        Position::Run(Step::MergeMain)
    } else if facts.merge_owed && state != Some(PrState::Closed) {
        // A ruling on a `merge_conflict` park: current main is merged first.
        // A PR closed since parks as any closed PR does.
        Position::Run(Step::MergeMain)
    } else if facts.fix_owed == Some(ParkReason::WorkflowEdit) && state != Some(PrState::Closed) {
        // A ruling sent a held workflow change back: its fix runs first,
        // outside the round count (parks.md section 3b).
        Position::Run(Step::Fix)
    } else {
        match next_step(shape, facts) {
            step if state == Some(PrState::Closed) => park(
                step,
                ParkReason::PrClosed,
                "the pull request was closed without merging".to_string(),
            ),
            // A ruling on a `ci_failed` park is a fix to make: it runs, with
            // the failed jobs' logs, while the checks still fail.
            Step::WaitCi | Step::Merge
                if facts.fix_owed == Some(ParkReason::CiFailed) && ci_failing(pr) =>
            {
                rounds = shape.starting(facts);
                Position::Run(Step::Fix)
            }
            Step::WaitCi => judge_ci(facts, pr),
            // Review may run on a read that says "wait" once CI passed on the
            // head. Merge may not: it acts on the PR, so it needs to see it.
            // A PR that began to conflict after CI passed merges main as at
            // the CI wait, with no limit: the reviews and verifies on the
            // head still count.
            // A refused merge is read again: a branch GitHub reports behind
            // its base merges main once per refused head, as a strict ruleset
            // wants; anything else is tried again, up to the cap.
            Step::Merge if facts.merge_refusals >= shape.limits.merge_refusals => park(
                Step::Merge,
                ParkReason::MergeRefused,
                format!(
                    "GitHub refused the merge {} times; last: {}",
                    facts.merge_refusals,
                    facts.refused.as_ref().map_or("", |(_, message)| message)
                ),
            ),
            Step::Merge => match trusted(Step::Merge, pr) {
                Ok(snapshot) if snapshot.conflicting() => Position::Run(Step::MergeMain),
                // Checks can go red, or be created, after `wait_ci.done`:
                // the merge judges them again as the CI wait does, before a
                // branch behind main merges it, since a stale `behind` goes
                // on to merge.
                Ok(snapshot) => match judge_checks(Step::Merge, facts, snapshot) {
                    Position::Run(Step::Merge)
                        if snapshot.behind
                            && facts.refused.as_ref().map(|(commit, _)| commit)
                                == facts.pushed.as_ref() =>
                    {
                        Position::Run(Step::MergeMain)
                    }
                    position => position,
                },
                Err(wait) => wait,
            },
            // An answer that sent the ticket back to a node runs it again.
            Step::Questions if facts.questions_asked && !facts.rerunning("questions") => park(
                Step::Questions,
                ParkReason::Questions,
                format!(
                    "questions no doc answers, for surveyor: {}",
                    facts.questions.join(" | ")
                ),
            ),
            // A bug builds only on a confirmed cause: a role gives one, runs
            // the diagnosis again, or closes the ticket.
            Step::Diagnose
                if !facts.rerunning("diagnose")
                    && let Some(ruled_out) = facts.cause_not_found() =>
            {
                park(
                    Step::Diagnose,
                    ParkReason::CauseNotFound,
                    format!("no cause found; ruled out: {}", ruled_out.join(" | ")),
                )
            }
            // A bug that shows only where the local check does not run
            // builds once a CI job can prove its fix there, or a role
            // waives the proof.
            Step::Diagnose if facts.no_ci_job() && !facts.rerunning("diagnose") => park(
                Step::Diagnose,
                ParkReason::NoCiJob,
                "reproduces only where the local check does not run; no CI job runs there"
                    .to_string(),
            ),
            // A finding the host or a tool caused is no fix either: it waits
            // on the tooling role's repair, then on the verify run again. It
            // parks first: that verify decides whether a spec gap still
            // stands, so the gap's taker is not asked about a broken host.
            Step::Fix if !facts.environment_findings().is_empty() => park(
                Step::Fix,
                ParkReason::Environment,
                environment_seen(facts, None, |_| None),
            ),
            // An unsettled question is no fix: it waits on a ruling before
            // any fix job starts, and is no round.
            Step::Fix if !facts.spec_gaps().is_empty() => park(
                Step::Fix,
                ParkReason::SpecGap,
                spec_gap_seen(facts, None, |_| None),
            ),
            // A stuck finding wins over a surveyor hold and the round limit.
            // The round alert is the one the fix would have raised. A ruling
            // since the park buys one fix round past both brakes.
            Step::Fix if !facts.stuck().is_empty() && facts.fix_owed.is_none() => {
                rounds = shape.starting(facts);
                park(
                    Step::Verify,
                    ParkReason::FindingStuck,
                    stuck_seen(shape, facts, |_| None),
                )
            }
            Step::Fix
                if !facts.open_findings.is_empty()
                    && facts
                        .open_findings
                        .iter()
                        .all(|id| facts.surveyor.contains(id)) =>
            {
                park(
                    Step::Fix,
                    ParkReason::Surveyor,
                    format!(
                        "UNDECIDED findings whose doc line changes what a user sees wait on surveyor: {}",
                        ids(&facts.surveyor)
                    ),
                )
            }
            Step::Fix => {
                rounds = shape.starting(facts);
                rounds.stop &= facts.fix_owed.is_none();
                if rounds.stop {
                    park(
                        Step::Fix,
                        shape.pipeline.rounds_limit().reason,
                        format!(
                            "round {} would start and no role has acknowledged; open findings: {}",
                            rounds.round,
                            ids(&facts.open_findings)
                        ),
                    )
                } else {
                    Position::Run(Step::Fix)
                }
            }
            // A `park` node parks the ticket with its reason.
            Step::Park => match shape.pipeline.park_due(shape, facts) {
                Some(node) => park(
                    Step::Park,
                    node.reason.unwrap_or(ParkReason::JobFailed),
                    format!(
                        "the {} node of pipeline {} parks the ticket; an unpark continues it",
                        node.name, shape.pipeline.name
                    ),
                ),
                None => Position::Run(Step::Park),
            },
            // A node's own `limit` parks the ticket when its work has run
            // as often as it allows, and no role has acknowledged.
            step => match shape.pipeline.limit_hit(shape, facts, step) {
                Some((reason, seen)) => park(step, reason, seen),
                None => Position::Run(step),
            },
        }
    };
    Derived { position, rounds }
}

/// The first step the record does not show as done: the walk of the default
/// pipeline. Check, push and wait-CI are keyed on the head commit, so each
/// new commit goes through them again.
pub(super) fn next_step(shape: Shape, facts: &Facts) -> Step {
    shape.pipeline.walk(shape, facts)
}

/// The PR as read, or the wait at `step` when the read is absent or says
/// "wait"; a moved head parks.
fn trusted(step: Step, pr: Option<&PrRead>) -> Result<&PrSnapshot, Position> {
    let on = match pr {
        Some(PrRead::Ready(snapshot)) => return Ok(snapshot),
        Some(PrRead::Moved { seen, pushed }) => return Err(head_moved(step, seen, pushed)),
        Some(PrRead::Wait(reason)) => Wait::Pr(reason.clone()),
        None => Wait::PrNotRead,
    };
    Err(Position::Wait { step, on })
}

/// Conflicting with main: merge main, every time; a conflict goes to a
/// repair.
/// Green: record it. Failed: the rerun step first merges main when it moved;
/// only when it had not does it rerun the failed jobs, once per pushed
/// commit, or park when they failed again. Otherwise wait.
///
/// GitHub can go on showing a rerun run's failed first attempt for a while,
/// so a failure goes to the rerun step after a rerun only when its attempt is
/// at least the one asked for. A failed check that is not an Actions job
/// cannot be rerun: the rerun step parks on it once main is in the branch.
fn judge_ci(facts: &Facts, pr: Option<&PrRead>) -> Position {
    match trusted(Step::WaitCi, pr) {
        Ok(snapshot) if snapshot.conflicting() => Position::Run(Step::MergeMain),
        Ok(snapshot) => match judge_checks(Step::WaitCi, facts, snapshot) {
            Position::Run(Step::WaitCi) => proven(facts, snapshot),
            position => position,
        },
        Err(wait) => wait,
    }
}

/// A green read at the CI wait, when the fix needs a CI job's proof: the
/// named check must have ended `success` on the head. `skipped` and
/// `neutral` count as not failed, but prove nothing; nor does a check the
/// read lacks, as for a job that runs only after merge. Either parks with
/// `no_ci_job` (review-rounds.md, section 2c).
fn proven(facts: &Facts, snapshot: &PrSnapshot) -> Position {
    let Some(job) = facts.proof_job() else {
        return Position::Run(Step::WaitCi);
    };
    // Check runs only: a status has no conclusion. Several may carry the name,
    // and one `success` among them proves the fix whatever order GitHub gives.
    let named = || {
        snapshot
            .checks
            .iter()
            .filter(|check| check.name == job)
            .filter_map(|check| check.conclusion.as_deref())
    };
    let conclusion = named().find(|&c| c == "success").or_else(|| named().next());
    if conclusion == Some("success") {
        return Position::Run(Step::WaitCi);
    }
    let head = facts.pushed.as_ref().unwrap_or(&snapshot.head);
    let sha: String = head.0.chars().take(7).collect();
    park(
        Step::WaitCi,
        ParkReason::NoCiJob,
        format!(
            "the fix's proof, CI job {job}, did not succeed on {sha} ({})",
            conclusion.unwrap_or("absent")
        ),
    )
}

/// The read shows a failed check.
fn ci_failing(pr: Option<&PrRead>) -> bool {
    matches!(pr, Some(PrRead::Ready(snapshot))
        if snapshot.checks.iter().any(|check| check.state == CheckState::Failed))
}

/// The checks of a read at `step`: a failure goes to the rerun step, a rerun's
/// old attempt or a pending check waits, and all green runs `step`.
fn judge_checks(step: Step, facts: &Facts, snapshot: &PrSnapshot) -> Position {
    let wait = |on| Position::Wait { step, on };
    let (cannot, fresh, stale) = failed_checks(facts, &snapshot.checks);
    let pending = snapshot
        .checks
        .iter()
        .any(|check| check.state == CheckState::Pending);
    if cannot.is_some() || fresh {
        Position::Run(Step::RerunCi)
    } else if stale {
        wait(Wait::Rerun)
    } else if pending {
        wait(Wait::ChecksPending)
    } else {
        Position::Run(step)
    }
}

/// The failed checks on the pushed head, sorted by what a rerun can do: the
/// `seen` of a `ci_failed` park when some cannot be rerun (not an Actions job,
/// or failed again on the attempt a rerun asked for), whether any has not
/// been rerun, and whether any is a rerun's old attempt still showing. The
/// rerun step merges main before it parks or reruns on this.
pub(super) fn failed_checks(facts: &Facts, checks: &[Check]) -> (Option<String>, bool, bool) {
    let rerun: &[RunAttempt] = match &facts.rerun {
        Some(commit) if facts.pushed.as_ref() == Some(commit) => &facts.rerun_runs,
        _ => &[],
    };
    let mut cannot = Vec::new();
    let mut again = Vec::new();
    let mut fresh = false;
    let mut stale = false;
    for check in checks
        .iter()
        .filter(|check| check.state == CheckState::Failed)
    {
        let Check { name, run, .. } = check;
        let Some(run) = run else {
            cannot.push(name.as_str());
            continue;
        };
        match rerun.iter().find(|asked| asked.run == run.run) {
            Some(asked) if run.attempt >= asked.attempt => again.push(name.as_str()),
            Some(_) => stale = true,
            None => fresh = true,
        }
    }
    let seen = if !cannot.is_empty() {
        Some(format!(
            "failed checks that are not GitHub Actions jobs and cannot be rerun: {}",
            cannot.join(", ")
        ))
    } else if !again.is_empty() {
        Some(format!("failed checks after a rerun: {}", again.join(", ")))
    } else {
        None
    };
    (seen, fresh, stale)
}

/// The `seen` of a `finding_stuck` park: one line per stuck finding, its id
/// and then the first line of its text when `first_line` gives one, and a
/// line saying so when the round limit is reached too. The conductor places
/// the park with no text and adds each finding's from the store.
pub fn stuck_seen(
    shape: Shape,
    facts: &Facts,
    first_line: impl Fn(FindingId) -> Option<String>,
) -> String {
    let mut seen = format!("findings {STUCK} verifies in a row left open:");
    for id in facts.stuck() {
        seen.push_str(&format!("\n{id}"));
        if let Some(line) = first_line(id) {
            seen.push_str(&format!(" {line}"));
        }
    }
    let rounds = shape.starting(facts);
    if rounds.stop {
        seen.push_str(&format!(
            "\nthe round limit is reached too: round {} would start and no role has acknowledged",
            rounds.round
        ));
    }
    seen
}

/// The `seen` of a `spec_gap` park: `spec gap for <role>: [<id>] <first
/// line of text>`, one line per unanswered `spec_gap` finding. The position
/// knows neither the asked role nor the text; the conductor adds both from
/// the store, and compares the bare form to tell the park still holds.
pub fn spec_gap_seen(
    facts: &Facts,
    role: Option<&str>,
    first_line: impl Fn(FindingId) -> Option<String>,
) -> String {
    let lines: Vec<String> = facts
        .spec_gaps()
        .into_iter()
        .map(|id| {
            let mut line = match role {
                Some(role) => format!("spec gap for {role}: [{id}]"),
                None => format!("spec gap: [{id}]"),
            };
            if let Some(text) = first_line(id) {
                line.push_str(&format!(" {text}"));
            }
            line
        })
        .collect();
    lines.join("\n")
}

/// The finding lines of an `environment` park a verify's findings raise:
/// `environment for <role>: [<id>] <first line of text>`, one line per open
/// `environment` finding. As with [`spec_gap_seen`], the conductor adds the
/// role and the text from the store, then what yard knows of the verify.
pub fn environment_seen(
    facts: &Facts,
    role: Option<&str>,
    first_line: impl Fn(FindingId) -> Option<String>,
) -> String {
    let lines: Vec<String> = facts
        .environment_findings()
        .into_iter()
        .map(|id| {
            let mut line = match role {
                Some(role) => format!("environment for {role}: [{id}]"),
                None => format!("environment: [{id}]"),
            };
            if let Some(text) = first_line(id) {
                line.push_str(&format!(" {text}"));
            }
            line
        })
        .collect();
    lines.join("\n")
}

fn ids(findings: &[FindingId]) -> String {
    let names: Vec<String> = findings.iter().map(FindingId::to_string).collect();
    names.join(", ")
}

/// Someone else pushed: the PR shows `seen`, which the record never pushed and
/// which is not in the history of `pushed`.
fn head_moved(step: Step, seen: &CommitSha, pushed: &CommitSha) -> Position {
    park(
        step,
        ParkReason::HeadMoved,
        format!(
            "GitHub shows head {seen}, a commit the record never pushed and not an ancestor of the pushed {pushed}: someone pushed to the branch"
        ),
    )
}

fn park(step: Step, reason: ParkReason, seen: String) -> Position {
    Position::Park(ParkReport {
        step,
        reason,
        seen,
        logs: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    mod empty_surveyor;
    mod gap_ruling;
    use crate::conductor::pipeline::Pipeline;
    use crate::ports::github::{Check, Mergeable, PrWait};
    use crate::store::Cause;
    use crate::types::{JobId, ReviewId, TicketId};

    fn sha(text: &str) -> CommitSha {
        CommitSha(text.to_string())
    }

    fn claimed() -> Event {
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: Worktree {
                path: PathBuf::from("worktrees/t-1"),
                branch: "yard/t-1".to_string(),
            },
        }
    }

    /// Check, push and green CI for `commit`.
    fn shipped(commit: &str) -> Vec<Event> {
        vec![
            Event::Checked {
                job: JobId(2),
                commit: sha(commit),
                receipt: None,
            },
            Event::Pushed {
                commit: sha(commit),
            },
            Event::CiPassed {
                commit: sha(commit),
            },
        ]
    }

    fn lost(commit: &str) -> Event {
        Event::CheckLost {
            job: JobId(2),
            commit: sha(commit),
            token_lost: false,
        }
    }

    fn built(commit: &str) -> Event {
        Event::Built {
            job: JobId(1),
            commit: sha(commit),
            node: None,
        }
    }

    /// A default answer (no `--then`) sends the ticket back to the node
    /// that asked, even when an earlier build left a head standing.
    #[test]
    fn a_default_answer_runs_the_asking_node_again() {
        let events = vec![
            claimed(),
            built("c1"),
            Event::Parked(ParkReport {
                step: Step::Build,
                reason: ParkReason::Question,
                seen: "the build job asks".to_string(),
                logs: Vec::new(),
            }),
            Event::QuestionAnswered {
                by: "surveyor".to_string(),
                then: None,
            },
        ];
        let facts = Facts::fold(&events);
        assert!(facts.rerunning("build"), "{:?}", facts.sent_back);
        let mut done = events;
        done.push(built("c2"));
        assert_eq!(Facts::fold(&done).sent_back, None);
    }

    #[test]
    fn a_check_result_that_is_not_a_loss_ends_the_streak_of_lost_checks() {
        let main_red = Event::CheckMainRed {
            job: JobId(3),
            commit: sha("c1"),
            what: "main is red".to_string(),
        };
        let failed = Event::CheckFailed {
            job: JobId(3),
            commit: sha("c1"),
            tests: Vec::new(),
            log: String::new(),
            running: None,
        };
        for between in [main_red, failed] {
            let events = [built("c1"), lost("c1"), lost("c1"), between, lost("c1")];
            assert_eq!(Facts::fold(&events).lost.len(), 1);
        }
        let passed = shipped("c1")[0].clone();
        let events = [built("c1"), lost("c1"), lost("c1"), passed, lost("c1")];
        assert_eq!(Facts::fold(&events).lost.len(), 1);
    }

    /// A command's result ends the streak of lost runs on one head, as a
    /// check's does.
    #[test]
    fn a_command_result_ends_the_streak_of_lost_checks() {
        let passed = Event::CommandPassed {
            job: JobId(3),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        };
        let failed = Event::CommandFailed {
            job: JobId(3),
            commit: sha("c1"),
            node: "format".to_string(),
            files: Vec::new(),
            log: String::new(),
        };
        for between in [passed, failed] {
            let events = [built("c1"), lost("c1"), lost("c1"), between, lost("c1")];
            assert_eq!(Facts::fold(&events).lost.len(), 1);
        }
    }

    #[test]
    fn a_new_head_ends_the_streak_of_lost_checks() {
        let events = [
            built("c1"),
            lost("c1"),
            lost("c1"),
            built("c2"),
            built("c1"),
        ];
        assert!(Facts::fold(&events).lost.is_empty());
        let events = [built("c1"), lost("c1"), lost("c1"), lost("c1")];
        assert_eq!(Facts::fold(&events).lost.len(), 3);
    }

    fn reviewed(findings: &[i64]) -> Event {
        review(ReviewKind::Code, findings)
    }

    fn review(kind: ReviewKind, findings: &[i64]) -> Event {
        Event::Reviewed {
            node: None,
            job: JobId(3),
            review: ReviewId(1),
            commit: sha("c1"),
            findings: findings.iter().copied().map(FindingId).collect(),
            kind,
            causes: Vec::new(),
        }
    }

    fn asked(questions: &[&str]) -> Event {
        Event::QuestionsAsked {
            job: JobId(9),
            questions: questions.iter().map(|q| q.to_string()).collect(),
            description: Default::default(),
            warning: None,
            node: None,
        }
    }

    /// A record up to a first review that left `findings` open.
    fn up_to_review(findings: &[i64]) -> Vec<Event> {
        let mut events = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::PrOpened { pr: PrNumber(5) },
        ];
        events.extend(shipped("c1"));
        events.push(reviewed(findings));
        events.push(review(ReviewKind::Behaviour, &[]));
        events
    }

    /// One whole round that leaves finding `number` open, and only it: fix,
    /// check, push, CI, verify.
    fn round(number: u32) -> Vec<Event> {
        round_open(number, &[i64::from(number)], &[])
    }

    /// One whole round whose verify leaves `open` open and holds `surveyor`.
    fn round_open(number: u32, open: &[i64], surveyor: &[i64]) -> Vec<Event> {
        let ids = |ids: &[i64]| ids.iter().copied().map(FindingId).collect();
        let commit = format!("f{number}");
        let mut events = vec![Event::Fixed {
            job: JobId(4),
            commit: sha(&commit),
            round: number,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        }];
        events.extend(shipped(&commit));
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha(&commit),
            open: ids(open),
            surveyor: ids(surveyor),
            causes: Default::default(),
        });
        events
    }

    /// Check n is a job of Actions run n, on its first attempt.
    fn pr_read(head: &str, state: PrState, checks: &[CheckState]) -> PrRead {
        pr_read_at(head, state, checks, 1)
    }

    fn pr_read_at(head: &str, state: PrState, checks: &[CheckState], attempt: u32) -> PrRead {
        let checks = checks.iter().enumerate().map(|(index, state)| Check {
            name: format!("check-{index}"),
            state: *state,
            run: Some(RunAttempt {
                run: index as i64,
                attempt,
            }),
            queued: false,
            platform: None,
            conclusion: state.conclusion(),
        });
        PrRead::Ready(PrSnapshot {
            head: sha(head),
            state,
            checks: checks.collect(),
            mergeable: Mergeable::Mergeable,
            merge_commit: None,
            behind: false,
            draft: false,
        })
    }

    fn at(events: &[Event], pr: Option<&PrRead>) -> Position {
        position(TicketKind::Task.into(), events, pr).position
    }

    #[test]
    fn the_common_path_advances_one_step_per_event() {
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        let path = [
            (claimed(), Step::Questions),
            (asked(&[]), Step::Build),
            (
                Event::Built {
                    job: JobId(1),
                    commit: sha("c1"),
                    node: None,
                },
                Step::Check,
            ),
            (
                Event::Checked {
                    job: JobId(2),
                    commit: sha("c1"),
                    receipt: None,
                },
                Step::Push,
            ),
            (Event::Pushed { commit: sha("c1") }, Step::OpenPr),
            (Event::PrOpened { pr: PrNumber(5) }, Step::WaitCi),
            (Event::CiPassed { commit: sha("c1") }, Step::Review),
            (reviewed(&[]), Step::Review),
            (review(ReviewKind::Behaviour, &[]), Step::Merge),
            (
                Event::Merged {
                    pr: PrNumber(5),
                    commit: sha("m1"),
                },
                Step::AfterMerge,
            ),
        ];

        let mut events = Vec::new();
        assert_eq!(at(&events, None), Position::Run(Step::Claim));
        for (event, next) in path {
            events.push(event);
            let pr = events.contains(&Event::PrOpened { pr: PrNumber(5) });
            assert_eq!(at(&events, pr.then_some(&green)), Position::Run(next));
        }
        events.push(Event::AfterMerge {
            unblocked: vec![TicketId(2)],
        });
        assert_eq!(at(&events, None), Position::Finished);
    }

    #[test]
    fn an_adopted_head_waits_on_ci_again_even_when_ci_passed_on_it_before() {
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        let mut events = up_to_review(&[]);
        events.push(Event::HeadAdopted {
            from: sha("c1"),
            commit: sha("c1"),
            by: "flywheel".to_string(),
            note: "back on c1".to_string(),
            rewritten: false,
            abandoned: None,
        });
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Check));
        events.push(Event::Checked {
            job: JobId(9),
            commit: sha("c1"),
            receipt: None,
        });
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::WaitCi));
    }

    #[test]
    fn a_bug_is_diagnosed_before_it_is_built() {
        let mut events = vec![claimed(), asked(&[])];
        let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
        assert_eq!(bug(&events), Position::Run(Step::Diagnose));
        events.push(Event::Diagnosed {
            job: JobId(1),
            report: "logs/job-1.log".to_string(),
            verdict: None,
            node: None,
        });
        assert_eq!(bug(&events), Position::Run(Step::Build));
    }

    fn diagnosed(job: i64, verdict: Diagnosis) -> Event {
        Event::Diagnosed {
            job: JobId(job),
            report: format!("logs/job-{job}.log"),
            verdict: Some(verdict),
            node: None,
        }
    }

    fn not_found(why: &str) -> Diagnosis {
        Diagnosis::NotFound {
            ruled_out: vec![why.to_string(), "the cache".to_string()],
        }
    }

    /// review-rounds.md section 2a: a `diagnose.done` with no `verdict`, as
    /// recorded before verdicts, reads as a confirmed cause; one with a
    /// verdict reads it back with every field.
    #[test]
    fn a_diagnosis_record_without_a_verdict_reads_as_confirmed() {
        let old = serde_json::json!({"job": 1, "report": "logs/job-1.log"});
        let row = |payload: serde_json::Value| crate::store::EventRow {
            seq: 1,
            ticket: crate::types::TicketId(1),
            name: "diagnose.done".to_string(),
            payload,
            at: crate::types::Timestamp(0),
        };
        let event = Event::from_row(&row(old)).unwrap();
        assert!(
            matches!(&event, Event::Diagnosed { verdict: None, .. }),
            "{event:?}"
        );
        let events = vec![claimed(), asked(&[]), event];
        let at = position(TicketKind::Bug.into(), &events, None).position;
        assert_eq!(at, Position::Run(Step::Build));

        let confirmed = diagnosed(
            1,
            Diagnosis::Confirmed {
                file: "src/a.rs".to_string(),
                line: 4,
                test: None,
                command: Some("cargo test a".to_string()),
                local: false,
                ci_job: Some("check-macos".to_string()),
                written: false,
                test_patch: None,
            },
        );
        let (_, payload) = confirmed.to_row().unwrap();
        assert_eq!(
            payload,
            serde_json::json!({
                "job": 1, "report": "logs/job-1.log", "verdict": "confirmed",
                "file": "src/a.rs", "line": 4, "command": "cargo test a",
                "local": false, "ci_job": "check-macos"
            })
        );
        assert_eq!(Event::from_row(&row(payload)).unwrap(), confirmed);
        let missing = not_found("the parser");
        let (_, payload) = diagnosed(1, missing).to_row().unwrap();
        assert_eq!(
            payload,
            serde_json::json!({
                "job": 1, "report": "logs/job-1.log", "verdict": "not_found",
                "ruled_out": ["the parser", "the cache"]
            })
        );
    }

    /// review-rounds.md section 2b: a cause not found parks at `diagnose`;
    /// a ruling sends the ticket to build. A diagnosis run again after
    /// `diagnose.again` that finds none parks again.
    #[test]
    fn a_cause_not_found_parks_until_a_ruling_or_a_second_diagnosis() {
        let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
        let stop = park(
            Step::Diagnose,
            ParkReason::CauseNotFound,
            "no cause found; ruled out: the parser | the cache".to_string(),
        );
        let mut events = vec![claimed(), asked(&[]), diagnosed(1, not_found("the parser"))];
        assert_eq!(bug(&events), stop);
        events.push(parked(Step::Diagnose, ParkReason::CauseNotFound));
        // The ruling gives the cause: the build goes on.
        let mut ruled = events.clone();
        ruled.push(Event::Unparked {
            by: "surveyor".to_string(),
            ruling: Some("D-1-1".to_string()),
            findings: Vec::new(),
            not_a_gap: false,
            causes: crate::store::Causes::new(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(bug(&ruled), Position::Run(Step::Build));

        // Run again: the diagnosis runs, and a second not found parks.
        events.push(Event::DiagnoseAgain {
            by: "surveyor".to_string(),
        });
        events.push(Event::Unparked {
            by: "surveyor".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: crate::store::Causes::new(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(bug(&events), Position::Run(Step::Diagnose));
        assert!(Facts::fold(&events).diagnosed_again);
        events.push(diagnosed(2, not_found("the parser")));
        assert_eq!(bug(&events), stop);
    }

    /// move.md section 4a: a capture ends the `cause_not_found` park and the
    /// diagnosis runs again on the ordinary list; a second cause not found
    /// parks again, and `diagnose.again` is still unused.
    #[test]
    fn a_capture_runs_the_diagnosis_again_on_the_ordinary_list() {
        let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
        let mut events = vec![
            claimed(),
            asked(&[]),
            diagnosed(1, not_found("the parser")),
            parked(Step::Diagnose, ParkReason::CauseNotFound),
            Event::CaptureFiled {
                capture: crate::types::TicketId(2),
                by: "surveyor".to_string(),
            },
            unparked(None),
        ];
        assert_eq!(bug(&events), Position::Run(Step::Diagnose));
        let facts = Facts::fold(&events);
        assert!(!facts.diagnose_deep && !facts.diagnosed_again);
        assert_eq!(facts.captures, [crate::types::TicketId(2)]);
        events.push(diagnosed(2, not_found("the lock")));
        let stop = park(
            Step::Diagnose,
            ParkReason::CauseNotFound,
            "no cause found; ruled out: the lock | the cache".to_string(),
        );
        assert_eq!(bug(&events), stop);
        assert_eq!(
            Facts::fold(&events).ruled_out,
            ["the parser", "the cache", "the lock"]
        );
    }

    /// move.md section 4a: a ticket reopened after a quiet close starts at
    /// its claim and then diagnoses, no park left, with what was ruled out
    /// and a used `diagnose.again` kept.
    #[test]
    fn a_reopened_ticket_diagnoses_again_keeping_its_record() {
        let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
        let mut events = vec![
            claimed(),
            asked(&[]),
            diagnosed(1, not_found("the parser")),
            parked(Step::Diagnose, ParkReason::CauseNotFound),
            Event::DiagnoseAgain {
                by: "surveyor".to_string(),
            },
            unparked(None),
            diagnosed(2, not_found("the lock")),
            parked(Step::Diagnose, ParkReason::CauseNotFound),
            Event::CloseRequested {
                reason: crate::store::QUIET.to_string(),
                by: "yardd".to_string(),
            },
            Event::TicketReopened {
                by: "yardd".to_string(),
            },
        ];
        assert_eq!(bug(&events), Position::Run(Step::Claim));
        events.push(claimed());
        assert_eq!(bug(&events), Position::Run(Step::Diagnose));
        let facts = Facts::fold(&events);
        assert!(facts.reopened && facts.diagnosed_again && !facts.diagnose_deep);
        assert_eq!(facts.ruled_out, ["the parser", "the cache", "the lock"]);
    }

    /// A confirmed cause that fails only where the local check does not
    /// run, with the CI job that runs there, or `null`.
    fn platform_only(ci_job: Option<&str>) -> Event {
        diagnosed(
            1,
            Diagnosis::Confirmed {
                file: "src/a.rs".to_string(),
                line: 4,
                test: Some("a::on_macos".to_string()),
                command: None,
                local: false,
                ci_job: ci_job.map(str::to_string),
                written: false,
                test_patch: None,
            },
        )
    }

    /// A role's unpark naming a CI job, or waiving the proof.
    fn unparked_proof(ci_job: Option<&str>, waive_proof: bool) -> Event {
        Event::Unparked {
            by: "surveyor".to_string(),
            ruling: Some("D-1-1".to_string()),
            findings: Vec::new(),
            not_a_gap: false,
            causes: crate::store::Causes::new(),
            ci_job: ci_job.map(str::to_string),
            waive_proof,
            recheck: false,
        }
    }

    /// A green read of `c1` with check `ci` and each named check, ended
    /// with its conclusion.
    fn read_with(named: &[(&str, &str)]) -> PrRead {
        let mut read = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        let PrRead::Ready(snapshot) = &mut read else {
            unreachable!()
        };
        for (name, conclusion) in named {
            snapshot.checks.push(Check {
                name: name.to_string(),
                state: CheckState::Passed,
                run: None,
                queued: false,
                platform: None,
                conclusion: Some(conclusion.to_string()),
            });
        }
        read
    }

    /// review-rounds.md section 2c: `local: false` with `ci_job` null parks
    /// with `no_ci_job` at `diagnose`; naming a job or waiving the proof
    /// sends the ticket to build. A local reproduction needs no CI job.
    #[test]
    fn a_platform_only_cause_with_no_ci_job_parks_at_diagnose() {
        let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
        let mut events = vec![claimed(), asked(&[]), platform_only(None)];
        assert_eq!(
            bug(&events),
            park(
                Step::Diagnose,
                ParkReason::NoCiJob,
                "reproduces only where the local check does not run; no CI job runs there"
                    .to_string(),
            )
        );
        events.push(parked(Step::Diagnose, ParkReason::NoCiJob));
        for unpark in [
            unparked_proof(Some("check-macos"), false),
            unparked_proof(None, true),
        ] {
            let mut released = events.clone();
            released.push(unpark);
            assert_eq!(bug(&released), Position::Run(Step::Build));
        }
        let named = Facts::fold(&[
            platform_only(None),
            unparked_proof(Some("check-macos"), false),
        ]);
        assert_eq!(named.proof_job(), Some("check-macos"));
        // A plain ruling changes nothing about the proof.
        events.push(unparked_proof(None, false));
        assert!(matches!(
            bug(&events),
            Position::Park(ParkReport {
                reason: ParkReason::NoCiJob,
                ..
            })
        ));
    }

    /// review-rounds.md section 2c: at the CI wait, a green read proves the
    /// fix only when the named check ended `success` on the head; absent,
    /// `skipped` or `neutral` parks with `no_ci_job`. A waived proof, or a
    /// job a role named since, decides it instead.
    #[test]
    fn a_platform_only_fix_waits_on_its_ci_job_succeeding() {
        let mut events = vec![
            claimed(),
            asked(&[]),
            platform_only(Some("check-macos")),
            Event::Built {
                job: JobId(1),
                commit: sha("c1abcdef99"),
                node: None,
            },
            Event::Checked {
                job: JobId(2),
                commit: sha("c1abcdef99"),
                receipt: None,
            },
            Event::Pushed {
                commit: sha("c1abcdef99"),
            },
            Event::PrOpened { pr: PrNumber(5) },
        ];
        let bug = |events: &[Event], read: &PrRead| {
            position(TicketKind::Bug.into(), events, Some(read)).position
        };
        let stop = |conclusion: &str| {
            park(
                Step::WaitCi,
                ParkReason::NoCiJob,
                format!(
                    "the fix's proof, CI job check-macos, did not succeed on c1abcde ({conclusion})"
                ),
            )
        };
        assert_eq!(bug(&events, &read_with(&[])), stop("absent"));
        for conclusion in ["skipped", "neutral"] {
            let read = read_with(&[("check-macos", conclusion)]);
            assert_eq!(bug(&events, &read), stop(conclusion));
        }
        let proven = read_with(&[("check-macos", "success")]);
        assert_eq!(bug(&events, &proven), Position::Run(Step::WaitCi));
        // Two check runs of the name: one `success` proves it, in either order.
        for order in [["skipped", "success"], ["success", "skipped"]] {
            let read = read_with(&[("check-macos", order[0]), ("check-macos", order[1])]);
            assert_eq!(
                bug(&events, &read),
                Position::Run(Step::WaitCi),
                "{order:?}"
            );
        }
        // A status of the name has no conclusion and proves nothing.
        let mut status = read_with(&[]);
        if let PrRead::Ready(snapshot) = &mut status {
            snapshot.checks.push(Check {
                name: "check-macos".to_string(),
                state: CheckState::Passed,
                run: None,
                queued: false,
                platform: None,
                conclusion: None,
            });
        }
        assert_eq!(bug(&events, &status), stop("absent"));
        // A failed check is a CI failure as before, not a missing proof.
        let mut failed = read_with(&[]);
        if let PrRead::Ready(snapshot) = &mut failed {
            snapshot.checks.push(Check {
                name: "check-macos".to_string(),
                state: CheckState::Failed,
                run: None,
                queued: false,
                platform: None,
                conclusion: Some("failure".to_string()),
            });
        }
        assert_eq!(bug(&events, &failed), Position::Run(Step::RerunCi));

        events.push(parked(Step::WaitCi, ParkReason::NoCiJob));
        // Waived: the green read without the job is enough.
        let mut waived = events.clone();
        waived.push(unparked_proof(None, true));
        assert_eq!(bug(&waived, &read_with(&[])), Position::Run(Step::WaitCi));
        // Named anew: that job is the proof from then on.
        events.push(unparked_proof(Some("check-arm"), false));
        let read = read_with(&[("check-macos", "success")]);
        assert_eq!(
            bug(&events, &read),
            park(
                Step::WaitCi,
                ParkReason::NoCiJob,
                "the fix's proof, CI job check-arm, did not succeed on c1abcde (absent)"
                    .to_string(),
            )
        );
        let read = read_with(&[("check-arm", "success")]);
        assert_eq!(bug(&events, &read), Position::Run(Step::WaitCi));
        // A local reproduction needs no CI job's proof.
        events[2] = diagnosed(
            1,
            Diagnosis::Confirmed {
                file: "src/a.rs".to_string(),
                line: 4,
                test: Some("a::fails".to_string()),
                command: None,
                local: true,
                ci_job: None,
                written: false,
                test_patch: None,
            },
        );
        events.truncate(7);
        assert_eq!(bug(&events, &read_with(&[])), Position::Run(Step::WaitCi));
    }

    #[test]
    fn a_finding_is_fixed_shipped_again_and_verified_before_merge() {
        let mut events = up_to_review(&[1]);
        assert_eq!(at(&events, None), Position::Run(Step::Fix));

        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("c2"),
            report: None,
            round: 1,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        events.extend(shipped("c2"));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));

        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha("c2"),
            open: Vec::new(),
            surveyor: Vec::new(),
            causes: Default::default(),
        });
        let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_fix_is_verified_even_when_its_last_open_finding_was_settled() {
        let mut events = up_to_review(&[1]);
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("c2"),
            report: None,
            round: 1,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(shipped("c2"));
        events.push(Event::FindingsSettled {
            findings: vec![FindingId(1)],
            by: "flywheel".to_string(),
            cause: Some(Cause::Disputed),
        });
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
    }

    #[test]
    fn merge_waits_on_a_pr_read_that_is_absent_or_says_wait() {
        let events = up_to_review(&[]);
        let stale = PrWait::StaleHead {
            seen: sha("c0"),
            pushed: sha("c1"),
        };
        let cases = [
            (None, Wait::PrNotRead),
            (Some(PrRead::Wait(stale.clone())), Wait::Pr(stale)),
            (
                Some(PrRead::Wait(PrWait::NoChecks {
                    mergeable: Mergeable::Unknown,
                })),
                Wait::Pr(PrWait::NoChecks {
                    mergeable: Mergeable::Unknown,
                }),
            ),
        ];
        for (pr, on) in cases {
            let step = Step::Merge;
            assert_eq!(at(&events, pr.as_ref()), Position::Wait { step, on });
        }

        // The same reads do not hold a review back once CI passed on the head.
        let mut events = events;
        events.pop();
        assert_eq!(at(&events, None), Position::Run(Step::Review));
    }

    #[test]
    fn merge_judges_the_checks_again_a_failure_reruns_and_a_pending_check_waits() {
        let mut events = up_to_review(&[]);
        let failed = pr_read("c1", PrState::Open, &[CheckState::Failed]);
        assert_eq!(at(&events, Some(&failed)), Position::Run(Step::RerunCi));

        let pending = pr_read(
            "c1",
            PrState::Open,
            &[CheckState::Passed, CheckState::Pending],
        );
        let waits = Position::Wait {
            step: Step::Merge,
            on: Wait::ChecksPending,
        };
        assert_eq!(at(&events, Some(&pending)), waits);

        // A rerun at the merge step sends the ticket back to the CI wait,
        // which records the green and files the flakes before the merge.
        events.push(rerun("c1", 0));
        let old_attempt = Position::Wait {
            step: Step::WaitCi,
            on: Wait::Rerun,
        };
        assert_eq!(at(&events, Some(&failed)), old_attempt);
        let green = pr_read_at("c1", PrState::Open, &[CheckState::Passed], 2);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::WaitCi));
        events.push(Event::CiPassed { commit: sha("c1") });
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_verify_that_leaves_a_finding_open_starts_another_round() {
        let mut events = up_to_review(&[1]);
        events.extend(round(1));
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds, Rounds::starting(2, false));
    }

    #[test]
    fn rounds_alert_from_4_and_stop_at_6_unless_acknowledged() {
        let mut events = up_to_review(&[1]);
        let mut seen = Vec::new();
        for number in 1..=6 {
            let derived = position(TicketKind::Task.into(), &events, None);
            assert_eq!(derived.rounds.round, number);
            let runs = derived.position == Position::Run(Step::Fix);
            seen.push((derived.rounds.alert, runs));
            events.extend(round(number));
        }
        assert_eq!(
            seen,
            [
                (false, true),
                (false, true),
                (false, true),
                (true, true),
                (true, true),
                (true, false)
            ]
        );

        let mut events = up_to_review(&[1]);
        (1..=5).for_each(|number| events.extend(round(number)));
        match at(&events, None) {
            Position::Park(report) => {
                assert_eq!(report.step, Step::Fix);
                assert_eq!(report.reason, ParkReason::RoundLimit);
            }
            other => panic!("expected a park, got {other:?}"),
        }

        events.push(Event::RoundsAcknowledged {
            by: "flywheel".to_string(),
        });
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds, Rounds::starting(6, true));
        assert!(derived.rounds.alert);
    }

    fn stuck_on(events: &[Event]) -> ParkReport {
        match at(events, None) {
            Position::Park(report) if report.reason == ParkReason::FindingStuck => report,
            other => panic!("expected a finding_stuck park, got {other:?}"),
        }
    }

    #[test]
    fn a_finding_two_verifies_leave_open_parks() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        events.extend(round_open(2, &[1], &[]));
        let report = stuck_on(&events);
        assert_eq!(report.step, Step::Verify);
        assert_eq!(report.seen, "findings 2 verifies in a row left open:\n1");
        assert_eq!(Facts::fold(&events).stuck(), [FindingId(1)]);
    }

    /// A record up to a first review whose code review gave each finding
    /// its cause.
    fn up_to_review_with(findings: &[(i64, Cause)]) -> Vec<Event> {
        let mut events = up_to_review(&[]);
        let code = events.len() - 2;
        events[code] = Event::Reviewed {
            node: None,
            job: JobId(3),
            review: ReviewId(1),
            commit: sha("c1"),
            findings: findings.iter().map(|(id, _)| FindingId(*id)).collect(),
            kind: ReviewKind::Code,
            causes: findings.iter().map(|(_, cause)| *cause).collect(),
        };
        events
    }

    fn ruled(findings: &[i64]) -> Event {
        Event::Unparked {
            by: "surveyor".to_string(),
            ruling: Some("D-1-1".to_string()),
            findings: findings.iter().copied().map(FindingId).collect(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        }
    }

    #[test]
    fn a_spec_gap_finding_parks_at_fix_before_any_round_until_a_ruling_names_it() {
        let mut events = up_to_review_with(&[(1, Cause::Implementation), (2, Cause::SpecGap)]);
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(
            derived.position,
            park(Step::Fix, ParkReason::SpecGap, "spec gap: [2]".to_string())
        );
        assert_eq!(derived.rounds.round, 0);
        events.push(parked(Step::Fix, ParkReason::SpecGap));
        // A bare unpark names no finding: the park holds.
        events.push(unparked(None));
        assert!(matches!(
            at(&events, None),
            Position::Park(ParkReport {
                reason: ParkReason::SpecGap,
                ..
            })
        ));
        events.push(parked(Step::Fix, ParkReason::SpecGap));
        events.push(ruled(&[2]));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        // The finding stays open with its cause; the ruling answered it.
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, [FindingId(1), FindingId(2)]);
        assert!(facts.spec_gaps().is_empty());
    }

    #[test]
    fn a_verify_that_makes_another_finding_a_spec_gap_parks_again_naming_only_it() {
        let mut events = up_to_review_with(&[(1, Cause::Implementation), (2, Cause::SpecGap)]);
        events.push(parked(Step::Fix, ParkReason::SpecGap));
        events.push(ruled(&[2]));
        let mut round = round_open(1, &[1, 2], &[]);
        if let Some(Event::Verified { causes, .. }) = round.last_mut() {
            causes.insert(FindingId(1), Cause::SpecGap);
        }
        events.extend(round);
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(
            derived.position,
            park(Step::Fix, ParkReason::SpecGap, "spec gap: [1]".to_string())
        );
        assert_eq!(derived.rounds.round, 1);
    }

    /// A verify of the fix of round `round` with no fix before it: what
    /// the unpark of an `environment` park runs.
    fn verified_again(round: u32, open: &[i64], causes: &[(i64, Cause)]) -> Event {
        Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(6),
            commit: sha(&format!("f{round}")),
            open: open.iter().copied().map(FindingId).collect(),
            surveyor: Vec::new(),
            causes: causes.iter().map(|(id, c)| (FindingId(*id), *c)).collect(),
        }
    }

    #[test]
    fn an_environment_finding_parks_before_any_fix_and_its_unpark_runs_the_verify_again() {
        let mut events = up_to_review(&[1, 2]);
        let mut round = round_open(1, &[1, 2], &[]);
        if let Some(Event::Verified { causes, .. }) = round.last_mut() {
            causes.insert(FindingId(1), Cause::Environment);
        }
        events.extend(round);
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(
            derived.position,
            park(
                Step::Fix,
                ParkReason::Environment,
                "environment: [1]".to_string()
            )
        );
        // The park is no round: the next fix would be round 2.
        assert_eq!(derived.rounds.round, 1);
        events.push(parked(Step::Fix, ParkReason::Environment));
        // A plain unpark after the repair runs the verify, not a fix.
        events.push(unparked(None));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        // That verify judged a broken host before: a finding it leaves open
        // again, now as the change's, is not stuck, and goes to a fix.
        events.push(verified_again(1, &[1, 2], &[(1, Cause::Implementation)]));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        assert!(Facts::fold(&events).stuck().is_empty());
    }

    #[test]
    fn an_environment_finding_parks_ahead_of_a_spec_gap_which_the_verify_run_again_decides() {
        let mut events = up_to_review(&[1, 2]);
        let mut round = round_open(1, &[1, 2], &[]);
        if let Some(Event::Verified { causes, .. }) = round.last_mut() {
            causes.insert(FindingId(1), Cause::Environment);
            causes.insert(FindingId(2), Cause::SpecGap);
        }
        events.extend(round);
        assert_eq!(
            at(&events, None),
            park(
                Step::Fix,
                ParkReason::Environment,
                "environment: [1]".to_string()
            )
        );
        events.push(parked(Step::Fix, ParkReason::Environment));
        events.push(unparked(None));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        // The verify closes the host's finding; the gap still stands.
        events.push(verified_again(1, &[2], &[]));
        assert_eq!(
            at(&events, None),
            park(Step::Fix, ParkReason::SpecGap, "spec gap: [2]".to_string())
        );
    }

    #[test]
    fn a_replacement_verify_that_ended_blocked_leaves_no_verdict_for_a_second_unpark_to_undo() {
        // 1 survived a clean verify, then the verify on a broken host left
        // it open: two verifies in a row, with the second one undone.
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        let mut round = round_open(2, &[1], &[]);
        if let Some(Event::Verified { causes, .. }) = round.last_mut() {
            causes.insert(FindingId(1), Cause::Environment);
        }
        events.extend(round);
        events.push(parked(Step::Fix, ParkReason::Environment));
        events.push(unparked(None));
        // The replacement verify exits BLOCKED environment: no verify.done.
        events.push(parked(Step::Fix, ParkReason::Environment));
        events.push(unparked(None));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        // The replacement verify leaves 1 open again, now as the change's:
        // the clean verify's count stands, so this is the second in a row.
        events.push(verified_again(2, &[1], &[(1, Cause::Implementation)]));
        assert_eq!(Facts::fold(&events).stuck(), vec![FindingId(1)]);
    }

    #[test]
    fn a_bare_unpark_of_another_park_runs_no_verify() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        events.push(parked(Step::Fix, ParkReason::Environment));
        events.push(unparked(None));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
    }

    #[test]
    fn a_finding_a_verify_added_counts_from_that_verify() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        // 1 closed, 2 added: neither was left open twice.
        events.extend(round_open(2, &[2], &[]));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        events.extend(round_open(3, &[2], &[]));
        assert_eq!(
            stuck_on(&events).seen,
            "findings 2 verifies in a row left open:\n2"
        );
    }

    #[test]
    fn after_an_unpark_a_stuck_finding_parks_again_after_two_more_verifies() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        events.extend(round_open(2, &[1], &[]));
        events.push(Event::Parked(stuck_on(&events)));
        events.push(Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        events.extend(round_open(3, &[1], &[]));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        events.extend(round_open(4, &[1], &[]));
        stuck_on(&events);
    }

    /// A verify of the fix of round `round`, keeping `open` open with no
    /// quoted line for `unquoted` (D-203-1).
    fn verified_unquoted(round: u32, open: &[i64], unquoted: &[i64]) -> Event {
        let ids = |ids: &[i64]| ids.iter().copied().map(FindingId).collect();
        Event::Verified {
            unquoted: ids(unquoted),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha(&format!("f{round}")),
            open: ids(open),
            surveyor: Vec::new(),
            causes: Default::default(),
        }
    }

    #[test]
    fn a_verify_that_repeats_a_finding_with_no_quote_does_not_park() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        // Round 2's verify repeats finding 1 with no quote from its commit:
        // not counted, and the fix is verified once more.
        let mut second = round_open(2, &[1], &[]);
        *second.last_mut().unwrap() = verified_unquoted(2, &[1], &[1]);
        events.extend(second);
        let facts = Facts::fold(&events);
        assert_eq!(facts.unquoted, [FindingId(1)]);
        assert!(facts.stuck().is_empty());
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        // The retry quotes the line: counted as any verify, it parks.
        let mut quoted = events.clone();
        quoted.push(verified_unquoted(2, &[1], &[]));
        assert!(Facts::fold(&quoted).unquoted.is_empty());
        stuck_on(&quoted);
        // The retry closes it: nothing is stuck.
        let mut closed = events.clone();
        closed.push(verified_unquoted(2, &[], &[]));
        assert!(!matches!(at(&closed, None), Position::Park(_)));
    }

    #[test]
    fn a_retry_verify_that_again_has_no_quote_counts_toward_finding_stuck() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        let mut second = round_open(2, &[1], &[]);
        *second.last_mut().unwrap() = verified_unquoted(2, &[1], &[1]);
        events.extend(second);
        // The retry is an ordinary verify (D-203-1, option A).
        events.push(verified_unquoted(2, &[1], &[1]));
        assert!(Facts::fold(&events).unquoted.is_empty());
        stuck_on(&events);
    }

    #[test]
    fn the_first_unquoted_verify_of_each_fix_gets_its_retry() {
        let mut events = up_to_review(&[1]);
        let mut first = round_open(1, &[1], &[]);
        *first.last_mut().unwrap() = verified_unquoted(1, &[1], &[1]);
        events.extend(first);
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        events.push(verified_unquoted(1, &[1], &[1]));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        // A new fix starts afresh: its first unquoted verify is retried too.
        let mut second = round_open(2, &[1], &[]);
        *second.last_mut().unwrap() = verified_unquoted(2, &[1], &[1]);
        events.extend(second);
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
    }

    #[test]
    fn an_unquoted_finding_does_not_hold_back_a_quoted_one() {
        // Verify 1 keeps 1 (quoted) and 2 (unquoted) open: 1 counts once, 2
        // is retried.
        let mut events = up_to_review(&[1, 2]);
        let mut first = round_open(1, &[1, 2], &[]);
        *first.last_mut().unwrap() = verified_unquoted(1, &[1, 2], &[2]);
        events.extend(first);
        let facts = Facts::fold(&events);
        assert_eq!(facts.unquoted, [FindingId(2)]);
        assert_eq!(facts.left_open, [(FindingId(1), 1), (FindingId(2), 0)]);
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        // The retry closes 2 and keeps 1 quoted: two quoted verifies park 1.
        events.push(verified_unquoted(1, &[1], &[]));
        stuck_on(&events);
    }

    #[test]
    fn a_retry_is_owed_per_finding() {
        // Verify 1 leaves 1 unquoted; the retry quotes 1 but leaves 2
        // unquoted for the first time: 2 has had no retry, so it is not
        // counted and nothing parks.
        let mut events = up_to_review(&[1, 2]);
        let mut first = round_open(1, &[1, 2], &[]);
        *first.last_mut().unwrap() = verified_unquoted(1, &[1], &[1]);
        events.extend(first);
        events.push(verified_unquoted(1, &[1, 2], &[2]));
        let facts = Facts::fold(&events);
        assert_eq!(facts.unquoted, [FindingId(2)]);
        assert!(facts.stuck().is_empty());
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        // 2's own retry, unquoted again, counts for 2.
        events.push(verified_unquoted(1, &[1, 2], &[2]));
        assert_eq!(
            Facts::fold(&events).left_open,
            [(FindingId(1), 2), (FindingId(2), 1)]
        );
    }

    #[test]
    fn a_settled_stuck_finding_parks_no_more() {
        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[]));
        events.extend(round_open(2, &[1], &[]));
        events.push(Event::FindingsSettled {
            findings: vec![FindingId(1)],
            by: "flywheel".to_string(),
            cause: Some(Cause::Disputed),
        });
        assert_eq!(
            next_step(TicketKind::Task.into(), &Facts::fold(&events)),
            Step::Merge
        );
        assert!(!matches!(at(&events, None), Position::Park(_)));
    }

    #[test]
    fn a_stuck_park_at_the_round_limit_keeps_the_round_alert() {
        let mut events = up_to_review(&[1]);
        (1..=4).for_each(|number| events.extend(round(number)));
        events.extend(round_open(5, &[4], &[]));
        let derived = position(TicketKind::Task.into(), &events, None);
        assert!(matches!(derived.position, Position::Park(_)));
        assert_eq!(derived.rounds, Rounds::starting(6, false));
        assert!(derived.rounds.alert);
    }

    #[test]
    fn a_stuck_finding_wins_over_the_round_limit_and_surveyor() {
        let mut events = up_to_review(&[1]);
        (1..=4).for_each(|number| events.extend(round(number)));
        events.extend(round_open(5, &[4], &[]));
        let report = stuck_on(&events);
        assert_eq!(
            report.seen,
            "findings 2 verifies in a row left open:\n4\nthe round limit is reached too: \
             round 6 would start and no role has acknowledged"
        );

        let mut events = up_to_review(&[1]);
        events.extend(round_open(1, &[1], &[1]));
        events.extend(round_open(2, &[1], &[1]));
        stuck_on(&events);
    }

    fn parked(step: Step, reason: ParkReason) -> Event {
        Event::Parked(ParkReport {
            step,
            reason,
            seen: String::new(),
            logs: Vec::new(),
        })
    }

    fn unparked(ruling: Option<&str>) -> Event {
        Event::Unparked {
            by: "flywheel".to_string(),
            ruling: ruling.map(str::to_string),
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        }
    }

    #[test]
    fn a_ruling_on_a_round_limit_park_runs_one_fix_round_past_a_stuck_finding() {
        // Round 5's verify leaves 4 open twice, on a record parked at the
        // round limit: an acknowledged bare unpark parks again at once.
        let mut events = up_to_review(&[1]);
        (1..=4).for_each(|number| events.extend(round(number)));
        events.extend(round_open(5, &[4], &[]));
        events.push(parked(Step::Fix, ParkReason::RoundLimit));
        events.push(Event::RoundsAcknowledged {
            by: "flywheel".to_string(),
        });
        let mut bare = events.clone();
        bare.push(unparked(None));
        stuck_on(&bare);

        events.push(unparked(Some("D-1-1")));
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        // One round only: the next verify that leaves 4 open parks.
        events.extend(round_open(6, &[4], &[]));
        stuck_on(&events);
    }

    #[test]
    fn a_ruling_on_an_unacknowledged_round_limit_runs_one_round_then_parks() {
        let mut events = up_to_review(&[1]);
        (1..=5).for_each(|number| events.extend(round(number)));
        events.push(parked(Step::Fix, ParkReason::RoundLimit));
        let mut bare = events.clone();
        bare.push(unparked(None));
        assert!(matches!(
            at(&bare, None),
            Position::Park(ParkReport {
                reason: ParkReason::RoundLimit,
                ..
            })
        ));

        events.push(unparked(Some("D-1-1")));
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert!(!derived.rounds.stop);
        events.extend(round(6));
        assert!(matches!(
            at(&events, None),
            Position::Park(ParkReport {
                reason: ParkReason::RoundLimit,
                ..
            })
        ));
    }

    #[test]
    fn a_ruling_on_a_ci_failed_park_runs_a_fix_in_place_of_the_rerun() {
        let mut events = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::PrOpened { pr: PrNumber(5) },
        ];
        events.extend(shipped("c1"));
        events.pop();
        events.push(parked(Step::WaitCi, ParkReason::CiFailed));
        let failed = pr_read("c1", PrState::Open, &[CheckState::Failed]);
        let mut bare = events.clone();
        bare.push(unparked(None));
        assert_eq!(at(&bare, Some(&failed)), Position::Run(Step::RerunCi));

        events.push(unparked(Some("D-1-1")));
        assert_eq!(at(&events, Some(&failed)), Position::Run(Step::Fix));
        // With no failed check on the read, the CI wait judges it as usual.
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::WaitCi));

        // CI passing ends the debt: a later failure reruns.
        let mut passed = events.clone();
        passed.push(Event::CiPassed { commit: sha("c1") });
        assert_eq!(Facts::fold(&passed).fix_owed, None);

        // The fix ends it too, and goes through check, push and CI.
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("f1"),
            round: 1,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        let facts = Facts::fold(&events);
        assert_eq!(facts.fix_owed, None);
        assert_eq!(facts.fix_base, Some(sha("c1")));
        assert_eq!(at(&events, Some(&failed)), Position::Run(Step::Check));
    }

    #[test]
    fn a_ci_fix_on_an_imported_ticket_counts_the_rounds_before_yard() {
        let mut events = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::PrOpened { pr: PrNumber(5) },
        ];
        events.extend(shipped("c1"));
        events.pop();
        events.push(parked(Step::WaitCi, ParkReason::CiFailed));
        events.push(unparked(Some("D-1-1")));
        let failed = pr_read("c1", PrState::Open, &[CheckState::Failed]);
        let shape = |rounds_before| Shape {
            kind: TicketKind::Task,
            diagnose_first: false,
            rounds_before,
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        };

        let derived = position(shape(3), &events, Some(&failed));
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds, Rounds::starting(4, false));
        assert!(derived.rounds.alert);

        // Five rounds before: the fix is round 6, past the limit, and the
        // ruling buys it.
        let derived = position(shape(5), &events, Some(&failed));
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds.round, 6);
        assert!(derived.rounds.alert);
    }

    #[test]
    fn a_ci_fix_on_an_unverified_fix_keeps_that_fix_for_the_verify() {
        let mut events = up_to_review(&[1]);
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("f1"),
            round: 1,
            report: Some("fix-1.log".to_string()),
            findings: vec![FindingId(1)],
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(shipped("f1"));
        events.pop();
        events.push(parked(Step::WaitCi, ParkReason::CiFailed));
        events.push(unparked(Some("D-1-1")));
        let failed = pr_read("f1", PrState::Open, &[CheckState::Failed]);
        assert_eq!(at(&events, Some(&failed)), Position::Run(Step::Fix));
        events.push(Event::Fixed {
            job: JobId(5),
            commit: sha("f2"),
            round: 2,
            report: Some("fix-2.log".to_string()),
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        let facts = Facts::fold(&events);
        assert_eq!(facts.head, Some(sha("f2")));
        assert_eq!(facts.fix_base, Some(sha("c1")));
        assert_eq!(facts.fix_findings, [FindingId(1)]);
        assert_eq!(facts.fix_report.as_deref(), Some("fix-1.log"));
        assert!(facts.fix_unverified);
    }

    #[test]
    fn mid_round_there_is_no_alert() {
        let mut events = up_to_review(&[1]);
        (1..=4).for_each(|number| events.extend(round(number)));
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("f5"),
            report: None,
            round: 5,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.position, Position::Run(Step::Check));
        assert_eq!(derived.rounds, Rounds::during(5));
    }

    fn waiting_for_ci() -> Vec<Event> {
        let mut events = up_to_review(&[]);
        events.truncate(6);
        events
    }

    #[test]
    fn ci_waits_on_an_untrusted_read_or_a_pending_check() {
        let events = waiting_for_ci();
        let stale = PrWait::StaleHead {
            seen: sha("c0"),
            pushed: sha("c1"),
        };
        let pending = [CheckState::Passed, CheckState::Pending];
        let cases = [
            (None, Wait::PrNotRead),
            (Some(PrRead::Wait(stale.clone())), Wait::Pr(stale)),
            (
                Some(PrRead::Wait(PrWait::NoChecks {
                    mergeable: Mergeable::Unknown,
                })),
                Wait::Pr(PrWait::NoChecks {
                    mergeable: Mergeable::Unknown,
                }),
            ),
            (
                Some(pr_read("c1", PrState::Open, &pending)),
                Wait::ChecksPending,
            ),
        ];
        for (pr, on) in cases {
            let step = Step::WaitCi;
            assert_eq!(at(&events, pr.as_ref()), Position::Wait { step, on });
        }
    }

    /// repos.md section 4: a head is green only once every required check is
    /// present and passed. One passed check with a required one missing waits.
    #[test]
    fn a_head_with_one_passed_check_and_a_required_one_missing_waits() {
        let events = waiting_for_ci();
        let PrRead::Ready(mut snapshot) = pr_read("c1", PrState::Open, &[CheckState::Passed])
        else {
            unreachable!()
        };
        let ready = PrRead::Ready(snapshot.clone());
        assert_eq!(at(&events, Some(&ready)), Position::Run(Step::WaitCi));
        snapshot.expect(&["check-0".to_string(), "late".to_string()]);
        let pr = PrRead::Ready(snapshot);
        assert_eq!(
            at(&events, Some(&pr)),
            Position::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending
            }
        );
    }

    #[test]
    fn a_failed_check_is_rerun_once_then_parks_and_names_the_check() {
        let mut events = waiting_for_ci();
        let checks = [CheckState::Passed, CheckState::Failed, CheckState::Pending];
        let pr = pr_read("c1", PrState::Open, &checks);
        assert_eq!(at(&events, Some(&pr)), Position::Run(Step::RerunCi));

        // A rerun on an earlier commit does not count for this one.
        events.insert(1, rerun("c0", 1));
        assert_eq!(at(&events, Some(&pr)), Position::Run(Step::RerunCi));
        events.push(rerun("c1", 1));
        let pr = pr_read_at("c1", PrState::Open, &checks, 2);
        // The rerun step merges main first, and parks on this when main is in.
        assert_eq!(at(&events, Some(&pr)), Position::Run(Step::RerunCi));
        assert_eq!(
            seen_by_rerun_step(&events, &pr),
            Some("failed checks after a rerun: check-1".to_string())
        );
    }

    /// The park `seen` the rerun step reads off `pr` once main is in the branch.
    fn seen_by_rerun_step(events: &[Event], pr: &PrRead) -> Option<String> {
        let PrRead::Ready(snapshot) = pr else {
            unreachable!()
        };
        failed_checks(&Facts::fold(events), &snapshot.checks).0
    }

    /// GitHub accepted a rerun of Actions run `run` on `commit`, to attempt 2.
    fn rerun(commit: &str, run: i64) -> Event {
        Event::RerunRequested {
            commit: sha(commit),
            tests: Vec::new(),
            runs: vec![RunAttempt { run, attempt: 2 }],
        }
    }

    #[test]
    fn after_a_rerun_the_first_attempt_s_failure_waits_and_only_a_later_attempt_parks() {
        let mut events = waiting_for_ci();
        let checks = [CheckState::Passed, CheckState::Failed];
        let original = pr_read("c1", PrState::Open, &checks);
        assert_eq!(at(&events, Some(&original)), Position::Run(Step::RerunCi));
        events.push(rerun("c1", 1));

        // GitHub goes on showing the first attempt's failure: every pass waits.
        let waits = Position::Wait {
            step: Step::WaitCi,
            on: Wait::Rerun,
        };
        for _ in 0..3 {
            assert_eq!(at(&events, Some(&original)), waits);
        }

        let failed_again = pr_read_at("c1", PrState::Open, &checks, 2);
        assert_eq!(
            at(&events, Some(&failed_again)),
            Position::Run(Step::RerunCi)
        );
        assert_eq!(
            seen_by_rerun_step(&events, &failed_again),
            Some("failed checks after a rerun: check-1".to_string())
        );

        let green = pr_read_at("c1", PrState::Open, &[CheckState::Passed; 2], 2);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::WaitCi));
    }

    #[test]
    fn a_failed_check_that_is_not_an_actions_job_goes_to_the_rerun_step_to_park() {
        let events = waiting_for_ci();
        let PrRead::Ready(mut snapshot) = pr_read("c1", PrState::Open, &[CheckState::Failed])
        else {
            unreachable!()
        };
        snapshot.checks[0].run = None;
        let pr = PrRead::Ready(snapshot);
        assert_eq!(at(&events, Some(&pr)), Position::Run(Step::RerunCi));
        assert_eq!(
            seen_by_rerun_step(&events, &pr),
            Some(
                "failed checks that are not GitHub Actions jobs and cannot be rerun: check-0"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_merge_before_a_rerun_keeps_the_lane_s_job_with_a_repair_of_its_own() {
        let built = Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        };
        let repaired = Event::CheckRepaired {
            job: JobId(2),
            commit: sha("c2"),
            node: None,
        };
        let mut events = vec![claimed(), built, repaired];
        assert!(Facts::fold(&events).repaired);
        events.push(Event::MainMergedBeforeRerun { commit: sha("m1") });
        let facts = Facts::fold(&events);
        assert_eq!(facts.head, Some(sha("m1")));
        assert_eq!(facts.head_job, Some(JobKind::Build));
        assert!(!facts.repaired);
        // A merge for a conflicting read keeps the present rule: no job.
        events.push(Event::MainMerged { commit: sha("m2") });
        assert_eq!(Facts::fold(&events).head_job, None);
    }

    #[test]
    fn a_second_rerun_on_the_same_commit_adds_its_runs_and_tests() {
        let mut events = waiting_for_ci();
        events.push(Event::RerunRequested {
            commit: sha("c1"),
            tests: vec!["a".to_string()],
            runs: vec![RunAttempt { run: 1, attempt: 2 }],
        });
        events.push(Event::RerunRequested {
            commit: sha("c1"),
            tests: vec!["a".to_string(), "b".to_string()],
            runs: vec![
                RunAttempt { run: 1, attempt: 2 },
                RunAttempt { run: 2, attempt: 2 },
            ],
        });
        let facts = Facts::fold(&events);
        assert_eq!(facts.rerun_tests, ["a", "b"]);
        assert_eq!(facts.rerun_runs.len(), 2);
    }

    fn refused(commit: &str, count: u32) -> Event {
        Event::MergeRefused {
            commit: sha(commit),
            message: "Base branch was modified".to_string(),
            count,
        }
    }

    /// #172: a refused merge is tried again, past the no-progress rule, and
    /// parks with a reason of its own at the cap, which holds until the
    /// unpark resets the count.
    #[test]
    fn a_refused_merge_is_tried_again_up_to_the_cap_then_parks() {
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        let mut events = up_to_review(&[]);
        let cap = Limits::DEFAULT.merge_refusals;
        for count in 1..cap {
            events.push(refused("c1", count));
            assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
        }
        events.push(refused("c1", cap));
        let parked = match at(&events, Some(&green)) {
            Position::Park(report) => report,
            other => panic!("expected a park, got {other:?}"),
        };
        assert_eq!(parked.step, Step::Merge);
        assert_eq!(parked.reason, ParkReason::MergeRefused);
        assert!(
            parked.seen.contains("Base branch was modified"),
            "{}",
            parked.seen
        );

        events.push(Event::Parked(parked));
        assert!(matches!(at(&events, Some(&green)), Position::Park(_)));
        events.push(Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    /// #172: under a strict ruleset GitHub refuses a branch behind main while
    /// `mergeable` stays true; after a refusal on the pushed head, a read
    /// that says behind merges main. Behind with no refusal merges as before.
    #[test]
    fn a_branch_behind_main_merges_main_only_after_a_refusal_on_its_head() {
        let behind = match pr_read("c1", PrState::Open, &[CheckState::Passed]) {
            PrRead::Ready(snapshot) => PrRead::Ready(PrSnapshot {
                behind: true,
                draft: false,
                ..snapshot
            }),
            other => other,
        };
        let mut events = up_to_review(&[]);
        assert_eq!(at(&events, Some(&behind)), Position::Run(Step::Merge));
        events.push(refused("c0", 1));
        assert_eq!(at(&events, Some(&behind)), Position::Run(Step::Merge));
        events.push(refused("c1", 2));
        assert_eq!(at(&events, Some(&behind)), Position::Run(Step::MergeMain));
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));

        // Behind after a refusal, the checks are judged first.
        let behind_with = |state| match pr_read("c1", PrState::Open, &[state]) {
            PrRead::Ready(snapshot) => PrRead::Ready(PrSnapshot {
                behind: true,
                draft: false,
                ..snapshot
            }),
            other => other,
        };
        let failed = behind_with(CheckState::Failed);
        assert_eq!(at(&events, Some(&failed)), Position::Run(Step::RerunCi));
        let pending = behind_with(CheckState::Pending);
        let waits = Position::Wait {
            step: Step::Merge,
            on: Wait::ChecksPending,
        };
        assert_eq!(at(&events, Some(&pending)), waits);
    }

    fn conflicting() -> PrRead {
        PrRead::Ready(PrSnapshot {
            head: sha("c1"),
            state: PrState::Open,
            checks: Vec::new(),
            mergeable: Mergeable::Conflicting,
            merge_commit: None,
            behind: false,
            draft: false,
        })
    }

    #[test]
    fn a_conflict_at_the_ci_wait_merges_main_every_time() {
        let mut events = waiting_for_ci();
        assert_eq!(
            at(&events, Some(&conflicting())),
            Position::Run(Step::MergeMain)
        );
        // Clean merges and repairs alike: no count parks the next conflict.
        for (n, commit) in ["m1", "r1", "m2", "r2", "m3", "r3"].into_iter().enumerate() {
            match n % 2 {
                0 => events.push(Event::MainMerged {
                    commit: sha(commit),
                }),
                _ => events.extend(repaired_merge(commit)),
            }
            // The merge is a new head: it is checked and pushed before CI
            // again.
            assert_eq!(at(&events, None), Position::Run(Step::Check));
            events.extend(shipped(commit).into_iter().take(2));
            assert_eq!(
                at(&events, Some(&conflicting())),
                Position::Run(Step::MergeMain)
            );
        }
        assert_eq!(Facts::fold(&events).repairs.len(), 3);
    }

    /// A conflicting merge of main sent to a fix job that finished it as `commit`.
    fn repaired_merge(commit: &str) -> Vec<Event> {
        let files = vec!["src/lib.rs".to_string()];
        vec![
            Event::MergeRepairStarted {
                main: sha("main1"),
                files: files.clone(),
                after_job: None,
            },
            Event::MergeRepaired {
                job: JobId(8),
                commit: sha(commit),
                main: sha("main1"),
                files,
            },
        ]
    }

    /// `merge.resolved` for `commit`: git's own merge of its parents
    /// conflicted in `conflicted` and differs from it in `differs`.
    fn resolved(commit: &str, conflicted: &[&str], differs: &[&str]) -> Event {
        let list = |files: &[&str]| files.iter().map(|file| file.to_string()).collect();
        Event::MergeResolved {
            commit: sha(commit),
            conflicted: list(conflicted),
            differs: list(differs),
            added: 0,
            dropped: 0,
            full: None,
        }
    }

    #[test]
    fn a_resolution_past_a_measure_runs_the_code_and_behaviour_reviews_again_and_no_merge_review() {
        let mut events = up_to_review(&[]);
        events.extend(repaired_merge("r1"));
        events.push(Event::MergeResolved {
            commit: sha("r1"),
            conflicted: vec!["src/lib.rs".to_string()],
            differs: vec!["src/lib.rs".to_string()],
            added: 101,
            dropped: 0,
            full: Some(Full::Added),
        });
        let facts = Facts::fold(&events);
        assert!(facts.resolution.is_empty());
        assert!(facts.reviewed.is_empty());
        assert_eq!(facts.repairs[0].full, Some(Full::Added));
        events.extend(shipped("r1"));
        let green = pr_read("r1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
        events.push(review(ReviewKind::Code, &[]));
        events.push(review(ReviewKind::Behaviour, &[]));
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_merge_repair_runs_whatever_the_pr_shows_and_its_resolution_is_reviewed() {
        let mut events = up_to_review(&[]);
        let [started, repaired] = <[Event; 2]>::try_from(repaired_merge("r1")).unwrap();
        events.push(started);
        for pr in [
            None,
            Some(pr_read("c1", PrState::Open, &[CheckState::Passed])),
        ] {
            assert_eq!(at(&events, pr.as_ref()), Position::Run(Step::MergeMain));
        }
        events.push(repaired);
        events.push(resolved("r1", &["src/lib.rs"], &["src/lib.rs"]));
        // The merge commit is the head before the next step starts.
        assert_eq!(Facts::fold(&events).head, Some(sha("r1")));
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        events.extend(shipped("r1"));
        let green = pr_read("r1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
        // The code and behaviour reviews stand (D-52-1): one review of the
        // resolution, and the merge step follows.
        events.push(review(ReviewKind::Merge, &[]));
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_second_merge_of_main_does_not_hide_the_first_ones_unread_resolution() {
        let mut events = up_to_review(&[]);
        events.push(Event::MainMerged { commit: sha("h1") });
        events.push(resolved("h1", &[], &["src/a.rs"]));
        // CI is still pending on h1 when main moves again.
        events.push(Event::MainMerged { commit: sha("h2") });
        events.push(resolved("h2", &["src/b.rs"], &["src/b.rs"]));
        let facts = Facts::fold(&events);
        let commits: Vec<_> = facts.resolution.iter().map(|r| r.commit.clone()).collect();
        assert_eq!(commits, [sha("h1"), sha("h2")]);
        events.extend(shipped("h2"));
        let green = pr_read("h2", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
        // One review reads them both.
        events.push(review(ReviewKind::Merge, &[]));
        assert!(Facts::fold(&events).resolution.is_empty());
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_clean_merge_of_main_starts_no_review_and_its_commit_is_the_head() {
        let mut events = up_to_review(&[]);
        events.push(Event::MainMerged { commit: sha("m1") });
        assert_eq!(Facts::fold(&events).head, Some(sha("m1")));
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        events.extend(shipped("m1"));
        let green = pr_read("m1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_merge_of_main_edited_by_hand_gets_a_resolution_review_whose_findings_are_fixed() {
        for event in [
            Event::MainMerged { commit: sha("h1") },
            Event::MainMergedBeforeRerun { commit: sha("h1") },
        ] {
            let mut events = up_to_review(&[]);
            events.push(event);
            events.push(resolved("h1", &[], &["src/other.rs"]));
            assert_eq!(Facts::fold(&events).head, Some(sha("h1")));
            assert_eq!(at(&events, None), Position::Run(Step::Check));
            events.extend(shipped("h1"));
            let green = pr_read("h1", PrState::Open, &[CheckState::Passed]);
            assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
            events.push(review(ReviewKind::Merge, &[7]));
            assert_eq!(at(&events, Some(&green)), Position::Run(Step::Fix));
        }
    }

    #[test]
    fn a_park_after_a_repair_ends_it_and_the_next_conflict_is_repaired_again() {
        let mut events = waiting_for_ci();
        events.push(Event::MergeRepairStarted {
            main: sha("main1"),
            files: vec!["src/lib.rs".to_string()],
            after_job: None,
        });
        events.push(Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::MergeConflict,
            seen: "a repair was tried".to_string(),
            logs: Vec::new(),
        }));
        let facts = Facts::fold(&events);
        assert_eq!(facts.merge_repair, None);
        // The park holds until its unpark; then a conflicting read merges
        // main again, and a conflict gets a repair of its own.
        events.push(Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(
            at(&events, Some(&conflicting())),
            Position::Run(Step::MergeMain)
        );
    }

    /// The record up to a park after a check repair that changed nothing.
    fn parked_after_an_unchanged_repair() -> Vec<Event> {
        vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::CheckFailed {
                job: JobId(2),
                commit: sha("c1"),
                tests: vec!["t".to_string()],
                log: "log-1".to_string(),
                running: None,
            },
            Event::Parked(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: String::new(),
                logs: vec!["log-1".to_string()],
            }),
        ]
    }

    /// A ruling on a check-step `job_failed` park whose check failed keeps
    /// the failure, so the check repair runs again with the ruling; a plain
    /// unpark drops it and the check reruns.
    #[test]
    fn t239_ruling_on_check_job_failed_park_reruns_check_not_repair() {
        let mut bare = parked_after_an_unchanged_repair();
        bare.push(unparked(None));
        assert_eq!(at(&bare, None), Position::Run(Step::Check));
        let facts = Facts::fold(&bare);
        assert!(facts.check_failed.is_none());
        assert!(facts.rerun_unchanged);
        assert_eq!(facts.answering, None);

        let mut ruled = parked_after_an_unchanged_repair();
        ruled.push(unparked(Some("D-1-1")));
        let facts = Facts::fold(&ruled);
        assert!(
            facts.check_failed.is_some(),
            "ruling dropped the failure: the check reruns, no repair"
        );
        assert!(!facts.rerun_unchanged);
        assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
        assert_eq!(at(&ruled, None), Position::Run(Step::Check));
    }

    /// A ruling on a check-step park with no failed check (a lost check)
    /// reruns the check, as a plain unpark does.
    #[test]
    fn a_ruling_on_a_check_park_with_no_failed_check_reruns_the_check() {
        let mut events = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::Parked(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: "the local check on c1 was lost 3 times".to_string(),
                logs: vec!["log-1".to_string()],
            }),
            unparked(Some("D-1-1")),
        ];
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        assert_eq!(Facts::fold(&events).answering, None);
        events.pop();
        events.push(unparked(None));
        assert_eq!(at(&events, None), Position::Run(Step::Check));
    }

    /// A ruling on a `merge_conflict` park of a repaired merge that failed
    /// the check merges current main on top of it; a plain unpark reruns
    /// the check on that merge, as before.
    #[test]
    fn a_ruling_on_a_merge_conflict_park_merges_current_main_onto_the_repaired_merge() {
        let mut events = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
        ];
        events.extend(repaired_merge("r1"));
        events.push(Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::MergeConflict,
            seen: String::new(),
            logs: vec!["l".to_string()],
        }));
        let mut bare = events.clone();
        bare.push(unparked(None));
        assert_eq!(at(&bare, None), Position::Run(Step::Check));

        events.push(unparked(Some("D-1-1")));
        assert_eq!(
            at(&events, None),
            Position::Run(Step::MergeMain),
            "ruling on merge_conflict park must start a merge repair"
        );
        let facts = Facts::fold(&events);
        assert!(facts.merge_owed);
        assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
        // Its merge repair starts: the owed merge is done.
        events.push(Event::MergeRepairStarted {
            main: sha("main2"),
            files: vec!["a".to_string()],
            after_job: None,
        });
        let facts = Facts::fold(&events);
        assert!(!facts.merge_owed);
        assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
    }

    /// A PR closed without merging while the ticket is parked on a merge
    /// conflict: a ruling's owed merge does not run, the PR-closed park does.
    #[test]
    fn a_ruling_on_a_merge_conflict_park_of_a_closed_pr_parks_pr_closed() {
        let mut events = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::Parked(ParkReport {
                step: Step::Check,
                reason: ParkReason::MergeConflict,
                seen: String::new(),
                logs: Vec::new(),
            }),
        ];
        events.push(unparked(Some("D-1-1")));
        assert!(Facts::fold(&events).merge_owed);
        let closed = pr_read("c1", PrState::Closed, &[CheckState::Passed]);
        match at(&events, Some(&closed)) {
            Position::Park(report) => assert_eq!(report.reason, ParkReason::PrClosed),
            other => panic!("expected the pr_closed park, got {other:?}"),
        }
    }

    /// A plain unpark reruns the check on a head whose repair changed
    /// nothing; the rerun fails and parks with its own log and the one it
    /// reran. A ruling then keeps that failure for the repair, with the new
    /// log; a lost check keeps none.
    #[test]
    fn a_ruling_after_a_failed_rerun_keeps_the_failure_for_the_repair() {
        let mut events = parked_after_an_unchanged_repair();
        events.push(unparked(None));
        events.push(Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::JobFailed,
            seen: "the check job failed".to_string(),
            logs: vec!["log-2".to_string(), "log-1".to_string()],
        }));
        let mut plain = events.clone();
        plain.push(unparked(None));
        let facts = Facts::fold(&plain);
        assert!(facts.check_failed.is_none() && facts.rerun_unchanged);
        assert_eq!(facts.rerun_failure.map(|f| f.log).as_deref(), Some("log-2"));

        events.push(unparked(Some("D-1-1")));
        let facts = Facts::fold(&events);
        assert_eq!(facts.check_failed.map(|f| f.log).as_deref(), Some("log-2"));
        assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
        assert_eq!(at(&events, None), Position::Run(Step::Check));

        // A rerun that was lost, not failed, names no failed check.
        let mut lost = parked_after_an_unchanged_repair();
        lost.push(unparked(None));
        lost.push(Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::JobFailed,
            seen: "the local check on c1 was lost 3 times".to_string(),
            logs: vec!["log-3".to_string()],
        }));
        lost.push(unparked(Some("D-1-1")));
        let facts = Facts::fold(&lost);
        assert!(facts.check_failed.is_none());
        assert_eq!(facts.answering, None);
    }

    /// A `merge_conflict` park at the claim has none of the ticket in the
    /// worktree: a ruling retries the claim, as a plain unpark does.
    #[test]
    fn a_ruling_on_a_claim_merge_conflict_park_owes_no_merge() {
        let events = vec![
            Event::Parked(ParkReport {
                step: Step::Claim,
                reason: ParkReason::MergeConflict,
                seen: String::new(),
                logs: Vec::new(),
            }),
            unparked(Some("D-1-1")),
        ];
        let facts = Facts::fold(&events);
        assert!(!facts.merge_owed);
        assert_eq!(facts.answering, None);
    }

    #[test]
    fn a_check_repair_after_the_verify_is_reviewed_before_merge() {
        let mut events = up_to_review(&[1]);
        events.extend(round(1));
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(6),
            commit: sha("f1"),
            open: Vec::new(),
            surveyor: Vec::new(),
            causes: Default::default(),
        });
        events.push(Event::MainMergedBeforeRerun { commit: sha("m1") });
        events.push(Event::CheckFailed {
            job: JobId(7),
            commit: sha("m1"),
            tests: Vec::new(),
            log: "logs/check.log".to_string(),
            running: None,
        });
        events.push(Event::CheckRepaired {
            job: JobId(8),
            commit: sha("r1"),
            node: None,
        });
        events.extend(shipped("r1"));
        let green = pr_read("r1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
    }

    /// A PR at `head` with its checks green that GitHub now says conflicts.
    fn conflicting_green(head: &str) -> PrRead {
        let PrRead::Ready(mut snapshot) = pr_read(head, PrState::Open, &[CheckState::Passed])
        else {
            unreachable!()
        };
        snapshot.mergeable = Mergeable::Conflicting;
        PrRead::Ready(snapshot)
    }

    #[test]
    fn a_conflict_at_the_merge_step_merges_main_and_comes_back_with_no_new_review() {
        let mut events = up_to_review(&[]);
        assert_eq!(
            at(&events, Some(&conflicting_green("c1"))),
            Position::Run(Step::MergeMain)
        );

        events.push(Event::MainMerged { commit: sha("m1") });
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        events.extend(shipped("m1"));
        let green = pr_read("m1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));

        // No cap: after more clean merges and a repair, the next conflict
        // still merges main.
        events.push(Event::MainMerged { commit: sha("m2") });
        events.extend(shipped("m2"));
        events.extend(repaired_merge("r1"));
        events.extend(shipped("r1"));
        events.extend([
            review(ReviewKind::Code, &[]),
            review(ReviewKind::Behaviour, &[]),
        ]);
        assert_eq!(
            at(&events, Some(&conflicting_green("r1"))),
            Position::Run(Step::MergeMain)
        );
    }

    #[test]
    fn a_pr_merged_or_closed_outside_the_conductor_is_seen_on_the_pr() {
        let events = up_to_review(&[1]);
        let merged = pr_read("c1", PrState::Merged, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&merged)), Position::Run(Step::AfterMerge));

        let closed = pr_read("c1", PrState::Closed, &[CheckState::Passed]);
        match at(&events, Some(&closed)) {
            Position::Park(report) => {
                assert_eq!(report.step, Step::Fix);
                assert_eq!(report.reason, ParkReason::PrClosed);
            }
            other => panic!("expected a park, got {other:?}"),
        }
    }

    #[test]
    fn park_records_and_unknown_events_do_not_move_the_position() {
        let mut events = waiting_for_ci();
        let before = Facts::fold(&events);
        events.push(Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::CiFailed,
            seen: "failed checks: ci".to_string(),
            logs: Vec::new(),
        }));
        events.push(other("board.posted"));
        // Only the no-progress run sees the unknown event.
        let after = Facts::fold(&events);
        assert_eq!(after.repeated, Some((other("board.posted"), 1)));
        assert_eq!(
            Facts {
                repeated: None,
                ..after
            },
            Facts {
                repeated: None,
                ..before
            }
        );
    }

    #[test]
    fn the_question_pass_parks_until_surveyor_answers() {
        let mut events = vec![claimed()];
        assert_eq!(at(&events, None), Position::Run(Step::Questions));
        events.push(asked(&["Which flag name?"]));
        let Position::Park(report) = at(&events, None) else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::Questions);
        assert!(report.seen.contains("Which flag name?"));
        events.push(Event::QuestionsAnswered {
            by: "surveyor".to_string(),
        });
        assert_eq!(at(&events, None), Position::Run(Step::Build));
    }

    #[test]
    fn findings_from_both_reviews_block_and_both_reviews_run_first() {
        let mut events = up_to_review(&[1]);
        events.pop();
        assert_eq!(at(&events, None), Position::Run(Step::Review));
        events.push(review(ReviewKind::Behaviour, &[2]));
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, [FindingId(1), FindingId(2)]);
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
    }

    #[test]
    fn an_undecided_finding_held_for_surveyor_parks_until_settled() {
        let mut events = up_to_review(&[1, 2]);
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("c2"),
            report: None,
            round: 1,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(shipped("c2"));
        assert_eq!(Facts::fold(&events).fix_base, Some(sha("c1")));
        // 1 is fixed; 2 proposed a user-visible doc line.
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha("c2"),
            open: vec![FindingId(2)],
            surveyor: vec![FindingId(2)],
            causes: Default::default(),
        });
        let Position::Park(report) = at(&events, None) else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::Surveyor);
        events.push(Event::FindingsSettled {
            findings: vec![FindingId(2)],
            by: "surveyor".to_string(),
            cause: Some(Cause::Disputed),
        });
        let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    /// A ruling on a `surveyor` park takes the findings it names out of the
    /// hold and buys one fix round, with the ruling for its brief; a bare
    /// unpark parks again (D-239-4).
    #[test]
    fn scratch_ruling_on_a_surveyor_park_buys_a_fix() {
        let mut events = up_to_review(&[1, 2]);
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("c2"),
            report: None,
            round: 1,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(shipped("c2"));
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha("c2"),
            open: vec![FindingId(2)],
            surveyor: vec![FindingId(2)],
            causes: Default::default(),
        });
        events.push(parked(Step::Fix, ParkReason::Surveyor));
        let mut bare = events.clone();
        bare.push(unparked(None));
        assert!(matches!(
            at(&bare, None),
            Position::Park(ParkReport {
                reason: ParkReason::Surveyor,
                ..
            })
        ));

        events.push(Event::Unparked {
            by: "surveyor".to_string(),
            ruling: Some("D-1-1".to_string()),
            findings: vec![FindingId(2)],
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(at(&events, None), Position::Run(Step::Fix));
        let facts = Facts::fold(&events);
        assert!(facts.surveyor.is_empty());
        assert_eq!(facts.fix_owed, Some(ParkReason::Surveyor));
        assert_eq!(facts.answering.as_deref(), Some("D-1-1"));

        // The fix parks before `fix.done` and is unparked bare: the retry is
        // still the ruling's fix.
        events.push(parked(Step::Fix, ParkReason::JobFailed));
        assert_eq!(
            Facts::fold(&events).answering.as_deref(),
            Some("D-1-1"),
            "a park before fix.done keeps the ruling"
        );
        events.push(unparked(None));
        let facts = Facts::fold(&events);
        assert_eq!(facts.fix_owed, Some(ParkReason::Surveyor));
        assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
    }

    /// Surveyor settles a held finding while a verify sent it is running;
    /// that verify's answer, recorded after, names it open and held.
    #[test]
    fn a_raise_is_the_higher_tier_and_never_lowers_the_set_one() {
        let raised = Facts::fold(&[Event::TierRaised {
            to: Tier::Deep,
            paths: vec!["yard/src/store/mod.rs".to_string()],
        }]);
        assert_eq!(raised.tier(Tier::Small), Tier::Deep);
        assert_eq!(raised.tier(Tier::Deep), Tier::Deep);
        let unraised = Facts::fold(&[]);
        assert_eq!(unraised.tier(Tier::Small), Tier::Small);
        assert_eq!(unraised.tier(Tier::Normal), Tier::Normal);
    }

    #[test]
    fn a_settlement_is_final_whatever_a_verify_says_after_it() {
        let mut events = up_to_review(&[1, 2]);
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("c2"),
            report: None,
            round: 1,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(shipped("c2"));
        events.push(Event::FindingsSettled {
            findings: vec![FindingId(1)],
            by: "surveyor".to_string(),
            cause: Some(Cause::Disputed),
        });
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha("c2"),
            open: vec![FindingId(1)],
            surveyor: vec![FindingId(1)],
            causes: Default::default(),
        });
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, Vec::new());
        assert_eq!(facts.surveyor, Vec::new());
        let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    /// Claimed, asked, built at `c1` and checked there.
    fn checked_c1() -> Vec<Event> {
        vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Event::Checked {
                job: JobId(2),
                commit: sha("c1"),
                receipt: None,
            },
        ]
    }

    fn reason(position: Position) -> Option<ParkReason> {
        match position {
            Position::Park(report) => Some(report.reason),
            _ => None,
        }
    }

    /// A head someone else pushed parks once CI passed too: the review, fix
    /// and verify steps never read the PR, so only the fold stops them.
    #[test]
    fn a_moved_head_after_ci_parks_the_fix() {
        let moved = PrRead::Moved {
            seen: sha("x9"),
            pushed: sha("c1"),
        };
        let Position::Park(report) = at(&up_to_review(&[1]), Some(&moved)) else {
            panic!("a moved head parks");
        };
        assert_eq!(report.step, Step::Fix);
        assert_eq!(report.reason, ParkReason::HeadMoved);
    }

    #[test]
    fn a_moved_worktree_is_the_head_and_not_yet_checked() {
        let mut events = checked_c1();
        events.push(Event::WorktreeMoved { commit: sha("h1") });
        let facts = Facts::fold(&events);
        assert_eq!(facts.head, Some(sha("h1")));
        assert_eq!(facts.checked, None);
        assert_eq!(at(&events, None), Position::Run(Step::Check));
    }

    #[test]
    fn a_commit_by_hand_after_the_reviews_is_reviewed_before_merge() {
        let mut events = up_to_review(&[]);
        events.push(Event::WorktreeMoved { commit: sha("x9") });
        events.extend(shipped("x9"));
        let green = pr_read("x9", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));

        for kind in [ReviewKind::Code, ReviewKind::Behaviour] {
            events.push(Event::Reviewed {
                node: None,
                job: JobId(6),
                review: ReviewId(2),
                commit: sha("x9"),
                findings: Vec::new(),
                kind,
                causes: Vec::new(),
            });
        }
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }

    #[test]
    fn a_commit_by_hand_during_a_fix_round_is_left_to_its_verify() {
        let mut events = up_to_review(&[1]);
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha("f1"),
            report: None,
            round: 1,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.push(Event::WorktreeMoved { commit: sha("x9") });
        events.extend(shipped("x9"));
        let facts = Facts::fold(&events);
        assert_eq!(facts.fix_base, Some(sha("c1")));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
    }

    /// Review finding (#181): a stop that lands after the conductor read the
    /// record, while its job's end is being written, still parks: the next
    /// position parks on it until a park or an unpark follows.
    #[test]
    fn a_stop_followed_by_no_park_parks_until_a_park_or_an_unpark() {
        let mut events = checked_c1();
        events.push(Event::JobStopped {
            job: JobId(7),
            by: "admin".to_string(),
            why: None,
            head: None,
            uncommitted: Vec::new(),
        });
        events.push(Event::Pushed { commit: sha("c1") });
        let Position::Park(report) = at(&events, None) else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::Stopped);
        assert_eq!(report.seen, "a job was stopped by admin");

        let mut parked = events.clone();
        parked.push(Event::Parked(report));
        assert_eq!(at(&parked, None), Position::Run(Step::OpenPr));

        events.push(Event::Unparked {
            by: "admin".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(at(&events, None), Position::Run(Step::OpenPr));
    }

    /// The limits a pass began with decide its parks (settings.md): a
    /// lowered `no_progress` or `merge_refusals` parks sooner.
    #[test]
    fn a_lowered_limit_parks_sooner() {
        let lowered = Shape::from(TicketKind::Task).under(Limits {
            no_progress: 2,
            merge_refusals: 2,
            ..Limits::DEFAULT
        });
        let pushed = || Event::Pushed { commit: sha("h1") };
        let mut events = checked_c1();
        events.extend([pushed(), pushed()]);
        assert_eq!(at(&events, None), Position::Run(Step::Push));
        let Position::Park(report) = position(lowered, &events, None).position else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::NoProgress);
        assert!(
            report.seen.starts_with("the last 2 events"),
            "{}",
            report.seen
        );

        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        let mut events = up_to_review(&[]);
        events.push(refused("c1", 1));
        assert_eq!(
            position(lowered, &events, Some(&green)).position,
            Position::Run(Step::Merge)
        );
        events.push(refused("c1", 2));
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
        let Position::Park(report) = position(lowered, &events, Some(&green)).position else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::MergeRefused);
    }

    #[test]
    fn three_equal_events_park_as_no_progress_until_an_unpark() {
        let pushed = || Event::Pushed { commit: sha("h1") };
        let mut events = checked_c1();
        events.extend([pushed(), pushed()]);
        assert_eq!(at(&events, None), Position::Run(Step::Push));

        events.push(pushed());
        let Position::Park(report) = at(&events, None) else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::NoProgress);
        assert!(report.seen.contains("push.done"), "{}", report.seen);

        // The park it writes neither breaks the run nor joins it.
        events.push(Event::Parked(report));
        assert_eq!(reason(at(&events, None)), Some(ParkReason::NoProgress));

        events.push(Event::Unparked {
            by: "lane".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
        });
        assert_eq!(at(&events, None), Position::Run(Step::Push));
        // A fourth push after the unpark starts a new run of one.
        events.push(pushed());
        assert_eq!(at(&events, None), Position::Run(Step::Push));
    }

    fn other(name: &str) -> Event {
        Event::Other {
            name: name.to_string(),
            payload: serde_json::json!({"tier": "deep", "by": "surveyor"}),
        }
    }

    #[test]
    fn a_wip_save_between_equal_events_does_not_break_the_run() {
        let pushed = || Event::Pushed { commit: sha("h1") };
        let saved = || Event::Other {
            name: "wip.saved".to_string(),
            payload: serde_json::json!({"commit": "h1", "after_job": 1}),
        };
        let mut events = checked_c1();
        events.extend([pushed(), saved(), pushed(), saved(), pushed()]);
        assert_eq!(reason(at(&events, None)), Some(ParkReason::NoProgress));
    }

    #[test]
    fn an_event_the_fold_does_not_know_breaks_a_run() {
        let pushed = || Event::Pushed { commit: sha("h1") };
        let mut events = checked_c1();
        events.extend([pushed(), other("tier.set"), pushed(), pushed()]);
        assert_eq!(at(&events, None), Position::Run(Step::Push));
    }

    #[test]
    fn three_equal_events_the_fold_does_not_know_park() {
        let mut events = checked_c1();
        events.extend([other("tier.set"), other("tier.set")]);
        assert_eq!(reason(at(&events, None)), None);
        events.push(other("tier.set"));
        let Position::Park(report) = at(&events, None) else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::NoProgress);
        assert!(report.seen.contains("tier.set"), "{}", report.seen);
        // The same name with another payload is progress.
        events.push(Event::Other {
            name: "tier.set".to_string(),
            payload: serde_json::json!({"tier": "normal", "by": "surveyor"}),
        });
        assert_eq!(reason(at(&events, None)), None);
    }

    #[test]
    fn equal_events_with_different_payloads_are_progress() {
        let mut events = checked_c1();
        for commit in ["h1", "h2", "h3"] {
            events.push(Event::Pushed {
                commit: sha(commit),
            });
        }
        assert_eq!(reason(at(&events, None)), None);
    }

    // The pipeline: the walk, its node events and its merge guard.

    fn fix_only(number: u32) -> Event {
        round(number).remove(0)
    }

    /// The record as stored rows, each name and payload as `to_record` writes.
    fn rows(events: &[Event]) -> Vec<crate::store::EventRow> {
        events
            .iter()
            .enumerate()
            .map(|(seq, event)| {
                let (name, payload) = event.to_record().unwrap();
                crate::store::EventRow {
                    seq: seq as i64 + 1,
                    ticket: TicketId(1),
                    name,
                    payload,
                    at: crate::types::Timestamp(0),
                }
            })
            .collect()
    }

    fn read(rows: &[crate::store::EventRow]) -> Vec<Event> {
        rows.iter()
            .map(|row| Event::from_row(row).unwrap())
            .collect()
    }

    #[test]
    fn a_record_written_before_node_events_folds_to_the_same_position() {
        use serde_json::json;
        // A ticket's record as stored before events carried `node` and
        // `outcome`: built, shipped, reviewed with a finding, fixed, and the
        // fix checked, pushed and green.
        let stored = [
            (
                "claim.done",
                json!({"holder": "run@m1", "worktree": {"path": "worktrees/t-1", "branch": "yard/t-1"}}),
            ),
            (
                "job.model_picked",
                json!({"job": 9, "model": "m", "provider": "p"}),
            ),
            ("questions.done", json!({"job": 9, "questions": []})),
            ("build.done", json!({"job": 1, "commit": "c1"})),
            ("check.done", json!({"job": 2, "commit": "c1"})),
            ("push.done", json!({"commit": "c1"})),
            ("open_pr.done", json!({"pr": 5})),
            ("wait_ci.done", json!({"commit": "c1"})),
            (
                "review.done",
                json!({"job": 3, "review": 1, "commit": "c1", "findings": [3], "kind": "code", "causes": ["implementation"]}),
            ),
            (
                "review.done",
                json!({"job": 4, "review": 2, "commit": "c1", "findings": [], "kind": "behaviour"}),
            ),
            (
                "fix.done",
                json!({"job": 5, "commit": "f1", "round": 1, "findings": [3]}),
            ),
            ("check.done", json!({"job": 6, "commit": "f1"})),
            ("push.done", json!({"commit": "f1"})),
            ("wait_ci.done", json!({"commit": "f1"})),
        ];
        let old: Vec<crate::store::EventRow> = stored
            .iter()
            .enumerate()
            .map(|(seq, (name, payload))| crate::store::EventRow {
                seq: seq as i64 + 1,
                ticket: TicketId(1),
                name: name.to_string(),
                payload: payload.clone(),
                at: crate::types::Timestamp(0),
            })
            .collect();
        let events = read(&old);
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.position, Position::Run(Step::Verify));
        assert_eq!(derived.rounds, Rounds::during(1));
        // Written now, with `node` and `outcome`, the record folds the same.
        let marked = rows(&events);
        assert!(marked.iter().all(|row| row.name == "job.model_picked"
            || row.name == "claim.done"
            || row.payload.get("node").is_some()));
        assert_eq!(read(&marked), events);
        // Each prefix of the old record is where today's order puts it.
        let steps: Vec<Step> = (1..=old.len())
            .map(|n| next_step(TicketKind::Task.into(), &Facts::fold(&read(&old[..n]))))
            .collect();
        assert_eq!(
            steps,
            [
                Step::Questions,
                Step::Questions,
                Step::Build,
                Step::Check,
                Step::Push,
                Step::OpenPr,
                Step::WaitCi,
                Step::Review,
                Step::Review,
                Step::Fix,
                Step::Check,
                Step::Push,
                Step::WaitCi,
                Step::Verify,
            ]
        );
    }

    #[test]
    fn a_fix_that_ended_question_is_not_a_round() {
        let mut events = up_to_review(&[1]);
        events.extend(round(1));
        let mut stored = rows(&events);
        let before = position(TicketKind::Task.into(), &read(&stored), None);
        assert_eq!(before.rounds, Rounds::starting(2, false));
        let mut asked = rows(&[fix_only(2)]).remove(0);
        asked.payload["outcome"] = serde_json::json!("question");
        stored.push(asked);
        let after = position(TicketKind::Task.into(), &read(&stored), None);
        assert_eq!(after.position, Position::Run(Step::Fix));
        assert_eq!(after.rounds, Rounds::starting(2, false));
    }

    #[test]
    fn rounds_before_count_toward_the_rounds_node_s_limit() {
        let shape = Shape {
            kind: TicketKind::Task,
            diagnose_first: false,
            rounds_before: 3,
            pipeline: Pipeline::default_pipeline(),
            limits: Limits::DEFAULT,
        };
        let derived = position(shape, &up_to_review(&[1]), None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        assert_eq!(derived.rounds, Rounds::starting(4, false));
        assert!(derived.rounds.alert);
        let shape = Shape {
            rounds_before: 5,
            ..shape
        };
        assert_eq!(
            reason(position(shape, &up_to_review(&[1]), None).position),
            Some(ParkReason::RoundLimit)
        );
    }

    fn walked(pipeline: &Pipeline, events: &[Event]) -> Step {
        pipeline.walk(TicketKind::Task.into(), &Facts::fold(events))
    }

    /// The default with `edit` applied to the node named `name`.
    fn edited(name: &str, edges: &[(&str, &str)]) -> Pipeline {
        let mut pipeline = Pipeline::default_pipeline().clone();
        let node = pipeline.nodes.iter_mut().find(|n| n.name == name).unwrap();
        node.edges = edges
            .iter()
            .map(|(outcome, to)| (outcome.to_string(), to.to_string()))
            .collect();
        pipeline
    }

    #[test]
    fn a_fix_round_reaches_the_verify_by_the_edges_of_the_first_review() {
        let default = Pipeline::default_pipeline();
        let mut events = up_to_review(&[3]);
        assert_eq!(walked(default, &events), Step::Fix);
        events.push(fix_only(1));
        // The fix's commit goes through check, push and CI by the same edges.
        assert_eq!(walked(default, &events), Step::Check);
        events.extend(shipped("f1"));
        // Then back at the review node, whose job after a fix is its verify.
        assert_eq!(walked(default, &events), Step::Verify);
        // The verify is the review node's: a pipeline with a second review
        // node in place of the first runs it there, by the same edges.
        let mut renamed = Pipeline::default_pipeline().clone();
        for node in &mut renamed.nodes {
            for (_, to) in &mut node.edges {
                if to == "code_review" {
                    *to = "renamed_review".to_string();
                }
            }
            if node.name == "code_review" {
                node.name = "renamed_review".to_string();
            }
        }
        // A record of that pipeline names its node.
        let mut written = events.clone();
        for event in &mut written {
            if let Event::Reviewed {
                node,
                kind: ReviewKind::Code,
                ..
            } = event
            {
                *node = Some("renamed_review".to_string());
            }
        }
        assert_eq!(walked(&renamed, &written), Step::Verify);
    }

    #[test]
    fn a_merge_is_not_made_with_an_open_finding_whatever_the_edges() {
        let to_merge = edited(
            "behaviour_review",
            &[("approved", "merge"), ("findings", "merge")],
        );
        let mut events = up_to_review(&[3]);
        assert_eq!(walked(&to_merge, &events), Step::Fix);
        events.extend(round_open(1, &[3], &[]));
        assert_eq!(walked(&to_merge, &events), Step::Fix);
        // A fix not yet verified does not merge either.
        events.push(fix_only(2));
        events.extend(shipped("f2"));
        assert_eq!(walked(&to_merge, &events), Step::Verify);
        // And a pipeline whose build leads straight to merge still checks,
        // ships and reviews first.
        let rushed = edited("build", &[("done", "merge")]);
        let built = vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
        ];
        assert_eq!(walked(&rushed, &built), Step::Check);
        let mut green = up_to_review(&[]);
        green.truncate(green.len() - 2);
        assert_eq!(walked(&rushed, &green), Step::Review);
    }

    /// The default with a formatter's check, `format`, as a `command` node
    /// between the build and the check, its `fail` to the repair.
    fn with_format() -> Pipeline {
        use super::super::pipeline::{Command, Node, NodeType};
        let mut pipeline = edited("build", &[("done", "format")]);
        let mut format = Node::new(
            "format",
            NodeType::Command,
            &[("pass", "check"), ("fail", "repair")],
        );
        format.command = Some(Command {
            run: "cargo fmt --check".to_string(),
            timeout_secs: None,
            receipt: false,
        });
        let at = pipeline
            .nodes
            .iter()
            .position(|n| n.name == "check")
            .unwrap();
        pipeline.nodes.insert(at, format);
        pipeline
    }

    fn built_to(commit: &str) -> Vec<Event> {
        vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(1),
                commit: sha(commit),
                node: None,
            },
        ]
    }

    /// A `command` node runs on each new head, before the check; its
    /// failure goes to the repair (the check step runs it), and a pass on
    /// an older head is not one on this.
    #[test]
    fn a_command_node_runs_on_the_head_and_its_failure_goes_to_the_repair() {
        let pipeline = with_format();
        let mut events = built_to("c1");
        assert_eq!(walked(&pipeline, &events), Step::Command);
        let task: Shape = TicketKind::Task.into();
        let due = pipeline.command_due(task, &Facts::fold(&events)).unwrap();
        assert_eq!(due.name, "format");
        let failed = Event::CommandFailed {
            job: JobId(2),
            commit: sha("c1"),
            node: "format".to_string(),
            files: vec!["src/lib.rs".to_string()],
            log: "Diff in src/lib.rs".to_string(),
        };
        events.push(failed.clone());
        // The repair is the check step's job, sent the command's log.
        assert_eq!(walked(&pipeline, &events), Step::Check);
        let facts = Facts::fold(&events);
        let failure = facts.check_failed.as_ref().unwrap();
        assert!(failure.log.contains("src/lib.rs"), "{}", failure.log);
        // A command's failure is not the check's: on the default, which
        // has no such node, the check still runs.
        assert!(!facts.failed_here(None));
        events.push(Event::CheckRepaired {
            job: JobId(3),
            commit: sha("c2"),
            node: None,
        });
        assert_eq!(walked(&pipeline, &events), Step::Command);
        events.push(Event::CommandPassed {
            job: JobId(4),
            commit: sha("c2"),
            node: "format".to_string(),
            receipt: None,
        });
        assert_eq!(walked(&pipeline, &events), Step::Check);
        // The events keep their node through the store.
        assert_eq!(read(&rows(std::slice::from_ref(&failed))), vec![failed]);
    }

    /// A cycle through a `park` node released twice holds at the park on
    /// the third lap: the walk goes round the cycle without a cap, each lap
    /// using up one release.
    #[test]
    fn a_cycle_through_a_park_node_released_twice_holds_at_the_park_on_the_third_lap() {
        use super::super::pipeline::{Node, NodeType};
        let mut pipeline = edited("build", &[("done", "hold")]);
        let mut hold = Node::new("hold", NodeType::Park, &[("released", "hold_two")]);
        hold.reason = Some(ParkReason::Environment);
        let mut hold_two = Node::new("hold_two", NodeType::Park, &[("released", "hold")]);
        hold_two.reason = Some(ParkReason::Environment);
        pipeline.nodes.insert(3, hold);
        pipeline.nodes.insert(4, hold_two);
        let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
        let mut events = built_to("c1");
        let release = |events: &mut Vec<Event>| {
            events.push(Event::Parked(ParkReport {
                step: Step::Park,
                reason: ParkReason::Environment,
                seen: "hold".to_string(),
                logs: Vec::new(),
            }));
            events.push(unparked(None));
        };
        release(&mut events);
        // One release: the second park holds.
        assert_eq!(walked(pipeline, &events), Step::Park);
        release(&mut events);
        // Two: the first park, come to again on the next lap, does.
        assert_eq!(walked(pipeline, &events), Step::Park);
        let at = pipeline.park_due(TicketKind::Task.into(), &Facts::fold(&events));
        assert_eq!(at.map(|node| node.name.as_str()), Some("hold"));
    }

    /// With `limit = { park = 6 }` on the fix node, review and fix rounds 3
    /// to 5 each run a configured command node in the cycle, round 6 parks
    /// `round_limit`, and no head goes on to the merge without that
    /// command's pass on it.
    #[test]
    fn a_command_in_a_review_and_fix_cycle_runs_each_round_and_the_limit_parks_round_six() {
        let mut pipeline = with_format();
        pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "fix")
            .unwrap()
            .edges = vec![("done".to_string(), "format".to_string())];
        let task: Shape = TicketKind::Task.into();
        let mut events = up_to_review(&[1]);
        events.insert(
            3,
            Event::CommandPassed {
                job: JobId(9),
                commit: sha("c1"),
                node: "format".to_string(),
                receipt: None,
            },
        );
        for n in 1..=5u32 {
            let mut next = round(n);
            let fixed = next.remove(0);
            events.push(fixed);
            // The new head has no pass of the command yet: it runs, and
            // nothing goes on to the check, the review or the merge.
            let facts = Facts::fold(&events);
            assert_eq!(pipeline.walk(task, &facts), Step::Command, "round {n}");
            assert_eq!(
                pipeline.command_due(task, &facts).map(|n| n.name.as_str()),
                Some("format"),
                "round {n}"
            );
            events.push(Event::CommandPassed {
                job: JobId(10 + i64::from(n)),
                commit: sha(&format!("f{n}")),
                node: "format".to_string(),
                receipt: None,
            });
            events.extend(next);
            let facts = Facts::fold(&events);
            assert_ne!(pipeline.walk(task, &facts), Step::Merge, "round {n}");
        }
        let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
        match position(task.on(pipeline), &events, None).position {
            Position::Park(report) => {
                assert_eq!(report.step, Step::Fix);
                assert_eq!(report.reason, ParkReason::RoundLimit);
            }
            other => panic!("expected the round limit's park, got {other:?}"),
        }
    }

    /// A `command` with no `receipt` runs each time the walk reaches it,
    /// on a head it has passed too: by a loop back to it, or a placement.
    #[test]
    fn a_command_without_a_receipt_runs_again_when_reached_again_on_a_head_it_passed() {
        let mut pipeline = with_format();
        let check = pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "check")
            .unwrap();
        check.edges = vec![
            ("pass".to_string(), "publish".to_string()),
            ("fail".to_string(), "format".to_string()),
        ];
        let mut events = built_to("c1");
        events.push(Event::CommandPassed {
            job: JobId(4),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
        assert_eq!(walked(&pipeline, &events), Step::Check);
        // The check fails on that head and the loop comes back to the
        // command, which has not run since.
        events.push(Event::CheckFailed {
            job: JobId(5),
            commit: sha("c1"),
            tests: Vec::new(),
            running: None,
            log: "failed".to_string(),
        });
        assert_eq!(walked(&pipeline, &events), Step::Command);
        // Its second pass answers the second visit.
        events.push(Event::CommandPassed {
            job: JobId(6),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
        assert_ne!(walked(&pipeline, &events), Step::Command);
        // A placement at it runs it again.
        let mut placed = built_to("c1");
        placed.push(Event::CommandPassed {
            job: JobId(4),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
        placed.push(Event::TicketPlaced {
            node: "format".to_string(),
            by: "flywheel".to_string(),
            decision: "D-1-1".to_string(),
        });
        assert_eq!(walked(&pipeline, &placed), Step::Command);
        // With a receipt, a pass on the head answers any visit.
        pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "format")
            .unwrap()
            .command
            .as_mut()
            .unwrap()
            .receipt = true;
        assert_ne!(walked(&pipeline, &events[..4]), Step::Command);
    }

    /// A fix that changes no file leaves the head as it was; a command with
    /// no `receipt` that the walk comes to after it runs again, and one
    /// with a receipt does not.
    #[test]
    fn a_fix_that_changes_no_file_makes_a_command_without_a_receipt_run_again() {
        let mut pipeline = with_format();
        let mut events = built_to("c1");
        events.push(Event::CommandPassed {
            job: JobId(4),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
        assert_eq!(walked(&pipeline, &events), Step::Check);
        events.push(Event::Fixed {
            job: JobId(5),
            commit: sha("c1"),
            round: 1,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        assert_eq!(walked(&pipeline, &events), Step::Command);
        pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "format")
            .unwrap()
            .command
            .as_mut()
            .unwrap()
            .receipt = true;
        assert_ne!(walked(&pipeline, &events), Step::Command);
    }

    /// A `park` node parks the ticket with its reason; an unpark of that
    /// park continues the walk by its `released` edge, and an unpark of
    /// another park does not release it.
    #[test]
    fn a_park_node_parks_the_ticket_and_an_unpark_releases_it() {
        use super::super::pipeline::{Node, NodeType};
        let mut pipeline = edited("build", &[("done", "hold")]);
        let mut hold = Node::new("hold", NodeType::Park, &[("released", "check")]);
        hold.reason = Some(ParkReason::Environment);
        pipeline.nodes.insert(3, hold);
        let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
        let shape = Shape::from(TicketKind::Task).on(pipeline);
        let mut events = built_to("c1");
        match position(shape, &events, None).position {
            Position::Park(report) => {
                assert_eq!(report.reason, ParkReason::Environment);
                assert_eq!(report.step, Step::Park);
            }
            other => panic!("{other:?}"),
        }
        events.push(Event::Parked(ParkReport {
            step: Step::Park,
            reason: ParkReason::Environment,
            seen: "hold".to_string(),
            logs: Vec::new(),
        }));
        events.push(unparked(None));
        assert_eq!(walked(pipeline, &events), Step::Check);
    }

    /// A park visited a third time in a cycle still waits for its own
    /// release: the walk does not leave it for the merge guard.
    #[test]
    fn a_park_node_on_a_third_visit_still_waits_for_its_release() {
        use super::super::pipeline::{Node, NodeType};
        let mut pipeline = edited("build", &[("done", "hold")]);
        let mut hold = Node::new("hold", NodeType::Park, &[("released", "hold")]);
        hold.reason = Some(ParkReason::Environment);
        pipeline.nodes.insert(3, hold);
        let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
        let mut events = built_to("c1");
        for _ in 0..2 {
            events.push(Event::Parked(ParkReport {
                step: Step::Park,
                reason: ParkReason::Environment,
                seen: "hold".to_string(),
                logs: Vec::new(),
            }));
            events.push(unparked(None));
        }
        assert_eq!(walked(pipeline, &events), Step::Park);
    }

    /// An unpark's release of a `park` node survives the results of the
    /// nodes after it: the next walk passes the park again.
    #[test]
    fn a_park_release_is_kept_across_downstream_results() {
        use super::super::pipeline::{Node, NodeType};
        let mut pipeline = edited("build", &[("done", "hold")]);
        let mut hold = Node::new("hold", NodeType::Park, &[("released", "check")]);
        hold.reason = Some(ParkReason::Environment);
        pipeline.nodes.insert(3, hold);
        let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
        let mut events = built_to("c1");
        events.push(Event::Parked(ParkReport {
            step: Step::Park,
            reason: ParkReason::Environment,
            seen: "hold".to_string(),
            logs: Vec::new(),
        }));
        events.push(unparked(None));
        events.push(Event::Checked {
            job: JobId(2),
            commit: sha("c1"),
            receipt: None,
        });
        assert_ne!(walked(pipeline, &events), Step::Park);
    }

    /// A passed command run counts against the node's `limit`, as a
    /// failed one does.
    #[test]
    fn a_passed_command_run_counts_against_its_limit() {
        let mut events = built_to("c1");
        for job in [4, 5] {
            events.push(Event::CommandPassed {
                job: JobId(job),
                commit: sha("c1"),
                node: "format".to_string(),
                receipt: None,
            });
        }
        assert_eq!(Facts::fold(&events).node_runs.get("format"), Some(&2));
    }

    /// A command with a pass edge to itself and a park limit: two passes
    /// are two runs against the limit, and the walk stays at the node so the
    /// limit is enforced, not left through the merge guard.
    #[test]
    fn a_command_cycle_on_pass_reaches_its_limit() {
        use super::super::rounds::Limit;
        let mut pipeline = with_format();
        let format = pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "format")
            .unwrap();
        format.edges = vec![
            ("pass".to_string(), "format".to_string()),
            ("fail".to_string(), "repair".to_string()),
        ];
        format.limit = Some(Limit {
            alert: None,
            park: 3,
            reason: ParkReason::RoundLimit,
        });
        let mut events = built_to("c1");
        for job in [4, 5] {
            events.push(Event::CommandPassed {
                job: JobId(job),
                commit: sha("c1"),
                node: "format".to_string(),
                receipt: None,
            });
        }
        assert_eq!(walked(&pipeline, &events), Step::Command);
        let facts = Facts::fold(&events);
        let hit = pipeline.limit_hit(TicketKind::Task.into(), &facts, Step::Command);
        assert_eq!(hit.map(|(reason, _)| reason), Some(ParkReason::RoundLimit));
    }

    /// A receipted command in a cycle still uses up one record per visit:
    /// its first pass does not answer the later laps, so the walk comes to
    /// it again and its limit is enforced; no walk leaves the graph.
    #[test]
    fn a_receipted_command_cycle_on_pass_reaches_its_limit() {
        use super::super::rounds::Limit;
        let mut pipeline = with_format();
        let format = pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "format")
            .unwrap();
        format.edges = vec![
            ("pass".to_string(), "format".to_string()),
            ("fail".to_string(), "repair".to_string()),
        ];
        format.command.as_mut().unwrap().receipt = true;
        format.limit = Some(Limit {
            alert: None,
            park: 3,
            reason: ParkReason::RoundLimit,
        });
        let mut events = built_to("c1");
        for job in [4, 5] {
            events.push(Event::CommandPassed {
                job: JobId(job),
                commit: sha("c1"),
                node: "format".to_string(),
                receipt: (job == 5).then_some(JobId(4)),
            });
        }
        assert_eq!(walked(&pipeline, &events), Step::Command);
        let facts = Facts::fold(&events);
        let hit = pipeline.limit_hit(TicketKind::Task.into(), &facts, Step::Command);
        assert_eq!(hit.map(|(reason, _)| reason), Some(ParkReason::RoundLimit));
    }

    /// Two checks on one head, a failure and then a pass, are two visits of
    /// the `check` node: the first follows its `fail` edge, so the command
    /// it leads to runs again before the pass is reached.
    #[test]
    fn a_check_visit_follows_its_own_result_when_a_head_was_checked_twice() {
        let mut pipeline = with_format();
        pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "check")
            .unwrap()
            .edges = vec![
            ("pass".to_string(), "publish".to_string()),
            ("fail".to_string(), "format".to_string()),
        ];
        let mut events = built_to("c1");
        events.push(Event::CommandPassed {
            job: JobId(4),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
        events.push(Event::CheckFailed {
            job: JobId(5),
            commit: sha("c1"),
            tests: Vec::new(),
            running: None,
            log: "failed".to_string(),
        });
        events.push(Event::Checked {
            job: JobId(6),
            commit: sha("c1"),
            receipt: None,
        });
        // The failure's edge leads back to the command, which has passed
        // once and is owed a second pass before the second check counts.
        assert_eq!(walked(&pipeline, &events), Step::Command);
    }

    /// `when = "bug"` runs a node for a bug only; the default's
    /// `diagnose_first` for a bug or a ticket marked so.
    #[test]
    fn when_bug_runs_a_job_node_only_for_a_bug() {
        use super::super::pipeline::When;
        let mut pipeline = Pipeline::default_pipeline().clone();
        pipeline
            .nodes
            .iter_mut()
            .find(|n| n.name == "diagnose")
            .unwrap()
            .when = Some(When::Bug);
        let events = vec![claimed(), asked(&[])];
        let facts = Facts::fold(&events);
        let marked = Shape {
            diagnose_first: true,
            ..Shape::from(TicketKind::Task)
        };
        assert_eq!(pipeline.walk(marked, &facts), Step::Build);
        assert_eq!(
            pipeline.walk(TicketKind::Bug.into(), &facts),
            Step::Diagnose
        );
        let default = Pipeline::default_pipeline();
        assert_eq!(default.walk(marked, &facts), Step::Diagnose);
    }

    /// `yard ticket place` at the merge: the walk starts there, and the
    /// merge guard, which reads the head, sends a ticket with an open
    /// finding to its fix.
    #[test]
    fn a_ticket_placed_at_merge_with_an_open_finding_does_not_merge() {
        let mut events = up_to_review(&[3]);
        events.push(Event::TicketPlaced {
            node: "merge".to_string(),
            by: "flywheel".to_string(),
            decision: "D-1-1".to_string(),
        });
        let facts = Facts::fold(&events);
        assert_eq!(facts.placed.as_deref(), Some("merge"));
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.position, Position::Run(Step::Fix));
        // With nothing open and every review read, it merges.
        let mut clean = up_to_review(&[]);
        clean.push(events.last().unwrap().clone());
        assert_eq!(walked(Pipeline::default_pipeline(), &clean), Step::Merge);
    }

    /// A ticket whose last node done is gone from its pipeline parks
    /// `pipeline_changed`, naming it; a placement is the remedy.
    #[test]
    fn a_ticket_whose_last_node_is_gone_parks_pipeline_changed() {
        let kept = edited("code_review", &[("approved", "merge"), ("findings", "fix")]);
        let mut pipeline = kept.clone();
        pipeline.nodes.retain(|n| n.name != "behaviour_review");
        let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
        let shape = Shape::from(TicketKind::Task).on(pipeline);
        let mut events = up_to_review(&[]);
        match position(shape, &events, None).position {
            Position::Park(report) => {
                assert_eq!(report.reason, ParkReason::PipelineChanged);
                assert!(report.seen.contains("behaviour_review"), "{}", report.seen);
            }
            other => panic!("{other:?}"),
        }
        // On the default it is where it was.
        assert_eq!(
            position(TicketKind::Task.into(), &events, None).position,
            Position::Wait {
                step: Step::Merge,
                on: Wait::PrNotRead
            }
        );
        events.push(Event::TicketPlaced {
            node: "code_review".to_string(),
            by: "flywheel".to_string(),
            decision: "D-1-1".to_string(),
        });
        assert!(pipeline.gone(&Facts::fold(&events)).is_none());
        assert!(!matches!(
            position(shape, &events, None).position,
            Position::Park(_)
        ));
        // A placement at a node the pipeline lost is gone too.
        events.push(Event::TicketPlaced {
            node: "behaviour_review".to_string(),
            by: "flywheel".to_string(),
            decision: "D-1-2".to_string(),
        });
        assert_eq!(
            pipeline.gone(&Facts::fold(&events)).as_deref(),
            Some("behaviour_review")
        );
    }

    /// A job node renamed with its brief kept is gone for a ticket whose
    /// last result is of it: the result names its node, and a record with
    /// none is of the default's node by name, not by brief (t-530).
    #[test]
    fn a_job_node_renamed_with_its_brief_kept_is_gone() {
        let mut renamed = Pipeline::default_pipeline().clone();
        for node in &mut renamed.nodes {
            if node.name == "build" {
                node.name = "make".to_string();
            }
            for (_, to) in &mut node.edges {
                if to == "build" {
                    *to = "make".to_string();
                }
            }
        }
        let built = |node: Option<&str>| {
            vec![
                claimed(),
                asked(&[]),
                Event::Built {
                    job: JobId(2),
                    commit: CommitSha("c1".to_string()),
                    node: node.map(str::to_string),
                },
            ]
        };
        let default = Pipeline::default_pipeline();
        // A record from before results named a job node, or one of the
        // default's `build`.
        assert_eq!(
            renamed.gone(&Facts::fold(&built(None))).as_deref(),
            Some("build")
        );
        assert!(default.gone(&Facts::fold(&built(None))).is_none());
        // A result of `make` is of the renamed node, and gone from the
        // default.
        assert!(renamed.gone(&Facts::fold(&built(Some("make")))).is_none());
        assert_eq!(
            default.gone(&Facts::fold(&built(Some("make")))).as_deref(),
            Some("make")
        );
        // The name survives the record; the default's reads back as none.
        for node in [Some("make"), None] {
            let event = built(node).pop().unwrap();
            let (name, payload) = event.to_record().unwrap();
            let row = crate::store::EventRow {
                seq: 1,
                ticket: TicketId(1),
                name,
                payload,
                at: crate::types::Timestamp(0),
            };
            assert_eq!(Event::from_row(&row).unwrap(), event);
        }
        let stored = Event::Built {
            job: JobId(2),
            commit: CommitSha("c1".to_string()),
            node: Some("build".to_string()),
        };
        assert_eq!(stored.to_record().unwrap().1["node"], "build");
    }
}
