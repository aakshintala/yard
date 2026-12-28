//! A `group` node's failed check: its record, what becomes of it once every
//! member has ended, and what the group's fix is told of it
//! (`docs/design/pipeline.md`, "Groups"). A check outside a group is in
//! `checks.rs`.

use super::*;
use crate::conductor::position::{CheckFailed, Compared};
use crate::ports::job_runner::{NO_CHECK_LOG, check_log_line};

/// How many check-only fixes in a row a group's failed check gets before the
/// ticket parks (D-1738-1).
const CHECK_FIXES: u32 = 2;

/// How many lines of the failed check's log the fix's brief carries: as many
/// as a failed check's repair is given.
const CHECK_LOG_LINES: usize = 200;

/// What a fix sent straight from a failed check is told first.
pub const RERUN_FIRST_BRIEF: &str = "rerun-first.md";

impl Conductor<'_> {
    /// Record the failed check of a group's member and go on to the other
    /// members: main is merged, waited for or blamed only at the group's end
    /// ([`Conductor::judged_without_fix`]). A failure after a fix that
    /// changed nothing parks at once. `recorded` is its `check.failed`.
    pub(super) fn group_check_failed(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        recorded: Event,
        failures: Vec<String>,
        result: JobResult,
    ) -> Result<(), Halt> {
        if let Some(kind) = facts.repair_unchanged {
            return Err(Halt::Park(self.unchanged_park(facts, kind, result)));
        }
        let mut rows = vec![row(&recorded)?];
        if let Event::CheckFailed { job, commit, .. } = &recorded
            && let JobOutput::Check {
                failed_on_base,
                base_timed_out,
                exit,
                ..
            } = &result.output
        {
            let suspects = suspects(&result.output);
            // A `--recheck` run that fails goes to the fix, whatever main
            // fails; so does any failure of the ticket that fixes main.
            let rechecked = facts.recheck && facts.head_job.is_some();
            let mains = !ticket.fixes_main
                && !rechecked
                && (*base_timed_out
                    || (!check_repeat::no_merge_fixes(&failures)
                        && !suspects.is_empty()
                        && suspects.iter().all(|test| failed_on_base.contains(test))));
            rows.push(row(&Event::CheckCompared {
                job: *job,
                commit: commit.clone(),
                failures,
                exit: exit.clone(),
                failed_on_base: failed_on_base.clone(),
                base_timed_out: *base_timed_out,
                mains,
            })?);
        }
        self.store.append_held_all(self.held(ticket.id), &rows)?;
        Ok(())
    }

    /// The group ended with the failed check `failure` and no open finding.
    /// Main is merged in unless no merge fixes such a failure; then one main
    /// has too is main's (a wait while main is red, else the host's), and one
    /// that two check-only fixes in a row did not fix parks. `false`: a
    /// check-only fix runs next. A failure a ruling sends to the fix, or one
    /// recorded with no comparison, goes to it at once.
    pub(super) fn judged_without_fix(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        worktree: &Worktree,
        failure: &CheckFailed,
        alone: bool,
    ) -> Result<bool, Halt> {
        let Some(main) = failure.compared.as_ref().filter(|main| !main.ruled) else {
            return Ok(false);
        };
        // A fix job already started for this failure is taken up again: its
        // work may be in the worktree, uncommitted.
        let started = self
            .store
            .jobs(ticket.id)?
            .iter()
            .any(|job| job.kind == JobKind::Fix && job.id > failure.job);
        let failures = &main.failures;
        let output = output_of(failure, main);
        let direct = !started && !main.mains && facts.check_direct == Some(failure.job);
        if direct && facts.check_to_fix != Some(failure.job) {
            let event = Event::CheckToFix { job: failure.job };
            self.append(ticket.id, &event)?;
            // The fix is briefed from facts that hold it.
            return Ok(true);
        }
        let no_merge = started
            || (!direct
                && (!alone
                    || self.local_fix_first(ticket, &output, &read_report(&failure.log))
                    || check_repeat::no_merge_fixes(failures)))
            || !check_repeat::repeated(facts, &failure.commit, failures).is_empty()
            || check_repeat::unnamed_too_often(facts, failures);
        if !no_merge
            && self.merge_main_before_rerun(
                ticket.id,
                Step::Check,
                worktree,
                &failure.commit,
                Vec::new(),
                failures.clone(),
            )?
        {
            return Ok(true);
        }
        // A fix with findings still runs, whatever the check's failure is.
        if !alone {
            return Ok(false);
        }
        if main.mains {
            if !suspects(&output).is_empty()
                && let Some(red) = self
                    .local_main_read(ticket)?
                    .0
                    .filter(|red| !red.failed.is_empty())
            {
                let event = self.check_main_red(
                    ticket,
                    failure.job,
                    failure.commit.clone(),
                    red.what(),
                    suspects(&output),
                )?;
                self.append(ticket.id, &event)?;
                return Ok(true);
            }
            let result = JobResult {
                log: failure.log.clone(),
                tokens: None,
                usage: Usage::default(),
                output,
                errors: None,
                cut: false,
            };
            let commit = failure.commit.clone();
            self.host_failure(ticket, failure.job, commit, result, false)?;
            return Ok(true);
        }
        if facts.check_fixes >= CHECK_FIXES && !started {
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the local check still fails after {} fixes in a row for it alone: {}",
                    facts.check_fixes,
                    what_failed(failure, &main.failures)
                ),
                logs: vec![failure.log.clone()],
            }));
        }
        Ok(false)
    }
}

impl Conductor<'_> {
    /// Whether a fix that left the head as it was ends `failure` with no full
    /// check: it went straight to the fix, its log said what failed, so the
    /// job could run that again, and CI covers on this host what the failed
    /// check never reached.
    pub(super) fn passes_unchanged(&self, facts: &Facts, failure: &CheckFailed) -> bool {
        let mut named = failure.tests.clone();
        named.extend(failure.running.iter().flatten().cloned());
        facts.check_to_fix == Some(failure.job)
            && (!named.is_empty()
                || check_repeat::is_named(&check_repeat::log_failures(&read_report(&failure.log))))
            && self.settings().ci_covers_check_on().contains(&self.host)
    }

    /// `brief`, telling a fix sent straight from the check to run what failed
    /// first.
    pub(super) fn with_rerun_first(
        &self,
        facts: &Facts,
        failure: &CheckFailed,
        brief: String,
    ) -> Result<String, Halt> {
        if facts.check_to_fix != Some(failure.job) {
            return Ok(brief);
        }
        let text = self.settings().briefs().fill(RERUN_FIRST_BRIEF, &[]);
        let text = text.map_err(|message| PortError::Failed {
            port: "briefs",
            message,
        })?;
        Ok(format!("{brief}\n\n{}", text.trim_end()))
    }
}

/// The failed check as its job ended.
fn output_of(failure: &CheckFailed, main: &Compared) -> JobOutput {
    JobOutput::Check {
        failed: failure.tests.clone(),
        failed_on_base: main.failed_on_base.clone(),
        exit: main.exit.clone(),
        flaky: Vec::new(),
        running: failure.running.clone().unwrap_or_default(),
        base_timed_out: main.base_timed_out,
        token_lost: false,
        test_report: None,
    }
}

fn names(tests: &[String]) -> String {
    let names: Vec<String> = tests.iter().map(|test| format!("`{test}`")).collect();
    names.join(", ")
}

/// What the park of a check that keeps failing says failed.
fn what_failed(failure: &CheckFailed, failures: &[String]) -> String {
    match (&failure.running, check_repeat::is_named(failures)) {
        (_, true) => names(failures),
        (Some(_), false) => "it timed out, with no test named as still running".to_string(),
        (None, false) => "its log names no test".to_string(),
    }
}

/// The part of a fix's brief that hands it the group's failed check:
/// this branch's failures, with main's named as main's. `None` when main has
/// all of them and no ruling sends them.
pub(super) fn section(failure: &CheckFailed, alone: bool, fixes_main: bool) -> Option<String> {
    let main = failure.compared.as_ref();
    if main.is_some_and(|main| !main.to_fix()) {
        return None;
    }
    let on_main = |test: &&String| main.is_some_and(|main| main.failed_on_base.contains(test));
    let split = |tests: &[String]| -> (Vec<String>, Vec<String>) {
        tests.iter().cloned().partition(|test| !on_main(&test))
    };
    let running = failure.running.as_deref().unwrap_or_default();
    let ((mut tests, theirs), (mut hung, theirs_hung)) = (split(&failure.tests), split(running));
    let mut theirs = [theirs, theirs_hung].concat();
    // All of it is this fix's: the ticket is main's fix, or a ruling or a
    // recheck sends what main fails too.
    if fixes_main || (tests.is_empty() && hung.is_empty()) {
        tests = failure.tests.clone();
        hung = running.to_vec();
        theirs.clear();
    }
    let mut text = format!(
        "## The local check failed\n\nThe local check failed on {}. Fix what makes it fail{}.",
        failure.commit,
        match alone {
            true => "",
            false => ", with the findings, in this one fix",
        }
    );
    if !tests.is_empty() {
        text += &format!("\n\nFailed tests: {}.", names(&tests));
    }
    if failure.running.is_some() {
        text += "\n\nThe check was stopped at its time limit";
        text += &match hung.is_empty() {
            true => ", with no test named as still running.".to_string(),
            false => format!(". Still running then: {}.", names(&hung)),
        };
    } else if tests.is_empty() {
        text += "\n\nIt names no failed test: read its output.";
    }
    if !theirs.is_empty() {
        text += &format!(
            "\n\nThe main branch fails these too, so they are main's and not this ticket's to \
             repair: {}.",
            names(&theirs)
        );
    }
    let (output, line) = match std::fs::read(&failure.log) {
        Ok(bytes) => (
            last_lines(&String::from_utf8_lossy(&bytes), CHECK_LOG_LINES),
            check_log_line(&failure.log),
        ),
        Err(error) => (
            format!("(the log cannot be read: {error})"),
            NO_CHECK_LOG.to_string(),
        ),
    };
    text +=
        &format!("\n\nThe last lines of the check's output:\n\n```text\n{output}\n```\n\n{line}");
    if alone {
        text += "\n\nThere are no findings for this fix: give no `claims`.";
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_that_cannot_be_read_is_not_named() {
        let failure = CheckFailed {
            job: JobId(1),
            commit: CommitSha("abc".to_string()),
            tests: vec!["x".to_string()],
            running: None,
            log: "/nowhere/check-log".to_string(),
            compared: None,
        };
        let text = section(&failure, true, false).unwrap();
        assert!(text.contains(NO_CHECK_LOG), "{text}");
        assert!(!text.contains(&failure.log), "{text}");
    }
}
