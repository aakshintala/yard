//! The diagnosis's test, committed by itself before the build, so a bug
//! branch's first commit fails without the fix (review-rounds.md, 2e).

use super::*;
use crate::ports::git::PatchCommit;

impl Conductor<'_> {
    /// Commit the confirmed diagnosis's `test_patch` when the branch does
    /// not hold it, and park when it does not apply: no build starts without
    /// the test. The commit is then saved to the wip ref, so a build on
    /// another host starts from it. Call only with no build job unfinished
    /// in the worktree.
    #[inline(never)]
    pub(super) fn commit_diagnosis_test(
        &self,
        at: StepRun<'_>,
        worktree: &Worktree,
    ) -> Result<(), Halt> {
        let Some(Diagnosis::Confirmed {
            test_patch: Some(patch),
            ..
        }) = &at.facts.verdict
        else {
            return Ok(());
        };
        let message = format!("Test for {}: fails until the fix", at.ticket.id);
        match self.git.commit_patch(worktree, patch, &message)? {
            PatchCommit::Committed(_) => Ok(self.save_test_commit(at.ticket.id)?),
            // A pass that died after the commit has not saved it.
            PatchCommit::AlreadyIn if self.test_commit_unsaved(at.ticket.id, worktree)? => {
                Ok(self.save_test_commit(at.ticket.id)?)
            }
            PatchCommit::AlreadyIn => Ok(()),
            PatchCommit::DoesNotApply(why) => Err(Halt::Park(ParkReport {
                step: at.step,
                reason: ParkReason::JobFailed,
                seen: format!("the diagnosis's test does not apply to the branch: {why}"),
                logs: Vec::new(),
            })),
        }
    }

    /// Save the head to the wip ref, recorded after the last job that could
    /// leave work, as a move of the ticket reads it. A failed save is
    /// recorded and stops nothing: `diagnose.done` holds the patch, so a
    /// host without the commit makes it again.
    fn save_test_commit(&self, ticket: TicketId) -> Result<(), ConductorError> {
        let last = self
            .store
            .jobs(ticket)?
            .into_iter()
            .rev()
            .find(|job| job.state.is_some() && !job.never_started() && !is_reviewer(job.kind));
        match last {
            Some(job) => self.save_wip_now(ticket, job.id),
            None => Ok(()),
        }
    }

    /// Whether the newest save lacks the branch's head. A save that failed
    /// is not tried again here: the build's own save follows, and equal
    /// `wip.failed` events in a row would park `no_progress`.
    fn test_commit_unsaved(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
    ) -> Result<bool, ConductorError> {
        let events = self.store.events(ticket)?;
        let newest = events
            .iter()
            .rev()
            .find(|event| event.name == WIP_SAVED || event.name == WIP_FAILED);
        let Some(newest) = newest else {
            return Ok(true);
        };
        if newest.name == WIP_FAILED {
            return Ok(false);
        }
        let Some(saved) = newest.payload["commit"].as_str() else {
            return Ok(true);
        };
        let head = self.git.current_head(worktree)?;
        // A saved commit git cannot find here is no save of this head.
        let held = self
            .git
            .is_ancestor(worktree, &head, &CommitSha(saved.to_string()));
        Ok(!held.unwrap_or(false))
    }
}
