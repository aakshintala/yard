//! Folding a ticket's event record into its facts.

use super::super::event::{Event, default_review_node};
use super::super::pipeline::{FIX_CI_NODE, SECOND_REVIEW};
use super::super::step::{ParkReason, Step};
use super::facts::*;
use crate::values::ids::{CommitSha, FindingId, Tier};
use crate::values::runner::{Diagnosis, JobKind};
use crate::values::ticket::{Cause, ReviewKind};

mod collections;

#[cfg(test)]
mod reference;
#[cfg(test)]
pub(super) mod tests;

/// Retained event interpretation, including context not exposed as facts.
/// No history or externally supplied review epoch is added by the transition.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EventState {
    pub facts: Facts,
    continuation: Continuation,
}

/// Park context survives intervening events until released or reopened.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Continuation {
    last_park: Option<ParkReason>,
    park_step: Option<Step>,
    // Only the close's own park releases a standing close request.
    close_parked: bool,
}

impl Facts {
    /// Count unnamed local failures consistently for clean and repaired merges.
    fn count_merged_check_failures(&mut self, failures: &[String]) {
        match failures {
            [only] if only == UNNAMED_CHECK => self.unnamed_checks += 1,
            [only] if only == "timeout" => {}
            [] => {}
            _ => self.unnamed_checks = 0,
        }
    }

    /// A command node passed on `commit`: one member a node and commit, so
    /// running it again adds none.
    fn command_passed(&mut self, node: &str, commit: &CommitSha) {
        let fix = self.command_fixes;
        let known = self
            .commands
            .iter_mut()
            .find(|pass| pass.node == node && pass.commit == *commit);
        match known {
            Some(pass) => {
                pass.since = if pass.fix == fix { pass.since + 1 } else { 1 };
                pass.fix = fix;
                pass.passes += 1;
            }
            None => self.commands.push(CommandPass {
                node: node.to_string(),
                commit: commit.clone(),
                passes: 1,
                fix,
                since: 1,
            }),
        }
    }

    fn approved(&mut self, role: &str, head: &CommitSha) {
        let known = |(by, at): &(String, CommitSha)| by == role && at == head;
        if !self.approvals.iter().any(known) {
            self.approvals.push((role.to_string(), head.clone()));
        }
    }

    fn published(&mut self, commit: &CommitSha) {
        if !self.pushed_all.contains(commit) {
            self.pushed_all.push(commit.clone());
        }
    }

    /// A plan was verified: the verdicts are kept as runs of one verdict.
    fn plan_verified(&mut self, passed: bool) {
        match self.plan_verdicts.last_mut() {
            Some((last, count)) if *last == passed => *count += 1,
            _ => self.plan_verdicts.push((passed, 1)),
        }
    }

    pub(crate) fn plan_verdict_count(&self) -> usize {
        self.plan_verdicts.iter().map(|(_, n)| *n as usize).sum()
    }

    /// The verdict of the `index`-th plan verify, from 0.
    pub(crate) fn plan_verdict(&self, mut index: usize) -> Option<bool> {
        for (passed, count) in &self.plan_verdicts {
            if index < *count as usize {
                return Some(*passed);
            }
            index -= *count as usize;
        }
        None
    }

    /// Whether the `second_review` node runs: the merge found the head due a
    /// second review, not for a check change (which only `role`'s approval
    /// takes), and no approval of the head by the role the due head names is
    /// recorded: an approval by a role the repo no longer names does not
    /// count, so the review runs.
    pub fn second_review_runs(&self) -> bool {
        self.second_review.as_ref().is_some_and(|due| {
            Some(&due.head) == self.head.as_ref()
                && due.check.is_empty()
                && !self.approvals.iter().any(|(role, head)| {
                    (*role == due.role || role == crate::values::ticket::ADMIN) && *head == due.head
                })
        })
    }

    /// The effective review tier: the set tier, or the conductor's raise when
    /// that is higher. A raise never lowers the tier.
    pub fn tier(&self, set: Tier) -> Tier {
        self.raised.map_or(set, |raised| raised.max(set))
    }

    /// The tier used by a model job, including the special repeated diagnosis.
    pub fn job_tier(&self, set: Tier, kind: JobKind) -> Tier {
        match kind {
            JobKind::Review | JobKind::Behaviour | JobKind::Verify => self.tier(set),
            JobKind::Diagnose if self.diagnose_deep => Tier::Deep,
            _ => set,
        }
    }

    /// Whether an answer sent the ticket back to the job node `node`, which
    /// has not ended done since (`yard answer --then`).
    pub fn rerunning(&self, node: &str) -> bool {
        self.sent_back.as_deref() == Some(node)
    }

    /// Before a fix job's `commit` becomes the head: when the fix was sent a
    /// group's failed check and left the head where it was, the check runs
    /// once more, and a failure parks (parks.md section 3a).
    fn fix_of_check(&mut self, commit: &CommitSha, check_only: bool) {
        let sent = self.failed_here(None)
            && self.check_failed.as_ref().is_some_and(|failure| {
                check_only || failure.compared.as_ref().is_some_and(|main| main.to_fix())
            });
        if sent && self.head.as_ref() == Some(commit) {
            self.repair_unchanged = Some(JobKind::Fix);
            self.rerun_failure = self.check_failed.clone();
        }
    }

    /// The head is a fix job's, not yet checked.
    fn fix_made_head(&mut self) {
        self.fix_owed = None;
        self.ci_fix = None;
        self.ci_merged_failure = None;
        self.repaired_merge = None;
        self.merge_grant = false;
        self.head_job = Some(JobKind::Fix);
        self.repaired = false;
        self.check_failed = None;
    }

    /// The fix node `node` ended done: the check and the commands run again.
    fn fix_ended(&mut self, node: Option<&str>) {
        if self.placed.as_deref() == Some(node.unwrap_or("fix")) {
            self.placed_fixed = true;
        }
        self.command_fixes += 1;
        self.check_before_fix = true;
    }

    /// The check's pass on `commit`: what a failure or a ruling left is over.
    fn check_passed(&mut self, commit: &CommitSha) {
        self.answering = None;
        if self.merge_owed {
            self.ruled_check = Some(commit.clone());
        }
        self.settle_owed();
        self.rerun_unchanged = false;
        self.recheck = false;
        self.repair_unchanged = None;
        self.checked = Some(commit.clone());
        self.check_fixes = 0;
        self.check_before_fix = false;
        self.check_failed = None;
        self.failed_last.clear();
        self.unnamed_checks = 0;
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

    /// The PR's head is `commit` now: a merge sent at another head is
    /// refused by GitHub from here on.
    fn head_past_merges(&mut self, commit: &CommitSha) {
        self.merges_sent.retain(|head| head == commit);
        self.head_moving = false;
    }

    /// The PR reads merged or closed: no merge sent is unresolved.
    fn merges_over(&mut self) {
        self.merges_sent.clear();
        self.head_moving = false;
    }

    /// No review has read the head: every `review` node runs again.
    fn clear_reviews(&mut self) {
        // A repeat that recorded both kinds is over. Until the reset, every
        // review counts in it, a second node of a kind too.
        if [ReviewKind::Code, ReviewKind::Behaviour]
            .iter()
            .all(|kind| self.clean_repeats.iter().any(|(known, _)| known == kind))
        {
            self.repeat_due = false;
        }
        self.reviewed.clear();
        self.clean_repeats.clear();
        self.reviewed_nodes.clear();
        for placed in &mut self.placed_reviews {
            placed.read.clear();
        }
    }

    /// Whether the latest code and behaviour reviews were both a repeat
    /// after a conflict repair with no blocking finding, and still stand.
    pub fn after_clean_repeat(&self) -> bool {
        [ReviewKind::Code, ReviewKind::Behaviour]
            .iter()
            .all(|kind| self.clean_repeats.contains(&(*kind, true)))
    }

    /// A code or behaviour review of `kind` ended, `clean` with no blocking
    /// finding.
    fn reviewed_repeat(&mut self, kind: ReviewKind, clean: bool) {
        let clean = clean && self.repeat_due;
        match self
            .clean_repeats
            .iter_mut()
            .find(|(known, _)| *known == kind)
        {
            Some(entry) => entry.1 &= clean,
            None => self.clean_repeats.push((kind, clean)),
        }
    }

    /// A commit by hand: the next reviews are no repeat, and none stands as
    /// one.
    fn end_repeats(&mut self) {
        self.repeat_due = false;
        self.clean_repeats.clear();
    }

    /// The park member `node` of a group recorded on the head.
    pub fn member_park(&self, node: &str) -> Option<&super::super::step::ParkReport> {
        self.member_parks
            .iter()
            .find(|parked| parked.node == node && Some(&parked.head) == self.head.as_ref())
            .map(|parked| &parked.park)
    }

    /// The open findings [`STUCK`] verifies in a row have left open.
    pub fn stuck(&self) -> Vec<FindingId> {
        self.left_open
            .iter()
            .filter(|(id, count)| *count >= STUCK && self.open_findings.contains(id))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Replay from empty for reference assertions in this crate's tests.
    #[cfg(test)]
    pub fn fold(events: &[Event]) -> Facts {
        let mut state = super::EventState::default();
        #[cfg(test)]
        let mut kept = super::kept::beside();
        for (index, event) in events.iter().enumerate() {
            state.advance(event);
            // The reference replays the whole prefix, so checking every prefix
            // of a history of thousands of events takes minutes.
            #[cfg(test)]
            {
                let check = index < 200 || index + 1 == events.len();
                if check {
                    assert_eq!(
                        state.facts,
                        Facts::reference_fold(&events[..=index]),
                        "incremental fold differs at prefix {}",
                        index + 1
                    );
                }
                // The kept rows take every event; only the comparison is skipped.
                kept.step(event, &state, check);
            }
            #[cfg(not(test))]
            let _ = index;
        }
        state.facts
    }
}

impl Event {
    /// The node a run of which this event counts (`Facts::node_runs`).
    pub(super) fn ran(&self) -> Option<&str> {
        match self {
            Event::Built { .. } => Some("build"),
            Event::Diagnosed { .. } => Some("diagnose"),
            Event::QuestionsAsked { .. } => Some("questions"),
            Event::Planned { .. } => Some("plan"),
            Event::PlanVerified { .. } => Some("plan-verify"),
            Event::CommandFailed { node, .. } | Event::CommandPassed { node, .. } => {
                Some(node.as_str())
            }
            _ => None,
        }
    }
}

impl EventState {
    /// Advance event-derived facts without loading earlier events. The review
    /// epoch belongs to the caller and is not changed by this transition.
    pub fn advance(&mut self, event: &Event) {
        let mut repeated = self.facts.repeated.take();
        let mut same_head = self.facts.same_head_checks.take();
        let Continuation {
            mut last_park,
            mut park_step,
            mut close_parked,
        } = std::mem::take(&mut self.continuation);
        let facts = &mut self.facts;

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
            | Event::FindingsCauseSet { .. }
            | Event::CloseRequested { .. }
            | Event::TicketSplit { .. }
            | Event::TicketWhole { .. }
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
        if let Some(ran) = event.ran() {
            *facts.node_runs.entry(ran.to_string()).or_default() += 1;
        }
        let head = facts.head.clone();
        match event {
            // A pick comes before every model job, so it would break any run.
            // A wip save follows every job, so it would break any run too,
            // and so would the end a job records through `yard job end`.
            // A clear of the build output is yardd's, not the ticket's.
            // The review worker's receipts and the fence's notes are
            // yardd's too. A lane capacity record is dispatch bookkeeping.
            Event::Other { name, .. }
                if crate::values::ticket::is_wip(name)
                    || matches!(
                        name.as_str(),
                        "check_machine.reserved" | "check_machine.started" | "check_machine.usage"
                    )
                    || name == crate::values::ticket::BUILD_CLEARED
                    || name == crate::values::ticket::LANE_OVER_CAP
                    || crate::values::ticket::is_review_note(name)
                    || super::super::is_fix_first_note(name) => {}
            Event::JobEnded { .. } => {}
            // The notes around a merge call: the same merge sent again
            // is no step without progress (t-1847).
            Event::MergeSent { .. }
            | Event::MergeAnswered { .. }
            | Event::MergeHeadMoving { .. }
            | Event::MergeHeadMoved { .. } => {}
            Event::Parked(_)
            | Event::JobModelPicked { .. }
            | Event::JobStarted { .. }
            | Event::CheckStarted { .. }
            | Event::CheckDirect { .. }
            | Event::CheckToFix { .. }
            | Event::MemberParked { .. }
            | Event::CheckSuperseded { .. } => {
                if matches!(event, Event::Parked(_)) {
                    facts.stop_pending = None;
                }
            }
            Event::Unparked { .. } => {
                repeated = None;
                facts.stop_pending = None;
                facts.cancelled_reruns.clear();
            }
            // Between two fixes the verify, the reviews and what the fix
            // appended with its end neither join nor break a run of
            // fixes (t-803).
            Event::Verified { .. }
            | Event::VerifyFindingsKept { .. }
            | Event::Reviewed { .. }
            | Event::FindingEvidence { .. }
            | Event::FixEvidence { .. }
            | Event::PipelineSmell { .. }
                if matches!(repeated, Some((Event::Fixed { .. }, _))) => {}
            _ => match &mut repeated {
                Some((last, count)) if no_progress(last, event) => *count += 1,
                _ => repeated = Some((event.clone(), 1)),
            },
        }
        match event {
            Event::CiHistoryRead { .. } => {}
            Event::Checked { commit, .. } | Event::CheckFailed { commit, .. } => {
                match &mut same_head {
                    Some((last, count)) if last == commit => *count += 1,
                    _ => same_head = Some((commit.clone(), 1)),
                }
            }
            Event::Other { name, .. }
                if crate::values::ticket::is_wip(name)
                    || matches!(
                        name.as_str(),
                        "check_machine.reserved" | "check_machine.started" | "check_machine.usage"
                    )
                    || name == crate::values::ticket::BUILD_CLEARED
                    || name == crate::values::ticket::LANE_OVER_CAP
                    || crate::values::ticket::is_review_note(name)
                    || super::super::is_fix_first_note(name) => {}
            Event::JobEnded { .. }
            | Event::Parked(_)
            | Event::JobModelPicked { .. }
            | Event::JobStarted { .. }
            | Event::CheckStarted { .. }
            | Event::CheckDirect { .. }
            | Event::CheckToFix { .. }
            | Event::MemberParked { .. }
            | Event::CheckSuperseded { .. } => {}
            _ => same_head = None,
        }
        // The node an answer sent the ticket back to is done again once
        // a job of it ends done.
        let done_node = match event {
            Event::QuestionsAsked { .. } => Some("questions"),
            Event::Diagnosed { .. } => Some("diagnose"),
            Event::Built { .. } => Some("build"),
            Event::Fixed { .. } | Event::CheckFixed { .. } => Some("fix"),
            Event::Planned { .. } => Some("plan"),
            Event::PlanVerified { .. } => Some("plan_verify"),
            _ => None,
        };
        if done_node.is_some() && facts.sent_back.as_deref() == done_node {
            facts.sent_back = None;
        }
        match event {
                Event::CiHistoryRead { commit, count, run } => {
                    facts.ci_history_failures = (*count > 0).then(|| (commit.clone(), *count, *run));
                }
                Event::Claimed { worktree, .. } => facts.worktree = Some(worktree.clone()),
                Event::WorktreeRerooted { worktree, .. } => {
                    facts.worktree = Some(worktree.clone());
                    if let Some(repair) = &mut facts.merge_repair {
                        repair.rerooted = true;
                    }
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
                        Some(Step::Plan) => Some("plan".to_string()),
                        Some(Step::PlanVerify) => Some("plan_verify".to_string()),
                        _ => None,
                    })
                }
                Event::PlanVerified { findings, .. } => {
                facts.plan_verified(findings.is_empty());
                facts.plan_findings = findings.clone();
            },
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
                    facts.approved(role, head);
                }
                Event::SecondReviewCarried { role, to, .. } => {
                    facts.approved(role, to);
                }
                Event::Diagnosed {
                    report,
                    verdict,
                    host_refused,
                    ..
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
                    facts.diagnosis_built = false;
                    facts.cause_ruled = false;
                    // A host's local check proves the fix once the ticket is
                    // marked for it; refused, it is no proof.
                    (facts.proof_needed, facts.ci_job) = match verdict {
                        Some(Diagnosis::Confirmed {
                            local: false,
                            host: Some(_),
                            ..
                        }) => (host_refused.is_some(), None),
                        Some(Diagnosis::Confirmed {
                            local: false,
                            ci_job,
                            ..
                        }) => (true, ci_job.clone()),
                        _ => (false, None),
                    };
                    facts.host_refused = host_refused.clone();
                    // The proof is the local check on that host, so the
                    // host is kept: a check run elsewhere proves nothing.
                    facts.proof_host = match verdict {
                        Some(Diagnosis::Confirmed {
                            local: false,
                            host: Some(host),
                            ..
                        }) if host_refused.is_none() => Some(host.clone()),
                        _ => None,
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
                    facts.host_refused = None;
                    facts.proof_host = None;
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
                    facts.host_refused = None;
                    facts.proof_host = None;
                    facts.captures.push(*capture);
                }
                // A quiet close undone: the ticket starts again at its claim
                // and diagnosis. What a role may do once stays done.
                Event::TicketReopened { .. } => {
                    *facts = Facts {
                        review_epoch: facts.review_epoch,
                        questions_asked: facts.questions_asked,
                        questions: std::mem::take(&mut facts.questions),
                        questions_answered: facts.questions_answered,
                        diagnosed_again: facts.diagnosed_again,
                        captures: std::mem::take(&mut facts.captures),
                        ruled_out: std::mem::take(&mut facts.ruled_out),
                        raised: facts.raised,
                        acknowledged: facts.acknowledged,
                        acknowledged_fixes: facts.acknowledged_fixes,
                        fixes: facts.fixes,
                        placements: facts.placements,
                        last_first_review: facts.last_first_review,
                        second_reviews: std::mem::take(&mut facts.second_reviews),
                        reopened: true,
                        ..Facts::default()
                    };
                    last_park = None;
                    park_step = None;
                    close_parked = false;
                }
                Event::IssueReopened { .. } => {}
                Event::BuildMainRefreshed { commit } => {
                    facts.build_refresh_pending = true;
                    facts.head = Some(commit.clone());
                }
                Event::Built { commit, .. } => {
                    // A build can write new code even after earlier reviews.
                    // Unlike a clean merge of main, that code needs review.
                    facts.clear_reviews();
                    facts.build_refresh_pending = false;
                    facts.diagnosis_built = true;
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
                    facts.placed_built = true;
                    facts.ci_merged_failure = None;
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
                Event::Checked { commit, .. } => facts.check_passed(commit),
                Event::CheckDirect { job } => facts.check_direct = Some(*job),
                Event::CheckToFix { job } => facts.check_to_fix = Some(*job),
                Event::CheckRerunPassed { commit, .. } => {
                    facts.check_passed(commit);
                    facts.placed_repaired = true;
                }
                Event::CheckMergeRepairGranted { commit } => {
                    if facts.head.as_ref() == Some(commit) && facts.main_merged_head.as_ref() == Some(commit) {
                        facts.head_job = Some(if facts.fixes == 0 { JobKind::Build } else { JobKind::Fix });
                        facts.merge_grant = true;
                        facts.repaired = false;
                    }
                }
                Event::CheckFailed {
                    job,
                    commit,
                    tests,
                    running,
                    log,
                    named,
                } => {
                    if *named {
                        facts.unnamed_checks = 0;
                    }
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
                    facts.failed_last = tests
                        .iter()
                        .chain(running.iter().flatten())
                        .cloned()
                        .collect();
                    facts.check_failed = Some(CheckFailed {
                        job: *job,
                        commit: commit.clone(),
                        tests: tests.clone(),
                        running: running.clone(),
                        log: log.clone(),
                        compared: None,
                    });
                    facts.last_check_failed = facts.check_failed.clone();
                }
                Event::CheckCompared {
                    job,
                    commit: _,
                    failures,
                    exit,
                    failed_on_base,
                    base_timed_out,
                    mains,
                } => {
                    if let Some(failure) = &mut facts.check_failed
                        && failure.job == *job
                    {
                        failure.compared = Some(Compared {
                            failures: failures.clone(),
                            exit: exit.clone(),
                            failed_on_base: failed_on_base.clone(),
                            base_timed_out: *base_timed_out,
                            mains: *mains,
                            ruled: false,
                        });
                        facts.last_check_failed = facts.check_failed.clone();
                    }
                }
                Event::CommandPassed { commit, node, .. } => {
                    facts.command_passed(node, commit);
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
 compared: None,
});
                }
                Event::MemberParked { member, head, park } => {
                    facts.member_parks.retain(|parked| parked.node != *member);
                    facts.member_parks.push(MemberPark {
                        node: member.clone(),
                        head: head.clone(),
                        park: park.clone(),
                    });
                }
                Event::TicketPlaced {
                    node,
                    decision,
                    after_job,
                    ..
                } => {
                    facts.member_parks.clear();
                    // A newer placement supersedes an earlier answer's send-back.
                    facts.sent_back = None;
                    facts.placed_after = *after_job;
                    facts.placed = Some(node.clone());
                    facts.placed_decision = Some(decision.clone());
                    facts.placements += 1;
                    // Findings open at a placement stay open: the review it
                    // runs again supersedes none of them.
                    facts.last_reviews.clear();
                    // The newest placement of a node is owed every review an older
                    // one of it is.
                    facts.placed_reviews.retain(|placed| placed.node != *node);
                    facts.placed_reviews.push(PlacedReview {
                        node: node.clone(),
                        decision: decision.clone(),
                        after: *after_job,
                        read: Vec::new(),
                    });
                    facts.placed_built = false;
                    facts.placed_repaired = false;
                    facts.placed_fixed = false;
                    // A role named the check node, so it runs next (t-1463).
                    if node == "check" {
                        // Placed while parked: a ruled unpark still to
                        // come starts the repair.
                        if last_park.is_some()
                            && let Some(failed) = &facts.check_failed
                        {
                            facts.placed_over = Some((failed.clone(), facts.command_failed.clone()));
                        }
                        facts.drop_owed_repair();
                    }
                    facts.placed_plan_base = (
                        facts.node_runs.get("plan").copied().unwrap_or(0),
                        facts.plan_verdict_count(),
                    );
                    facts.last_done = None;
                    // A placement starts the walk afresh: a command it
                    // reaches runs again.
                    facts.commands.clear();
                    facts.park_releases = 0;
                    // A park at a `park` node the placement moves the ticket
                    // back past (a replan at `plan_review`, t-1260): the
                    // unpark that follows it releases no node of the new
                    // walk, which reaches that node again.
                    if park_step == Some(Step::Park) {
                        park_step = None;
                    }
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
                Event::CheckMainRed {
                    commit,
                    tests,
                    checks,
                    snapshot,
                    ..
                } => {
                    facts.main_red_tests = tests.clone();
                    facts.main_red_checks = checks.clone();
                    facts.main_red_snapshot = snapshot.clone();
                    facts.check_failed = None;
                    facts.check_main_red = Some(commit.clone());
                    // What main is red on is named.
                    facts.unnamed_checks = 0;
                }
                // A repair that left the head as it was: the check runs
                // again on it, and a failure parks with no second repair.
                // The ruling, if one started it, was the repair's.
                Event::CheckUnchanged { job, .. } => {
                    facts.answering = None;
                    facts.settle_owed();
                    facts.repair_unchanged = Some(facts.head_job.unwrap_or(JobKind::Fix));
                    facts.rerun_failure = facts.check_failed.take();
                    facts.repaired = true;
                    if facts.placed_after.is_none_or(|after| *job > after) {
                        // A placed repair on a passed or unchecked head has no
                        // failure; its name need not be `repair`. A command
                        // repair retains its failed command and check result.
                        if facts.placed.is_some()
                            && !facts.placed_repaired
                            && facts.rerun_failure.is_none()
                        {
                            facts.checked = None;
                        }
                        facts.placed_repaired = true;
                    }
                }
                // A repair of a repaired merge's check is that merge's one
                // grant: a failure after it parks as the merge's (D-241-1).
                Event::CheckRepaired { job, commit, .. } => {
                    let before = facts.head.clone();
                    let waiting = facts.fix_unverified;
                    if let Some(before) = before
                        && before != *commit
                        && (waiting || !facts.reviewed_nodes.is_empty())
                    {
                        if !waiting {
                            facts.fix_base = Some(before.clone());
                            facts.fix_report = None;
                            facts.fix_findings.clear();
                            facts.fix_unclaimed.clear();
                            facts.fix_evidence_notes.clear();
                            facts.fix_claims.clear();
                            facts.unquoted.clear();
                            facts.ci_fix_verify = None;
                        }
                        let checks = facts.check_failed.as_ref()
                            .map(|failure| failure.tests.clone())
                            .unwrap_or_default();
                        facts.ci_fix_verify.get_or_insert_with(|| CiFixVerify {
                            from: before,
                            alone: !waiting,
                            has_ci_fix: false,
                            fixes: Vec::new(),
                        }).fixes.push((*job, checks));
                        facts.fix_unverified = true;
                    }
                    facts.answering = None;
                    facts.settle_owed();
                    facts.rerun_unchanged = false;
                    facts.repair_unchanged = None;
                    facts.head = Some(commit.clone());
                    facts.repaired = true;
                    if facts.placed_after.is_none_or(|after| *job > after) {
                        facts.placed_repaired = true;
                    }
                    facts.check_failed = None;
                    // Prior readings stand; the scoped verify reads the repair.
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
                    facts.end_repeats();
                    // No review saw a commit by hand, so both run again. A
                    // fix waiting on its verify needs none: the verify's
                    // diff, from the fix base to the head, holds the move.
                    if !facts.fix_unverified {
                        facts.clear_reviews();
                    }
                }
                Event::Pushed { commit } => {
                    facts.pushed = Some(commit.clone());
                    facts.published(commit);
                    facts.head_past_merges(commit);
                }
                // The same tree as the head it replaced: the check and a
                // command's pass on that head hold for it (a receipt is for
                // a tree), so neither runs again.
                Event::PushRebuilt {
                    replaced, commit, ..
                } => {
                    for held in [&mut facts.head, &mut facts.checked] {
                        if held.as_ref() == Some(replaced) {
                            *held = Some(commit.clone());
                        }
                    }
                    for passed in facts.commands.iter_mut().map(|pass| &mut pass.commit) {
                        if passed == replaced {
                            *passed = commit.clone();
                        }
                    }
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
                    facts.published(commit);
                    facts.clear_reviews();
                    facts.end_repeats();
                    facts.head_past_merges(commit);
                }
                Event::MergeSent { head, .. } => facts.merges_sent.push(head.clone()),
                // The newest one only: an earlier request at the same head
                // had no answer, and this is not its.
                Event::MergeAnswered { head, .. } => {
                    if let Some(at) = facts.merges_sent.iter().rposition(|sent| sent == head) {
                        facts.merges_sent.remove(at);
                    }
                }
                Event::MergeHeadMoving { .. } => facts.head_moving = true,
                // A new pushed head: checked, waited on and reviewed as any
                // other. What the move was for (a fix owed, a merge owed, an
                // open finding) stays due. A head not pushed yet stays the
                // head: its own push puts it on this one.
                Event::MergeHeadMoved { from, commit, .. } => {
                    facts.pushed = Some(commit.clone());
                    facts.published(commit);
                    facts.head_past_merges(commit);
                    if facts.head.as_ref() == Some(from) {
                        facts.head = Some(commit.clone());
                        facts.head_job = None;
                        facts.check_failed = None;
                        facts.checked = None;
                        facts.ci_passed = None;
                        if !facts.fix_unverified {
                            facts.clear_reviews();
                        }
                    }
                }
                Event::PrOpened { pr } => facts.pr = Some(*pr),
                Event::PrMarkedReady { .. } => {
                    facts.marked_ready = true;
                    facts.ready_retried = false;
                }
                Event::PrReadyRetry { .. } => facts.ready_retried = true,
                Event::CiPassed { commit } => {
                    facts.ci_passed = Some(commit.clone());
                    if facts.flake_no_runs.as_ref() == Some(commit) {
                        facts.flake_no_runs = None;
                    }
                    facts.ci_merged_failure = None;
                    facts.ci_failure = None;
                    facts.ci_fix_sent = false;
                    if facts.fix_owed == Some(ParkReason::CiFailed) {
                        facts.fix_owed = None;
                    }
                }
                Event::MainMerged { commit, carried } => {
                    if *carried && facts.checked == facts.head {
                        facts.checked = Some(commit.clone());
                    }
                    facts.main_merged_head = Some(commit.clone());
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
                Event::WorkflowCheckCarried { before, commit } => {
                    if facts.checked.as_ref() == Some(before) && facts.head.as_ref() == Some(commit) {
                        facts.checked = Some(commit.clone());
                    }
                }
                Event::MergeRepairStarted {
                    main,
                    files,
                    after_job,
                    failed,
                    check_failed,
                } => {
                    facts.settle_owed();
                    facts.merge_repair = Some(MergeRepair {
                        main: main.clone(),
                        files: files.clone(),
                        from: facts.head.clone(),
                        job: None,
                        after_job: *after_job,
                        failed: failed.clone(),
                        check_failed: check_failed.clone(),
                        rerooted: false,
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
                    // A repaired merge made for a CI failure counts as
                    // wait_ci's merge of main for it (t-1104). One that names
                    // no failure keeps the earlier record (t-1587).
                    match (&facts.pushed, &facts.merge_repair) {
                        (Some(pushed), Some(repair)) if !repair.failed.is_empty() => {
                            facts.ci_merged_failure =
                                Some((pushed.clone(), repair.failed.clone()));
                        }
                        _ => {}
                    }
                    if let Some(check_failed) = facts.merge_repair.as_ref()
                        .map(|repair| repair.check_failed.clone())
                        && !check_failed.is_empty()
                    {
                        facts.count_merged_check_failures(&check_failed);
                        facts.check_merged_failure = Some((commit.clone(), check_failed));
                    }
                    facts.merge_repair = None;
                    facts.merge_grant = true;
                    facts.repaired_merge = Some(MergeRepair {
                        main: main.clone(),
                        files: files.clone(),
                        from: None,
                        job: Some(*job),
                        after_job: None,
                        failed: Vec::new(),
                        check_failed: Vec::new(),
                        rerooted: false,
                    });
                    facts.repairs.push(Repaired {
                        main: main.clone(),
                        files: files.clone(),
                        commit: commit.clone(),
                        full: None,
                        skipped: None,
                        merge_commit: None,
                        follow_ups: Vec::new(),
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
                    skipped,
                    merge_commit,
                    follow_ups,
                    ..
                } => {
                    let mut conflict_repair = false;
                    if let Some(repair) = facts.repairs.last_mut()
                        && &repair.commit == commit
                    {
                        conflict_repair = true;
                        repair.full = *full;
                        repair.skipped = *skipped;
                        repair.merge_commit = merge_commit.clone();
                        repair.follow_ups = follow_ups.clone();
                    }
                    match full {
                        Some(_) => {
                            facts.clear_reviews();
                            facts.resolution.clear();
                            facts.repeat_due |= conflict_repair;
                        }
                        None => facts.resolution.push(MergeResolved {
                            commit: commit.clone(),
                            conflicted: conflicted.clone(),
                            differs: differs.clone(),
                            merge_commit: merge_commit.clone(),
                        }),
                    }
                }
                // A CI failure's merge: the lane's last build or fix answers
                // for the merged tree, with one repair of its own.
                Event::MainMergedBeforeRerun {
                    commit,
                    failed,
                    check_failed,
                    carried,
                } => {
                    if *carried && facts.checked == facts.head {
                        facts.checked = Some(commit.clone());
                    }
                    facts.ci_merged_failure = match (&facts.pushed, failed.is_empty()) {
                        (Some(pushed), false) => Some((pushed.clone(), failed.clone())),
                        _ => None,
                    };
                    // A local check's failure the merge was made for: the
                    // same failure on the merge is a repeat (t-1226).
                    facts.check_merged_failure = (!check_failed.is_empty())
                        .then(|| (commit.clone(), check_failed.clone()));
                    facts.count_merged_check_failures(check_failed);
                    // A pending repair whose merge, made again in a new
                    // worktree, no longer conflicts is over.
                    facts.merge_repair = None;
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
                    let kept = facts.check_failed.take().filter(|failure| {
                        !check_failed.is_empty() && facts.check_to_fix == Some(failure.job)
                    });
                    facts.check_failed = kept.map(|failure| CheckFailed {
                        commit: commit.clone(),
                        ..failure
                    });
                }
                Event::RerunRequested {
                    commit,
                    tests,
                    checks,
                    runs,
                } => {
                    // A later rerun on the same commit adds the runs that
                    // failed after the first was asked for.
                    // A rerun at the merge step undoes the green: the CI
                    // wait runs again, and files the flakes when it passes.
                    if facts.ci_passed.as_ref() == Some(commit) {
                        facts.ci_passed = None;
                    }
                    if facts.ci_failure.as_ref().map(|failure| &failure.commit) == Some(commit) {
                        facts.ci_failure = None;
                    }
                    // The rerun a `fix_ci` job's suspected flake asked for.
                    if facts.flake_asked.as_ref() == Some(commit) {
                        facts.flake_asked = None;
                    }
                    if facts.flake_owed.as_ref() == Some(commit) {
                        facts.flake_owed = None;
                        facts.flake_rerun = Some(commit.clone());
                    }
                    if facts.rerun.as_ref() != Some(commit) {
                        facts.rerun = Some(commit.clone());
                        facts.rerun_tests.clear();
                        facts.rerun_checks.clear();
                        facts.rerun_runs.clear();
                    }
                    for test in tests {
                        if !facts.rerun_tests.contains(test) {
                            facts.rerun_tests.push(test.clone());
                        }
                    }
                    for check in checks {
                        if !facts.rerun_checks.contains(check) {
                            facts.rerun_checks.push(check.clone());
                        }
                    }
                    for run in runs {
                        facts.rerun_runs.retain(|known| known.run != run.run);
                        facts.rerun_runs.push(*run);
                    }
                }
                // Yardd's own CI fix round: the fix runs next, with the
                // failed logs, as after a ruling on a `ci_failed` park.
                Event::CiFixSent {
                    commit,
                    checks,
                    tests,
                    no_log,
                    ..
                } => {
                    facts.fix_owed = Some(ParkReason::CiFailed);
                    facts.ci_fix_sent = true;
                    facts.ci_fix = Some(CiFix {
                        commit: commit.clone(),
                        checks: checks.clone(),
                        tests: tests.clone(),
                        no_log: no_log.clone(),
                    });
                }
                Event::Reviewed {
                    findings,
                    kind,
                    causes,
                    node,
                    commit,
                    job,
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
                    if node == SECOND_REVIEW {
                        facts.second_reviews.push(*job);
                    } else {
                        facts.last_first_review = facts.last_first_review.max(Some(*job));
                    }
                    if matches!(kind, ReviewKind::Code | ReviewKind::Behaviour) {
                        facts.reviewed_repeat(*kind, findings.is_empty());
                        facts.reviewed_nodes.push(node.to_string());
                        // A review begun before a placement does not answer it.
                        for placed in &mut facts.placed_reviews {
                            if placed.after.is_none_or(|after| *job > after) {
                                placed.read.push(node.to_string());
                            }
                        }
                    }
                    facts.raise(node, findings);
                    if facts.fix_unverified {
                        facts.beside.extend(findings.iter().copied());
                    }
                    facts.supersede(*kind, node, commit, findings);
                    facts.open_findings.extend(findings.iter().copied());
                }
                Event::CiFailed {
                    commit,
                    checks,
                    rerun_failed,
                    new,
                    jobs,
                    build_failed,
                    ..
                } => {
                    facts.flake_owed = None;
                    facts.flake_asked = None;
                    if facts.flake_no_runs.as_ref() == Some(commit) {
                        facts.flake_no_runs = None;
                    }
                    // A failure at the merge step undoes the green, as a
                    // rerun there does: the walk leaves `wait_ci` by `fail`.
                    if facts.ci_passed.as_ref() == Some(commit) {
                        facts.ci_passed = None;
                    }
                    facts.ci_failure = Some(CiFailure {
                        commit: commit.clone(),
                        checks: checks.clone(),
                        rerun_failed: *rerun_failed,
                        new: new.clone(),
                        jobs: jobs.clone(),
                        build_failed: build_failed.clone(),
                    });
                }
                // A suspected flake is a round: its failed jobs run once
                // more on the same head (ci-throughput.md, section 3).
                Event::FlakeSuspected { commit, .. } => {
                    facts.fix_ci_rounds += 1;
                    if facts.fix_owed == Some(ParkReason::CiFailed) {
                        facts.fix_owed = None;
                    }
                    facts.flake_owed = Some(commit.clone());
                }
                Event::FlakeRerunUnavailable { commit } => {
                    if facts.ci_failure.as_ref().map(|failure| &failure.commit) == Some(commit) {
                        facts.ci_failure = None;
                    }
                    if facts.flake_owed.as_ref() == Some(commit) {
                        facts.flake_owed = None;
                    }
                    facts.flake_no_runs = Some(commit.clone());
                }
                Event::FlakeRerunAsked {
                    commit,
                    declined,
                    requested,
                } => {
                    facts.flake_asked = (!declined).then(|| commit.clone());
                    facts.flake_asked_runs = requested.clone();
                }
                // A fix_ci job that ended blocked is a round too; the failure
                // stands, so the next pass after the park starts the next.
                Event::FixCiBlocked { .. } => {
                    facts.fix_ci_rounds += 1;
                }
                // A CI fix is no review round and sends no findings. One
                // that changes a head the reviews read is owed a scoped
                // verify, on the fix a review is already waiting to verify,
                // or on its own (t-1774).
                Event::Fixed {
                    job,
                    commit,
                    report,
                    node: Some(node),
                    ..
                } if node == FIX_CI_NODE => {
                    facts.fix_ci_rounds += 1;
                    facts.ci_merged_failure = None;
                    let failure = facts.ci_failure.take();
                    let waiting = facts.fix_unverified;
                    if let Some(before) = facts.head.clone()
                        && before != *commit
                        && (waiting || !facts.reviewed_nodes.is_empty())
                    {
                        if !waiting {
                            facts.fix_base = Some(before.clone());
                            facts.fix_report = report.clone();
                            facts.fix_findings.clear();
                            facts.fix_unclaimed.clear();
                            facts.fix_evidence_notes.clear();
                            facts.fix_claims.clear();
                            facts.unquoted.clear();
                            facts.ci_fix_verify = None;
                        }
                        let checks = failure
                            .map(|failure| [failure.checks, failure.new].concat())
                            .unwrap_or_default();
                        let verify = facts
                            .ci_fix_verify
                            .get_or_insert_with(|| CiFixVerify {
                                from: before,
                                alone: !waiting,
                                has_ci_fix: false,
                                fixes: Vec::new(),
                            });
                        verify.has_ci_fix = true;
                        verify.fixes.push((*job, checks));
                        facts.fix_unverified = true;
                    }
                    if facts.fix_owed == Some(ParkReason::CiFailed) {
                        facts.fix_owed = None;
                    }
                    facts.head = Some(commit.clone());
                    facts.answering = None;
                    facts.rerun_unchanged = false;
                    facts.repaired_merge = None;
                    facts.merge_grant = false;
                    facts.head_job = Some(JobKind::Fix);
                    facts.repaired = false;
                    facts.check_failed = None;
                    facts.command_fixes += 1;
                }
                Event::Fixed {
                    commit,
                    report,
                    findings,
                    unclaimed,
                    evidence_notes,
                    claims,
                    node,
                    ..
                } => {
                    // A CI fix sent no findings: on a fix still waiting on its
                    // verify, that verify judges both, from the first fix's
                    // base and with its findings and report.
                    let first = !(facts.fix_unverified && findings.is_empty());
                    // A group's failed check went to this fix too, unless
                    // main has all of it.
                    facts.fix_of_check(commit, false);
                    facts.beside.retain(|id| !findings.contains(id));
                    let before = facts.head.replace(commit.clone());
                    if !facts.fix_unverified {
                        facts.ci_fix_verify = None;
                    }
                    if first {
                        facts.fix_findings = findings.clone();
                        facts.fix_unclaimed = unclaimed.clone();
                        facts.fix_evidence_notes = evidence_notes.clone();
                        facts.fix_claims = claims.clone();
                        // A CI fix waiting on its verify keeps its base, so
                        // that verify still reads it.
                        if facts.ci_fix_verify.is_none() {
                            facts.fix_base = before;
                        }
                        facts.fix_report = report.clone();
                    }
                    if let Some(ci) = &mut facts.ci_fix_verify {
                        ci.alone = false;
                    }
                    facts.answering = None;
                    facts.rerun_unchanged = false;
                    // The fix a `workflow_edit` ruling started is no review
                    // round: no review asked for it (parks.md section 3b).
                    if facts.fix_owed != Some(ParkReason::WorkflowEdit) {
                        facts.fixes += 1;
                        facts.check_fixes = 0;
                    }
                    facts.fix_made_head();
                    // The first commit on record has none before it to diff
                    // from: no verify can judge it, and no review has read an
                    // earlier head, so the reviews read all of it (t-1696).
                    facts.fix_unverified = facts.fix_base.is_some();
                    // Only a fix of the placed node counts: a fix of
                    // another node still running at the placement says
                    // nothing of this one. A record naming no node is the
                    // default `fix`.
                    facts.fix_ended(node.as_deref());
                    facts.unquoted.clear();
                }
                // A check-only fix is no round. The verify reads what it
                // changed, with the fix before it when no verify has read
                // that one yet.
                Event::CheckFixed {
                    commit,
                    report,
                    node,
                    ..
                } => {
                    let moved = facts.head.as_ref() != Some(commit);
                    facts.fix_of_check(commit, true);
                    let before = facts.head.replace(commit.clone());
                    if moved && !facts.fix_unverified {
                        facts.fix_findings.clear();
                        facts.fix_unclaimed.clear();
                        facts.fix_evidence_notes.clear();
                        facts.fix_claims.clear();
                        facts.fix_base = before;
                        facts.fix_report = report.clone();
                        facts.fix_unverified = facts.fix_base.is_some();
                    }
                    facts.answering = None;
                    facts.rerun_unchanged = false;
                    facts.check_fixes += 1;
                    facts.fix_made_head();
                    facts.fix_ended(node.as_deref());
                }
                Event::FindingEvidence { job, finding, text } => {
                    facts.set_evidence(*finding, *job, text);
                }
                Event::FixEvidence { job, text } => {
                    facts.free_evidence = Some((*job, text.clone()));
                }
                Event::VerifyFindingsKept { findings, node, .. } => {
                    facts.raise(node.as_deref().unwrap_or("code_review"), findings);
                    facts.open_findings.extend(findings.iter().copied());
                }
                Event::Verified {
                    job,
                    open,
                    surveyor,
                    causes,
                    reading,
                    unquoted,
                    failed,
                    refused,
                    unsent,
                    node,
                    ..
                } => {
                    facts.raise(node.as_deref().unwrap_or("code_review"), open);
                    facts.verify_job = Some(*job);
                    facts.verify_reading = reading.clone();
                    for (id, cause) in causes {
                        facts.set_cause(*id, *cause);
                    }
                    // A verify that keeps a finding `environment` may omit
                    // the cause and its evidence, as its cause stands
                    // (review-rounds.md, section 1d): the command an
                    // earlier verify named stays for it, and fresh evidence
                    // replaces it. A finding no longer `environment` keeps
                    // none.
                    let mut kept = std::mem::take(&mut facts.verify_failed);
                    kept.retain(|(id, _)| {
                        !failed.iter().any(|(given, _)| given == id)
                            && facts
                                .causes
                                .iter()
                                .any(|(known, cause)| known == id && *cause == Cause::Environment)
                    });
                    kept.extend(failed.iter().cloned());
                    facts.verify_failed = kept;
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
                    let counted: Vec<FindingId> = facts
                        .open_findings
                        .iter()
                        .copied()
                        .filter(|id| {
                            !unquoted.contains(id) && !refused.contains(id) && !unsent.contains(id)
                        })
                        .filter(|id| !facts.beside.contains(id))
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
                            (*id, before + u32::from(counted.contains(id)))
                        })
                        .collect();
                    facts.verify_counted = counted;
                    facts.fix_unverified = !unquoted.is_empty();
                    // Once that verify has ended, they are open findings like
                    // any other.
                    if !facts.fix_unverified {
                        facts.beside.clear();
                    }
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
                // A role corrected the findings' cause: an `environment`
                // one put right no longer parks the fix (t-757).
                Event::FindingsCauseSet {
                    findings, cause, ..
                } => {
                    for finding in findings {
                        facts.set_cause(*finding, *cause);
                    }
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
                    facts.merges_over();
                }
                Event::CloseRequested { reason, by } => {
                    facts.close_reason.get_or_insert_with(|| reason.clone());
                    facts.closed_by = Some(by.clone());
                    close_parked = false;
                }
                Event::CloseSaved { .. } | Event::CloseSavedDeleted { .. } => {}
                // The split's close request moves the position; the size
                // backstop reads the record itself.
                Event::TicketSplit { .. } | Event::TicketWhole { .. } => {}
                Event::ResolutionNoted { .. } => facts.noted = true,
                Event::IssueClosed { .. } => facts.issue_closed = true,
                Event::WorktreeRemoved { .. } => facts.worktree_removed = true,
                Event::CheckWorktreeMade { .. } => {}
                // The host check reads these itself.
                Event::HostCheckLost { .. }
                | Event::HostCheckCompleted { .. }
                | Event::HostCheckFailed { .. } => {}
                Event::CheckWorktreeRemoved { host } => {
                    facts.check_worktrees_removed.push(host.clone());
                }
                Event::PrClosed { .. } => {
                    facts.pr_closed = true;
                    facts.merges_over();
                }
                Event::SaveUnused { .. } => facts.save_unused = true,
                Event::BranchDeleted { .. } => facts.branch_deleted = true,
                Event::AfterMerge { .. } => facts.finished = true,
                Event::RoundsAcknowledged { .. } => {
                    facts.acknowledged = true;
                    facts.acknowledged_fixes = Some(facts.fixes);
                }
                Event::JobRetried {
                    kind, commit, rule, ..
                } => facts.retried.push((*kind, commit.clone(), rule.clone())),
                Event::JobModelPicked { .. }
                | Event::JobStarted { .. }
                | Event::CheckStarted { .. }
                | Event::CheckSuperseded { .. }
                // The raise that follows, or the failed-check path, moves
                // the position (t-702).
                | Event::CheckFileSizeOnly { .. }
                // An overlap wait drops its merge; the conductor reads it
                // from the record (conductor-holes.md section 4).
                | Event::MergeOverlapWait { .. }
                | Event::MergeOverlapDone { .. }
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
                    facts.parked_unrecorded = facts.parked_unrecorded_of(report);
                    last_park = Some(report.reason);
                    if report.reason == ParkReason::PrClosed {
                        facts.merges_over();
                    }
                    park_step = Some(report.step);
                    // A fix a surveyor ruling started that parks before
                    // `fix.done` is still that ruling's fix: the retry keeps
                    // the section naming the park and the ruling.
                    if facts.fix_owed != Some(ParkReason::Surveyor) {
                        facts.answering = None;
                    }
                    facts.settle_owed();
                    facts.close_save_released = false;
                    close_parked = facts.close_reason.is_some()
                        && (report.step == Step::AfterMerge
                            || report.reason == ParkReason::Stopped);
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
                    // A plain reason is no decision the repair answers.
                    let ruling = &ruling.clone().filter(|r| crate::values::names_decision(r));
                    facts.member_parks.clear();
                    facts.ci_history_failures = None;
                    facts.lost.clear();
                    facts.token_lost.clear();
                    facts.ci_fix = None;
                    // A role named the CI job that proves the fix, or
                    // waived the proof (review-rounds.md, section 2c).
                    if let Some(job) = ci_job {
                        facts.ci_job = Some(job.clone());
                        // A host diagnosis cleared `proof_needed` because
                        // the host's check was the proof; a CI job in its
                        // place must be required again.
                        if facts.proof_host.take().is_some() {
                            facts.proof_needed = true;
                        }
                    }
                    if *waive_proof {
                        facts.proof_needed = false;
                        facts.proof_host = None;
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
                        // Only the findings that verify counted lose the
                        // count: one it did not (its cause was refused, or
                        // its quote missing) keeps what an earlier verify
                        // gave it.
                        let counted = std::mem::take(&mut facts.verify_counted);
                        facts.left_open.retain_mut(|(id, count)| {
                            if counted.contains(id) {
                                *count = count.saturating_sub(1);
                            }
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
                    let unrecorded = facts.parked_unrecorded.take();
                    let failure = match (facts.parked_failure.take(), ruling) {
                        // A ruling is never spent on a bare rerun: a check
                        // park with no recorded failure (a check that failed
                        // again after its repair) gives the repair its log
                        // (t-912).
                        (None, Some(_)) => unrecorded,
                        (failure, _) => failure,
                    };
                    let placed_over = facts.placed_over.take();
                    let step = park_step.take();
                    if step == Some(Step::Park) {
                        facts.park_releases += 1;
                    }
                    let check_park = step == Some(Step::Check)
                        && last_park == Some(ParkReason::JobFailed)
                        && failure.is_some();
                    facts.settle_owed();
                    facts.check_fixes = 0;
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
                        && (last_park == Some(ParkReason::JobFailed)
                            || (last_park == Some(ParkReason::HostFit)
                                && facts.failed_here(None)));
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
                            facts.check_failed = failure.map(CheckFailed::ruled);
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
                    // This ruling came after the placement, so it still
                    // starts the repair of the failure the placement dropped.
                    if let Some((failure, command)) = placed_over
                        && ruling.is_some()
                        && !recheck
                        && facts.check_failed.is_none()
                        && !facts.merge_owed
                    {
                        facts.check_failed = Some(failure.ruled());
                        facts.command_failed = command;
                        facts.answering = ruling.clone();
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
                | Event::CiFailedSeen { .. } => {}
                // A run cancelled for a red main's fix gives no verdict: its
                // requeue makes the next attempt (ci-throughput.md, section 6).
                Event::Other { name, payload } if name == super::super::CI_CANCELLED_RERUN => {
                    facts
                        .cancelled_reruns
                        .extend(serde_json::from_value::<crate::values::github::RunAttempt>(payload.clone()).ok());
                }
                Event::Other { name, payload } if name == super::super::CI_CANCELLED_FOR_FIX => {
                    if let Ok(run) = serde_json::from_value::<super::CancelledRun>(payload.clone()) {
                        facts.cancelled_runs.retain(|known| known.run != run.run);
                        facts.cancelled_runs.push(run);
                    }
                }
                // A confirmed refusal means the recorded attempt was never
                // cancelled. Do not remove a later cancellation of the run.
                Event::Other { name, payload }
                    if name == super::super::CI_REQUEUED
                        && payload["reason"] == "cancel refused" =>
                {
                    if let Ok(run) = serde_json::from_value::<super::CancelledRun>(payload.clone()) {
                        facts.cancelled_runs.retain(|known| *known != run);
                    }
                }
                // A role's hand mark naming the host the diagnosis chose and
                // the mark was refused for: the refusal is mended, and the
                // check on that host is the proof (D-823-11). A mark naming
                // another host leaves the refusal as it is.
                Event::Other { name, payload } => {
                    if name == crate::values::ticket::TICKET_MARKED {
                        let marked = payload.get("host").and_then(|host| host.as_str());
                        let diagnosed = match &facts.verdict {
                            Some(Diagnosis::Confirmed {
                                local: false,
                                host: Some(host),
                                ..
                            }) => Some(host.as_str()),
                            _ => None,
                        };
                        if facts.host_refused.is_some() && marked.is_some() && marked == diagnosed {
                            facts.host_refused = None;
                            facts.proof_host = marked.map(str::to_string);
                            facts.proof_needed = false;
                        }
                    }
                }
                // Counted in `node_runs` above; the build and the verify read the plan.
                Event::Planned { plan, .. } => facts.plan = Some(plan.clone()),
                Event::Unknown => {}
            }
        // The losses count in a row on one head: a new head, or a check
        // that ran to a result of its own, ends the streak.
        if facts.head != head
            || matches!(
                event,
                Event::Checked { .. }
                    | Event::CheckRerunPassed { .. }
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
            Event::Checked { commit, .. } | Event::CheckRerunPassed { commit, .. }
                if Some(commit) == facts.head.as_ref() =>
            {
                facts.check_results.push(true);
            }
            Event::CheckFailed { commit, .. } if Some(commit) == facts.head.as_ref() => {
                facts.check_results.push(false);
            }
            // The host check's failure is the check's result on the head:
            // the local pass before it must not carry the walk past it.
            Event::HostCheckFailed { commit, .. } if Some(commit) == facts.head.as_ref() => {
                facts.check_results = vec![false];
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
        facts.repeated = repeated;
        facts.same_head_checks = same_head;
        self.continuation = Continuation {
            last_park,
            park_step,
            close_parked,
        };
    }
}

/// Whether `event` repeats `last` for `limits.no_progress`: the same event,
/// or a `fix.done` with the same head and the same claims as the one before,
/// whatever its job and round (t-803).
fn no_progress(last: &Event, event: &Event) -> bool {
    match (last, event) {
        (
            Event::Fixed {
                commit: last_commit,
                claims: last_claims,
                ..
            },
            Event::Fixed { commit, claims, .. },
        ) => {
            let sorted = |claims: &[(FindingId, String)]| {
                let mut claims = claims.to_vec();
                claims.sort();
                claims
            };
            last_commit == commit && sorted(last_claims) == sorted(claims)
        }
        _ => last == event,
    }
}
