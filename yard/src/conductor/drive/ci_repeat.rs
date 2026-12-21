//! A CI failure that repeats the last head's (t-1104;
//! `docs/design/pipeline.md`, "wait_ci"): wait_ci merges main and reruns at
//! most once per failure, so a head made by that merge that fails again on
//! one of the same tests, or the same check where no test is named, goes to
//! the fix with no second merge of main and no rerun.
//!
//! Holds: what failed in CI on a head, as wait_ci's merge records it, and
//! whether a failure is a repeat of the one merged onto.
//!
//! Edit it for: What counts as the same failure.

use super::*;
use crate::ports::github::{FailedTestPattern, log_failed_tests};

impl Conductor<'_> {
    /// What failed in CI on the pushed head: each test a failed check's log
    /// names, and `job:<check>` for a failed check whose log names none or
    /// could not be had. Empty with no failed check. With `only`, just the
    /// failed checks of those names.
    pub(super) fn ci_failures(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
        only: Option<&[String]>,
    ) -> Result<Vec<String>, Halt> {
        let failed: Vec<&Check> = match pr {
            Some(PrRead::Ready(snapshot)) => snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Failed)
                .filter(|check| only.is_none_or(|names| names.contains(&check.name)))
                .collect(),
            _ => Vec::new(),
        };
        if failed.is_empty() {
            return Ok(Vec::new());
        }
        let commit = need(&facts.pushed, "a pushed commit")?;
        let pattern = self
            .settings()
            .failed_test_pattern()
            .as_ref()
            .and_then(|patterns| patterns.compile().ok());
        // A log GitHub cannot give now is no proof that the failure names
        // no test: the pass stops and asks again (an `Err` is a retry).
        let logs = match failed.iter().any(|check| check.run.is_some()) {
            true => self
                .github
                .for_ticket(ticket.id)
                .failed_logs(&ticket.repo, commit)?,
            false => Vec::new(),
        };
        Ok(failure_ids(&failed, &logs, pattern.as_ref()))
    }
}

/// The identities of `failed`'s failures: each test the logs of a failed
/// check's job name, each stale quarantine entry they name
/// (`verdict::stale_quarantine_entries`), and `job:<workflow>/<job>` for a check whose job's log
/// names none (`job:<job>` where no log says its workflow). A log belongs to
/// a check by its job's name and, where both give a run, by its run, so two
/// workflows' jobs of one name stay two failures.
fn failure_ids(
    failed: &[&Check],
    logs: &[FailedLog],
    pattern: Option<&FailedTestPattern>,
) -> Vec<String> {
    let mut failures: Vec<String> = Vec::new();
    for check in failed {
        let mut named = false;
        let mut workflow = "";
        for FailedLog {
            run,
            workflow: from,
            job,
            log,
        } in logs
        {
            let same_run = *run == 0 || check.run.is_none_or(|at| at.run == *run);
            if *job != check.name || !same_run {
                continue;
            }
            workflow = from;
            // A stale quarantine entry is the failure, by its file (t-1252).
            let stale = crate::conductor::verdict::stale_quarantine_entries(log);
            for test in stale.into_iter().chain(log_failed_tests(pattern, log)) {
                named = true;
                if !failures.contains(&test) {
                    failures.push(test);
                }
            }
        }
        let job = match workflow {
            "" => format!("job:{}", check.name),
            workflow => format!("job:{workflow}/{}", check.name),
        };
        if !named && !failures.contains(&job) {
            failures.push(job);
        }
    }
    failures
}

/// The failures of `now`, on the pushed head, that also failed on the head
/// wait_ci last merged main onto, with that head. A relocation back to that
/// original head does not undo the merge attempt or permit another one.
pub(super) fn repeated<'a>(
    facts: &'a Facts,
    now: &[String],
) -> Option<(&'a CommitSha, Vec<String>)> {
    let (before, failed) = facts.ci_merged_failure.as_ref()?;
    let both: Vec<String> = now
        .iter()
        .filter(|failure| failed.contains(failure))
        .cloned()
        .collect();
    (!both.is_empty()).then_some((before, both))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::github::RunAttempt;

    #[test]
    fn a_failure_is_not_merged_twice_after_a_reroot_loses_the_first_merge() {
        let before = CommitSha("old".into());
        let facts = Facts {
            pushed: Some(before.clone()),
            ci_merged_failure: Some((before, vec!["worker::test".into()])),
            ..Facts::default()
        };
        assert!(
            repeated(&facts, &["worker::test".into()]).is_some(),
            "the same failure must not trigger a second merge after a reroot"
        );
    }

    fn failed_check(name: &str, run: i64) -> Check {
        Check {
            name: name.to_string(),
            state: CheckState::Failed,
            run: Some(RunAttempt { run, attempt: 1 }),
            queued: false,
            platform: None,
            conclusion: CheckState::Failed.conclusion(),
        }
    }

    fn log(run: i64, workflow: &str, job: &str, log: &str) -> FailedLog {
        FailedLog {
            run,
            workflow: workflow.to_string(),
            job: job.to_string(),
            log: log.to_string(),
        }
    }

    /// A failure naming no test is the same failure on the same
    /// workflow's job, and a new one on another workflow's job of that name.
    #[test]
    fn a_failure_naming_no_test_is_the_workflow_s_job_and_two_workflows_stay_two() {
        let build = failed_check("build", 1);
        let first = failure_ids(&[&build], &[log(1, "A", "build", "error")], None);
        assert_eq!(first, ["job:A/build"]);
        let again = failure_ids(
            &[&failed_check("build", 5)],
            &[log(5, "A", "build", "")],
            None,
        );
        assert_eq!(again, first, "the same workflow's job repeats");
        let other = failure_ids(
            &[&failed_check("build", 6)],
            &[log(6, "B", "build", "")],
            None,
        );
        assert_eq!(other, ["job:B/build"]);
        assert_ne!(other, first, "another workflow's job is a new failure");
    }

    /// Two failed checks of one name in two workflows each read their own
    /// run's log.
    #[test]
    fn a_log_belongs_to_the_check_of_its_run() {
        let a = failed_check("test", 1);
        let b = failed_check("test", 2);
        let logs = [
            log(1, "A", "test", "test a::one ... FAILED"),
            log(2, "B", "test", "no test line"),
        ];
        assert_eq!(
            failure_ids(&[&a, &b], &logs, None),
            ["a::one", "job:B/test"]
        );
    }

    /// A job that failed only on a stale quarantine entry names the entry,
    /// not `job:<workflow>/<job>` (t-1252).
    #[test]
    fn a_stale_quarantine_entry_is_the_failure_of_its_job() {
        let app = failed_check("app", 3);
        let line = "quarantine-skips: error: scripts/quarantine/app/ui::x names no test \
                    in the app workspace; rename it to the test's new full name or delete it";
        assert_eq!(
            failure_ids(&[&app], &[log(3, "app", "app", line)], None),
            ["stale quarantine entry scripts/quarantine/app/ui::x"]
        );
    }
}
