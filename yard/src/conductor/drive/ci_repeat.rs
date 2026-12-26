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

/// Failed names, fix-first names, and names caused by a failed build.
type CiFailures = (Vec<String>, Vec<String>, Vec<String>);

impl Conductor<'_> {
    /// What failed in CI on the pushed head: each test a failed check's log
    /// names, and `job:<check>` for a failed check whose log names none or
    /// could not be had. Empty with no failed check. With `only`, just the
    /// failed checks of those names. The second list is those of them that
    /// `fix_first_pattern` names (t-1770). With that key set, a failed job
    /// of a run still going whose log matches, or cannot be read yet (the
    /// job may not be listed or finished), ends the pass in a wait for the
    /// run (t-2105).
    pub(super) fn ci_failures(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
        only: Option<&[String]>,
    ) -> Result<CiFailures, Halt> {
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
            return Ok(Default::default());
        }
        let commit = need(&facts.pushed, "a pushed commit")?;
        let pattern = self
            .settings()
            .failed_test_pattern()
            .as_ref()
            .and_then(|patterns| patterns.compile().ok());
        // A log GitHub cannot give now is no proof that the failure names
        // no test: the pass stops and asks again (an `Err` is a retry).
        let fix_first = self.fix_first();
        let github = self.code_host.for_ticket(ticket.id);
        let logs = match (failed.iter().any(|check| check.run.is_some()), &fix_first) {
            (false, _) => Vec::new(),
            (true, None) => github.ended_failed_logs(&ticket.repo, commit)?,
            (true, Some(pattern)) => {
                // Asked before the logs: a run ended by now has every
                // failed job in the read that follows.
                let runs: Vec<_> = failed.iter().filter_map(|check| check.run).collect();
                let ended = github.ended_runs(&ticket.repo, commit, &runs)?;
                let mut logs = github.failed_logs(&ticket.repo, commit)?;
                // A job not listed, or not finished, in a run still going
                // has a log nobody has read.
                let unread = failed.iter().any(|check| {
                    check.run.is_some_and(|run| !ended.contains(&run))
                        && !logs.iter().any(|log| is_log_of(log, check))
                });
                if unread || logs.iter().any(|log| holds_the_wait(pattern, &failed, log)) {
                    return Err(Halt::Wait(Step::WaitCi, Wait::FailedRunNotDone));
                }
                // Read, with no match: what failed is named as before the
                // run ends.
                logs.retain(|log| !log.run_unfinished);
                logs
            }
        };
        let verdict = if self.settings().ci_verdict().is_some()
            && failed
                .iter()
                .any(|check| check.name == "yard/ci" && check.run.is_none())
        {
            self.last_verdict(ticket.id, commit)?
        } else {
            None
        };
        let named = fix_first_names(
            fix_first.as_ref(),
            logs.iter()
                .filter(|log| failed.iter().any(|check| is_log_of(log, check))),
        );
        let failures = failure_ids(
            &failed,
            &logs,
            pattern.as_ref(),
            fix_first.as_ref(),
            verdict.as_ref(),
        );
        let mut build_failed = build_failed_names(&failed, &logs, pattern.as_ref());
        if let Some(verdict) = &verdict {
            for test in &verdict.failures.build_failed {
                if !build_failed.contains(&test.test) {
                    build_failed.push(test.test.clone());
                }
            }
        }
        Ok((failures, named, build_failed))
    }

    /// The names of the failed checks on the pushed head whose log
    /// `fix_first_pattern` matches.
    pub(super) fn fix_first_checks(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<Vec<String>, Halt> {
        let (Some(fix_first), Some(PrRead::Ready(snapshot))) = (self.fix_first(), pr) else {
            return Ok(Vec::new());
        };
        let logs = self
            .code_host
            .for_ticket(ticket.id)
            .ended_failed_logs(&ticket.repo, need(&facts.pushed, "a pushed commit")?)?;
        Ok(snapshot
            .checks
            .iter()
            .filter(|check| check.state == CheckState::Failed)
            .filter(|check| {
                let own = logs.iter().filter(|log| is_log_of(log, check));
                !fix_first_names(Some(&fix_first), own).is_empty()
            })
            .map(|check| check.name.clone())
            .collect())
    }

    /// The repo's `fix_first_pattern`, compiled; load has checked it.
    pub(super) fn fix_first(&self) -> Option<FailedTestPattern> {
        self.settings()
            .fix_first_pattern()?
            .compile_for("fix_first_pattern")
            .ok()
    }
}

/// Whether `log`, of a failed Actions check's job in a run still going,
/// keeps wait_ci waiting for that run: it matches `fix_first`, so the fix is
/// to be told every match of the run, or it cannot be read yet, so nothing
/// shows that a merge or rerun can help.
fn holds_the_wait(fix_first: &FailedTestPattern, failed: &[&Check], log: &FailedLog) -> bool {
    log.run_unfinished
        && failed
            .iter()
            .any(|check| check.run.is_some() && is_log_of(log, check))
        && (log.log.trim().is_empty() || !fix_first_names(Some(fix_first), [log]).is_empty())
}

/// Test names from failed checks whose logs explicitly report a build failure.
fn build_failed_names(
    failed: &[&Check],
    logs: &[FailedLog],
    pattern: Option<&FailedTestPattern>,
) -> Vec<String> {
    let mut names = Vec::new();
    for log in logs
        .iter()
        .filter(|log| failed.iter().any(|check| is_log_of(log, check)))
    {
        if crate::ports::job_runner::test_report::build_failed_output(&log.log) {
            for name in log_failed_tests(pattern, &log.log) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names
}

/// Each name `fix_first` gives in `logs`, once, in the order met. Empty with
/// no pattern.
pub(super) fn fix_first_names<'a>(
    fix_first: Option<&FailedTestPattern>,
    logs: impl IntoIterator<Item = &'a FailedLog>,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let Some(fix_first) = fix_first else {
        return names;
    };
    for FailedLog { log, .. } in logs {
        for name in log_failed_tests(Some(fix_first), log) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Whether `log` is `check`'s: by its job's name and, where both give a run,
/// by its run.
fn is_log_of(log: &FailedLog, check: &Check) -> bool {
    log.job == check.name && (log.run == 0 || check.run.is_none_or(|at| at.run == log.run))
}

/// The identities of `failed`'s failures: each test the logs of a failed
/// check's job name, each stale quarantine entry they name
/// (`verdict::stale_quarantine_entries`), each name `fix_first` gives them,
/// and `job:<workflow>/<job>` for a check whose job's log names none
/// (`job:<job>` where no log says its workflow). A log belongs to a check by
/// [`is_log_of`], so two workflows' jobs of one name stay two failures.
fn failure_ids(
    failed: &[&Check],
    logs: &[FailedLog],
    pattern: Option<&FailedTestPattern>,
    fix_first: Option<&FailedTestPattern>,
    verdict: Option<&Posted>,
) -> Vec<String> {
    let mut failures: Vec<String> = Vec::new();
    for check in failed {
        if check.name == "yard/ci"
            && check.run.is_none()
            && let Some(verdict) = verdict
        {
            for entry in &verdict.new {
                let test = verdict
                    .failures
                    .tests
                    .iter()
                    .chain(&verdict.failures.flaky)
                    .find(|test| {
                        entry
                            .strip_suffix(crate::conductor::verdict::FIXES_MAIN_TARGET)
                            .unwrap_or(entry)
                            == test.to_string()
                    });
                let id = if let Some(test) = test {
                    test.test.clone()
                } else if crate::conductor::verdict::is_stale_quarantine(entry) {
                    entry.clone()
                } else {
                    let job = [
                        " ended ",
                        " uploaded no ",
                        ": binary ",
                        ": ",
                        " failed with ",
                    ]
                    .iter()
                    .find_map(|separator| entry.split_once(separator).map(|(job, _)| job))
                    .unwrap_or(entry);
                    if job.contains('/') {
                        format!("job:{job}")
                    } else {
                        continue;
                    }
                };
                if !failures.contains(&id) {
                    failures.push(id);
                }
            }
            if !failures.is_empty() {
                continue;
            }
        }
        let mut named = false;
        let mut workflow = "";
        for found in logs.iter().filter(|found| is_log_of(found, check)) {
            workflow = &found.workflow;
            // A stale quarantine entry is the failure, by its file (t-1252).
            let stale = crate::conductor::verdict::stale_quarantine_entries(&found.log);
            let tests = log_failed_tests(pattern, &found.log);
            let only_fix = fix_first_names(fix_first, [found]);
            for test in stale.into_iter().chain(tests).chain(only_fix) {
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
    fn laid_over_verdict_failure_repeats_the_named_test() {
        // A stale PR read left the real check pending, so lay_over added this
        // run-less failure even though the verdict named worker::test.
        let mut check = failed_check("yard/ci", 1);
        check.run = None;
        let test = crate::conductor::verdict::TestId {
            workflow: "yard".into(),
            job: "check".into(),
            binary: "yard".into(),
            test: "worker::test".into(),
        };
        let verdict = Posted {
            new: vec![test.to_string()],
            failures: crate::conductor::verdict::Failures {
                tests: vec![test],
                ..Default::default()
            },
            ..Default::default()
        };
        let failures = failure_ids(&[&check], &[], None, None, Some(&verdict));
        let facts = Facts {
            ci_merged_failure: Some((CommitSha("old".into()), vec!["worker::test".into()])),
            ..Facts::default()
        };
        assert!(
            repeated(&facts, &failures).is_some(),
            "the verdict's named failure should repeat, got {failures:?}"
        );
    }

    #[test]
    fn laid_over_verdict_records_tests_jobs_and_empty_fallback() {
        let mut check = failed_check("yard/ci", 1);
        check.run = None;
        let test = crate::conductor::verdict::TestId {
            workflow: "yard".into(),
            job: "check".into(),
            binary: "yard".into(),
            test: "worker::test".into(),
        };
        let verdict = Posted {
            new: vec![test.to_string(), "yard/lint ended failure".into()],
            failures: crate::conductor::verdict::Failures {
                tests: vec![test],
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            failure_ids(&[&check], &[], None, None, Some(&verdict)),
            ["worker::test", "job:yard/lint"]
        );
        assert_eq!(
            failure_ids(&[&check], &[], None, None, Some(&Posted::default())),
            ["job:yard/ci"]
        );
    }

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

    #[test]
    fn a_repaired_merge_failure_naming_another_test_is_not_a_repeat() {
        // The record a conflict repair kept (t-1587): the same test repeats,
        // another test is a new failure and gets its merge of main and rerun.
        let before = CommitSha("old".into());
        let facts = Facts {
            pushed: Some(before.clone()),
            ci_merged_failure: Some((before, vec!["worker::test".into()])),
            ..Facts::default()
        };
        assert!(repeated(&facts, &["worker::test".into()]).is_some());
        assert!(repeated(&facts, &["other::test".into()]).is_none());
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
            run_unfinished: false,
            run,
            workflow: workflow.to_string(),
            job: job.to_string(),
            log: log.to_string(),
        }
    }

    #[test]
    fn build_failure_excludes_only_names_from_its_failed_check() {
        let build = failed_check("build", 1);
        let test = failed_check("test", 2);
        let logs = [
            log(
                1,
                "ci",
                "build",
                "error: could not compile widget\ntest widgets::build ... FAILED",
            ),
            log(2, "ci", "test", "test widgets::other ... FAILED"),
        ];
        assert_eq!(
            build_failed_names(&[&build, &test], &logs, None),
            ["widgets::build"]
        );
        assert_eq!(
            failure_ids(&[&build, &test], &logs, None, None, None),
            ["widgets::build", "widgets::other"]
        );
    }

    /// A failure naming no test is the same failure on the same
    /// workflow's job, and a new one on another workflow's job of that name.
    #[test]
    fn a_failure_naming_no_test_is_the_workflow_s_job_and_two_workflows_stay_two() {
        let build = failed_check("build", 1);
        let first = failure_ids(
            &[&build],
            &[log(1, "A", "build", "error")],
            None,
            None,
            None,
        );
        assert_eq!(first, ["job:A/build"]);
        let again = failure_ids(
            &[&failed_check("build", 5)],
            &[log(5, "A", "build", "")],
            None,
            None,
            None,
        );
        assert_eq!(again, first, "the same workflow's job repeats");
        let other = failure_ids(
            &[&failed_check("build", 6)],
            &[log(6, "B", "build", "")],
            None,
            None,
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
            failure_ids(&[&a, &b], &logs, None, None, None),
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
            failure_ids(&[&app], &[log(3, "app", "app", line)], None, None, None),
            ["stale quarantine entry scripts/quarantine/app/ui::x"]
        );
    }
}
