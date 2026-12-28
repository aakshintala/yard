//! A branch's own repeated failure (D-1520-1; `docs/design/move.md`, section
//! 4a): which of a head's new failures are noted on a closed flake ticket
//! instead of reopening it.
//!
//! Holds: `excepted_failures`: the tests in the verdict's `new` list that
//! failed at least twice, on a branch that holds the merged fix, while main
//! passes them.
//!
//! Edit it for: When a failed test leaves its closed flake ticket closed.

use super::*;
use crate::conductor::verdict::{self as ci, TestId};
use crate::ports::github::CommitRun;
use crate::store::VERDICT_POSTED;

impl Conductor<'_> {
    /// The tests of `commit`'s verdict whose failure reopens no closed flake
    /// ticket. Each is in `new`, failed twice (on a rerun of `commit`, or on
    /// the head main was merged into), its ticket's merged fix is in `commit`
    /// (not in `lacks`), and main's latest finished run passes it. Anything
    /// that cannot be read leaves the test out, so it reopens.
    pub(super) fn excepted_failures(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        commit: &CommitSha,
        lacks: &[String],
    ) -> Result<Vec<String>, ConductorError> {
        let Some(posted) = self.last_verdict(ticket.id, commit)? else {
            return Ok(Vec::new());
        };
        // Every entry of one test name must qualify: a ticket tracks the
        // name, whichever job ran it.
        let mut tests: Vec<(&str, Vec<Option<&TestId>>)> = Vec::new();
        for entry in &posted.new {
            let name = crate::conductor::test_identity(entry);
            let full = entry.strip_suffix(ci::FIXES_MAIN_TARGET).unwrap_or(entry);
            let id = posted
                .failures
                .tests
                .iter()
                .chain(&posted.failures.flaky)
                .find(|test| test.to_string() == full);
            match tests.iter_mut().find(|(known, _)| *known == name) {
                Some((_, ids)) => ids.push(id),
                None => tests.push((name, vec![id])),
            }
        }
        let mut excepted = Vec::new();
        for (name, ids) in tests {
            let Some(ids) = ids.into_iter().collect::<Option<Vec<_>>>() else {
                continue;
            };
            if lacks.iter().any(|test| test == name)
                || self.store.merged_fix(&ticket.repo, name)?.is_none()
            {
                continue;
            }
            let mut twice = true;
            for id in &ids {
                twice &= self.failed_before(ticket.id, facts, &posted, id)?;
            }
            if twice && ids.iter().all(|id| self.main_passes(ticket, &posted, id)) {
                excepted.push(name.to_string());
            }
        }
        Ok(excepted)
    }

    /// Whether `test` failed before `posted` too: on the same head, in an
    /// earlier attempt of a run that fails it in `posted` (a new attempt of
    /// another run is no rerun of the test), or on the head that main was
    /// merged into to make this one. The failed tests of that head are read
    /// from its verdict, not from `facts.ci_merged_failure`, which names a
    /// job where no log names a test.
    fn failed_before(
        &self,
        ticket: TicketId,
        facts: &Facts,
        posted: &Posted,
        test: &TestId,
    ) -> Result<bool, ConductorError> {
        let merged_onto = facts.ci_merged_failure.as_ref().map(|(head, _)| &head.0);
        Ok(self
            .store
            .events(ticket)?
            .iter()
            .filter(|event| event.name == VERDICT_POSTED)
            .filter_map(|event| serde_json::from_value::<Posted>(event.payload.clone()).ok())
            .any(|earlier| {
                if earlier.head == posted.head {
                    return failing_runs(posted, test).any(|(run, attempt)| {
                        failing_runs(&earlier, test)
                            .any(|(before, first)| before == run && first < attempt)
                    });
                }
                merged_onto == Some(&earlier.head) && real_failure(&earlier, test)
            }))
    }

    /// Whether main's decided head, the one `posted` was judged against, ran
    /// `test` and passed it: each of its runs of the test's job has a report
    /// that names the test as passed. A job that succeeded is no proof, as it
    /// may not have run the test. `false` when that is not known.
    fn main_passes(&self, ticket: &Ticket, posted: &Posted, test: &TestId) -> bool {
        let (Some(main), Some(gate)) = (&posted.main_commit, self.settings().ci_verdict()) else {
            return false;
        };
        let Some(test_job) = gate.test_jobs.iter().find(|known| known.job == test.job) else {
            return false;
        };
        if posted.main_failing.contains(test) {
            return false;
        }
        let github = self.code_host.for_ticket(ticket.id);
        let Ok(runs) = github.commit_runs(&ticket.repo, main) else {
            return false;
        };
        let runs: Vec<CommitRun> = runs.into_iter().filter(|run| run.event == "push").collect();
        let mut keys: Vec<(i64, u32)> = runs
            .iter()
            .map(|run| (run.run.run, run.run.attempt))
            .collect();
        keys.sort();
        // A run since that verdict: what main does now is not known.
        if keys != posted.main_runs {
            return false;
        }
        let mut passed = false;
        for run in runs.iter().filter(|run| run.workflow == test.workflow) {
            let Ok(jobs) = github.run_jobs(&ticket.repo, run.run) else {
                return false;
            };
            if !jobs.iter().any(|job| job.name == test.job) {
                continue;
            }
            let Ok(Some(files)) = github.run_artifact(&ticket.repo, run.run, &test_job.artifact)
            else {
                return false;
            };
            let named = ci::read_report(&files).is_ok_and(|report| {
                report.cases.iter().any(|(binary, case, outcome)| {
                    *binary == test.binary && *case == test.test && *outcome == ci::Outcome::Passed
                })
            });
            if !named {
                return false;
            }
            passed = true;
        }
        passed
    }
}

/// A test failure attributable to the test rather than its build.
fn real_failure(posted: &Posted, test: &TestId) -> bool {
    !posted.failures.build_failed.contains(test)
        && posted
            .failures
            .tests
            .iter()
            .chain(&posted.failures.flaky)
            .any(|failed| failed == test)
}

/// The runs, each `(run, attempt)`, that failed `test` in `posted`.
fn failing_runs<'a>(posted: &'a Posted, test: &'a TestId) -> impl Iterator<Item = (i64, u32)> + 'a {
    posted
        .failed_in
        .iter()
        .filter(move |(_, _, tests)| tests.contains(test))
        .map(|(run, attempt, _)| (*run, *attempt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_failure_is_not_an_earlier_test_failure() {
        let test = TestId {
            workflow: "ci".into(),
            job: "test".into(),
            binary: "bin".into(),
            test: "widget".into(),
        };
        let mut posted = Posted::default();
        posted.failures.tests.push(test.clone());
        assert!(real_failure(&posted, &test));
        posted.failures.build_failed.push(test.clone());
        assert!(!real_failure(&posted, &test));
    }
}
