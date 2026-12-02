use std::cell::{Cell, RefCell};

use super::{Check, CheckState, GitHub, IssueClose, OpenPr, PrSnapshot, PrState, ReviewStatus};
use crate::ports::PortError;
use crate::types::{CommitSha, IssueNumber, PrNumber};

/// GitHub held in memory. A PR opens with one passing check, `ci`, unless the
/// branch already has an open PR, which is returned instead; a test
/// changes what later reads see with [`FakeGitHub::set_pr`]. Like the real
/// ruleset, `merge` refuses a head with no approved review status; like the
/// API, a moved head and an unmergeable PR are different errors.
pub struct FakeGitHub {
    opened: RefCell<Vec<OpenPr>>,
    prs: RefCell<Vec<PrSnapshot>>,
    statuses: RefCell<Vec<(CommitSha, ReviewStatus)>>,
    comments: RefCell<Vec<(IssueNumber, String)>>,
    closed: RefCell<Vec<(IssueNumber, IssueClose)>>,
    fail_close: Cell<bool>,
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "github",
        message,
    }
}

impl FakeGitHub {
    pub fn new() -> FakeGitHub {
        FakeGitHub {
            opened: RefCell::new(Vec::new()),
            prs: RefCell::new(Vec::new()),
            statuses: RefCell::new(Vec::new()),
            comments: RefCell::new(Vec::new()),
            closed: RefCell::new(Vec::new()),
            fail_close: Cell::new(false),
        }
    }

    /// An open PR at `head` whose one check, `ci`, is in `state`.
    pub fn snapshot(head: &CommitSha, state: CheckState) -> PrSnapshot {
        PrSnapshot {
            head: head.clone(),
            state: PrState::Open,
            checks: vec![Check {
                name: "ci".to_string(),
                state,
            }],
        }
    }

    /// Replace what GitHub shows for `pr`.
    pub fn set_pr(&self, pr: PrNumber, snapshot: PrSnapshot) -> Result<(), PortError> {
        let index = self.index(pr)?;
        self.prs.borrow_mut()[index] = snapshot;
        Ok(())
    }

    /// Every PR opened so far, oldest first.
    pub fn opened(&self) -> Vec<OpenPr> {
        self.opened.borrow().clone()
    }

    /// Every review status posted so far, oldest first.
    pub fn statuses(&self) -> Vec<(CommitSha, ReviewStatus)> {
        self.statuses.borrow().clone()
    }

    /// Every issue comment posted so far, oldest first.
    pub fn comments(&self) -> Vec<(IssueNumber, String)> {
        self.comments.borrow().clone()
    }

    /// Every issue closed, oldest first. Closing a closed issue adds nothing.
    pub fn closed_issues(&self) -> Vec<(IssueNumber, IssueClose)> {
        self.closed.borrow().clone()
    }

    /// Make the next `close_issue` fail, as a crash partway would.
    pub fn fail_next_close_issue(&self) {
        self.fail_close.set(true);
    }

    fn index(&self, pr: PrNumber) -> Result<usize, PortError> {
        usize::try_from(pr.0 - 1)
            .ok()
            .filter(|index| *index < self.prs.borrow().len())
            .ok_or_else(|| failed(format!("no pull request #{pr}")))
    }
}

impl Default for FakeGitHub {
    fn default() -> FakeGitHub {
        FakeGitHub::new()
    }
}

impl GitHub for FakeGitHub {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        let mut opened = self.opened.borrow_mut();
        let mut prs = self.prs.borrow_mut();
        // `opened` and `prs` run in step: entry n is pull request n + 1.
        let open = opened.iter().zip(prs.iter()).position(|(earlier, pr)| {
            earlier.repo == request.repo
                && earlier.branch == request.branch
                && pr.state == PrState::Open
        });
        let number = open.map_or(prs.len() + 1, |index| index + 1);
        if open.is_none() {
            opened.push(request.clone());
            prs.push(FakeGitHub::snapshot(&request.head, CheckState::Passed));
        }
        i64::try_from(number)
            .map(PrNumber)
            .map_err(|error| failed(error.to_string()))
    }

    fn fetch_pr(&self, _repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        Ok(self.prs.borrow()[self.index(pr)?].clone())
    }

    fn post_status(
        &self,
        _repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.statuses.borrow_mut().push((commit.clone(), status));
        Ok(())
    }

    fn merge(&self, _repo: &str, pr: PrNumber, head: &CommitSha) -> Result<CommitSha, PortError> {
        let index = self.index(pr)?;
        let mut prs = self.prs.borrow_mut();
        let snapshot = &mut prs[index];
        let approved = self
            .statuses
            .borrow()
            .contains(&(head.clone(), ReviewStatus::Approved));
        let green = !snapshot.checks.is_empty()
            && snapshot
                .checks
                .iter()
                .all(|check| check.state == CheckState::Passed);
        if snapshot.state == PrState::Open && snapshot.head != *head {
            return Err(PortError::HeadMoved {
                port: "github",
                message: format!("#{pr} is at {}, not {head}", snapshot.head),
            });
        }
        if snapshot.state != PrState::Open || !green || !approved {
            return Err(PortError::NotMergeable {
                port: "github",
                message: format!(
                    "#{pr} at {head} needs to be open, with passing checks and an \
                     approved review status"
                ),
            });
        }
        snapshot.state = PrState::Merged;
        Ok(CommitSha(format!("merge-{head}")))
    }

    fn post_resolution(
        &self,
        _repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let mut comments = self.comments.borrow_mut();
        let posted = comments
            .iter()
            .any(|(on, text)| *on == issue && text.lines().next() == Some(marker));
        if !posted {
            comments.push((issue, format!("{marker}\n\n{body}")));
        }
        Ok(())
    }

    fn close_issue(
        &self,
        _repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        if self.fail_close.replace(false) {
            return Err(failed(format!("closing #{issue} failed")));
        }
        let mut closed = self.closed.borrow_mut();
        if !closed.iter().any(|(on, _)| *on == issue) {
            closed.push((issue, how));
        }
        Ok(())
    }
}
