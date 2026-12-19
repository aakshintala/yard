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
use crate::ports::github::log_failed_tests;

impl Conductor<'_> {
    /// What failed in CI on the pushed head: each test a failed check's log
    /// names, and `job:<check>` for a failed check whose log names none or
    /// could not be had. Empty with no failed check.
    pub(super) fn ci_failures(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<Vec<String>, Halt> {
        let failed: Vec<&Check> = match pr {
            Some(PrRead::Ready(snapshot)) => snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Failed)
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
        // Logs that cannot be read name no test: each check stands for itself.
        let logs = match failed.iter().any(|check| check.run.is_some()) {
            true => self
                .github
                .for_ticket(ticket.id)
                .failed_logs(&ticket.repo, commit)
                .unwrap_or_default(),
            false => Vec::new(),
        };
        let mut failures: Vec<String> = Vec::new();
        for check in failed {
            let mut named = false;
            for FailedLog { job, log } in &logs {
                if *job != check.name {
                    continue;
                }
                for test in log_failed_tests(pattern.as_ref(), log) {
                    named = true;
                    if !failures.contains(&test) {
                        failures.push(test);
                    }
                }
            }
            let job = format!("job:{}", check.name);
            if !named && !failures.contains(&job) {
                failures.push(job);
            }
        }
        Ok(failures)
    }
}

/// The failures of `now`, on the pushed head, that also failed on the head
/// wait_ci last merged main onto, with that head: empty when the pushed head
/// is that head itself or no such merge stands.
pub(super) fn repeated<'a>(
    facts: &'a Facts,
    now: &[String],
) -> Option<(&'a CommitSha, Vec<String>)> {
    let (before, failed) = facts.ci_merged_failure.as_ref()?;
    if facts.pushed.as_ref() == Some(before) {
        return None;
    }
    let both: Vec<String> = now
        .iter()
        .filter(|failure| failed.contains(failure))
        .cloned()
        .collect();
    (!both.is_empty()).then_some((before, both))
}
