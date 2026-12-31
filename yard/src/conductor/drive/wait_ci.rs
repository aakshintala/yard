//! Recording a passed CI head and the tests that passed only on its rerun.

use super::*;
use crate::conductor::verdict::CI_CONTEXT;
use crate::values::github::CheckState;

impl Conductor<'_> {
    // The position runs wait-CI only after the PR read shows it passing.
    pub(super) fn wait_ci_step(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<(), Halt> {
        // A merge of main that a pass made and died before recording
        // is not in the commit CI ran on: it is recorded first, and
        // the check, push and CI wait run on it.
        let worktree = need(&facts.worktree, "a worktree")?;
        if self.unrecorded_head(ticket.id, worktree, need(&facts.head, "a commit")?)? {
            return Ok(());
        }
        let commit = need(&facts.pushed, "a pushed commit")?.clone();
        let checks: Vec<String> = match pr {
            Some(PrRead::Ready(snapshot)) if snapshot.head == commit => snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Passed && check.name != CI_CONTEXT)
                .map(|check| check.name.clone())
                .collect(),
            _ => Vec::new(),
        };
        // A pass that died after GitHub accepted a rerun and before
        // `wait_ci.rerun` left green checks and no rerun in the
        // record. `GitHub::past_reruns` only reads: any run already past
        // its first attempt is the rerun of a pass that died, so it
        // is recorded now and the pass after it takes the
        // passed-on-rerun path. A failed run nobody reran is not one.
        if facts.rerun.as_ref() != Some(&commit) {
            let github = self.code_host.for_ticket(ticket.id);
            let Reruns { runs, tests } = github.past_reruns(&ticket.repo, &commit)?;
            if !runs.is_empty() {
                let event = Event::RerunRequested {
                    commit,
                    tests,
                    checks: Vec::new(),
                    runs,
                };
                self.append(ticket.id, &event)?;
                return Ok(());
            }
        }
        if facts.rerun.as_ref() == Some(&commit) {
            let tests = self.rerun_passed_tests(ticket, &commit, &facts.rerun_tests)?;
            // With no names at all, retain the old fail policy: CI
            // itself passed only on a rerun. When all named tests are
            // still failing under a verdict, none is a flake.
            let all_still_failed = !facts.rerun_tests.is_empty() && tests.is_empty();
            if !all_still_failed
                && self.settings().flake() == FlakePolicy::Fail
                && !self.only_cancelled(ticket, &commit)?
            {
                let failed = match facts.rerun_checks.is_empty() {
                    true => tests.clone(),
                    false => facts.rerun_checks.clone(),
                };
                self.ci_end(ticket, facts, pr, failed, Vec::new())?;
                return self.rerun_pass_parks(ticket, facts, commit, &tests);
            }
            if !tests.is_empty() {
                let passed = Event::CiPassed {
                    commit: commit.clone(),
                    checks,
                };
                self.flakes_seen(ticket, &commit, &tests, Seen::Ci, Some(passed))?;
                self.ci_end(ticket, facts, pr, Vec::new(), Vec::new())?;
                return Ok(());
            }
        }
        self.append(ticket.id, &Event::CiPassed { commit, checks })?;
        self.ci_end(ticket, facts, pr, Vec::new(), Vec::new())?;
        Ok(())
    }
}
