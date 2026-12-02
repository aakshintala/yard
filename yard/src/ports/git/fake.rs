use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use super::{Git, MergeMain, Worktree};
use crate::ports::PortError;
use crate::types::{CommitSha, TicketId};

/// Git with no repository behind it. Commits are named `c1`, `c2`, and so on.
pub struct FakeGit {
    commits: Cell<u32>,
    head: RefCell<Option<CommitSha>>,
    pushed: RefCell<Vec<CommitSha>>,
    merge_main: RefCell<MergeMain>,
    removed: RefCell<Vec<Worktree>>,
    fail_remove: Cell<bool>,
    deleted: RefCell<Vec<String>>,
    unchanged: Cell<bool>,
}

impl FakeGit {
    pub fn new() -> FakeGit {
        FakeGit {
            commits: Cell::new(0),
            head: RefCell::new(None),
            pushed: RefCell::new(Vec::new()),
            merge_main: RefCell::new(MergeMain::UpToDate),
            removed: RefCell::new(Vec::new()),
            fail_remove: Cell::new(false),
            deleted: RefCell::new(Vec::new()),
            unchanged: Cell::new(false),
        }
    }

    /// Every remote branch deleted so far, oldest first.
    pub fn deleted_branches(&self) -> Vec<String> {
        self.deleted.borrow().clone()
    }

    /// Make the next `changed` say the worktree has nothing to commit, as
    /// after a fix job that refuted every finding.
    pub fn leave_unchanged(&self) {
        self.unchanged.set(true);
    }

    /// What `merge_main` returns from now on. The default is `UpToDate`. A
    /// `Merged` commit becomes the branch head.
    pub fn set_merge_main(&self, result: MergeMain) {
        *self.merge_main.borrow_mut() = result;
    }

    /// Move the branch head with no record of it, as a pass that died after
    /// a commit and before its event leaves it.
    pub fn set_head(&self, head: CommitSha) {
        *self.head.borrow_mut() = Some(head);
    }

    /// Every worktree removed so far, oldest first.
    pub fn removed(&self) -> Vec<Worktree> {
        self.removed.borrow().clone()
    }

    /// Make the next `remove_worktree` fail, as a crash partway would.
    pub fn fail_next_remove(&self) {
        self.fail_remove.set(true);
    }

    /// Every commit pushed so far, oldest first.
    pub fn pushed(&self) -> Vec<CommitSha> {
        self.pushed.borrow().clone()
    }
}

impl Default for FakeGit {
    fn default() -> FakeGit {
        FakeGit::new()
    }
}

impl Git for FakeGit {
    fn worktree(&self, _repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        Ok(located(ticket))
    }

    fn changed(&self, _worktree: &Worktree) -> Result<bool, PortError> {
        Ok(!self.unchanged.replace(false))
    }

    fn commit(&self, _worktree: &Worktree, _message: &str) -> Result<CommitSha, PortError> {
        self.commits.set(self.commits.get() + 1);
        let head = CommitSha(format!("c{}", self.commits.get()));
        *self.head.borrow_mut() = Some(head.clone());
        Ok(head)
    }

    fn current_head(&self, _worktree: &Worktree) -> Result<CommitSha, PortError> {
        self.head.borrow().clone().ok_or(PortError::Failed {
            port: "git",
            message: "the branch has no commit".to_string(),
        })
    }

    fn push(&self, _worktree: &Worktree) -> Result<CommitSha, PortError> {
        let head = self.head.borrow().clone().ok_or(PortError::Failed {
            port: "git",
            message: "nothing to push: the branch has no commit".to_string(),
        })?;
        self.pushed.borrow_mut().push(head.clone());
        Ok(head)
    }

    fn merge_main(&self, _worktree: &Worktree) -> Result<MergeMain, PortError> {
        let result = self.merge_main.borrow().clone();
        if let MergeMain::Merged(commit) = &result {
            *self.head.borrow_mut() = Some(commit.clone());
        }
        Ok(result)
    }

    fn remove_worktree(&self, _repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        if self.fail_remove.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "remove_worktree failed".to_string(),
            });
        }
        let worktree = located(ticket);
        self.removed.borrow_mut().push(worktree.clone());
        Ok(worktree)
    }

    fn delete_branch(&self, _repo: &str, ticket: TicketId) -> Result<String, PortError> {
        let branch = located(ticket).branch;
        let mut deleted = self.deleted.borrow_mut();
        // Deleting a branch already gone adds nothing.
        if !deleted.contains(&branch) {
            deleted.push(branch.clone());
        }
        Ok(branch)
    }
}

fn located(ticket: TicketId) -> Worktree {
    Worktree {
        path: PathBuf::from(format!("worktrees/{ticket}")),
        branch: format!("yard/{ticket}"),
    }
}
