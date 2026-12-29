//! The fake git's edit jobs (harness.md, Edit mode; t-1211): a real empty
//! directory for each job's worktree under a root a test gives, so a gate
//! can run in it; a push that "pushes" `job/<id>` when the job left a file
//! there; and the directory's removal.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use super::FakeGit;
use crate::ports::PortError;
use crate::ports::git::{JobPush, Worktree, job_branch};
use crate::types::CommitSha;

/// What the fake holds of edit jobs.
#[derive(Default)]
pub(super) struct Jobs {
    /// Where job worktrees are made; none until a test sets it, and the
    /// port's default refusal stands.
    root: RefCell<Option<PathBuf>>,
    /// Each job's branch pushed, in order.
    pushed: RefCell<Vec<String>>,
    /// Each job whose worktree was removed.
    removed: RefCell<Vec<i64>>,
    /// Whether a push is refused, as an unreachable remote does.
    push_fails: Cell<bool>,
    /// Whether a worktree's removal is refused.
    remove_fails: Cell<bool>,
    /// Whether making a worktree unwinds once the directory is there.
    stop_after_make: Cell<bool>,
}

impl FakeGit {
    /// Make edit jobs' worktrees as directories under `root`.
    #[cfg(test)]
    pub(crate) fn set_job_root(&self, root: PathBuf) {
        *self.jobs.root.borrow_mut() = Some(root);
    }

    /// Refuse every edit job's push while `fails`.
    #[cfg(test)]
    pub(crate) fn fail_job_pushes(&self, fails: bool) {
        self.jobs.push_fails.set(fails);
    }

    /// Refuse every edit job's worktree removal while `fails`.
    #[cfg(test)]
    pub(crate) fn fail_job_removals(&self, fails: bool) {
        self.jobs.remove_fails.set(fails);
    }

    /// Panic once a job's directory is made, as a yardd that stops there.
    pub fn stop_after_job_worktree(&self) {
        self.jobs.stop_after_make.set(true);
    }

    /// Each edit job's branch pushed, in order.
    #[cfg(test)]
    pub(crate) fn job_branches_pushed(&self) -> Vec<String> {
        self.jobs.pushed.borrow().clone()
    }

    /// Each edit job whose worktree was removed, in order.
    #[cfg(test)]
    pub(crate) fn job_worktrees_removed(&self) -> Vec<i64> {
        self.jobs.removed.borrow().clone()
    }

    pub(super) fn job_dir(&self, repo: &str, job: i64) -> Result<PathBuf, PortError> {
        let root = self.jobs.root.borrow().clone().ok_or(PortError::Failed {
            port: "git",
            message: format!("{repo}: the fake makes no edit job worktrees"),
        })?;
        Ok(root.join(format!("job-{job}")))
    }

    pub(super) fn fake_job_worktree(&self, repo: &str, job: i64) -> Result<Worktree, PortError> {
        let path = self.job_dir(repo, job)?;
        std::fs::create_dir_all(&path).map_err(|error| PortError::Failed {
            port: "git",
            message: error.to_string(),
        })?;
        if self.jobs.stop_after_make.get() {
            panic!("stopped after making the edit worktree");
        }
        Ok(Worktree {
            path,
            branch: job_branch(job),
        })
    }

    pub(super) fn fake_push_job(&self, repo: &str, job: i64) -> Result<JobPush, PortError> {
        if self.jobs.push_fails.get() {
            return Err(PortError::Failed {
                port: "git",
                message: "the remote is unreachable".to_string(),
            });
        }
        let path = self.job_dir(repo, job)?;
        let files = std::fs::read_dir(&path)
            .map_err(|error| PortError::Failed {
                port: "git",
                message: format!("edit job {job}'s worktree: {error}"),
            })?
            .count();
        if files == 0 {
            return Ok(JobPush {
                branch: None,
                head: None,
                diff_stat: "no change".to_string(),
            });
        }
        let branch = job_branch(job);
        self.jobs.pushed.borrow_mut().push(branch.clone());
        Ok(JobPush {
            branch: Some(branch),
            head: Some(CommitSha(format!("j{job}"))),
            diff_stat: format!("{files} files changed"),
        })
    }

    pub(super) fn fake_remove_job_worktree(&self, repo: &str, job: i64) -> Result<(), PortError> {
        if self.jobs.remove_fails.get() {
            return Err(PortError::Failed {
                port: "git",
                message: "the worktree is busy".to_string(),
            });
        }
        let path = self.job_dir(repo, job)?;
        let _ = std::fs::remove_dir_all(&path);
        self.jobs.removed.borrow_mut().push(job);
        Ok(())
    }
}
