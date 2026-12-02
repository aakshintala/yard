//! GitHub: the PR, its checks, the review status, the merge, and the issue's
//! resolution note and close.

pub mod fake;
pub mod live;

use super::PortError;
use crate::types::{CommitSha, IssueNumber, PrNumber, TicketId};

/// A request to open a PR for a pushed branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPr {
    pub repo: String,
    pub branch: String,
    /// The commit the conductor pushed.
    pub head: CommitSha,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// What GitHub says about a PR at one moment. Never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrSnapshot {
    pub head: CommitSha,
    pub state: PrState,
    pub checks: Vec<Check>,
}

/// Why a PR read cannot be trusted yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrWait {
    /// GitHub still shows a head other than the commit that was pushed.
    StaleHead { seen: CommitSha, pushed: CommitSha },
    /// GitHub lists no checks for the head yet.
    NoChecks,
}

/// A PR read, judged against the commit the conductor pushed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrRead {
    /// Not a state: read again later.
    Wait(PrWait),
    Ready(PrSnapshot),
}

impl PrRead {
    /// The rule every PR read obeys: while the PR is open, a head that differs
    /// from the pushed commit, or an empty check list, means "wait". GitHub
    /// can return the old head just after a push. A PR that is merged or
    /// closed is `Ready` whatever its head and checks: that state is final,
    /// and a wait would hide it for good.
    pub fn judge(snapshot: PrSnapshot, pushed: &CommitSha) -> PrRead {
        if snapshot.state != PrState::Open {
            PrRead::Ready(snapshot)
        } else if snapshot.head != *pushed {
            PrRead::Wait(PrWait::StaleHead {
                seen: snapshot.head,
                pushed: pushed.clone(),
            })
        } else if snapshot.checks.is_empty() {
            PrRead::Wait(PrWait::NoChecks)
        } else {
            PrRead::Ready(snapshot)
        }
    }
}

/// The review status yard posts on a commit. The ruleset on `main` requires it
/// on the exact commit being merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Approved,
}

/// Why an issue is closed, as GitHub records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueClose {
    /// The work was done.
    Completed,
    /// Closed with no PR: won't-do, duplicate, split.
    NotPlanned,
}

pub trait GitHub {
    /// Open a PR for the branch. Idempotent by repo and branch: when the
    /// branch already has an open PR, an adapter returns that PR and opens
    /// nothing, so a caller that lost the number can ask again.
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError>;

    /// The PR as GitHub returns it, unjudged. Callers use [`GitHub::read_pr`].
    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError>;

    /// Read the PR's head and checks and apply [`PrRead::judge`]. Adapters
    /// implement `fetch_pr` and leave this as it is.
    fn read_pr(&self, repo: &str, pr: PrNumber, pushed: &CommitSha) -> Result<PrRead, PortError> {
        Ok(PrRead::judge(self.fetch_pr(repo, pr)?, pushed))
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError>;

    /// Merge the PR if its head is still `head`. Returns the merge commit.
    fn merge(&self, repo: &str, pr: PrNumber, head: &CommitSha) -> Result<CommitSha, PortError>;

    /// Comment `body` on the issue, after `marker` on the first line, unless
    /// the agents App has already commented with `marker` as its first line.
    /// Only the App's own comment counts: anyone can write a marker, so a
    /// forged or quoted one does not suppress the note. Idempotent by marker:
    /// a caller that crashed after posting can ask again and nothing is
    /// posted twice.
    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError>;

    /// Close the issue. Closing a closed issue succeeds.
    fn close_issue(&self, repo: &str, issue: IssueNumber, how: IssueClose)
    -> Result<(), PortError>;

    /// Rerun the failed jobs of every CI run on `commit`, once: a run that
    /// has been rerun already is left alone, so a caller that crashed after
    /// asking can ask again and nothing is rerun twice. Returns the names of
    /// the tests the first attempt's failed jobs' logs say failed, as
    /// [`failed_tests`] reads them; empty when no log names one.
    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Vec<String>, PortError>;

    /// Whether every check on the head of the base branch passed. False when
    /// any failed or is still running, or there are none.
    fn base_ci_green(&self, repo: &str) -> Result<bool, PortError>;

    /// Name the ticket the next calls are made for, so the call log can count
    /// calls per ticket. `None` clears it. Only [`ForTicket`] calls this; an
    /// adapter with no call log keeps the default.
    fn set_ticket(&self, _ticket: Option<TicketId>) {}
}

impl dyn GitHub + '_ {
    /// This port with every call tagged with `ticket` in the call log.
    pub fn for_ticket(&self, ticket: TicketId) -> ForTicket<'_> {
        ForTicket {
            github: self,
            ticket,
        }
    }
}

/// A [`GitHub`] whose calls are made for one ticket.
pub struct ForTicket<'a> {
    github: &'a dyn GitHub,
    ticket: TicketId,
}

impl ForTicket<'_> {
    fn scoped<T>(&self, call: impl FnOnce(&dyn GitHub) -> T) -> T {
        self.github.set_ticket(Some(self.ticket));
        let result = call(self.github);
        self.github.set_ticket(None);
        result
    }
}

impl GitHub for ForTicket<'_> {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        self.scoped(|github| github.open_pr(request))
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.scoped(|github| github.fetch_pr(repo, pr))
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_status(repo, commit, status))
    }

    fn merge(&self, repo: &str, pr: PrNumber, head: &CommitSha) -> Result<CommitSha, PortError> {
        self.scoped(|github| github.merge(repo, pr, head))
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_resolution(repo, issue, marker, body))
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.close_issue(repo, issue, how))
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Vec<String>, PortError> {
        self.scoped(|github| github.rerun_failed(repo, commit))
    }

    fn base_ci_green(&self, repo: &str) -> Result<bool, PortError> {
        self.scoped(|github| github.base_ci_green(repo))
    }
}

/// The tests a test log says failed, in the order it names them, each once.
/// Reads the libtest line `test <name> ... FAILED`, with or without the
/// timestamp prefix GitHub puts on each line of a job log.
pub fn failed_tests(log: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(start) = line.find("test ") else {
            continue;
        };
        let Some(name) = line[start + 5..].trim_end().strip_suffix(" ... FAILED") else {
            continue;
        };
        let name = name.trim();
        if !name.is_empty() && !name.contains(' ') && !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(head: &str, checks: Vec<Check>) -> PrSnapshot {
        PrSnapshot {
            head: CommitSha(head.to_string()),
            state: PrState::Open,
            checks,
        }
    }

    fn check(state: CheckState) -> Check {
        Check {
            name: "ci".to_string(),
            state,
        }
    }

    #[test]
    fn failed_tests_are_read_from_libtest_lines_once_each() {
        let log = "2026-12-01T10:00:00.0Z test store::a ... ok\n\
                   2026-12-01T10:00:00.1Z test store::b ... FAILED\n\
                   test conductor::c ... FAILED\n\
                   test result: FAILED. 1 passed; 2 failed\n\
                   test store::b ... FAILED\n";
        assert_eq!(failed_tests(log), ["store::b", "conductor::c"]);
        assert!(failed_tests("error: could not compile").is_empty());
    }

    #[test]
    fn a_head_other_than_the_pushed_commit_means_wait() {
        let pushed = CommitSha("c2".to_string());
        let read = PrRead::judge(snapshot("c1", vec![check(CheckState::Passed)]), &pushed);
        assert_eq!(
            read,
            PrRead::Wait(PrWait::StaleHead {
                seen: CommitSha("c1".to_string()),
                pushed,
            })
        );
    }

    #[test]
    fn an_empty_check_list_means_wait() {
        let pushed = CommitSha("c1".to_string());
        let read = PrRead::judge(snapshot("c1", Vec::new()), &pushed);
        assert_eq!(read, PrRead::Wait(PrWait::NoChecks));
    }

    #[test]
    fn a_merged_or_closed_pr_is_ready_whatever_its_head_and_checks() {
        let pushed = CommitSha("c2".to_string());
        for state in [PrState::Merged, PrState::Closed] {
            for checks in [Vec::new(), vec![check(CheckState::Pending)]] {
                let seen = PrSnapshot {
                    state,
                    ..snapshot("c1", checks)
                };
                assert_eq!(PrRead::judge(seen.clone(), &pushed), PrRead::Ready(seen));
            }
        }
    }

    #[test]
    fn the_pushed_head_with_checks_is_ready_whatever_their_state() {
        let pushed = CommitSha("c1".to_string());
        let seen = snapshot("c1", vec![check(CheckState::Pending)]);
        assert_eq!(PrRead::judge(seen.clone(), &pushed), PrRead::Ready(seen));
    }
}
