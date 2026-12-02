use super::{Git, MergeMain, Worktree};
use crate::ports::PortError;
use crate::types::{CommitSha, TicketId};

/// The real git adapter. Not written yet: every call says so.
pub struct LiveGit;

fn not_implemented<T>(operation: &'static str) -> Result<T, PortError> {
    Err(PortError::NotImplemented {
        port: "git",
        operation,
    })
}

impl Git for LiveGit {
    fn worktree(&self, _repo: &str, _ticket: TicketId) -> Result<Worktree, PortError> {
        not_implemented("worktree")
    }

    fn commit(&self, _worktree: &Worktree, _message: &str) -> Result<CommitSha, PortError> {
        not_implemented("commit")
    }

    fn push(&self, _worktree: &Worktree) -> Result<CommitSha, PortError> {
        not_implemented("push")
    }

    fn merge_main(&self, _worktree: &Worktree) -> Result<MergeMain, PortError> {
        not_implemented("merge_main")
    }
}
