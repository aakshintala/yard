use std::cell::{Cell, RefCell};

use super::{
    Check, CheckState, GitHub, IssueClose, OpenPr, PrSnapshot, PrState, Rerun, ReviewStatus,
    RunAttempt,
};
use crate::ports::PortError;
use crate::types::{CommitSha, IssueNumber, PrNumber};

/// GitHub held in memory. A PR opens with one check, `ci`, passing unless a
/// test says otherwise with [`FakeGitHub::open_with`], unless the
/// branch already has an open PR, which is returned instead; a test
/// changes what later reads see with [`FakeGitHub::set_pr`]. Like the real
/// ruleset, `merge` refuses a head with no approved review status, and one
/// where a check named by [`FakeGitHub::require_check`] is not passing; a
/// check nobody requires may be red. Like the API, a moved head and an
/// unmergeable PR are different errors.
pub struct FakeGitHub {
    opened: RefCell<Vec<OpenPr>>,
    bodies: RefCell<Vec<(PrNumber, String)>>,
    prs: RefCell<Vec<PrSnapshot>>,
    statuses: RefCell<Vec<(CommitSha, ReviewStatus)>>,
    comments: RefCell<Vec<(IssueNumber, String)>>,
    closed: RefCell<Vec<(IssueNumber, IssueClose)>>,
    pr_comments: RefCell<Vec<(PrNumber, String)>>,
    fail_close: Cell<bool>,
    merge_on_close: Cell<bool>,
    failed_tests: RefCell<Vec<(CommitSha, Vec<String>)>>,
    reruns: RefCell<Vec<CommitSha>>,
    next_rerun: RefCell<Option<Rerun>>,
    base_green: Cell<bool>,
    opens_with: Cell<CheckState>,
    required: RefCell<Vec<String>>,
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
            bodies: RefCell::new(Vec::new()),
            prs: RefCell::new(Vec::new()),
            statuses: RefCell::new(Vec::new()),
            comments: RefCell::new(Vec::new()),
            closed: RefCell::new(Vec::new()),
            pr_comments: RefCell::new(Vec::new()),
            fail_close: Cell::new(false),
            merge_on_close: Cell::new(false),
            failed_tests: RefCell::new(Vec::new()),
            reruns: RefCell::new(Vec::new()),
            next_rerun: RefCell::new(None),
            base_green: Cell::new(true),
            opens_with: Cell::new(CheckState::Passed),
            required: RefCell::new(Vec::new()),
        }
    }

    /// An open PR at `head` whose one check, `ci`, is in `state`, on the
    /// first attempt of Actions run 1.
    pub fn snapshot(head: &CommitSha, state: CheckState) -> PrSnapshot {
        FakeGitHub::snapshot_at(head, state, 1)
    }

    /// [`FakeGitHub::snapshot`] with `ci` on `attempt` of run 1.
    pub fn snapshot_at(head: &CommitSha, state: CheckState, attempt: u32) -> PrSnapshot {
        PrSnapshot {
            head: head.clone(),
            state: PrState::Open,
            checks: vec![Check {
                name: "ci".to_string(),
                state,
                run: Some(RunAttempt { run: 1, attempt }),
            }],
            conflicting: false,
            behind: false,
        }
    }

    /// Make the next `rerun_failed` answer `answer` and do nothing else.
    pub fn answer_next_rerun(&self, answer: Rerun) {
        self.next_rerun.replace(Some(answer));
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

    /// Every body set on a PR after it opened, oldest first.
    pub fn bodies(&self) -> Vec<(PrNumber, String)> {
        self.bodies.borrow().clone()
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

    /// Every PR comment posted by `close_pr`, oldest first.
    pub fn pr_comments(&self) -> Vec<(PrNumber, String)> {
        self.pr_comments.borrow().clone()
    }

    /// Make the next `close_issue` fail, as a crash partway would.
    /// Make the next `close_pr` find the PR merged: a merge that won the race
    /// against the close.
    pub fn merge_during_next_close(&self) {
        self.merge_on_close.set(true);
    }

    pub fn fail_next_close_issue(&self) {
        self.fail_close.set(true);
    }

    /// The test names the failed jobs' logs give for `commit`.
    pub fn set_failed_tests(&self, commit: &CommitSha, tests: &[&str]) {
        let tests = tests.iter().map(|name| name.to_string()).collect();
        self.failed_tests.borrow_mut().push((commit.clone(), tests));
    }

    /// Every commit whose failed jobs were rerun, oldest first.
    pub fn reruns(&self) -> Vec<CommitSha> {
        self.reruns.borrow().clone()
    }

    /// PRs opened from now on start with their `ci` check in `state`.
    pub fn open_with(&self, state: CheckState) {
        self.opens_with.set(state);
    }

    /// Set what [`GitHub::base_ci_green`] answers. True at first.
    pub fn set_base_green(&self, green: bool) {
        self.base_green.set(green);
    }

    /// Make `name` a required check, as the ruleset's list does: `merge`
    /// refuses a PR where it is absent or not passing. None are required at
    /// first.
    pub fn require_check(&self, name: &str) {
        self.required.borrow_mut().push(name.to_string());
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
            prs.push(FakeGitHub::snapshot(&request.head, self.opens_with.get()));
        }
        i64::try_from(number)
            .map(PrNumber)
            .map_err(|error| failed(error.to_string()))
    }

    fn find_pr(&self, repo: &str, branch: &str) -> Result<Option<PrNumber>, PortError> {
        let opened = self.opened.borrow();
        let prs = self.prs.borrow();
        // `opened` and `prs` run in step: entry n is pull request n + 1.
        let theirs: Vec<usize> = opened
            .iter()
            .enumerate()
            .filter(|(_, earlier)| earlier.repo == repo && earlier.branch == branch)
            .map(|(index, _)| index)
            .collect();
        let open = theirs
            .iter()
            .find(|index| prs[**index].state == PrState::Open);
        let found = open.or(theirs.last()).copied();
        Ok(found.map(|index| PrNumber(index as i64 + 1)))
    }

    fn fetch_pr(&self, _repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        Ok(self.prs.borrow()[self.index(pr)?].clone())
    }

    fn set_pr_body(&self, _repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.index(pr)?;
        self.bodies.borrow_mut().push((pr, body.to_string()));
        Ok(())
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
        let green = self.required.borrow().iter().all(|name| {
            snapshot
                .checks
                .iter()
                .any(|check| check.name == *name && check.state == CheckState::Passed)
        });
        if snapshot.state == PrState::Open && snapshot.head != *head {
            return Err(PortError::HeadMoved {
                port: "github",
                message: format!("#{pr} is at {}, not {head}", snapshot.head),
            });
        }
        if snapshot.state != PrState::Open || !green || !approved || snapshot.conflicting {
            return Err(PortError::NotMergeable {
                port: "github",
                message: format!(
                    "#{pr} at {head} needs to be open, with its required checks passing, an \
                     approved review status and no conflict with its base"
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

    fn close_pr(
        &self,
        _repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let index = self.index(pr)?;
        let mut comments = self.pr_comments.borrow_mut();
        let posted = comments
            .iter()
            .any(|(on, text)| *on == pr && text.lines().next() == Some(marker));
        if !posted {
            comments.push((pr, format!("{marker}\n\n{body}")));
        }
        // A merged PR stays merged; closing an open one closes it.
        let snapshot = &mut self.prs.borrow_mut()[index];
        if snapshot.state == PrState::Open {
            snapshot.state = match self.merge_on_close.replace(false) {
                true => PrState::Merged,
                false => PrState::Closed,
            };
        }
        Ok(())
    }

    /// Reruns once per commit: the failed checks on PRs at `commit` go back
    /// to pending on their run's next attempt. Every call reports the runs
    /// rerun on `commit`.
    fn rerun_failed(&self, _repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        if let Some(answer) = self.next_rerun.take() {
            return Ok(answer);
        }
        let mut runs = Vec::new();
        let first = !self.reruns.borrow().contains(commit);
        for pr in self.prs.borrow_mut().iter_mut() {
            if pr.head != *commit {
                continue;
            }
            for check in pr.checks.iter_mut() {
                let Some(run) = check.run.as_mut() else {
                    continue;
                };
                if first && check.state == CheckState::Failed {
                    check.state = CheckState::Pending;
                    run.attempt += 1;
                }
                if run.attempt > 1 && !runs.contains(run) {
                    runs.push(*run);
                }
            }
        }
        if first {
            self.reruns.borrow_mut().push(commit.clone());
        }
        let tests = self.failed_tests.borrow();
        let found = tests.iter().find(|(on, _)| on == commit);
        let tests = found.map(|(_, tests)| tests.clone()).unwrap_or_default();
        Ok(Rerun::Requested { runs, tests })
    }

    fn base_ci_green(&self, _repo: &str) -> Result<bool, PortError> {
        Ok(self.base_green.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PR at `c1` with one check, `lint`, in `state`, opened and approved.
    fn approved(github: &FakeGitHub, state: CheckState) -> (PrNumber, CommitSha) {
        let head = CommitSha("c1".to_string());
        let pr = github
            .open_pr(&OpenPr {
                repo: "example/widgets".to_string(),
                branch: "yard/t-1".to_string(),
                head: head.clone(),
                title: "t".to_string(),
                body: String::new(),
            })
            .unwrap();
        let mut snapshot = FakeGitHub::snapshot(&head, state);
        snapshot.checks[0].name = "lint".to_string();
        github.set_pr(pr, snapshot).unwrap();
        github
            .post_status("example/widgets", &head, ReviewStatus::Approved)
            .unwrap();
        (pr, head)
    }

    #[test]
    fn a_red_check_nobody_requires_does_not_stop_a_merge() {
        let github = FakeGitHub::new();
        let (pr, head) = approved(&github, CheckState::Failed);
        github.merge("example/widgets", pr, &head).unwrap();
    }

    #[test]
    fn a_required_check_that_is_not_passing_or_not_there_stops_a_merge() {
        let github = FakeGitHub::new();
        let (pr, head) = approved(&github, CheckState::Failed);
        github.require_check("lint");
        let refused = github.merge("example/widgets", pr, &head).unwrap_err();
        assert!(
            matches!(refused, PortError::NotMergeable { .. }),
            "{refused}"
        );
        github
            .set_pr(pr, FakeGitHub::snapshot(&head, CheckState::Passed))
            .unwrap();
        let refused = github.merge("example/widgets", pr, &head).unwrap_err();
        assert!(
            matches!(refused, PortError::NotMergeable { .. }),
            "{refused}"
        );
    }
}
