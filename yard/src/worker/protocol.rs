//! The messages between `yardd` and a worker: one JSON object per line, each
//! with a `type`. See `docs/design/worker.md` section 2.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ports::PortError;
use crate::ports::git::Worktree;
use crate::ports::git::live::bundle::Outgoing;
use crate::ports::job_runner::live::Order;
use crate::ports::job_runner::{JobKind, JobOutput, JobState, Usage};
use crate::types::{CommitSha, TicketId};

/// The version both sides must run: a skewed worker is refused. The package
/// version and the commit built, or a hash of the sources when there is no
/// git checkout (`build.rs`), so it differs between builds of different code.
pub const VERSION: &str = env!("YARD_VERSION");

/// The commit this binary was built from, its first 12 hex characters, or
/// `unknown` (`build.rs`).
pub const BUILD: &str = match option_env!("YARD_BUILD") {
    Some(build) => build,
    None => "unknown",
};

/// What a `register` that names no build is shown as.
pub const UNKNOWN_BUILD: &str = "unknown";

/// A job dir under the worker's state root, as `register` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobEntry {
    pub key: String,
    pub state: JobDirState,
    /// The tools version the job's link names; none for an unpinned job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<String>,
}

/// The most bytes of job entries a `register` carries: well under yardd's
/// 16 MiB line limit, so the line fits however many job dirs the worker holds.
pub const REGISTER_JOBS_BUDGET: usize = 8 << 20;

/// `jobs` cut to [`REGISTER_JOBS_BUDGET`] bytes. Every pending, running or
/// lost entry stays; ended ones stay newest key first while they fit. An
/// ended dir left out is one yardd has long had a result for.
pub fn bounded_jobs(jobs: Vec<JobEntry>, budget: usize) -> Vec<JobEntry> {
    let size = |job: &JobEntry| serde_json::to_string(job).map_or(0, |text| text.len() + 1);
    let (mut kept, mut ended): (Vec<_>, Vec<_>) = jobs
        .into_iter()
        .partition(|job| job.state != JobDirState::Ended);
    let mut used: usize = kept.iter().map(size).sum();
    ended.sort_by(|a, b| b.key.cmp(&a.key));
    for job in ended {
        used += size(&job);
        if used > budget {
            break;
        }
        kept.push(job);
    }
    kept.sort_by(|a, b| a.key.cmp(&b.key));
    kept
}

/// A tools version a host holds: its name and the deploy number `n` it was
/// installed for (`docs/design/worker.md`, section 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsAt {
    pub version: String,
    pub n: u64,
}

/// The tools a job started with: its version, and the harnesses on its host
/// that offer no per-job skills dir, whose skills the job does not pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobTools {
    pub version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpinned: Vec<String>,
}

/// One file of a tools tree, as the runner reads it from the clone: its
/// path, its git mode (`100644`, `100755` or `120000` for a link) and its
/// bytes in base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    pub mode: String,
    pub data: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobDirState {
    Pending,
    Running,
    Ended,
    Lost,
}

/// How a call failed, as `PortError` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallError {
    /// `failed`, `head_moved`, `rate_limited`, `not_mergeable`, `claim_lost`, `branch_missing`,
    /// `merge_blocked`, `workflow_refused` or `no_tools`.
    pub kind: String,
    /// The error's message without its port, which the receiving side adds.
    pub message: String,
    /// How long a `rate_limited` caller should wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_secs: Option<u64>,
}

impl CallError {
    pub fn from_port(error: &PortError) -> CallError {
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

    pub fn into_port(self, port: &'static str) -> PortError {
        let message = self.message;
        match self.kind.as_str() {
            "head_moved" => PortError::HeadMoved { port, message },
            "not_mergeable" => PortError::NotMergeable { port, message },
            "claim_lost" => PortError::ClaimLost { port, message },
            "branch_missing" => PortError::BranchMissing { port, message },
            "merge_blocked" => PortError::MergeBlocked { port, message },
            "workflow_refused" => PortError::WorkflowRefused { port, message },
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
/// host, inside the gate, so these are the three job-runner calls of it.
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
    WorktreeOn {
        repo: String,
        branch: String,
    },
    Changed {
        worktree: Worktree,
    },
    Commit {
        worktree: Worktree,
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
    SaveWip {
        worktree: Worktree,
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
    Parents {
        worktree: Worktree,
        commit: CommitSha,
    },
    Tree {
        worktree: Worktree,
        commit: CommitSha,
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
    pub fn worktree(&self) -> Option<&Worktree> {
        match self {
            GitCall::Changed { worktree }
            | GitCall::Commit { worktree, .. }
            | GitCall::CurrentHead { worktree }
            | GitCall::Push { worktree, .. }
            | GitCall::SaveWip { worktree }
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
            | GitCall::Parents { worktree, .. }
            | GitCall::Tree { worktree, .. }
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
    pub fn writes(&self) -> bool {
        matches!(
            self,
            GitCall::Push { .. }
                | GitCall::SaveWip { .. }
                | GitCall::DeleteBranch { .. }
                | GitCall::SaveClosed { .. }
                | GitCall::DeleteClosed { .. }
        )
    }

    /// Whether the call makes the ticket's worktree: one the ticket takes
    /// once it is placed on a host again after its worktree there was
    /// removed.
    pub fn makes_worktree(&self) -> bool {
        matches!(
            self,
            GitCall::Worktree { .. }
                | GitCall::FreshWorktree { .. }
                | GitCall::Locate { .. }
                | GitCall::WorktreeOn { .. }
        )
    }

    /// Whether the call makes a scratch checkout of a commit, which is not
    /// the ticket's worktree: a removal tombstone of the ticket on the host
    /// does not refuse it, and it clears none.
    pub fn scratch(&self) -> bool {
        matches!(self, GitCall::ScratchCheckout { .. })
    }

    /// Whether the call is one of those a closed ticket still takes: the
    /// removals, clearing its build output, reading its wip ref for an unused
    /// save before the branch's delete removes it, deleting its saved ref 30 days
    /// on, and the save a close
    /// retries. A close that died after the worktree went but before it
    /// recorded that retries the save, which finds no worktree and does
    /// nothing; it never makes one.
    pub fn cleanup(&self) -> bool {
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

/// The job files `yardd` copies, named as they are in its copy of the job
/// dir. `base/stdout` is the worker's `<key>-base/stdout`, the check's base
/// run. A name outside this list is refused on both sides.
pub const FILES: [&str; 4] = ["text", "stdout", "stderr", "base/stdout"];

/// The reply to `cargo`: the user the runner runs as, and what
/// `cargo --version` did in each repo's clone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoReport {
    pub uid: u32,
    /// The name of `uid`, or the uid itself when the system has none.
    pub user: String,
    pub repos: Vec<CargoRun>,
}

/// `cargo --version` in one repo's clone: its exit status (`None` when it
/// did not start or did not finish, with `output` saying why) and its
/// output, stdout then stderr, trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoRun {
    pub repo: String,
    pub status: Option<i32>,
    pub output: String,
}

/// The reply to `events`: the lines read, each a JSON object, and whether
/// the file had none after them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventLines {
    pub lines: Vec<serde_json::Value>,
    pub eof: bool,
    /// The file ends in bytes with no newline: an event cut off or still
    /// being written, which `lines` leaves out.
    #[serde(default)]
    pub partial: bool,
}

/// A job file and its size when the job ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobFile {
    pub name: String,
    pub bytes: u64,
}

/// What a worker says of a job that has ended: `finished`, and the reply to
/// `result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub state: JobState,
    /// The supervisor's `exit` file: `0`, `exit <n>`, `signal`, `timeout`,
    /// `cleanup`, `stopped` or `lost`.
    pub exit: String,
    /// The name, one of [`FILES`], of the job's log: `stdout` for a check,
    /// `text` for a model job, `stderr` for a failed launch.
    pub log: String,
    pub tokens: Option<u64>,
    /// Absent from a worker that predates it.
    #[serde(default)]
    pub usage: Usage,
    pub output: JobOutput,
    /// The job was cut short ([`crate::ports::job_runner::JobResult::cut`]).
    /// Absent from a worker that predates it.
    #[serde(default)]
    pub cut: bool,
    /// The [`FILES`] the job dir holds.
    pub files: Vec<JobFile>,
}

/// The reply to `fetch`: up to `max` bytes from `offset`, base64, and
/// whether they reach the end of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetched {
    pub data: String,
    pub eof: bool,
}

/// A worker's scope, as its `register` says it: the review worker's has
/// `review` (identities.md ticket 6). A lane host's worker sends none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    #[serde(default)]
    pub review: bool,
}

/// One lives per line read or written, briefly, so the size of `Launch`
/// costs nothing worth a box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// Worker: the first line on every connection.
    Register {
        host: String,
        token: String,
        version: String,
        /// The commit the worker was built from ([`BUILD`]); absent from a
        /// worker before it, shown as [`UNKNOWN_BUILD`].
        #[serde(default, skip_serializing_if = "String::is_empty")]
        build: String,
        /// The worker's roots, which may differ from `yard.toml`'s.
        clones: PathBuf,
        worktrees: PathBuf,
        /// Whether the host keeps tools versions (`tools` in worker.toml),
        /// and the one its `current` names, if any.
        #[serde(default)]
        pinned: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<ToolsAt>,
        /// What the worker is for: `review` for the review worker, which
        /// runs review, behaviour and verify jobs and no lane's work.
        #[serde(default)]
        scope: Scope,
        /// The keys of the `yard slot-guard`s still running on the host, so
        /// a restarted yardd keeps their slots held (repos.md section 3).
        /// Absent from a worker before it: yardd cannot tell which run, so it
        /// keeps every hold of a guard it cannot check.
        #[serde(default)]
        guards: Option<Vec<String>>,
        /// Every job dir under the worker's jobs root. Last, so that a line
        /// too long for yardd to read before the token is proven still
        /// carries everything else in its first `MAX_REGISTER` bytes
        /// (`service::workers`).
        jobs: Vec<JobEntry>,
    },
    /// yardd: the worker is accepted.
    Registered {
        lease_secs: u64,
        stop: Vec<String>,
        /// When the worker's issued token ends, in Unix ms: set for a
        /// connection accepted on an issued token, absent for one accepted
        /// on the file (identities.md, the link takes the issued token).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_expires_at: Option<i64>,
    },
    /// worker: this host's own ceiling, after `registered` and again after
    /// the worker rereads its config (`SIGHUP`). `None` is no ceiling;
    /// `repos` are the `owner/name` clones present. `only_marked`: the host
    /// takes only tickets marked for it (identities.md section 3).
    Capacity {
        lanes: Option<u32>,
        builds: Option<u32>,
        /// The most model jobs at once (worker.md section 6a); absent from
        /// an older worker or one that sets none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jobs: Option<u32>,
        repos: Vec<String>,
        #[serde(default)]
        only_marked: bool,
        /// The harnesses the host runs no job on; empty from an older
        /// worker.
        #[serde(default)]
        refuse_harness: Vec<String>,
        /// The host's `check_env`, as `worker.toml` gives it: part of each
        /// check receipt's command (pipeline.md section 5).
        #[serde(default)]
        check_env: Vec<String>,
        /// The `RUST_TEST_THREADS` each model job on the host gets
        /// (worker.md section 6c), 0 for none; absent from an older worker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test_threads: Option<u32>,
        /// The host's OS, from the worker's build target: `mac` for macOS,
        /// `linux` (worker.md section 6, the placement by label). Absent
        /// from an older worker: its host is of no kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        os: Option<String>,
        /// The runner runs jobs as a user other than the worker's (the
        /// runner split of worker.md section 7). False from an older worker,
        /// read as one user: a stop while the host is down then waits for
        /// it to register (worker.md section 5).
        #[serde(default)]
        split: bool,
    },
    /// yardd: the worker is not accepted, and the connection closes.
    Refused { reason: String },
    /// yardd: start the job `order` describes under `key`.
    Launch {
        id: u64,
        key: String,
        order: Box<Order>,
        /// The lane's token, which the job gets as `YARD_TOKEN` and the
        /// worker never writes to disk. Absent until yardd issues lane
        /// tokens (identities.md, ticket 3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// Worker: the reply to `launch`; the job runs.
    Started {
        id: u64,
        key: String,
        handle: String,
        /// The tools the job runs with; none when it is unpinned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<JobTools>,
        /// From the review worker: the nonce and the head of the order the
        /// job dir keeps, which `yardd` checks against its job row before it
        /// writes the job's receipt (identities.md, the amendment of
        /// 2026-12-06). Absent from a lane host's worker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// yardd: the job started under `key`, if there is one.
    Find { id: u64, key: String },
    /// yardd: the tools the job under `key` runs with, as its link names
    /// them. The reply carries a [`JobTools`], or null for an unpinned job
    /// or none. What `yardd` asks for a job it finds but never recorded the
    /// version of, since it stopped between the start and the record.
    ToolsOf { id: u64, key: String },
    /// yardd: the result of the job under `key`; null while it runs.
    Result { id: u64, key: String },
    /// yardd: the token total the job under `key` has reported so far.
    /// The reply is a number, or null when it has reported none.
    Tokens { id: u64, key: String },
    /// yardd: give the running session of the job under `key` the message
    /// `text` (`docs/design/harness.md` section 2). The worker writes it to
    /// the job's supervisor itself, on its `ctl` socket, and never through
    /// the runner: the supervisor takes a message only from a user other
    /// than the jobs'. The reply is `"sent"`, `"held"` or `"ended"`, once
    /// the supervisor answers; a job with no supervisor listening has
    /// ended.
    Send { id: u64, key: String, text: String },
    /// yardd: up to `max` bytes of the job file `file`, one of [`FILES`],
    /// from `offset`. The reply carries a [`Fetched`].
    Fetch {
        id: u64,
        key: String,
        file: String,
        offset: u64,
        max: u64,
    },
    /// yardd: stop the job under `key`, or tombstone the key.
    Cancel { id: u64, key: String, kind: JobKind },
    /// yardd: one `Git` port call for `ticket`, under its lock, with
    /// `base_branch` as the repo's main.
    Git {
        id: u64,
        ticket: TicketId,
        base_branch: String,
        #[serde(flatten)]
        call: GitCall,
        /// The lane's token, which the git command gets as `YARD_TOKEN`;
        /// never the worker's own. Absent as for `launch`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// Edit-job git: only the worker pushes, from its bare repository.
    JobGit {
        id: u64,
        job: i64,
        base_branch: String,
        #[serde(flatten)]
        call: JobGitCall,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// yardd: one call on the test half of the split check under `key`.
    Test {
        id: u64,
        key: String,
        #[serde(flatten)]
        call: TestCall,
    },
    /// yardd: one call on the host's repo caches.
    Cache {
        id: u64,
        #[serde(flatten)]
        call: CacheCall,
    },
    /// Worker: the reply to any call but `launch` that went well. `find`
    /// gets a handle or null, `result` an [`Ended`] or null while the job
    /// runs, `tokens` a number or null, `fetch` a [`Fetched`], `cancel` null.
    Reply {
        id: u64,
        #[serde(default)]
        ok: serde_json::Value,
    },
    /// Worker: the reply to a call that failed.
    Error { id: u64, error: CallError },
    /// Worker: a job ended. Sent once; not acknowledged.
    Finished {
        key: String,
        #[serde(flatten)]
        ended: Ended,
    },
    /// Worker: still here, with `running` jobs, and what the host read of
    /// its disks and memory (`docs/design/repos.md`, section 5).
    Heartbeat {
        seq: u64,
        running: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gauges: Option<crate::gauges::Gauges>,
        /// The keys of the slot guards the runner finds running, as
        /// `register.guards`; `None` when it could not tell, which drops no
        /// hold (repos.md, The command).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guards: Option<Vec<String>>,
    },
    HeartbeatAck {
        seq: u64,
        /// As `registered`'s: when the token the connection was accepted on
        /// ends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_expires_at: Option<i64>,
    },
    /// Worker to its runner: every job dir under the state root and how it
    /// stands, what `register.jobs` lists. The reply carries a
    /// `[JobEntry]`.
    Jobs { id: u64 },
    /// Worker to its runner: the `owner/name` of each clone under the
    /// runner's `clones` root, what `capacity.repos` lists. The reply
    /// carries a `[String]`. The worker cannot read the clones itself: they
    /// belong to the runner's user.
    Repos { id: u64 },
    /// `yard doctor` to the runner: run `cargo --version` in the clone of
    /// each of `repos` (`owner/name`), as the runner's user and with the
    /// environment a check gets, so a repo's `rust-toolchain.toml` picks
    /// the toolchain. The reply carries a [`CargoReport`] (D-1067-1).
    Cargo { id: u64, repos: Vec<String> },
    /// Runner to the worker: a job ended. The worker sends yardd a
    /// `finished` built from it. Sent once to each worker connected then.
    Ended {
        key: String,
        #[serde(flatten)]
        ended: Ended,
    },
    /// yardd: install the tools repo `repo` at `sha` as deploy `n`, and move
    /// `current` to it if `n` is the highest yet. No file under `bin/` may
    /// hold a `forbid` string. Answered with `tools_ok` or `tools_failed`.
    Tools {
        sha: String,
        n: u64,
        repo: String,
        #[serde(default)]
        forbid: Vec<String>,
    },
    /// Worker: deploy `n` is installed as `version`.
    ToolsOk { n: u64, version: String },
    /// Worker: deploy `n` of `sha` could not be installed.
    ToolsFailed { n: u64, sha: String, reason: String },
    /// Worker to its runner, where the runner is another user: the tree of
    /// `repo` at `sha`, read from the runner's clone. The reply carries a
    /// `[TreeEntry]`. A commit the clone lacks is fetched by the runner's
    /// git with `github_token`, a 1-hour GitHub token for `repo` that the
    /// worker got from `yardd` itself, as `YARD_GIT_TOKEN` in that one git
    /// process's environment (the helper every yard git command runs
    /// answers git with it): never the worker's own token, never written to
    /// disk or sent on, and never in the `tools` message of `yardd`.
    ToolsTree {
        id: u64,
        repo: String,
        sha: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        github_token: Option<crate::ports::job_runner::LaneToken>,
    },
    /// Worker to its runner: end the job under `key` as failed, with `note`
    /// in its log. The worker sends it for a job whose tools version is gone
    /// and cannot be installed again, so the ticket parks `job_failed` with
    /// the version named, not a job that runs on a dangling link.
    Fail { id: u64, key: String, note: String },
    /// yardd: move the job under `key` to the tools version `to`, or to the
    /// host's `current` when none. The reply carries `{from, to}`.
    Retool {
        id: u64,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// Worker: events `from` on of the session log of the job under `job`,
    /// lines of its `events.jsonl` with their secrets already removed
    /// (`docs/design/harness.md`, section 3). `yardd` stores them only when
    /// `from` is the number it expects next, and answers `log.next` either
    /// way. A batch with no events asks for that number alone.
    #[serde(rename = "log.append")]
    LogAppend {
        job: String,
        from: u64,
        #[serde(default)]
        events: Vec<serde_json::Value>,
    },
    /// yardd: the number the next event of `job`'s log must have. The
    /// worker sends again from it. `closed` says the job's ticket is closed
    /// in `yardd`'s store, merged or not (a parked ticket is open): once the
    /// job has ended and its log is whole, the worker has its directories
    /// removed (D21).
    #[serde(rename = "log.next")]
    LogNext {
        job: String,
        next: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        closed: bool,
    },
    /// Worker to its runner: remove the directories of the job under `key`
    /// (with a check's base run and rerun), once it and they have ended.
    /// Refused while any of them has not; the worker asks again later.
    Remove { id: u64, key: String },
    /// Worker to its runner: the whole lines of the job's `events.jsonl`
    /// from line `from` on, at most about `max` bytes of them and at least
    /// one. The reply carries an [`EventLines`].
    Events {
        id: u64,
        key: String,
        from: u64,
        max: u64,
    },
    /// yardd: re-exec yourself, with your own binary and argv, once every
    /// call in flight has written what it writes. Carries nothing the worker
    /// executes. Not answered: the connection drops and the new process
    /// registers. Jobs outlive it (section 5).
    Restart,
}

impl Message {
    /// The id of a call or of the reply to one; `None` for any other line.
    pub fn id(&self) -> Option<u64> {
        match self {
            Message::Launch { id, .. }
            | Message::Started { id, .. }
            | Message::Find { id, .. }
            | Message::Result { id, .. }
            | Message::ToolsOf { id, .. }
            | Message::Tokens { id, .. }
            | Message::Send { id, .. }
            | Message::Fetch { id, .. }
            | Message::Cancel { id, .. }
            | Message::Git { id, .. }
            | Message::Test { id, .. }
            | Message::Cache { id, .. }
            | Message::Reply { id, .. }
            | Message::Error { id, .. }
            | Message::Jobs { id }
            | Message::Repos { id }
            | Message::Cargo { id, .. }
            | Message::ToolsTree { id, .. }
            | Message::Fail { id, .. }
            | Message::Retool { id, .. }
            | Message::Events { id, .. }
            | Message::JobGit { id, .. }
            | Message::Remove { id, .. } => Some(*id),
            _ => None,
        }
    }

    /// The same call or reply under the id `to`; any other line unchanged.
    pub fn with_id(mut self, to: u64) -> Message {
        match &mut self {
            Message::Launch { id, .. }
            | Message::Started { id, .. }
            | Message::Find { id, .. }
            | Message::Result { id, .. }
            | Message::ToolsOf { id, .. }
            | Message::Tokens { id, .. }
            | Message::Send { id, .. }
            | Message::Fetch { id, .. }
            | Message::Cancel { id, .. }
            | Message::Git { id, .. }
            | Message::Test { id, .. }
            | Message::Cache { id, .. }
            | Message::Reply { id, .. }
            | Message::Error { id, .. }
            | Message::Jobs { id }
            | Message::Repos { id }
            | Message::Cargo { id, .. }
            | Message::ToolsTree { id, .. }
            | Message::Fail { id, .. }
            | Message::Retool { id, .. }
            | Message::Events { id, .. }
            | Message::JobGit { id, .. }
            | Message::Remove { id, .. } => *id = to,
            _ => {}
        }
        self
    }

    /// The message as one line, newline included.
    pub fn line(&self) -> String {
        let mut line = serde_json::to_string(self).unwrap_or_default();
        line.push('\n');
        line
    }
}

#[cfg(test)]
mod tests {
    /// A register over any number of ended dirs stays under the budget and
    /// keeps every unfinished one.
    #[test]
    fn bounded_jobs_keeps_unfinished_and_newest_ended() {
        let entry = |n: usize, state| JobEntry {
            key: format!("job-directory-key-{n:08}"),
            state,
            tools: None,
        };
        let mut jobs: Vec<JobEntry> = (0..5000).map(|n| entry(n, JobDirState::Ended)).collect();
        jobs.push(entry(0, JobDirState::Running));
        let bounded = bounded_jobs(jobs, 64 * 1024);
        let bytes: usize = bounded
            .iter()
            .map(|job| serde_json::to_string(job).unwrap().len() + 1)
            .sum();
        assert!(bytes <= 64 * 1024, "{bytes}");
        assert!(bounded.iter().any(|j| j.state == JobDirState::Running));
        assert!(bounded.iter().any(|j| j.key.ends_with("00004999")));
        assert!(bounded.len() < 5000);
    }

    #[test]
    fn edit_job_git_round_trips_without_a_ticket() {
        for call in [
            JobGitCall::Worktree {
                repo: "example/widgets".into(),
                base: "main".into(),
            },
            JobGitCall::Push {
                repo: "example/widgets".into(),
                base: "main".into(),
                message: "Edit".into(),
            },
            JobGitCall::Gate {
                repo: "example/widgets".into(),
                command: "cargo test".into(),
                timeout_secs: 60,
            },
            JobGitCall::Remove {
                repo: "example/widgets".into(),
            },
        ] {
            let message = Message::JobGit {
                id: 7,
                job: 42,
                base_branch: "main".into(),
                call,
                token: None,
            };
            let line = message.line();
            assert!(!line.contains("ticket"));
            let decoded: Message = serde_json::from_str(&line).unwrap();
            assert_eq!(decoded, message);
            assert_eq!(decoded.with_id(9).id(), Some(9));
        }
    }

    use super::*;
    use crate::ports::job_runner::live::CheckOrder;
    use crate::types::TicketId;

    /// The version names the commit built, or the sources when there is no git
    /// checkout: 12 hex digits either way, so two builds of different code are
    /// refused to each other (D24).
    #[test]
    fn the_version_names_the_commit_built() {
        let commit = VERSION
            .strip_prefix(concat!(env!("CARGO_PKG_VERSION"), "+"))
            .unwrap_or_else(|| panic!("{VERSION} names no commit"));
        assert_eq!(commit.len(), 12, "{VERSION}");
        assert!(commit.bytes().all(|b| b.is_ascii_hexdigit()), "{VERSION}");
    }

    fn round_trip(message: Message, kind: &str) {
        let line = message.line();
        assert!(line.ends_with('\n') && !line.trim_end().contains('\n'));
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["type"], kind, "{line}");
        assert_eq!(serde_json::from_str::<Message>(&line).unwrap(), message);
    }

    fn ended() -> Ended {
        Ended {
            state: JobState::Failed,
            exit: "exit 1".to_string(),
            log: "stdout".to_string(),
            tokens: None,
            usage: Usage::default(),
            cut: false,
            output: JobOutput::Check {
                failed: vec!["a::b".to_string()],
                failed_on_base: Vec::new(),
                exit: "exit 1".to_string(),
                flaky: Vec::new(),
                running: Vec::new(),
                base_timed_out: false,
                token_lost: false,
                test_report: None,
            },
            files: vec![JobFile {
                name: "stdout".to_string(),
                bytes: 12,
            }],
        }
    }

    #[test]
    fn register_round_trips() {
        let jobs = vec![JobEntry {
            key: "t-1-build-1-1".to_string(),
            state: JobDirState::Running,
            tools: Some("abc-def".to_string()),
        }];
        let message = Message::Register {
            host: "box".to_string(),
            token: "secret".to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: PathBuf::from("/c"),
            worktrees: PathBuf::from("/w"),
            guards: Some(Vec::new()),
            jobs,
            pinned: true,
            tools: Some(ToolsAt {
                version: "abc-def".to_string(),
                n: 3,
            }),
            scope: Default::default(),
        };
        round_trip(message, "register");
    }

    /// A worker from before the guards were reported sends none: that is not
    /// a worker that runs no guard.
    #[test]
    fn a_register_with_no_guards_is_one_whose_guards_are_unknown() {
        let line = r#"{"type":"register","host":"box","token":"t","version":"1","clones":"/c","worktrees":"/w","pinned":false,"jobs":[]}"#;
        let Message::Register { guards, .. } = serde_json::from_str(line).unwrap() else {
            panic!("not a register");
        };
        assert_eq!(guards, None);
    }

    #[test]
    fn tools_messages_round_trip() {
        let sha = "a".repeat(40);
        let repo = "o/tools".to_string();
        let forbid = vec!["/home/".to_string()];
        round_trip(
            Message::Tools {
                sha: sha.clone(),
                n: 2,
                repo: repo.clone(),
                forbid,
            },
            "tools",
        );
        let version = "aaa-bbb".to_string();
        round_trip(Message::ToolsOk { n: 2, version }, "tools_ok");
        let reason = "no such commit".to_string();
        round_trip(
            Message::ToolsFailed {
                n: 2,
                sha: sha.clone(),
                reason,
            },
            "tools_failed",
        );
        let github_token = Some(crate::ports::job_runner::LaneToken(
            "worker-secret".to_string(),
        ));
        let tree = Message::ToolsTree {
            id: 4,
            repo,
            sha,
            github_token,
        };
        assert!(!format!("{tree:?}").contains("worker-secret"));
        assert_eq!(tree.id(), Some(4));
        round_trip(tree, "tools_tree");
        let key = "t-1-build-1-1".to_string();
        let fail = Message::Fail {
            id: 7,
            key: key.clone(),
            note: "tools version x is gone".to_string(),
        };
        assert_eq!(fail.id(), Some(7));
        round_trip(fail, "fail");
        let retool = Message::Retool {
            id: 5,
            key,
            to: None,
        };
        assert_eq!(retool.clone().with_id(6).id(), Some(6));
        round_trip(retool, "retool");
    }

    #[test]
    fn registered_round_trips() {
        let stop = vec!["t-2-fix-1-3".to_string()];
        round_trip(
            Message::Registered {
                lease_secs: 7200,
                stop: stop.clone(),
                token_expires_at: None,
            },
            "registered",
        );
        round_trip(
            Message::Registered {
                lease_secs: 7200,
                stop,
                token_expires_at: Some(1_700_000_000_000),
            },
            "registered",
        );
    }

    #[test]
    fn refused_round_trips() {
        let reason = "wrong token".to_string();
        round_trip(Message::Refused { reason }, "refused");
    }

    #[test]
    fn launch_round_trips() {
        let order = Order {
            outputs: None,
            edit: false,
            kind: JobKind::Check,
            ticket: Some(TicketId(1)),
            worktree: PathBuf::from("/w/t-1"),
            findings: vec![3],
            prompt: None,
            model: None,
            check: Some(CheckOrder {
                builds: None,
                build_threads: None,
                split: None,
                check: "cargo test".to_string(),
                check_tests: None,
                base_branch: "main".to_string(),
                check_timeout_ms: 1000,
                check_env: vec!["CI".to_string()],
                base_timeout_ms: None,
                failed_test_pattern: None,
                passed_test_pattern: None,
                cache_max_gb: None,
                running_test_pattern: None,
                test_report: None,
                phase: None,
                failed_first: Vec::new(),
            }),
            job_timeout_ms: None,
            resume: None,
            env: Vec::new(),
            thread_env: Vec::new(),
            start_within_secs: Some(60),
            harness: None,
            format: None,
            token: Some(crate::ports::job_runner::LaneToken(
                "yard_lane_x".to_string(),
            )),
            tools: Some(crate::ports::job_runner::live::OrderTools {
                dir: PathBuf::from("/tools/abc-def"),
                skills: vec!["SKILLS".to_string()],
            }),
            pin_tools: true,
            review: None,
            restore: None,
            compact_window_tokens: None,
            session_keep_days: None,
            slot: None,
            head: None,
            ending: None,
            every_job: None,
            system: None,
            auto_mode_settings: None,
            token_limit: None,
            measure_build: false,
        };
        assert!(
            serde_json::to_value(&order)
                .unwrap()
                .get("outputs")
                .is_none()
        );
        let mut helper = order.clone();
        helper.kind = JobKind::Helper;
        helper.check = None;
        helper.outputs = Some(crate::ports::job_runner::OutputLimits {
            files: 40,
            mb: 4,
            total_mb: 32,
        });
        assert_eq!(
            serde_json::to_value(&helper).unwrap()["outputs"],
            serde_json::json!({"files": 40, "mb": 4, "total_mb": 32})
        );
        round_trip(
            Message::Launch {
                id: 2,
                key: "t-0-helper-1-1".into(),
                order: Box::new(helper),
                token: None,
            },
            "launch",
        );
        let key = "t-1-check-1-1".to_string();
        let token = Some("yard_lane_x".to_string());
        round_trip(
            Message::Launch {
                id: 1,
                key,
                order: Box::new(order),
                token,
            },
            "launch",
        );
    }

    #[test]
    fn started_round_trips() {
        let (key, handle) = ("t-1-build-1-1".to_string(), "t-1-build-1-1".to_string());
        let tools = Some(JobTools {
            version: "abc-def".to_string(),
            unpinned: vec!["plain".to_string()],
        });
        round_trip(
            Message::Started {
                id: 2,
                key,
                handle,
                tools,
                nonce: Some("00ff".to_string()),
                head: Some("c1".to_string()),
            },
            "started",
        );
    }

    #[test]
    fn session_log_messages_round_trip() {
        let events = vec![serde_json::json!({"kind": "said", "at": 1, "text": "hi"})];
        round_trip(
            Message::LogAppend {
                job: "t-1-build-1-1".to_string(),
                from: 3,
                events,
            },
            "log.append",
        );
        round_trip(
            Message::LogNext {
                job: "t-1-build-1-1".to_string(),
                next: 4,
                closed: false,
            },
            "log.next",
        );
        round_trip(
            Message::LogNext {
                job: "t-1-build-1-1".to_string(),
                next: 4,
                closed: true,
            },
            "log.next",
        );
        round_trip(
            Message::Remove {
                id: 3,
                key: "t-1-build-1-1".to_string(),
            },
            "remove",
        );
        round_trip(
            Message::Events {
                id: 2,
                key: "t-1-build-1-1".to_string(),
                from: 0,
                max: 10,
            },
            "events",
        );
    }

    #[test]
    fn find_round_trips() {
        let key = "t-1-build-1-1".to_string();
        round_trip(Message::Find { id: 3, key }, "find");
    }

    #[test]
    fn result_round_trips() {
        let key = "t-1-build-1-1".to_string();
        round_trip(Message::Result { id: 4, key }, "result");
        let ok = serde_json::to_value(ended()).unwrap();
        round_trip(Message::Reply { id: 4, ok }, "reply");
    }

    #[test]
    fn send_round_trips() {
        round_trip(
            Message::Send {
                id: 9,
                key: "t-1-build-1-1".to_string(),
                text: "[yard] decision".to_string(),
            },
            "send",
        );
    }

    #[test]
    fn test_calls_round_trip() {
        let key = "t-1-check-1-1".to_string();
        for call in [
            TestCall::Awaits,
            TestCall::SlotOf,
            TestCall::Start {
                slot: 2,
                threads: Some(4),
            },
        ] {
            let key = key.clone();
            round_trip(Message::Test { id: 5, key, call }, "test");
        }
    }

    #[test]
    fn tokens_round_trips() {
        let key = "t-0-activation-1-1".to_string();
        round_trip(Message::Tokens { id: 8, key }, "tokens");
    }

    #[test]
    fn fetch_round_trips() {
        let (key, file) = ("t-1-check-1-1".to_string(), "base/stdout".to_string());
        let message = Message::Fetch {
            id: 6,
            key,
            file,
            offset: 3,
            max: 1024,
        };
        round_trip(message, "fetch");
        let fetched = Fetched {
            data: "aGk=".to_string(),
            eof: true,
        };
        let ok = serde_json::to_value(fetched).unwrap();
        round_trip(Message::Reply { id: 6, ok }, "reply");
    }

    #[test]
    fn cancel_round_trips() {
        let key = "t-1-review-behaviour-1-1".to_string();
        let kind = JobKind::Behaviour;
        round_trip(Message::Cancel { id: 5, key, kind }, "cancel");
        let error = CallError::from_port(&PortError::Failed {
            port: "job_runner",
            message: "no".to_string(),
        });
        round_trip(Message::Error { id: 5, error }, "error");
    }

    #[test]
    fn finished_round_trips() {
        let key = "t-1-check-1-1".to_string();
        let message = Message::Finished {
            key,
            ended: ended(),
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["log"], "stdout");
        assert_eq!(value["files"][0]["bytes"], 12);
        assert_eq!(value["output"]["type"], "check");
        round_trip(message, "finished");
    }

    #[test]
    fn jobs_and_ended_round_trip_and_a_reply_takes_a_new_id() {
        round_trip(Message::Jobs { id: 3 }, "jobs");
        round_trip(Message::Repos { id: 4 }, "repos");
        round_trip(
            Message::Cargo {
                id: 5,
                repos: vec!["o/r".to_string()],
            },
            "cargo",
        );
        round_trip(
            Message::Cache {
                id: 5,
                call: CacheCall::Clear {
                    repo: "o/r".to_string(),
                },
            },
            "cache",
        );
        round_trip(
            Message::Cache {
                id: 6,
                call: CacheCall::SlotDirs,
            },
            "cache",
        );
        round_trip(
            Message::Cache {
                id: 7,
                call: CacheCall::Guards,
            },
            "cache",
        );
        round_trip(
            Message::Cache {
                id: 8,
                call: CacheCall::Expire {
                    repo: "o/r".to_string(),
                    slot: 2,
                    group: Some(4242),
                    job: "t-1-build-1".to_string(),
                    started_ms: Some(1_000),
                },
            },
            "cache",
        );
        let key = "t-1-check-1-1".to_string();
        let message = Message::Ended {
            key,
            ended: ended(),
        };
        assert_eq!(serde_json::to_value(&message).unwrap()["log"], "stdout");
        round_trip(message, "ended");
        let reply = Message::Reply {
            id: 4,
            ok: serde_json::Value::Null,
        };
        assert_eq!(reply.id(), Some(4));
        assert_eq!(reply.with_id(9).id(), Some(9));
        assert_eq!(Message::Restart.with_id(9).id(), None);
    }

    #[test]
    fn locate_round_trips() {
        let recorded = Worktree {
            path: PathBuf::from("/old/example/widgets/t-1"),
            branch: "yard/t-1".to_string(),
        };
        let call = GitCall::Locate {
            repo: "example/widgets".to_string(),
            recorded,
            branch: None,
            given_up: false,
            start: Some(crate::ports::git::Start::Commit(CommitSha("abc".into()))),
        };
        let message = Message::Git {
            id: 5,
            ticket: TicketId(1),
            base_branch: "main".to_string(),
            call,
            token: None,
        };
        assert_eq!(serde_json::to_value(&message).unwrap()["op"], "locate");
        round_trip(message, "git");
    }

    #[test]
    fn heartbeat_round_trips() {
        round_trip(
            Message::Heartbeat {
                seq: 7,
                running: 2,
                gauges: None,
                guards: None,
            },
            "heartbeat",
        );
        let gauges = crate::gauges::Gauges {
            disks: vec![crate::gauges::DiskGauge {
                path: "/w".to_string(),
                free_gb: 40,
                min_free_gb: 20,
                lanes: true,
                unreadable: false,
            }],
            memory: Some(crate::gauges::Memory {
                total_mb: 30_000,
                avail_mb: 6_000,
            }),
            mem_pressure: Some(3),
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            ..Default::default()
        };
        round_trip(
            Message::Heartbeat {
                seq: 8,
                running: 0,
                gauges: Some(gauges),
                guards: Some(vec!["t-1-build-1~slot".to_string()]),
            },
            "heartbeat",
        );
    }

    #[test]
    fn capacity_round_trips() {
        let message = Message::Capacity {
            lanes: Some(2),
            builds: None,
            jobs: Some(1),
            repos: vec!["owner/name".to_string()],
            only_marked: true,
            refuse_harness: vec!["claude".to_string()],
            check_env: vec!["CARGO_BUILD_JOBS=2".to_string()],
            test_threads: Some(4),
            os: Some("mac".to_string()),
            split: false,
        };
        round_trip(message, "capacity");
    }

    #[test]
    fn heartbeat_ack_round_trips() {
        round_trip(
            Message::HeartbeatAck {
                seq: 7,
                token_expires_at: None,
            },
            "heartbeat_ack",
        );
        round_trip(
            Message::HeartbeatAck {
                seq: 8,
                token_expires_at: Some(1_700_000_000_000),
            },
            "heartbeat_ack",
        );
    }

    #[test]
    fn git_round_trips_with_op_and_args() {
        let worktree = Worktree {
            path: PathBuf::from("/w/example/widgets/t-1"),
            branch: "yard/t-1".to_string(),
        };
        let message = Message::Git {
            id: 8,
            ticket: TicketId(1),
            base_branch: "main".to_string(),
            call: GitCall::IsAncestor {
                worktree,
                ancestor: CommitSha("a".to_string()),
                descendant: CommitSha("b".to_string()),
            },
            token: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["op"], "is_ancestor", "{value}");
        assert_eq!(value["ticket"], "t-1", "{value}");
        assert_eq!(value["args"]["ancestor"], "a", "{value}");
        round_trip(message, "git");
        let call = GitCall::RemoveWorktree {
            repo: "example/widgets".to_string(),
        };
        let message = Message::Git {
            id: 9,
            ticket: TicketId(1),
            base_branch: "main".to_string(),
            call,
            token: Some("yard_lane_x".to_string()),
        };
        round_trip(message, "git");
    }

    #[test]
    fn every_port_error_kind_survives_the_trip() {
        let port = "git";
        let message = "the head is c".to_string();
        let errors = [
            PortError::Failed {
                port,
                message: message.clone(),
            },
            PortError::HeadMoved {
                port,
                message: message.clone(),
            },
            PortError::NotMergeable {
                port,
                message: message.clone(),
            },
            PortError::RateLimited {
                port,
                wait: std::time::Duration::from_secs(30),
                message: message.clone(),
                held_by: crate::ports::HeldBy::Port,
            },
            PortError::BranchMissing {
                port,
                message: message.clone(),
            },
            PortError::MergeBlocked {
                port,
                message: message.clone(),
            },
            PortError::WorkflowRefused {
                port,
                message: message.clone(),
            },
        ];
        for error in errors {
            let call = CallError::from_port(&error);
            let line = Message::Error { id: 1, error: call }.line();
            let Message::Error { error: back, .. } = serde_json::from_str(&line).unwrap() else {
                panic!("{line}");
            };
            assert_eq!(back.into_port(port), error, "{line}");
        }
    }
}
