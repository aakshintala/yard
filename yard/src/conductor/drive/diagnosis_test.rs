//! The diagnosis's test, committed by itself before the build, so a bug
//! branch's first commit fails without the fix (review-rounds.md, 2e).

use super::*;
use crate::ports::git::PatchCommit;

impl Conductor<'_> {
    /// Commit the confirmed diagnosis's `test_patch` when the branch does
    /// not hold it, and park when it does not apply: no build starts without
    /// the test. Call only with no build job unfinished in the worktree.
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
            PatchCommit::Committed(_) | PatchCommit::AlreadyIn => Ok(()),
            PatchCommit::DoesNotApply(why) => Err(Halt::Park(ParkReport {
                step: at.step,
                reason: ParkReason::JobFailed,
                seen: format!("the diagnosis's test does not apply to the branch: {why}"),
                logs: Vec::new(),
            })),
        }
    }
}
