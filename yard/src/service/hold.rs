//! Holding merges while a repo's main is red.

use std::time::Duration;

use super::Shared;
use crate::ports::PortError;
use crate::ports::github::{
    BaseCi, FailedLog, GitHub, IssueClose, OpenPr, PrSnapshot, Rerun, Reruns, ReviewStatus,
};
use crate::store::Store;
use crate::types::{CommitSha, IssueNumber, PrNumber, TicketId};

/// A GitHub port that refuses to merge into a repo whose main is red. The
/// refusal is a [`PortError::RateLimited`] for `wait`, which the conductor
/// turns into a wait at the merge step, so the ticket keeps its place and
/// merges on a later pass once main is green.
///
/// The merge of `pass`'s ticket goes through when the ticket is marked as
/// the fix for its repo's red main, and is recorded with
/// [`Store::record_hold_passed`] (`docs/design/order.md`, section 4).
pub struct HoldMerges<'a> {
    pub github: &'a dyn GitHub,
    pub shared: &'a Shared,
    pub wait: Duration,
    /// The store and the ticket of the pass this port serves.
    pub pass: Option<(&'a Store, TicketId)>,
}

impl HoldMerges<'_> {
    /// The pass's ticket, when it is marked as fixing main. A store that
    /// cannot be read holds the merge.
    fn fix(&self) -> Option<(&Store, TicketId)> {
        let (store, ticket) = self.pass?;
        match store.ticket(ticket) {
            Ok(found) if found.fixes_main => Some((store, ticket)),
            Ok(_) => None,
            Err(error) => {
                eprintln!("yardd: reading {ticket}'s fixes-main mark: {error}");
                None
            }
        }
    }
}

impl GitHub for HoldMerges<'_> {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        self.github.open_pr(request)
    }

    fn find_pr(&self, repo: &str, branch: &str) -> Result<Option<PrNumber>, PortError> {
        self.github.find_pr(repo, branch)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.github.fetch_pr(repo, pr)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.github.post_status(repo, commit, status)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.github.set_pr_body(repo, pr, body)
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.github.set_pr_title(repo, pr, title)
    }

    fn merge(&self, repo: &str, pr: PrNumber, head: &CommitSha) -> Result<CommitSha, PortError> {
        let red = self.shared.lock().red.contains(repo);
        if red && let Some((store, ticket)) = self.fix() {
            let merged = self.github.merge(repo, pr, head)?;
            if let Err(error) = store.record_hold_passed(ticket, "merge") {
                eprintln!("yardd: recording {ticket}'s merge on a red main: {error}");
            }
            return Ok(merged);
        }
        let mut state = self.shared.lock();
        if state.red.contains(repo) {
            state.held.entry(repo.to_string()).or_default().insert(pr);
            return Err(PortError::RateLimited {
                port: "github",
                wait: self.wait,
                message: format!("merges into {repo} are held: CI on its main is red"),
            });
        }
        drop(state);
        self.github.merge(repo, pr, head)
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.github.post_resolution(repo, issue, marker, body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.github.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.github.close_pr(repo, pr, marker, body)
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.github.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.github.past_reruns(repo, commit)
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.github.failed_logs(repo, commit)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.github.base_ci(repo)
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.github.set_ticket(ticket);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::github::fake::FakeGitHub;

    #[test]
    fn a_merge_into_a_red_repo_is_a_wait_and_others_go_through() {
        let fake = FakeGitHub::new();
        let shared = Shared::new(1);
        let hold = HoldMerges {
            github: &fake,
            shared: &shared,
            wait: Duration::from_secs(60),
            pass: None,
        };
        let pr = hold
            .open_pr(&OpenPr {
                repo: "example/widgets".to_string(),
                branch: "yard/t-1".to_string(),
                head: CommitSha("c1".to_string()),
                title: "t".to_string(),
                body: String::new(),
            })
            .unwrap();
        let head = CommitSha("c1".to_string());
        hold.post_status("example/widgets", &head, ReviewStatus::Approved)
            .unwrap();
        shared.lock().red.insert("example/widgets".to_string());

        let held = hold.merge("example/widgets", pr, &head).unwrap_err();
        assert!(
            matches!(held, PortError::RateLimited { wait, .. } if wait.as_secs() == 60),
            "{held}"
        );

        shared.lock().red.clear();
        assert!(hold.merge("example/widgets", pr, &head).is_ok());
    }
}
