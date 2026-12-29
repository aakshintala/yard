//! Moving a PR's head past a merge that got no answer, before any work on
//! its branch (code-hosts.md section 1, "An answer that never comes";
//! t-1847). GitHub may carry the merge out late, and it merges only the head
//! the request named: once the branch is at another commit, it cannot land.
//!
//! `merge.head_moving` is recorded, one empty commit is pushed on the head,
//! and the PR is read:
//!
//! - Merged or closed: nothing starts. The next pass over the record reads
//!   the same and records it.
//! - Open at the empty commit: `merge.head_moved` is recorded, and the work
//!   that was due starts there, once the new head has been through its own
//!   checks and reviews.
//! - No answer, the old head, or a failed push: nothing starts, and the next
//!   pass, this lane's or another's, takes the move up where it stopped.
//!
//! A merge sent again at the same head needs no move, and neither does a
//! step that adds no commit.

use super::*;
use crate::ports::git::EmptyPush;
use crate::ports::github::reader::reading;

/// Whether `step` waits for the head to move: a move is begun and not
/// finished, or a merge sent at the head is unresolved and `step` can add
/// commits to the branch. The local check and a command can, by a merge of
/// main or a repair.
pub(super) fn due(step: Step, facts: &Facts) -> bool {
    if step == Step::AfterMerge {
        return false;
    }
    let adds = matches!(
        step,
        Step::Diagnose
            | Step::Build
            | Step::Fix
            | Step::MergeMain
            | Step::RerunCi
            | Step::Check
            | Step::Command
            | Step::Push
    );
    facts.head_moving || (adds && !facts.merges_sent.is_empty())
}

impl Conductor<'_> {
    /// Move the head, as far as this pass gets. `step`, which waits for it,
    /// is not run: the record is read again after.
    #[inline(never)]
    pub(super) fn move_head(&self, step: Step, ticket: &Ticket, facts: &Facts) -> Result<(), Halt> {
        let pr = *need(&facts.pr, "a pull request")?;
        let from = need(&facts.pushed, "a pushed commit")?;
        let worktree = need(&facts.worktree, "a worktree")?;
        if !facts.head_moving {
            self.append(ticket.id, &moving(pr, from))?;
        }
        let github = self.code_host.for_ticket(ticket.id);
        let read = |head: &CommitSha| {
            let _reading = reading("conductor::move_head");
            github.read_pr(&ticket.repo, pr, head)
        };
        let commit = match self.git.push_empty(worktree, from) {
            Ok(EmptyPush::Pushed(commit)) => commit,
            // The branch is not this ticket's to move any more. A merge that
            // landed may have deleted it, so the PR says first.
            Ok(EmptyPush::Other(seen)) => {
                return match over(&read(from)?) {
                    true => Ok(()),
                    false => Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::HeadMoved,
                        seen: format!(
                            "the remote branch is at {}, not at {}, which this ticket pushed \
                             last: someone pushed to the branch",
                            seen.0, from.0
                        ),
                        logs: Vec::new(),
                    })),
                };
            }
            Err(PortError::BranchMissing { .. }) => {
                return match over(&read(from)?) {
                    true => Ok(()),
                    false => Err(branch_missing(step, &pr_branch(ticket, worktree))),
                };
            }
            Err(error) => return Err(error.into()),
        };
        let seen = read(&commit)?;
        if over(&seen) {
            return Ok(());
        }
        // GitHub may show the old head for a while after a push.
        if let PrRead::Wait(wait @ PrWait::StaleHead { .. }) = seen {
            return Err(Halt::Wait(step, Wait::Pr(wait)));
        }
        // A commit not pushed yet stays the head: its push goes on this one.
        if self.git.current_head(worktree)? == *from {
            self.git.move_branch(worktree, from, &commit)?;
        }
        let moved = Event::MergeHeadMoved {
            pr,
            from: from.clone(),
            commit,
        };
        Ok(self.append(ticket.id, &moved)?)
    }

    /// For a merge check about to keep a commit on the branch: when a merge
    /// sent at `pushed` is unresolved, put the worktree back at `pushed` and
    /// begin the move instead. `true` when it did, and the step ends.
    #[inline(never)]
    pub(super) fn move_head_first(
        &self,
        ticket: TicketId,
        facts: &Facts,
        worktree: &Worktree,
        pushed: &CommitSha,
    ) -> Result<bool, Halt> {
        let (false, Some(pr)) = (facts.merges_sent.is_empty(), facts.pr) else {
            return Ok(false);
        };
        self.git.reset(worktree, pushed)?;
        self.append(ticket, &moving(pr, pushed))?;
        Ok(true)
    }
}

fn moving(pr: PrNumber, head: &CommitSha) -> Event {
    Event::MergeHeadMoving {
        pr,
        head: head.clone(),
    }
}

/// Whether the PR reads merged or closed: no merge of it can land any more.
fn over(read: &PrRead) -> bool {
    matches!(read, PrRead::Ready(snapshot) if snapshot.state != PrState::Open)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(sent: bool, moving: bool) -> Facts {
        Facts {
            merges_sent: Vec::from_iter(sent.then(|| CommitSha("c1".to_string()))),
            head_moving: moving,
            ..Facts::default()
        }
    }

    /// Every step that can add commits waits for the move while a merge is
    /// unresolved, and no other does; once it is begun, only after-merge
    /// comes before it.
    #[test]
    fn a_step_that_can_add_commits_waits_for_the_head_to_move() {
        use Step::*;
        for step in [
            Diagnose, Build, Fix, MergeMain, RerunCi, Check, Command, Push,
        ] {
            assert!(due(step, &facts(true, false)), "{step:?}");
            assert!(!due(step, &facts(false, false)), "{step:?}");
        }
        for step in [WaitCi, Review, Verify, Merge, AfterMerge] {
            assert!(!due(step, &facts(true, false)), "{step:?}");
        }
        assert!(due(Merge, &facts(true, true)));
        assert!(!due(AfterMerge, &facts(true, true)));
    }
}
