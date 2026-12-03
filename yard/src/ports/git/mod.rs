//! Git in a ticket's worktree.

pub mod fake;
pub mod live;
pub mod remote;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::PortError;
use crate::types::{CommitSha, TicketId};

/// A ticket's checkout and the branch it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

/// What merging main into the branch did. Branches are never rebased.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMain {
    UpToDate,
    Merged(CommitSha),
    /// The merge was abandoned; the worktree is as it was.
    Conflict {
        paths: Vec<String>,
    },
}

pub trait Git {
    /// Create the ticket's worktree and branch, or return the ones that exist.
    fn worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError>;

    /// Whether the worktree has any change to commit: a changed, new or
    /// deleted file.
    fn changed(&self, worktree: &Worktree) -> Result<bool, PortError>;

    /// Commit every change in the worktree and return the branch head. Fails
    /// when nothing changed; ask [`Git::changed`] first.
    fn commit(&self, worktree: &Worktree, message: &str) -> Result<CommitSha, PortError>;

    /// The commit the worktree's branch is on now, whether or not this
    /// session made it. A step that must know where a job left the branch
    /// reads it here, never from the record.
    fn current_head(&self, worktree: &Worktree) -> Result<CommitSha, PortError>;

    /// Push the branch and return the commit that was pushed. Never forces.
    fn push(&self, worktree: &Worktree) -> Result<CommitSha, PortError>;

    /// Merge main into the branch.
    fn merge_main(&self, worktree: &Worktree) -> Result<MergeMain, PortError>;

    /// Whether `commit` is a merge of main onto `onto`: two parents, the
    /// first `onto` and the second in main's history, fetched first, and not
    /// in `onto`'s; or a fast-forward, a commit in main's history whose own
    /// history holds `onto`.
    fn is_main_merge(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        onto: &CommitSha,
    ) -> Result<bool, PortError>;

    /// The paths the ticket's branch changes against main: the files its pull
    /// request's diff holds, whichever commits made them.
    fn changed_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError>;

    /// Whether `ancestor` is in the history of `descendant`. Fetches the
    /// ticket's branch from the remote first, so a commit someone pushed to
    /// it from outside is known here.
    fn is_ancestor(
        &self,
        worktree: &Worktree,
        ancestor: &CommitSha,
        descendant: &CommitSha,
    ) -> Result<bool, PortError>;

    /// Delete the ticket's worktree and everything in it, build output
    /// included, and return the worktree that was removed. The branch is
    /// kept. The worktree's path and branch depend only on the repo and the
    /// ticket, so this needs no record of having made it: a worktree that
    /// does not exist, or is already gone, is removed with success.
    fn remove_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError>;

    /// Delete the ticket's branch on the remote and return its name. Found by
    /// repo and ticket, like [`Git::remove_worktree`]. A branch already gone
    /// from the remote is removed with success. The local branch is kept.
    fn delete_branch(&self, repo: &str, ticket: TicketId) -> Result<String, PortError>;
}
