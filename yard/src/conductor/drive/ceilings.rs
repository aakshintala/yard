//! Yard's own raise of the file-size ceilings (t-702, D-702-1;
//! `docs/design/pipeline.md` section 5, "A check failed only on file size").
//! A local check whose named failure is the file-size ratchet alone needs no
//! model for it: yard runs `yard/scripts/file-size-raise.sh`,
//! which raises each grown file's entry under a new reason line, within the
//! 3,000-line stop, and runs `file-size.sh` again. The conductor commits the
//! raise and records `check.ceilings_raised`, and the check runs again on it
//! in full; the raise shows in the PR's
//! diff for review. Any other failure, or a raise the script refuses, takes
//! the normal path.

use std::time::Duration;

use super::{Conductor, Halt};
use crate::conductor::event::Event;
use crate::conductor::position::Facts;
use crate::conductor::step::Step;
use crate::ports::git::Worktree;
use crate::ports::job_runner::{CheckCommand, CheckEnd, JobKind, JobOutput, JobSpec, JobState};
use crate::store::Ticket;
use crate::types::{CommitSha, JobId};

/// The test of the local check that runs `file-size.sh` on the tree: the
/// libtest name its log gives.
pub const FILE_SIZE_TEST: &str = "this_tree_passes";

/// The script that writes the raise, from the repo root.
pub const RAISE_SCRIPT: &str = "yard/scripts/file-size-raise.sh";

/// The only file a raise may change.
pub const CEILINGS_FILE: &str = "yard/scripts/file-size-ceilings.txt";

/// How long the raise may run: two runs of `file-size.sh`.
const RAISE_TIMEOUT: Duration = Duration::from_secs(300);

/// Whether a failed check's structured output leaves the file-size ratchet
/// as its only failure: a run that ended on its own (not at its timeout)
/// whose failed tests are [`FILE_SIZE_TEST`] alone, or that names no failed
/// test, the shape of `file-size.sh` run as a command of its own. The second
/// shape says nothing by itself: [`ratchet_only`] reads the log for it. Even
/// the first does not show the rest of the check passed: `cargo test` stops
/// after the first failing test binary, and a command can fail outside any
/// test. So the raise is not a passed check: the check runs again on the
/// raised head in full, and anything else that failed surfaces there and
/// takes the normal repair.
pub fn file_size_only(output: &JobOutput) -> bool {
    match output {
        JobOutput::Check {
            failed,
            running,
            exit,
            ..
        } => {
            CheckEnd::of(exit) == CheckEnd::Failed
                && running.is_empty()
                && failed.iter().all(|test| test == FILE_SIZE_TEST)
        }
        _ => false,
    }
}

/// Whether a failed check is the file-size ratchet alone, from its output
/// and its log (pipeline.md section 5, "A check failed only on file size").
/// Two shapes: the libtest failure [`FILE_SIZE_TEST`] alone, or no failed
/// test and a log whose only failure is `file-size.sh` with ceiling FAIL
/// lines alone ([`ceilings_only_log`]).
pub fn ratchet_only(output: &JobOutput, log: &str) -> bool {
    if !file_size_only(output) {
        return false;
    }
    match output {
        JobOutput::Check { failed, .. } if failed.is_empty() => ceilings_only_log(log),
        _ => true,
    }
}

/// The part name `local-check.sh` gives the run of `file-size.sh`.
const FILE_SIZE_PART: &str = "file-size";

/// The largest file yard raises (`file-size.sh`'s 3,000-line stop).
const STOP_AT: u64 = 3000;

/// Whether a check log that names no failed test failed on `file-size.sh`
/// alone, with only files grown past their ceilings. Every `FAIL ` line in
/// it is `FAIL <path>: <n> lines, past its ceiling of <m>...`, with `<n>`
/// within the 3,000-line stop, and their count is the `failed` count of
/// `file-size.sh`'s summary line. And `file-size.sh` is the failure: in a
/// log of `local-check.sh`, `file-size` is its only failed part; in any
/// other log, the summary is its last line, so the script was its last
/// command (and a `local-check.sh` log ends on its total line). An entry
/// diagnostic or failure, a file over the stop, or anything else
/// failed takes the normal repair.
pub fn ceilings_only_log(log: &str) -> bool {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    let mut fails = 0u64;
    for line in &lines {
        if line.starts_with("FAIL ") {
            if !ceiling_fail(line) {
                return false;
            }
            fails += 1;
        } else if line.starts_with("file-size.sh: ") && summary_failed(line).is_none() {
            // An entry diagnostic: it fails the script with no FAIL line.
            return false;
        }
    }
    let summaries: Vec<usize> = (0..lines.len())
        .filter(|&i| summary_failed(lines[i]).is_some())
        .collect();
    let Some(&last) = summaries.last() else {
        return false;
    };
    if fails == 0 || summary_failed(lines[last]) != Some(fails) {
        return false;
    }
    let parts: Vec<(&str, bool)> = lines.iter().filter_map(|line| part_end(line)).collect();
    if parts.is_empty() {
        return last == lines.len() - 1;
    }
    // `local-check.sh` ends on its total line: a later line is another
    // command, which may have failed.
    if lines
        .last()
        .and_then(|line| part_end(line))
        .map(|(part, _)| part)
        != Some("total")
    {
        return false;
    }
    parts
        .iter()
        .filter(|(_, ok)| !ok)
        .all(|(part, _)| *part == FILE_SIZE_PART || *part == "total")
        && parts.contains(&(FILE_SIZE_PART, false))
}

/// Whether `line` is `file-size.sh`'s FAIL for a file grown past its
/// ceiling, within the stop.
fn ceiling_fail(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("FAIL ") else {
        return false;
    };
    let Some((_, what)) = rest.split_once(": ") else {
        return false;
    };
    let Some((size, rest)) = what.split_once(" lines, past its ceiling of ") else {
        return false;
    };
    let ceiling = rest
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("");
    match (size.parse::<u64>(), ceiling.parse::<u64>()) {
        (Ok(size), Ok(ceiling)) => size > ceiling && size <= STOP_AT,
        _ => false,
    }
}

/// The failed count of `file-size.sh`'s last line, `file-size.sh: <n> files
/// counted, <w> over <l> lines, <k> failed`.
fn summary_failed(line: &str) -> Option<u64> {
    let rest = line.strip_prefix("file-size.sh: ")?;
    if !rest.contains(" files counted, ") {
        return None;
    }
    rest.strip_suffix(" failed")?
        .rsplit(", ")
        .next()?
        .parse()
        .ok()
}

/// A `local-check.sh` part's end line, `local-check: <part> ok|failed
/// <secs>s...`: the part and whether it passed.
fn part_end(line: &str) -> Option<(&str, bool)> {
    let mut words = line.strip_prefix("local-check: ")?.split(' ');
    let part = words.next()?;
    let ok = match words.next()? {
        "ok" => true,
        "failed" => false,
        _ => return None,
    };
    words.next()?.strip_suffix('s')?.parse::<u64>().ok()?;
    Some((part, ok))
}

impl Conductor<'_> {
    /// A pass that died between the raise script's write and its commit left
    /// the ceilings file dirty on `commit`, the head `check.file_size_only`
    /// was recorded for, with no `check.ceilings_raised` after it. That tree
    /// is not the one the check judged: put it back, and the check runs
    /// again on it. A pass that died after the commit and before the event
    /// leaves a head the record lacks, which `unrecorded_head` records as
    /// `worktree.moved` and checks in full.
    pub(super) fn discard_interrupted_raise(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<(), Halt> {
        if self.uncommitted(ticket)? != [CEILINGS_FILE] {
            return Ok(());
        }
        let mut open = false;
        for row in self.store.events(ticket.id)? {
            match row.name.as_str() {
                "check.file_size_only" => {
                    open = row.payload["commit"].as_str() == Some(commit.0.as_str());
                }
                "check.ceilings_raised" => open = false,
                _ => {}
            }
        }
        if open {
            self.git.reset(worktree, commit)?;
        }
        Ok(())
    }

    /// For check `job` failed on `commit` on file size alone, run the raise
    /// and commit it. True when the raise was committed and
    /// `check.ceilings_raised` recorded; false when the check takes the
    /// normal failed-check path, with the worktree put back at `commit`.
    pub(super) fn raise_ceilings(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: &CommitSha,
        output: &JobOutput,
        log: &str,
    ) -> Result<bool, Halt> {
        if !file_size_only(output) {
            return Ok(false);
        }
        // A check that names no failed test is the ratchet only when its
        // log says so; a log that cannot be read is not.
        let log = std::fs::read_to_string(log).unwrap_or_default();
        if !ratchet_only(output, &log) {
            return Ok(false);
        }
        let Some(worktree) = facts.worktree.as_ref() else {
            return Ok(false);
        };
        // A tree already dirty is not the one the check judged.
        if !self.uncommitted(ticket)?.is_empty() {
            return Ok(false);
        }
        let Some((check, _, _)) = self.store.job_placed(job)? else {
            return Ok(false);
        };
        let spec = JobSpec {
            models: None,
            lane: Default::default(),
            slot: None,
            command: Some(CheckCommand {
                run: format!("bash {RAISE_SCRIPT} {}", ticket.id),
                timeout: Some(RAISE_TIMEOUT),
            }),
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief: format!(
                "Raise the file-size ceilings check job {job} failed on alone ({RAISE_SCRIPT})."
            ),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: self.tier(ticket.id, Step::Check)?,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
        };
        // The check job ends first, on the record: the raise is a job of
        // its own, not the check's left-behind one, and its end does not
        // take the check's place.
        let event = Event::CheckFileSizeOnly {
            job,
            commit: commit.clone(),
        };
        self.append(ticket.id, &event)?;
        // Started on no commit: a pass that dies while it runs leaves a job
        // the check step will not reattach to as its check, since that one
        // is asked for on a commit.
        let (raise, state, _, _) = self.run_job(Step::Check, check.run, &spec, None, false)?;
        let changed = self.uncommitted(ticket)?;
        let moved = self.git.current_head(worktree)? != *commit;
        if state != JobState::Succeeded || moved || changed != [CEILINGS_FILE] {
            // Put back what the script left, unless someone moved the
            // branch: the normal path then finds that head.
            if !moved && !changed.is_empty() {
                self.git.reset(worktree, commit)?;
            }
            return Ok(false);
        }
        let message = format!(
            "{}: raise the file-size ceilings the local check failed on\n\n\
             Written by yard ({RAISE_SCRIPT}): the check's only failure was the \
             file-size ratchet.",
            ticket.id
        );
        let raised = self.git.commit(worktree, &message)?;
        let event = Event::CeilingsRaised {
            job: raise,
            from: commit.clone(),
            commit: raised,
        };
        self.append(ticket.id, &event)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// t-936: a check that failed with no failed test, because its last
    /// command `file-size.sh` printed ceiling FAIL lines, is ratchet-only.
    #[test]
    fn ceiling_fail_with_no_failed_test_is_file_size_only() {
        let output = JobOutput::Check {
            failed: vec![],
            failed_on_base: vec![],
            exit: "exit 1".to_string(),
            flaky: vec![],
            running: vec![],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        };
        assert!(file_size_only(&output));
    }

    fn check(failed: &[&str]) -> JobOutput {
        JobOutput::Check {
            failed: failed.iter().map(|test| test.to_string()).collect(),
            failed_on_base: vec![],
            exit: "exit 1".to_string(),
            flaky: vec![],
            running: vec![],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    }

    const FAIL_A: &str = "FAIL yard/src/a.rs: 1601 lines, past its ceiling of 1600 in \
                          yard/scripts/file-size-ceilings.txt; raise the ceiling with a \
                          reason in this PR";
    const FAIL_B: &str = "FAIL yard/src/b.rs: 1717 lines, past its ceiling of 1700 in \
                          yard/scripts/file-size-ceilings.txt; raise the ceiling with a \
                          reason in this PR";

    /// A log shaped like the jobs' of t-833 and t-928: every test ok, then
    /// `file-size.sh` as the last command, with `fails` as its FAIL lines.
    fn last_command_log(fails: &[&str]) -> String {
        format!(
            "running 12 tests\n\
             test widgets::holds_three ... ok\n\
             test result: ok. 12 passed; 0 failed; 0 ignored\n\
             warn yard/src/c.rs: 900 lines, over 800\n\
             {}\n\
             file-size.sh: 812 files counted, {} over 800 lines, {} failed\n",
            fails.join("\n"),
            fails.len() + 1,
            fails.len()
        )
    }

    /// A log of `local-check.sh` whose failed parts are `failed`, with
    /// `fails` as `file-size.sh`'s FAIL lines.
    fn local_check_log(fails: &[&str], failed: &[&str]) -> String {
        let part = |name: &str| match failed.contains(&name) {
            true => format!("local-check: {name} failed 3s"),
            false => format!("local-check: {name} ok 3s"),
        };
        format!(
            "local-check: repo-checks: sh yard/scripts/repo-checks.sh\n{}\n\
             local-check: file-size: bash scripts/file-size.sh\n{}\n\
             file-size.sh: 812 files counted, {} over 800 lines, {} failed\n{}\n\
             {}\n{}\nlocal-check: total failed 90s base abc123\n",
            part("repo-checks"),
            fails.join("\n"),
            fails.len(),
            fails.len(),
            part("file-size"),
            part("clippy"),
            part("lib-tests"),
        )
    }

    #[test]
    fn ceiling_fails_as_the_last_command_are_ratchet_only() {
        let log = last_command_log(&[FAIL_A, FAIL_B]);
        assert!(ratchet_only(&check(&[]), &log), "{log}");
    }

    #[test]
    fn ceiling_fails_as_the_only_failed_part_of_local_check_are_ratchet_only() {
        let log = local_check_log(&[FAIL_A, FAIL_B], &["file-size"]);
        assert!(ratchet_only(&check(&[]), &log), "{log}");
    }

    #[test]
    fn the_ignored_test_alone_is_still_ratchet_only() {
        assert!(ratchet_only(&check(&[FILE_SIZE_TEST]), ""));
    }

    #[test]
    fn a_failed_test_is_not_ratchet_only() {
        let log = last_command_log(&[FAIL_A, FAIL_B]);
        assert!(!ratchet_only(&check(&["widgets::holds_three"]), &log));
        assert!(!ratchet_only(
            &check(&["widgets::holds_three", FILE_SIZE_TEST]),
            &log
        ));
    }

    #[test]
    fn any_other_fail_line_is_not_ratchet_only() {
        let entry = "FAIL yard/src/a.rs: its entry in file-size-ceilings.txt was raised \
                     from 1600 to 1700 with no new reason";
        let over_stop = "FAIL yard/src/big.rs: 3100 lines, past its ceiling of 3000 in \
                         yard/scripts/file-size-ceilings.txt; raise the ceiling with a reason \
                         in this PR; it is over 3000 lines, so yard does not raise it: split \
                         it, or ask";
        let no_ceiling = "FAIL yard/src/new.rs: 1600 lines, over 1500; split it, or add a \
                          ceiling with a reason in file-size-ceilings.txt";
        for other in [entry, over_stop, no_ceiling] {
            let log = last_command_log(&[FAIL_A, other]);
            assert!(!ratchet_only(&check(&[]), &log), "{log}");
            let log = local_check_log(&[FAIL_A, other], &["file-size"]);
            assert!(!ratchet_only(&check(&[]), &log), "{log}");
        }
    }

    #[test]
    fn another_failure_beside_the_ceilings_is_not_ratchet_only() {
        // Another part of local-check.sh failed too.
        let log = local_check_log(&[FAIL_A], &["file-size", "clippy"]);
        assert!(!ratchet_only(&check(&[]), &log), "{log}");
        // A command ran after file-size.sh and failed.
        let log = format!(
            "{}error: could not compile `yard`\n",
            last_command_log(&[FAIL_A])
        );
        assert!(!ratchet_only(&check(&[]), &log), "{log}");
        // A command ran after local-check.sh and failed.
        let log = format!(
            "{}error: could not compile `yard`\n",
            local_check_log(&[FAIL_A], &["file-size"])
        );
        assert!(!ratchet_only(&check(&[]), &log), "{log}");
        // An entry diagnostic has no FAIL line, beside a ceiling FAIL.
        let entry =
            "file-size.sh: yard/scripts/file-size-ceilings.txt:3: not `<ceiling> <path>`: x";
        for log in [
            last_command_log(&[FAIL_A])
                .replace("file-size.sh: 812", &format!("{entry}\nfile-size.sh: 812")),
            local_check_log(&[FAIL_A], &["file-size"])
                .replace("file-size.sh: 812", &format!("{entry}\nfile-size.sh: 812")),
        ] {
            assert!(!ratchet_only(&check(&[]), &log), "{log}");
        }
        // No FAIL at all, or no log.
        let log = local_check_log(&[], &["clippy"]);
        assert!(!ratchet_only(&check(&[]), &log), "{log}");
        assert!(!ratchet_only(&check(&[]), ""));
    }

    #[test]
    fn a_timed_out_or_running_check_is_not_ratchet_only() {
        let log = last_command_log(&[FAIL_A]);
        let mut timed_out = check(&[]);
        if let JobOutput::Check { exit, .. } = &mut timed_out {
            *exit = "timeout".to_string();
        }
        assert!(!ratchet_only(&timed_out, &log));
        let mut running = check(&[]);
        if let JobOutput::Check { running, .. } = &mut running {
            running.push("widgets::slow".to_string());
        }
        assert!(!ratchet_only(&running, &log));
    }
}
