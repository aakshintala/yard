//! The traits the conductor and the store reach the outside world through.
//!
//! Each port is a directory. Its `mod.rs` holds the trait and its value types:
//! edit it for a change to the port's contract, and update the fake and the
//! adapter in the same PR. `live.rs` holds the real adapter, `fake.rs` the
//! fake for tests, and `remote.rs` the adapter over a worker's connection:
//! each is edited by the ticket that builds that adapter.

pub mod clock;
pub mod git;
pub mod github;
pub mod job_runner;
pub mod rental;

/// The limit a hold of `yardd`'s names, so the wait it ends in is recorded
/// with its reason (`docs/design/worker.md`, section 6b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldBy {
    /// The port's own limit: GitHub's rate limit, or a call `yardd` sends
    /// back to be made again.
    Port,
    /// A build slot: `cause` is the fixed word for what held it, `detail`
    /// its text with the figures.
    BuildSlot { cause: &'static str, detail: String },
    /// A host's job cap: `ahead` names the ticket a free slot is kept for
    /// and the first key it is ahead on; `placed` whether this ticket holds
    /// a claim.
    JobCap {
        ahead: Option<(crate::types::TicketId, &'static str)>,
        placed: bool,
        /// The host whose job slots refused: the review worker's for a
        /// review routed there.
        host: String,
    },
    /// A merge held while the repo's main is red.
    MainRed,
    /// A merge held while another ticket's pass holds the repo's merge
    /// lock (contracts.md, the merge step; t-473): `repo`, and `holder`,
    /// the ticket holding it. A hold, never a refusal.
    MergeLock {
        repo: String,
        holder: crate::types::TicketId,
    },
    /// A merge held while the repo's newest counting release run is red, or
    /// not read yet since `yardd` started (order.md, Amendment 2026-12-09).
    ReleaseRed,
    /// A job's launch held while launching is paused globally.
    Paused,
    /// A job's launch held while launching is paused for its repo alone;
    /// the repo's name.
    RepoPaused(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PortError {
    #[error("{port}: {operation} is not implemented yet")]
    NotImplemented {
        port: &'static str,
        operation: &'static str,
    },
    #[error("{port}: {message}")]
    Failed { port: &'static str, message: String },
    /// A merge was refused because the PR's head is no longer the given commit.
    #[error("{port}: the head moved: {message}")]
    HeadMoved { port: &'static str, message: String },
    /// A merge was refused because the PR cannot be merged as it stands.
    #[error("{port}: not mergeable: {message}")]
    NotMergeable { port: &'static str, message: String },
    /// GitHub refused the App's merge because the PR changes a file under
    /// `.github/workflows/` and the App lacks the `workflows` permission,
    /// which it is never given: a person merges it by hand (t-909).
    #[error("{port}: the merge changes a workflow file: {message}")]
    WorkflowRefused { port: &'static str, message: String },
    /// The service asked for a wait longer than the adapter will sleep. The
    /// caller can wait `wait` and try the pass again later.
    /// The caller's claim on the ticket is gone, so the pass must stop: a
    /// close request drops it, or another holder took it.
    #[error("{port}: {message}")]
    ClaimLost { port: &'static str, message: String },
    /// A call was not sent: the merge lock its caller holds was lost
    /// (`GitHub::merge_unless_lost`). The caller takes its turn again.
    #[error("{port}: the merge lock was lost; the call was not sent")]
    LockLost { port: &'static str },
    /// A merge request was sent and no clear answer came: the host may still
    /// carry it out (code-hosts.md section 1, "An answer that never comes").
    /// Only a merge answers this, and the adapter never sends it again.
    #[error("{port}: no answer to the merge: {message}")]
    Unknown { port: &'static str, message: String },
    /// A push was refused because the remote branch it must update is gone
    /// from the remote: it is never made again.
    #[error("{port}: {message}")]
    BranchMissing { port: &'static str, message: String },
    /// A merge of main was refused by git before it reached a conflict:
    /// local changes or untracked files in the worktree would be
    /// overwritten. `message` is git's, with the files it lists. Trying
    /// again changes nothing until someone cleans the worktree, so the
    /// ticket parks `environment` (t-762, D-762-1).
    #[error("{port}: {message}")]
    MergeBlocked { port: &'static str, message: String },
    #[error("{port}: rate limited, try again in {}s: {message}", wait.as_secs())]
    RateLimited {
        port: &'static str,
        wait: std::time::Duration,
        message: String,
        /// The limit that held the call: [`HeldBy::Port`] but for `yardd`'s
        /// own holds.
        held_by: HeldBy,
    },
    /// The host's worker is not connected, or its connection dropped under
    /// the call. The caller can try the pass again once it reconnects.
    #[error("the worker for {host} is not connected")]
    HostDown { host: String },
    /// `[tools]` is set and the host's worker has no tools version yet: a
    /// job would start unpinned. The caller waits for a deploy.
    #[error("no tools version is installed on {host} yet: run `yard tools deploy <sha>`")]
    NoTools { host: String },
}
