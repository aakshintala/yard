//! Yard's own raise of the file-size ceilings (t-702, D-702-1;
//! `docs/design/pipeline.md` section 5, "A check failed only on file size").
//! A local check whose only failure is the file-size ratchet needs no model
//! and no second full check: yard runs `yard/scripts/file-size-raise.sh`,
//! which raises each grown file's entry under a new reason line, within the
//! 3,000-line stop, and runs `file-size.sh` again. The conductor commits the
//! raise and records `check.ceilings_raised`; the raise shows in the PR's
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

/// Whether a failed check's output is the file-size ratchet's alone: a run
/// that ended on its own (not at its timeout) whose only failed test is
/// [`FILE_SIZE_TEST`], and whose `log` shows nothing else failed or went
/// unrun. The failed list alone does not show that: `cargo test` stops after
/// the first failing test binary, and a command can fail outside any test.
/// So the log must end on cargo's footer for a run that went on past
/// failures (`--no-fail-fast`): `error: 1 target failed:` and the one
/// target, with nothing after it, and carry no "test failed, to rerun" line,
/// which cargo prints when it stopped there. A log that cannot be read, or
/// shows anything else, is not file-size only.
pub fn file_size_only(output: &JobOutput, log: &str) -> bool {
    match output {
        JobOutput::Check {
            failed,
            running,
            exit,
            ..
        } => {
            CheckEnd::of(exit) == CheckEnd::Failed
                && running.is_empty()
                && !failed.is_empty()
                && failed.iter().all(|test| test == FILE_SIZE_TEST)
                && ran_to_the_end(log)
        }
        _ => false,
    }
}

/// Whether `log` ends on cargo's footer for exactly one failed target, with
/// no sign that cargo stopped at a failure.
fn ran_to_the_end(log: &str) -> bool {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    if lines
        .iter()
        .any(|line| line.starts_with("error: test failed, to rerun pass"))
    {
        return false;
    }
    match lines.as_slice() {
        [.., footer, target] => {
            *footer == "error: 1 target failed:" && target.trim_start().starts_with("`--")
        }
        _ => false,
    }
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
        if !file_size_only(output, log) {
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
