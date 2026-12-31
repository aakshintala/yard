//! Call types and errors for the worker protocol.

use serde::{Deserialize, Serialize};

use crate::ports::PortError;
use crate::ports::git::Worktree;
use crate::ports::git::live::bundle::Outgoing;
use crate::types::CommitSha;

/// How a call failed, as `PortError` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallError {
    /// `failed`, `head_moved`, `rate_limited`, `not_mergeable`, `claim_lost`, `branch_missing`,
    /// `merge_blocked`, `workflow_refused`, `unknown` or `no_tools`.
    pub(crate) kind: String,
    /// The error's message without its port, which the receiving side adds.
    pub(crate) message: String,
    /// How long a `rate_limited` caller should wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wait_secs: Option<u64>,
}

impl CallError {
    pub(crate) fn from_port(error: &PortError) -> CallError {
        let (kind, message, wait_secs) = match error {
            PortError::HeadMoved { message, .. } => ("head_moved", message.clone(), None),
            PortError::NotMergeable { message, .. } => ("not_mergeable", message.clone(), None),
            PortError::RateLimited { message, wait, .. } => {
                ("rate_limited", message.clone(), Some(wait.as_secs()))
            }
            PortError::Failed { message, .. } => ("failed", message.clone(), None),
            PortError::ClaimLost { message, .. } => ("claim_lost", message.clone(), None),
            PortError::BranchMissing { message, .. } => ("branch_missing", message.clone(), None),
            PortError::MergeBlocked { message, .. } => ("merge_blocked", message.clone(), None),
            PortError::WorkflowRefused { message, .. } => {
                ("workflow_refused", message.clone(), None)
            }
            PortError::Unknown { message, .. } => ("unknown", message.clone(), None),
            // The host's name alone, so the receiver says it as its own.
            PortError::NoTools { host } => ("no_tools", host.clone(), None),
            PortError::NotImplemented { .. }
            | PortError::HostDown { .. }
            | PortError::LockLost { .. } => ("failed", error.to_string(), None),
        };
        CallError {
            kind: kind.to_string(),
            message,
            wait_secs,
        }
    }

    pub(crate) fn into_port(self, port: &'static str) -> PortError {
        let message = self.message;
        match self.kind.as_str() {
            "head_moved" => PortError::HeadMoved { port, message },
            "not_mergeable" => PortError::NotMergeable { port, message },
            "claim_lost" => PortError::ClaimLost { port, message },
            "branch_missing" => PortError::BranchMissing { port, message },
            "merge_blocked" => PortError::MergeBlocked { port, message },
            "workflow_refused" => PortError::WorkflowRefused { port, message },
            "unknown" => PortError::Unknown { port, message },
            "no_tools" => PortError::NoTools { host: message },
            "rate_limited" => PortError::RateLimited {
                port,
                wait: std::time::Duration::from_secs(self.wait_secs.unwrap_or(0)),
                message,
                held_by: crate::ports::HeldBy::Port,
            },
            _ => PortError::Failed { port, message },
        }
    }
}

/// One call on the test half of a split check (ci-throughput.md section 5,
/// D-874-1), answered by the runner: the hand-off runs on the check's own
/// host, inside the gate. The two on its token serve a whole check too, one
/// whose runner restarted (t-2330).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case")]
pub enum TestCall {
    /// Whether the check's build ended in success and waits for its test
    /// job; the reply is a bool.
    Awaits,
    /// The test slot the check's test job runs in; the reply is a number,
    /// or null when it is not running.
    SlotOf,
    /// Start the check's test job in test slot `slot`, with `threads` as
    /// `NEXTEST_TEST_THREADS`. Started once. After it, the worker waits on
    /// the check's key again and sends `ended` when the test job ends.
    Start { slot: u32, threads: Option<u32> },
    /// Whether the check waits for a new lane token to go on; the reply is a
    /// bool. A worker that predates it answers with an error.
    NeedsToken,
    /// Hold `token` for the check, in memory only. After it, the worker
    /// waits on the check's key again, unless its test job is still to be
    /// started.
    GiveToken {
        token: crate::ports::job_runner::LaneToken,
    },
}

/// One call on a lane host's repo caches (repos.md section 3), answered by
/// the runner, which owns them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case")]
pub enum CacheCall {
    /// Remove `repo`'s whole `{cache}`; the reply is whether there was one.
    Clear { repo: String },
    /// Each slot directory and its size; the reply is a
    /// `[SlotDirSize]`.
    SlotDirs,
    /// The keys of the `yard slot-guard`s still running; the reply is a
    /// `[String]`, or null when the host cannot say. The worker cannot enter the lane user's worktrees, so it
    /// asks the runner, which can.
    Guards,
    /// Remove each slot directory over its repo's cap in `caps` (GB) whose
    /// `(repo, slot)` is not in `held`; the reply is a `[String]`, the
    /// directories removed.
    Sweep {
        caps: std::collections::BTreeMap<String, u64>,
        held: Vec<(String, u32)>,
    },
    /// Make the host ready to be stopped (machines.md section 3): stop the
    /// build daemons yard started, then write everything to the disk. The
    /// reply is null, once both are done. A runner that predates it answers
    /// with an error.
    Settle,
    /// Expire the build of `job` that held slot `slot` of `repo` past its
    /// deadline (D-848-1): kill its command's group, `group` when the slot
    /// holds no group file, and set its directory aside when a process is
    /// left. `started_ms` is when the command started: a group whose leader
    /// started later is another command. The reply is an `Expired`.
    Expire {
        repo: String,
        slot: u32,
        group: Option<u32>,
        job: String,
        started_ms: Option<i64>,
    },
}

/// Edit-job calls, keyed by job rather than ticket. Older peers refuse
/// this separate protocol rather than falling back to a ticket's branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case")]
pub enum JobGitCall {
    /// Where `Worktree` would make the job's worktree; makes nothing.
    Path {
        repo: String,
    },
    Worktree {
        repo: String,
        base: String,
    },
    Push {
        repo: String,
        base: String,
        message: String,
    },
    Gate {
        repo: String,
        command: String,
        timeout_secs: u64,
    },
    Remove {
        repo: String,
    },
}

/// One `Git` port call: `op` is the method's name, `args` its arguments.
/// The worker replies with the method's return value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case")]
pub enum GitCall {
    FetchNamedSaved {
        worktree: Worktree,
        body: String,
    },
    Worktree {
        repo: String,
    },
    /// [`crate::ports::git::Git::fresh_worktree`]: as `worktree`, never
    /// restoring the wip ref. A yardd before it refuses the call rather
    /// than restore work given up.
    FreshWorktree {
        repo: String,
    },
    /// [`crate::ports::git::Git::locate`]: whether the worktree the record
    /// names is usable here, else one made from what the remote holds.
    Locate {
        repo: String,
        recorded: Worktree,
        #[serde(default)]
        branch: Option<String>,
        /// A move gave the saved work up (`--from-branch`): start from the
        /// branch's head, not the wip ref. Absent from a yardd before it.
        #[serde(default)]
        given_up: bool,
        /// Where to start from, which `given_up` only approximates. Absent
        /// from a yardd before it.
        #[serde(default)]
        start: Option<crate::ports::git::Start>,
    },
    /// Before a `locate` from a kept save (parks.md section 3): take
    /// `commit` into the lane's clone, from the remote's heads or from
    /// `bundle`, a base64 bundle yardd made. Answers whether it is there.
    Receive {
        repo: String,
        commit: CommitSha,
        #[serde(default)]
        bundle: Option<String>,
    },
    WorktreeOn {
        repo: String,
        branch: String,
    },
    SetAsideSavedCopies {
        worktree: Worktree,
    },
    Changed {
        worktree: Worktree,
    },
    Commit {
        worktree: Worktree,
        message: String,
    },
    CommitPatch {
        worktree: Worktree,
        patch: String,
        message: String,
    },
    CurrentHead {
        worktree: Worktree,
    },
    Push {
        worktree: Worktree,
        /// The commit this ticket last pushed, the only remote head a head
        /// that rewrote it may be rebuilt on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own_last_push: Option<CommitSha>,
    },
    WipTree {
        worktree: Worktree,
    },
    SaveWip {
        worktree: Worktree,
    },
    ConflictsWithMain {
        worktree: Worktree,
        commit: CommitSha,
    },
    MergeMain {
        worktree: Worktree,
    },
    AbortMerge {
        worktree: Worktree,
    },
    TakeMain {
        worktree: Worktree,
        paths: Vec<String>,
    },
    RenumberMigrations {
        worktree: Worktree,
        migrations: crate::ports::git::Migrations,
        merge: CommitSha,
    },
    /// [`crate::ports::git::Git::undo_renumber`]: the reply is the commit
    /// the worktree went back to, if it did.
    UndoRenumber {
        worktree: Worktree,
        head: CommitSha,
    },
    Reset {
        worktree: Worktree,
        to: CommitSha,
    },
    /// [`crate::ports::git::Git::reset_keep`].
    ResetKeep {
        worktree: Worktree,
        to: CommitSha,
    },
    /// [`crate::ports::git::Git::stray_paths`]: the paths a discard would
    /// remove; the reply is the list.
    StrayPaths {
        worktree: Worktree,
    },
    /// [`crate::ports::git::Git::discard_strays`]: what a review or verify
    /// left in the worktree, discarded; the reply is the paths it held.
    DiscardStrays {
        worktree: Worktree,
        to: CommitSha,
    },
    /// [`crate::ports::git::Git::move_branch`]: the branch moved to a
    /// rebuilt commit once its push is recorded.
    MoveBranch {
        worktree: Worktree,
        from: CommitSha,
        to: CommitSha,
    },
    /// [`crate::ports::git::Git::push_empty`]: an empty commit pushed onto
    /// `on`; the reply is a [`crate::ports::git::EmptyPush`].
    PushEmpty {
        worktree: Worktree,
        on: CommitSha,
    },
    Parents {
        worktree: Worktree,
        commit: CommitSha,
    },
    Tree {
        worktree: Worktree,
        commit: CommitSha,
    },
    SavedHead {
        worktree: Worktree,
    },
    MainHead {
        worktree: Worktree,
    },
    MergeBase {
        worktree: Worktree,
        commit: CommitSha,
    },
    ConflictMarkers {
        worktree: Worktree,
        paths: Vec<String>,
    },
    IsMainMerge {
        worktree: Worktree,
        commit: CommitSha,
        onto: CommitSha,
    },
    ReproducesMerge {
        worktree: Worktree,
        commit: CommitSha,
    },
    MergeTree {
        worktree: Worktree,
        ours: CommitSha,
        theirs: CommitSha,
    },
    Resolution {
        worktree: Worktree,
        commit: CommitSha,
    },
    FollowUp {
        worktree: Worktree,
        merge: CommitSha,
        head: CommitSha,
    },
    ChangedPaths {
        worktree: Worktree,
    },
    AlreadyOnMain {
        worktree: Worktree,
    },
    DifferFrom {
        worktree: Worktree,
        commit: CommitSha,
    },
    PushedPaths {
        worktree: Worktree,
        source: String,
    },
    Workflows {
        worktree: Worktree,
    },
    WorkflowFiles {
        worktree: Worktree,
    },
    DiffStat {
        worktree: Worktree,
    },
    /// [`crate::ports::git::Git::branch_lines`].
    BranchLines {
        worktree: Worktree,
    },
    /// [`crate::ports::git::Git::moved_lines`].
    MovedLines {
        worktree: Worktree,
    },
    /// [`crate::ports::git::Git::lines_between`].
    LinesBetween {
        worktree: Worktree,
        from: CommitSha,
        to: CommitSha,
    },
    Uncommitted {
        worktree: Worktree,
    },
    /// [`crate::ports::git::Git::restore_saved`].
    RestoreSaved {
        worktree: Worktree,
    },
    /// [`crate::ports::git::Git::unused_save`].
    UnusedSave {
        repo: String,
        #[serde(default)]
        head: Option<CommitSha>,
    },
    WorktreeDiff {
        worktree: Worktree,
    },
    OnMain {
        worktree: Worktree,
        paths: Vec<String>,
    },
    HasLine {
        worktree: Worktree,
        commit: CommitSha,
        path: String,
        line: String,
    },
    MainHolds {
        worktree: Worktree,
        path: String,
        quotes: Vec<String>,
    },
    BaseHolds {
        worktree: Worktree,
        commit: CommitSha,
        path: String,
        lines: Vec<u32>,
        quotes: Vec<String>,
    },
    MainDir {
        worktree: Worktree,
        dir: String,
    },
    DirAt {
        worktree: Worktree,
        commit: CommitSha,
        dir: String,
    },
    AheadOfMain {
        worktree: Worktree,
    },
    IsAncestor {
        worktree: Worktree,
        ancestor: CommitSha,
        descendant: CommitSha,
    },
    RemoveWorktree {
        repo: String,
    },
    /// [`crate::ports::git::Git::remove_scratch_checkout`].
    RemoveScratchCheckout {
        repo: String,
    },
    /// [`crate::ports::git::Git::scratch_checkout`].
    ScratchCheckout {
        repo: String,
        commit: CommitSha,
    },
    /// Delete the build output in the ticket's worktree at `paths`; the
    /// reply is each path cleared or skipped
    /// ([`crate::ports::git::Git::clear_build`]).
    ClearBuild {
        repo: String,
        #[serde(default)]
        paths: Option<Vec<String>>,
    },
    DeleteBranch {
        repo: String,
        #[serde(default)]
        imported: Option<String>,
    },
    State {
        repo: String,
    },
    SaveClosed {
        repo: String,
    },
    DeleteClosed {
        repo: String,
    },
    /// What a close would save, and its workflow files (parks.md 3b).
    ClosedWorkflows {
        repo: String,
    },
    /// Between the worker and its runner alone: write the commit a push or a
    /// save sends as a bundle, for the worker to push from its own
    /// repository (identities.md, ticket 16). The runner answers
    /// `Option<Bundled>` and pushes nothing.
    Bundle {
        repo: String,
        outgoing: Outgoing,
        /// Carry the commit whole even when the base branch holds it: a
        /// `yard park bundle` hands it to a clone that may lack it.
        #[serde(default)]
        whole: bool,
        /// Leave nothing out, not even what the base branch held: yardd
        /// keeps a `workflow_edit` park's head in a clone that may lack it
        /// (parks.md section 3b, D-816-1).
        #[serde(default)]
        entire: bool,
        /// Keep the bundle (always whole) in a file and answer its size in
        /// `bytes`, not its bytes: yardd reads it with `bundle_part`, so no
        /// reply passes the cap on a worker's line.
        #[serde(default)]
        kept: bool,
    },
    /// The next part of the bundle a `bundle` call with `kept` kept: up to
    /// 4 MiB from `offset`. The runner answers a `BundlePart`, and removes
    /// the file once a part reaches its end.
    BundlePart {
        repo: String,
        offset: u64,
    },
}

impl GitCall {
    /// The worktree the call works in, for the calls that take one.
    pub(crate) fn worktree(&self) -> Option<&Worktree> {
        match self {
            GitCall::FetchNamedSaved { worktree, .. }
            | GitCall::SetAsideSavedCopies { worktree }
            | GitCall::Changed { worktree }
            | GitCall::Commit { worktree, .. }
            | GitCall::CommitPatch { worktree, .. }
            | GitCall::CurrentHead { worktree }
            | GitCall::Push { worktree, .. }
            | GitCall::WipTree { worktree }
            | GitCall::SaveWip { worktree }
            | GitCall::ConflictsWithMain { worktree, .. }
            | GitCall::MergeMain { worktree }
            | GitCall::AbortMerge { worktree }
            | GitCall::TakeMain { worktree, .. }
            | GitCall::RenumberMigrations { worktree, .. }
            | GitCall::UndoRenumber { worktree, .. }
            | GitCall::Reset { worktree, .. }
            | GitCall::ResetKeep { worktree, .. }
            | GitCall::StrayPaths { worktree }
            | GitCall::DiscardStrays { worktree, .. }
            | GitCall::MoveBranch { worktree, .. }
            | GitCall::PushEmpty { worktree, .. }
            | GitCall::Parents { worktree, .. }
            | GitCall::Tree { worktree, .. }
            | GitCall::SavedHead { worktree }
            | GitCall::MainHead { worktree }
            | GitCall::MergeBase { worktree, .. }
            | GitCall::ConflictMarkers { worktree, .. }
            | GitCall::IsMainMerge { worktree, .. }
            | GitCall::ReproducesMerge { worktree, .. }
            | GitCall::MergeTree { worktree, .. }
            | GitCall::Resolution { worktree, .. }
            | GitCall::FollowUp { worktree, .. }
            | GitCall::ChangedPaths { worktree }
            | GitCall::AlreadyOnMain { worktree }
            | GitCall::DifferFrom { worktree, .. }
            | GitCall::PushedPaths { worktree, .. }
            | GitCall::Workflows { worktree }
            | GitCall::WorkflowFiles { worktree }
            | GitCall::DiffStat { worktree }
            | GitCall::BranchLines { worktree }
            | GitCall::MovedLines { worktree }
            | GitCall::LinesBetween { worktree, .. }
            | GitCall::Uncommitted { worktree }
            | GitCall::RestoreSaved { worktree }
            | GitCall::WorktreeDiff { worktree }
            | GitCall::OnMain { worktree, .. }
            | GitCall::HasLine { worktree, .. }
            | GitCall::MainHolds { worktree, .. }
            | GitCall::BaseHolds { worktree, .. }
            | GitCall::MainDir { worktree, .. }
            | GitCall::DirAt { worktree, .. }
            | GitCall::AheadOfMain { worktree }
            | GitCall::IsAncestor { worktree, .. } => Some(worktree),
            GitCall::Worktree { .. }
            | GitCall::FreshWorktree { .. }
            | GitCall::Locate { .. }
            | GitCall::Receive { .. }
            | GitCall::WorktreeOn { .. }
            | GitCall::RemoveWorktree { .. }
            | GitCall::ScratchCheckout { .. }
            | GitCall::RemoveScratchCheckout { .. }
            | GitCall::ClearBuild { .. }
            | GitCall::DeleteBranch { .. }
            | GitCall::State { .. }
            | GitCall::UnusedSave { .. }
            | GitCall::SaveClosed { .. }
            | GitCall::DeleteClosed { .. }
            | GitCall::ClosedWorkflows { .. }
            | GitCall::Bundle { .. }
            | GitCall::BundlePart { .. } => None,
        }
    }

    /// Whether the call writes to the remote: the worker makes these from
    /// its own repository, never the runner.
    pub(crate) fn writes(&self) -> bool {
        matches!(
            self,
            GitCall::Push { .. }
                | GitCall::SaveWip { .. }
                | GitCall::DeleteBranch { .. }
                | GitCall::SaveClosed { .. }
                | GitCall::DeleteClosed { .. }
        )
    }

    /// Whether the call makes the ticket's worktree, or readies one: one the ticket takes
    /// once it is placed on a host again after its worktree there was
    /// removed.
    pub(crate) fn makes_worktree(&self) -> bool {
        matches!(
            self,
            GitCall::Worktree { .. }
                | GitCall::FreshWorktree { .. }
                | GitCall::Locate { .. }
                | GitCall::Receive { .. }
                | GitCall::WorktreeOn { .. }
        )
    }

    /// Whether the call makes a scratch checkout of a commit, which is not
    /// the ticket's worktree: a removal tombstone of the ticket on the host
    /// does not refuse it, and it clears none.
    pub(crate) fn scratch(&self) -> bool {
        matches!(self, GitCall::ScratchCheckout { .. })
    }

    /// Whether the call is one of those a closed ticket still takes: the
    /// removals, clearing its build output, reading its wip ref for an unused
    /// save before the branch's delete removes it, deleting its saved ref 30 days
    /// on, and the save a close
    /// retries. A close that died after the worktree went but before it
    /// recorded that retries the save, which finds no worktree and does
    /// nothing; it never makes one.
    pub(crate) fn cleanup(&self) -> bool {
        matches!(
            self,
            GitCall::RemoveWorktree { .. }
                | GitCall::RemoveScratchCheckout { .. }
                | GitCall::ClearBuild { .. }
                | GitCall::UnusedSave { .. }
                | GitCall::DeleteBranch { .. }
                | GitCall::SaveClosed { .. }
                | GitCall::ClosedWorkflows { .. }
                | GitCall::DeleteClosed { .. }
                | GitCall::Bundle {
                    outgoing: Outgoing::Closed | Outgoing::Commit(_),
                    ..
                }
                | GitCall::BundlePart { .. }
        )
    }
}
