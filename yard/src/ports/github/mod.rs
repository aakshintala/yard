//! GitHub: the PR, its checks, the review status, the merge, and the issue's
//! resolution note and close.

mod aggregate;
pub mod fake;
pub mod live;
pub mod main_run_cache;
pub mod main_state_cache;
pub mod reader;
pub mod redact;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::PortError;
use crate::types::{CommitSha, IssueNumber, LockWatch, PrNumber, TicketId, Timestamp};

/// What every GitHub call of a `yardd` with no `[github]` answers, and what
/// a command that needs GitHub says (`docs/design/setup.md`, section 8).
pub(crate) const NOT_CONNECTED: &str = "GitHub is not connected";

/// A request to open a PR for a pushed branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPr {
    pub repo: String,
    pub branch: String,
    /// The commit the conductor pushed.
    pub head: CommitSha,
    pub title: String,
    pub body: String,
    /// Open it as a draft. A PR already open for the branch is left as it
    /// is: yard never turns a ready PR back into a draft.
    pub draft: bool,
    /// Labels the PR carries once opened, put on a PR already open too. One
    /// it carries already stays.
    pub labels: Vec<String>,
}

/// The merge commit's title and message (descriptions.md, section 4a):
/// `<PR title> (#N)`, and the link line with what changed and how to check
/// it, and how GitHub merges the PR. Under `squash` a branch commit's
/// "fixes #N" never reaches main's log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Squash {
    pub title: String,
    pub message: String,
    pub method: MergeMethod,
}

/// A repo's `merge_method` (repos.md section 2): how GitHub merges its PRs.
/// `rebase` and `queue` are refused at config load (t-653, D-653-1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MergeMethod {
    /// One squash commit on main: the default.
    #[default]
    Squash,
    /// A merge commit; the branch's own commits reach main too.
    Merge,
}

impl MergeMethod {
    /// The name GitHub's merge call and the config use.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Squash => "squash",
            Self::Merge => "merge",
        }
    }
}

impl<'de> Deserialize<'de> for MergeMethod {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match String::deserialize(deserializer)?.as_str() {
            "squash" => Ok(Self::Squash),
            "merge" => Ok(Self::Merge),
            other @ ("rebase" | "queue") => Err(D::Error::custom(format!(
                "merge_method \"{other}\" is not supported; see t-653"
            ))),
            other => Err(D::Error::custom(format!(
                "merge_method \"{other}\" is not one of \"squash\" or \"merge\""
            ))),
        }
    }
}

/// CI on the head of a repo's base branch. `Pending` while a check is
/// queued or running, or none has been reported: the commit has no verdict
/// yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseCi {
    Green,
    Red,
    Pending,
}

/// Yard's Mac tests, a job of `.github/workflows/yard-macos.yml`: they run
/// on a timer, not with each main run.
pub const MAC_CHECK: &str = "check-macos";
/// The job of that workflow that decides whether [`MAC_CHECK`] runs.
pub const MAC_CHECK_DUE: &str = "check-macos-due";

/// CI on one commit of the base branch, as `yard deploy pick` reads it
/// (worker.md, section 9a): from the same push runs and checks the read of
/// main's head uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitCi {
    /// Every push run on it completed `success` and its checks passed.
    Green,
    /// No push run on the base branch is listed at it.
    Missing,
    /// A run, or a check, has not finished: GitHub's status word.
    Running(String),
    /// A run, or a check, ended other than `success`: how it ended.
    Ended(String),
}

/// The most runs of a release workflow [`GitHub::workflow_runs`] lists, and
/// so the most the release hold goes back through.
pub(crate) const WORKFLOW_RUNS: usize = 20;

/// The checks that decide whether main is red (`docs/design/repos.md`,
/// section 4): the repo's `main_checks`, or its `required_checks` when that
/// is empty. Empty: every check counts.
pub(crate) fn main_counted<'a>(
    main_checks: &'a [String],
    required_checks: &'a [String],
) -> &'a [String] {
    match main_checks.is_empty() {
        true => required_checks,
        false => main_checks,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Passed,
    Failed,
}

impl CheckState {
    /// The conclusion a check in this state ends with when nothing more is
    /// known: `success` for a pass, `failure` for a failure, none while
    /// pending. For fakes and statuses built from a state alone.
    pub fn conclusion(self) -> Option<String> {
        match self {
            CheckState::Pending => None,
            CheckState::Passed => Some("success".to_string()),
            CheckState::Failed => Some("failure".to_string()),
        }
    }
}

/// A GitHub Actions workflow run and one attempt of it. A rerun of a run's
/// failed jobs makes its next attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunAttempt {
    pub run: i64,
    pub attempt: u32,
}

/// One run of a named workflow, at its newest attempt, as
/// [`GitHub::workflow_runs`] lists it (order.md, Amendment 2026-12-09).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    pub id: i64,
    /// Its newest attempt: a rerun makes the next one.
    pub attempt: u32,
    /// What started it: `schedule`, `workflow_dispatch`, `push`...
    pub event: String,
    /// The branch it ran on.
    pub branch: String,
    /// `completed` once it has ended; `queued`, `in_progress`... before.
    pub status: String,
    /// How its newest attempt ended: `success`, `failure`, `cancelled`...
    /// `None` while it runs.
    pub conclusion: Option<String>,
    /// When it was created: runs are ordered by this, never by when they
    /// completed.
    pub created_at: Timestamp,
    /// Its page on GitHub, which an alert links.
    pub url: String,
}

/// A run of the repo's PRs in progress, as [`GitHub::active_runs`] lists it:
/// what a red main's fix may cancel (ci-throughput.md, section 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRun {
    pub run: RunAttempt,
    /// The branch it runs on: a ticket's, `yard/t-<n>`, for a lane's PR.
    pub branch: String,
    pub started_at: Timestamp,
    /// The median time its workflow's last completed runs took; `None` when
    /// none is known, and a run with none is never cancelled.
    pub median_secs: Option<u64>,
}

/// One Actions run a commit started, as [`GitHub::commit_runs`] lists it:
/// its newest attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRun {
    /// The workflow's name, as a test's identity names it.
    pub workflow: String,
    pub run: RunAttempt,
    /// What started it: `push`, `pull_request`...
    pub event: String,
    /// `completed` once it has ended; `queued`, `in_progress`... before.
    pub status: String,
    /// `success`, `failure`, `cancelled`... `None` while it runs.
    pub conclusion: Option<String>,
}

/// A cancel request received a definite 4xx refusal from the code host.
const CANCEL_REFUSED: &str = "cancel refused: ";

/// Construct the definite-refusal result of `GitHub::cancel_run`.
pub fn cancel_refused(message: &str) -> PortError {
    PortError::Failed {
        port: "github",
        message: format!("{CANCEL_REFUSED}{message}"),
    }
}

/// Whether a cancel was definitely refused, rather than left uncertain.
pub fn is_cancel_refused(error: &PortError) -> bool {
    matches!(error, PortError::Failed { port: "github", message } if message.starts_with(CANCEL_REFUSED))
}

/// One open PR against a base branch, as [`GitHub::open_prs`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPull {
    pub number: PrNumber,
    /// The PR's head commit.
    pub head: CommitSha,
    /// The head branch's name, in the repo it lives in.
    pub branch: String,
    /// The head branch lives in another repo (a fork), or in one GitHub no
    /// longer shows.
    pub fork: bool,
}

/// The files of one artifact, by name, as [`GitHub::run_artifact`] reads
/// them: only the text files a verdict reads.
pub(crate) type ArtifactFiles = std::collections::BTreeMap<String, String>;

/// One job of one attempt of a run, as [`GitHub::run_jobs`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunJob {
    pub(crate) name: String,
    /// How it ended: `success`, `failure`, `skipped`... `None` while it runs.
    pub(crate) conclusion: Option<String>,
    /// How long it ran, in seconds: `0` when GitHub gave no start or end.
    pub(crate) seconds: u64,
}

/// One reading of main for colour, failure details and outside-main alerts.
/// Independent errors keep an unavailable alert read from hiding main's colour.
#[derive(Debug, Clone)]
pub struct MainReading {
    /// The pinned head, when the adapter provides a shared snapshot.
    pub(crate) head: Result<Option<CommitSha>, PortError>,
    pub(crate) ci: Result<BaseCi, PortError>,
    pub(crate) failed: Result<Vec<Check>, PortError>,
    pub(crate) finished: Result<Vec<FinishedMainRun>, PortError>,
}

/// A finished push run and its failed checks, or unassociated failures on
/// the finished head, for outside-main alerts.
#[derive(Debug, Clone)]
pub struct FinishedMainRun {
    pub(crate) commit: CommitSha,
    /// None for head checks without a known Actions run.
    pub(crate) run: Option<i64>,
    pub(crate) failed: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    /// The Actions run and attempt a failed check belongs to. `None` for a
    /// check that is not an Actions job, such as a status or another App's
    /// check run: it counts as attempt 1 and cannot be rerun. Adapters need
    /// only fill it in for a failed check; `GitHub::pending_runs` gives it for a pending one.
    pub run: Option<RunAttempt>,
    /// A pending check that has not started: queued, or not yet created.
    /// A check that is running or finished is not queued.
    pub queued: bool,
    /// The runner labels of the Actions job behind a check whose run is
    /// known (`ubuntu-latest`, `self-hosted/macOS`), joined by `/`: the
    /// platform an alert names beside the run. Filled with `run`.
    pub platform: Option<String>,
    /// How a completed check ended, as GitHub gives it: a check run's
    /// `conclusion` (`success`, `neutral`, `skipped`, `failure`...). `None`
    /// while it is pending, and for a commit status, which never proves a
    /// fix. Only a check run's `success` proves a fix (`docs/design/review-rounds.md`, section 2c).
    pub conclusion: Option<String>,
}

impl Check {
    /// The check as an alert names it: its name, and its Actions run and
    /// the platform it runs on when they are known.
    pub(crate) fn named(&self) -> String {
        match (self.run, &self.platform) {
            (Some(run), Some(platform)) => {
                format!("{} (run {} on {platform})", self.name, run.run)
            }
            (Some(run), None) => format!("{} (run {})", self.name, run.run),
            _ => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// What GitHub says about a PR at one moment. Never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrSnapshot {
    pub head: CommitSha,
    pub state: PrState,
    pub checks: Vec<Check>,
    /// Whether GitHub reports the PR as mergeable with its base, conflicting
    /// with it, or has not worked that out yet.
    pub mergeable: Mergeable,
    /// The commit the merge made on the base, once the PR is merged.
    pub merge_commit: Option<CommitSha>,
    /// GitHub reports the PR's branch as behind its base (`mergeable_state`
    /// `behind`). Under a ruleset that wants branches up to date, such a PR
    /// cannot merge until main is merged into it.
    pub behind: bool,
    /// GitHub shows the PR as a draft. A draft repo's checks are chosen by
    /// this, not by what yard's record says it did: a PR marked ready by
    /// hand, or just before a crash, is judged against `required_checks`.
    pub draft: bool,
}

/// GitHub's answer to whether a PR merges cleanly into its base (GraphQL's
/// `mergeable`; REST gives `true`, `false` or `null`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mergeable {
    Mergeable,
    /// GitHub creates no `pull_request` run for such a PR.
    Conflicting,
    /// GitHub computes it lazily, after a push: read it again later.
    Unknown,
}

impl Mergeable {
    /// The word GitHub's GraphQL API uses for it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Mergeable::Mergeable => "MERGEABLE",
            Mergeable::Conflicting => "CONFLICTING",
            Mergeable::Unknown => "UNKNOWN",
        }
    }
}

impl PrSnapshot {
    /// GitHub reports the PR as conflicting with its base. False while
    /// GitHub is still working that out.
    pub(crate) fn conflicting(&self) -> bool {
        self.mergeable == Mergeable::Conflicting
    }

    /// Count each of `required` that GitHub lists no check for as pending.
    /// GitHub creates a check only when its job is queued, so a read can show
    /// some of a head's checks all green before a later one exists.
    pub(crate) fn expect(&mut self, required: &[String]) {
        for name in required {
            if !self.checks.iter().any(|check| &check.name == name) {
                self.checks.push(Check {
                    name: name.clone(),
                    state: CheckState::Pending,
                    run: None,
                    queued: true,
                    platform: None,
                    conclusion: CheckState::Pending.conclusion(),
                });
            }
        }
    }
}

/// Why a PR read cannot be trusted yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrWait {
    /// GitHub still shows a head other than the commit that was pushed.
    StaleHead { seen: CommitSha, pushed: CommitSha },
    /// GitHub lists no checks for the head yet. `mergeable` is never
    /// `Conflicting`: such a PR is ready, as it gets no checks.
    NoChecks { mergeable: Mergeable },
}

/// A PR read, judged against the commit the conductor pushed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrRead {
    /// Not a state: read again later.
    Wait(PrWait),
    Ready(PrSnapshot),
    /// The PR is open at `seen`, a commit the record never pushed, and that
    /// commit is not an ancestor of `pushed`: someone else pushed to the
    /// branch. Only the conductor makes this read, once it has asked git;
    /// [`PrRead::judge`] never does. The ticket parks.
    Moved {
        seen: CommitSha,
        pushed: CommitSha,
    },
}

impl PrRead {
    /// The rule every PR read obeys: while the PR is open, a head that differs
    /// from the pushed commit, or an empty check list, means "wait". GitHub
    /// can return the old head just after a push. A PR that is merged or
    /// closed is `Ready` whatever its head and checks: that state is final,
    /// and a wait would hide it for good. So is a PR at the pushed head that
    /// conflicts with its base: GitHub runs no checks on it, so a wait for
    /// them would never end.
    pub(crate) fn judge(snapshot: PrSnapshot, pushed: &CommitSha) -> PrRead {
        if snapshot.state != PrState::Open {
            PrRead::Ready(snapshot)
        } else if snapshot.head != *pushed {
            PrRead::Wait(PrWait::StaleHead {
                seen: snapshot.head,
                pushed: pushed.clone(),
            })
        } else if snapshot.checks.is_empty() && !snapshot.conflicting() {
            PrRead::Wait(PrWait::NoChecks {
                mergeable: snapshot.mergeable,
            })
        } else {
            PrRead::Ready(snapshot)
        }
    }
}

/// What asking for a rerun came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rerun {
    /// GitHub accepted a rerun of these runs, each to show `attempt`, now or
    /// on an earlier call. `tests` are the failed tests the logs of their
    /// first attempts' failed jobs name.
    Requested {
        runs: Vec<RunAttempt>,
        tests: Vec<String>,
    },
    /// A failed run has not completed, so its failed jobs cannot be rerun
    /// yet. Nothing was asked; ask again later.
    NotYet,
    /// The failed checks cannot be rerun, and why.
    Refused(String),
}

/// The failed Actions runs on a commit, read without asking for a rerun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailedRuns {
    /// A run with a failed job has not completed: its failed jobs cannot
    /// be rerun yet.
    NotDone,
    /// Each failed run, at the attempt it is on. Empty when none failed.
    Done(Vec<RunAttempt>),
}

/// The reruns already made on a commit, read without asking for any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reruns {
    /// The Actions runs on a later attempt than the first, each at its
    /// latest attempt. Empty when nothing was rerun.
    pub(crate) runs: Vec<RunAttempt>,
    /// The failed tests the logs of those runs' first attempts name.
    pub(crate) tests: Vec<String>,
}

/// One failed job of one attempt of a CI run, for the flake policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFailure {
    /// `<workflow>/<job>`, the name after `job:`.
    pub job: String,
    /// The failed tests its log names, or `job:<workflow>/<job>`.
    pub names: Vec<String>,
    /// That attempt of the run was cancelled.
    pub cancelled: bool,
}

/// A failed CI job and its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedLog {
    /// The Actions run the job belongs to; `0` when the adapter has none.
    pub(crate) run: i64,
    /// The workflow the job is in; empty when the adapter has none.
    pub(crate) workflow: String,
    pub(crate) job: String,
    /// Empty when GitHub no longer has it, or does not give it yet.
    pub(crate) log: String,
    /// The job has finished and its run has not.
    pub(crate) run_unfinished: bool,
}

/// The review status yard posts on a commit. The ruleset on `main` requires it
/// on the exact commit being merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Approved,
}

/// Why an issue is closed, as GitHub records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueClose {
    /// The work was done.
    Completed,
    /// Closed with no PR: won't-do, duplicate, split.
    NotPlanned,
}

/// An issue as the import reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub(crate) number: IssueNumber,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) labels: Vec<String>,
    pub(crate) milestone: Option<String>,
    /// The author's login.
    pub(crate) author: String,
}

/// What an external hold knows of an issue or pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalState {
    Open,
    Closed,
    /// A merged pull request.
    Merged,
}

impl ExternalState {
    pub fn word(self) -> &'static str {
        match self {
            ExternalState::Open => "open",
            ExternalState::Closed => "closed",
            ExternalState::Merged => "merged",
        }
    }

    /// The state [`ExternalState::word`] names; the store holds no other.
    pub fn from_word(word: &str) -> Self {
        match word {
            "open" => ExternalState::Open,
            "merged" => ExternalState::Merged,
            _ => ExternalState::Closed,
        }
    }
}

/// [`GitHub::external_issue`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalIssue {
    pub state: ExternalState,
    pub newest_comment: Option<IssueComment>,
}

/// A comment on an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    /// The author's login.
    pub(crate) author: String,
    pub(crate) body: String,
    pub(crate) url: String,
    /// When it was posted.
    pub(crate) created_at: Timestamp,
}

/// Whether an issue is open. A deleted issue (410) reads as closed: there is
/// nothing to wait on. A number GitHub answers 404 for is an error, since the
/// App may only be unable to read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueState {
    Open,
    Closed,
}

/// An issue as the poll reads it (move.md section 5): what the import
/// reads, whether it is open, and when it last changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolledIssue {
    pub(crate) issue: Issue,
    pub(crate) state: IssueState,
    /// The login that closed it, when GitHub names one.
    pub(crate) closed_by: Option<String>,
    /// GitHub's `updated_at`. Yard uses it to advance the repo's cursor,
    /// capped at the start of the listing, after processing the issue.
    pub(crate) updated_at: String,
}

/// An issue yard files for a ticket made in yard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewIssue {
    pub(crate) repo: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) labels: Vec<String>,
    pub(crate) milestone: Option<String>,
}

/// What yard changes on an issue. A field left `None` and an empty label
/// list change nothing: a label yard does not name is left as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueWrite {
    pub(crate) title: Option<String>,
    pub(crate) body: Option<String>,
    pub(crate) add_labels: Vec<String>,
    pub(crate) remove_labels: Vec<String>,
    /// `Some(None)` takes the milestone off.
    pub(crate) milestone: Option<Option<String>>,
}

impl IssueWrite {
    /// Whether the write changes nothing.
    pub(crate) fn is_empty(&self) -> bool {
        *self == IssueWrite::default()
    }
}

/// What [`GitHub::upsert_comment`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentWrite {
    Posted,
    Edited,
    /// The comment was there with the same text.
    Unchanged,
}

fn writes_no_issues() -> PortError {
    PortError::Failed {
        port: "github",
        message: "this GitHub adapter writes no issue comments or labels".to_string(),
    }
}

fn reads_no_issues() -> PortError {
    PortError::Failed {
        port: "github",
        message: "this GitHub adapter reads no issues".to_string(),
    }
}

/// A pull request's title and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrText {
    pub(crate) title: String,
    pub(crate) body: String,
}

pub trait GitHub {
    /// Open a PR for the branch. Idempotent by repo and branch: when the
    /// branch already has an open PR, an adapter returns that PR and opens
    /// nothing but its title and body, which it sets to the request's: a PR
    /// opened by hand, or before the caller recorded it, may hold older ones.
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError>;

    /// The PR whose head is `branch`: the open one when there is one, else the
    /// latest one, closed or merged. `None` when the branch never had a PR.
    /// Finds a PR the record has no number for, so a close can still reach it.
    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError>;

    /// Read only a pull request's state, without checks or statuses.
    /// Adapters may fall back to their full snapshot.
    fn pr_state(&self, repo: &str, pr: PrNumber) -> Result<PrState, PortError> {
        Ok(self.fetch_pr(repo, pr)?.state)
    }

    /// The PR as GitHub returns it, unjudged. Callers use [`GitHub::read_pr`].
    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError>;

    /// [`GitHub::fetch_pr`] that takes no longer than `within` in all: an
    /// adapter cuts each request to what is left of it, and fails the read
    /// once it is used up. An adapter with no such bound reads as `fetch_pr`.
    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        _within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.fetch_pr(repo, pr)
    }

    /// Read the PR's head and checks and apply [`PrRead::judge`]. Adapters
    /// implement `fetch_pr` and leave this as it is.
    fn read_pr(&self, repo: &str, pr: PrNumber, pushed: &CommitSha) -> Result<PrRead, PortError> {
        Ok(PrRead::judge(self.fetch_pr(repo, pr)?, pushed))
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError>;

    /// The PR's body as GitHub shows it now. `None` when the adapter cannot
    /// read one.
    fn pr_body(&self, _repo: &str, _pr: PrNumber) -> Result<Option<String>, PortError> {
        Ok(None)
    }

    /// Set the PR's body to `body`. Idempotent: the same body twice leaves the
    /// PR as once.
    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError>;

    /// Set the PR's title to `title`. Idempotent.
    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError>;

    /// Mark a draft PR ready for review, with yardd's own credentials
    /// (move.md, Amendment 2026-12-12, F9). Idempotent: a PR that is ready
    /// already succeeds. A transient failure (5xx, timeout, rate limit) is
    /// [`PortError::RateLimited`], as for every other call; a refusal is
    /// [`PortError::Failed`] naming GitHub's status and message.
    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError>;

    /// Merge the PR with the method, title and message `squash` names, if its
    /// head is still `head`.
    /// Returns the merge commit. [`PortError::Unknown`] when the request was
    /// sent and no clear answer came: it is never sent again by the adapter,
    /// and may still merge. Every other error is a clear answer, or means
    /// that nothing was sent.
    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError>;

    /// The refusal [`GitHub::merge`] would give because yard itself holds
    /// merges into `repo`, asked before a merge is recorded as sent. The
    /// default holds none. A merge may still be refused after an `Ok`.
    fn merge_held(&self, _repo: &str, _pr: PrNumber) -> Result<(), PortError> {
        Ok(())
    }

    /// [`GitHub::merge`] for a caller that holds a lock a keeper renews:
    /// `watch` is that keeper's. A request is not sent, nor is a retry after
    /// a wait, once the keeper has given up on the lock or the lease has no
    /// more than the request's timeout left: the answer is
    /// [`PortError::LockLost`]. A request already in flight when the flag is
    /// set is waited for and its answer returned: it cannot be taken back,
    /// and the lease outlasts it, as it had more than the timeout left when
    /// the request went. The default checks the flag once, before the call.
    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        watch: &Arc<LockWatch>,
    ) -> Result<CommitSha, PortError> {
        if watch.lost() {
            return Err(PortError::LockLost { port: "github" });
        }
        self.merge(repo, pr, head, squash)
    }

    /// Comment `body` on the issue, after `marker` on the first line, unless
    /// the agents App has already commented with `marker` as its first line.
    /// Only the App's own comment counts: anyone can write a marker, so a
    /// forged or quoted one does not suppress the note. Idempotent by marker:
    /// a caller that crashed after posting can ask again and nothing is
    /// posted twice.
    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError>;

    /// Close the issue. Closing a closed issue succeeds.
    fn close_issue(&self, repo: &str, issue: IssueNumber, how: IssueClose)
    -> Result<(), PortError>;

    /// Comment `body` on the PR, after `marker` on the first line, unless the
    /// agents App has already commented with it, then close the PR. Idempotent
    /// as [`GitHub::post_resolution`] is: a caller that crashed after either
    /// step can ask again. Closing a closed PR succeeds.
    fn close_pr(&self, repo: &str, pr: PrNumber, marker: &str, body: &str)
    -> Result<(), PortError>;

    /// Rerun the failed jobs of every failed CI run on `commit`, once: a run
    /// that has been rerun already is left alone and reported as requested,
    /// so a caller that crashed after asking can ask again and nothing is
    /// rerun twice. Asks for nothing while a failed run has not completed.
    /// The tests named are those [`failed_tests`] reads in the first
    /// attempt's failed jobs' logs (with the repo's `failed_test_pattern`
    /// when it has one), and `job:<workflow>/<job>` for a failed job whose
    /// log names none or could not be had.
    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError>;

    /// The reruns already made on `commit`, whoever asked for them. Asks for
    /// nothing, so it is safe to call on a commit that has no failed run:
    /// only a run past its first attempt is reported.
    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError>;

    /// The failed Actions runs on `commit`, each at its latest attempt, for
    /// a `fix_ci` flake rerun to record before it asks. Asks for nothing.
    fn failed_runs(&self, _repo: &str, _commit: &CommitSha) -> Result<FailedRuns, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "failed_runs",
        })
    }

    /// Every failed job of every attempt of each Actions run on `commit`,
    /// with what it names and whether that attempt was cancelled. Only a
    /// read. A host that cannot say answers none.
    fn job_failures(&self, _repo: &str, _commit: &CommitSha) -> Result<Vec<JobFailure>, PortError> {
        Ok(Vec::new())
    }

    /// Rerun the failed jobs of each of `runs` on `commit` at whatever
    /// attempt it is on: a `fix_ci` flake rerun, outside
    /// [`GitHub::rerun_failed`]'s once per commit, so a run on attempt 2
    /// goes to attempt 3. Not idempotent: the caller records each run's
    /// attempt before asking, and a run past it was taken. A run GitHub
    /// answers 422 for while it is in progress was taken already, and is
    /// reported at its current attempt. Any other 403, 404 or 422 is
    /// [`Rerun::Refused`], as `<status>: <message>`. The tests named are
    /// those the runs' first attempts' failed jobs' logs name, as
    /// [`GitHub::rerun_failed`]'s are.
    fn rerun_failed_jobs(
        &self,
        _repo: &str,
        _commit: &CommitSha,
        _runs: &[RunAttempt],
    ) -> Result<Rerun, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "rerun_failed_jobs",
        })
    }

    /// The failed jobs of the Actions runs on `commit`, each run at its
    /// latest attempt, with their logs: those of the failed runs, and each
    /// finished failed job of a run still going
    /// ([`FailedLog::run_unfinished`]). Asks for nothing.
    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError>;

    /// Read main once for the dispatcher's colour, details and alerts.
    fn main_reading(&self, repo: &str) -> MainReading {
        MainReading {
            head: Ok(None),
            ci: self.base_ci(repo),
            failed: self.base_failed(repo),
            finished: self.base_finished_run(repo),
        }
    }

    /// As [`GitHub::failed_logs`], of the failed runs alone: a run still
    /// going is not read.
    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError>;

    /// Those of `runs` on `commit` that have ended: listed as finished, at
    /// that attempt or a later one. A run not listed yet has not. Asks for
    /// nothing.
    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Vec<RunAttempt>, PortError>;

    /// CI on the head of the base branch: green when every check passed, red
    /// when all have finished and one failed, pending while any is still
    /// running or there are none, or while a push run on the head has not
    /// finished (its checks may not exist yet).
    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError>;

    /// The repo's open issues, pull requests left out, by number, every page.
    fn open_issues(&self, _repo: &str) -> Result<Vec<Issue>, PortError> {
        Err(reads_no_issues())
    }

    /// The repo's closed issues, pull requests left out, by number, every
    /// page: what the archive keeps.
    fn closed_issues(&self, _repo: &str) -> Result<Vec<Issue>, PortError> {
        Err(reads_no_issues())
    }

    /// The comments on an issue, oldest first, every page.
    fn issue_comments(
        &self,
        _repo: &str,
        _issue: IssueNumber,
    ) -> Result<Vec<IssueComment>, PortError> {
        Err(reads_no_issues())
    }

    /// `repo`'s issue or pull request `number`, for a hold by a ticket of
    /// `as_repo`, whose token reads it: its state and newest comment.
    fn external_issue(
        &self,
        _as_repo: &str,
        _repo: &str,
        _number: IssueNumber,
    ) -> Result<ExternalIssue, PortError> {
        Err(reads_no_issues())
    }

    /// Every comment on the repo's issues and pull requests, each once with
    /// the number it is on, one issue's oldest first. `None` when GitHub says
    /// the list is more than `instead_of` pages, so that asking for that many
    /// issues' comments one by one is fewer requests, or when so many share
    /// one second of update that GitHub's page limit hides the rest: the
    /// caller then asks issue by issue.
    fn repo_comments(
        &self,
        _repo: &str,
        _instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
        Err(reads_no_issues())
    }

    /// Whether the issue is open or closed.
    fn issue_state(&self, _repo: &str, _issue: IssueNumber) -> Result<IssueState, PortError> {
        Err(reads_no_issues())
    }

    /// The labels the issue carries now.
    fn issue_labels(&self, _repo: &str, _issue: IssueNumber) -> Result<Vec<String>, PortError> {
        Err(reads_no_issues())
    }

    /// Open a closed issue again. Opening an open one succeeds.
    fn reopen_issue(&self, _repo: &str, _issue: IssueNumber) -> Result<(), PortError> {
        Err(writes_no_issues())
    }

    /// How many different commits of the base branch have at least one
    /// workflow run on that branch, created at or after `since`, that
    /// finished `success` or `failure`: what a quiet close counts
    /// (`docs/design/move.md`, section 4a).
    fn base_runs_since(&self, _repo: &str, _since: Timestamp) -> Result<u32, PortError> {
        Err(reads_no_issues())
    }

    /// The repo's issues, open and closed, pull requests left out, that
    /// changed at or after `since` (all of them with `None`), the least
    /// recently changed first, every page.
    fn issues_since(
        &self,
        _repo: &str,
        _since: Option<&str>,
    ) -> Result<Vec<PolledIssue>, PortError> {
        Err(reads_no_issues())
    }

    /// The login the agents App's own issues and comments carry
    /// (`<slug>[bot]`) on `repo`.
    fn own_login(&self, _repo: &str) -> Result<String, PortError> {
        Err(reads_no_issues())
    }

    /// One issue as the poll reads it, now.
    fn polled_issue(&self, _repo: &str, _issue: IssueNumber) -> Result<PolledIssue, PortError> {
        Err(reads_no_issues())
    }

    /// File an issue; returns its number. The milestone is made when the
    /// repo has none of that title.
    fn create_issue(&self, _issue: &NewIssue) -> Result<IssueNumber, PortError> {
        Err(reads_no_issues())
    }

    /// Change the issue as `write` says. Adding a label it has, or removing
    /// one it lacks, succeeds.
    fn write_issue(
        &self,
        _repo: &str,
        _issue: IssueNumber,
        _write: &IssueWrite,
    ) -> Result<(), PortError> {
        Err(reads_no_issues())
    }

    /// Close or open each of the repo's milestones named in `closed` (title
    /// to whether it is to be closed) that is not so already. A title the
    /// repo has no milestone of is passed over: none is made. Answers the
    /// titles the repo does have, each now as `closed` says.
    fn set_milestones_closed(
        &self,
        _repo: &str,
        _closed: &BTreeMap<String, bool>,
    ) -> Result<BTreeSet<String>, PortError> {
        Err(reads_no_issues())
    }

    /// Make the agents App's comment on the issue whose first line is
    /// `marker` read `marker`, a blank line, then `body`: posted when there
    /// is none, edited in place when its text differs, left alone when it
    /// is the same. Only the App's own comment counts, as for
    /// [`GitHub::post_resolution`]. One comment per marker, however many
    /// calls (move.md section 8).
    fn upsert_comment(
        &self,
        _repo: &str,
        _issue: IssueNumber,
        _marker: &str,
        _body: &str,
    ) -> Result<CommentWrite, PortError> {
        Err(writes_no_issues())
    }

    /// Put `label` on the issue. One it carries already stays.
    fn add_label(&self, _repo: &str, _issue: IssueNumber, _label: &str) -> Result<(), PortError> {
        Err(writes_no_issues())
    }

    /// Take `label` off the issue. One it does not carry is removed with
    /// success.
    fn remove_label(
        &self,
        _repo: &str,
        _issue: IssueNumber,
        _label: &str,
    ) -> Result<(), PortError> {
        Err(writes_no_issues())
    }

    /// The newest finished, non-cancelled push run per workflow on the base
    /// branch and its failed checks, plus head failures without a known run
    /// once no head push run is unfinished. This does not decide main's colour.
    fn base_finished_run(&self, _repo: &str) -> Result<Vec<FinishedMainRun>, PortError> {
        Ok(Vec::new())
    }

    /// What [`Self::main_reading`] last read as `finished`, with no request
    /// made: `None` when none has been read, or the adapter keeps none.
    fn last_finished_run(&self, _repo: &str) -> Result<Option<Vec<FinishedMainRun>>, PortError> {
        Ok(None)
    }

    /// The failed jobs' logs of one finished attempt of `run`, on `commit`.
    /// They do not change, so an adapter reads them once and keeps them.
    fn finished_run_logs(
        &self,
        _repo: &str,
        _commit: &CommitSha,
        _run: i64,
        _attempt: u32,
    ) -> Result<Vec<FailedLog>, PortError> {
        Ok(Vec::new())
    }

    /// The failed checks on the head of the base branch, each with its run,
    /// for the alert a red main sends. An adapter that cannot say lists
    /// none.
    fn base_failed(&self, _repo: &str) -> Result<Vec<Check>, PortError> {
        Ok(Vec::new())
    }

    /// The title and body of the merged PR that made `commit` on the base
    /// branch: PR `pr` when the caller knows it, else the one GitHub lists
    /// for the commit. `None` when there is none. What a tools deploy's note
    /// quotes (`docs/design/worker.md`, section 9).
    fn merged_pr(
        &self,
        _repo: &str,
        _commit: &CommitSha,
        _pr: Option<PrNumber>,
    ) -> Result<Option<PrText>, PortError> {
        Ok(None)
    }

    /// The commit at the head of the base branch, for a brief to name main's
    /// red commit. An adapter that cannot say gives `None`.
    fn base_head(&self, _repo: &str) -> Result<Option<CommitSha>, PortError> {
        Ok(None)
    }

    /// Whether the repo allows GitHub's auto-merge, which would merge on a
    /// passing `yard/review` that `yardd` did not act on (identities.md, the
    /// amendment of 2026-12-06). An adapter that cannot say answers an
    /// error, so nothing is taken as off that was not read.
    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        Err(PortError::Failed {
            port: "github",
            message: format!("this GitHub adapter cannot read whether {repo} allows auto-merge"),
        })
    }

    /// The checks on `reference` still to finish, each Actions check with
    /// its run and platform, for the alert a CI wait sends. It costs one call
    /// for each, so it is asked for only when an alert is due. An adapter that
    /// cannot say lists none.
    fn pending_runs(&self, _repo: &str, _reference: &str) -> Result<Vec<Check>, PortError> {
        Ok(Vec::new())
    }

    /// The newest runs of `workflow` (its file name) on `branch`, at most
    /// [`WORKFLOW_RUNS`], newest created first, each at its newest attempt
    /// (order.md, Amendment 2026-12-09). An adapter that cannot read them
    /// fails.
    fn workflow_runs(
        &self,
        _repo: &str,
        _workflow: &str,
        _branch: &str,
    ) -> Result<Vec<WorkflowRun>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "workflow_runs",
        })
    }

    /// The run with id `run`, of any workflow and branch, at its newest
    /// attempt; `None` when GitHub has no such run, as after it was deleted.
    /// An adapter that cannot read it fails.
    fn workflow_run(&self, _repo: &str, _run: i64) -> Result<Option<WorkflowRun>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "workflow_run",
        })
    }

    /// The runs of pull requests in progress on runners, with their
    /// workflows' median times. An adapter that cannot say lists none.
    fn active_runs(&self, _repo: &str) -> Result<Vec<ActiveRun>, PortError> {
        Ok(Vec::new())
    }

    /// Cancel `run`, to free its runners for a red main's fix. Answers the
    /// attempt it cancelled: the run's current one, which is not `run`'s when
    /// the run was rerun after it was listed. A definite 4xx refusal is
    /// returned by [`cancel_refused`]; any other error leaves its result uncertain.
    fn cancel_run(&self, _repo: &str, _run: RunAttempt) -> Result<RunAttempt, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "cancel_run",
        })
    }

    /// Run `run` again in full: its next attempt.
    fn rerun_run(&self, _repo: &str, _run: RunAttempt) -> Result<(), PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "rerun_run",
        })
    }

    /// The newest `n` commits of the base branch, newest first, `n` at most
    /// 100. An adapter that cannot read them fails.
    fn base_commits(&self, _repo: &str, _n: usize) -> Result<Vec<CommitSha>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "base_commits",
        })
    }

    /// `commit`, a full id or a prefix of one, and every commit of the base
    /// branch after it, newest first, however many; `None` when the base
    /// branch's history does not hold it, as after a force push. An adapter
    /// that cannot read them fails.
    fn base_commits_from(
        &self,
        _repo: &str,
        _commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "base_commits_from",
        })
    }

    /// CI on `commit` of the base branch ([`CommitCi`]). An adapter that
    /// cannot read it fails.
    fn commit_ci(&self, _repo: &str, _commit: &str) -> Result<CommitCi, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "commit_ci",
        })
    }

    /// Main's colour at `commit` by the checks that count (`counted`, all
    /// when empty): pending while no push run is listed or one has not
    /// finished, else red when a counted check failed. An adapter that
    /// cannot read it fails.
    fn commit_main_state(
        &self,
        _repo: &str,
        _commit: &str,
        _counted: &[String],
    ) -> Result<BaseCi, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "commit_main_state",
        })
    }

    /// Whether a check run named `name` on `commit` ended `success`;
    /// `skipped`, `neutral` and a commit status do not count. An adapter
    /// that cannot read it fails.
    fn commit_check_passed(
        &self,
        _repo: &str,
        _commit: &str,
        _name: &str,
    ) -> Result<bool, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "commit_check_passed",
        })
    }

    /// Whether main passed at `commit`: [`GitHub::commit_main_state`] is
    /// green and every check of `counted` is there. A missing one may belong
    /// to a push run not created yet. An adapter that cannot read it fails.
    fn commit_passed(
        &self,
        _repo: &str,
        _commit: &str,
        _counted: &[String],
    ) -> Result<bool, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "commit_passed",
        })
    }

    /// The checks that failed on `commit` of the base branch, each once: how
    /// a head is compared with main's newest red commit once a newer commit
    /// is still running (order.md section 4). An adapter that cannot read
    /// them fails.
    fn commit_failed(&self, _repo: &str, _commit: &str) -> Result<Vec<Check>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "commit_failed",
        })
    }

    /// The shared readings of main ([`main_state_cache`]) and the base
    /// branch they are of, when this adapter supplies them. The adapter
    /// drops a repo's on its own merge and rerun.
    fn main_state_cache(&self) -> Option<(&main_state_cache::MainStateCache, &str)> {
        None
    }

    /// Main of `repo` for [`main_state_cache`]: its CI, and unless that is
    /// green its failed checks and head.
    fn base_reading(&self, repo: &str) -> Result<main_state_cache::BaseReading, PortError> {
        let ci = self.base_ci(repo)?;
        let (failed, head) = match ci {
            BaseCi::Green => (Vec::new(), None),
            _ => (self.base_failed(repo)?, self.base_head(repo)?),
        };
        Ok(main_state_cache::BaseReading { ci, failed, head })
    }

    /// Shared cache for main's run lists, when this adapter supplies one.
    fn main_run_cache(&self) -> Option<&main_run_cache::MainRunCache> {
        None
    }

    /// Every Actions run `commit` started, by any event, each at its newest
    /// attempt (ci-throughput.md section 1).
    fn commit_runs(&self, _repo: &str, _commit: &str) -> Result<Vec<CommitRun>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "commit_runs",
        })
    }

    /// Every open PR whose base is `base` (all bases when empty), with its
    /// head and whether that head is a fork's (ci-throughput.md section 1,
    /// "Which PRs get `yard/ci`").
    fn open_prs(&self, _repo: &str, _base: &str) -> Result<Vec<OpenPull>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "open_prs",
        })
    }

    /// The artifact named `name` that attempt `run` of a run uploaded, its
    /// `junit.xml` and `binaries.json` read; `None` when that attempt
    /// uploaded none of that name (an earlier attempt's upload is not it).
    /// A download or unpack that fails is an error.
    fn run_artifact(
        &self,
        _repo: &str,
        _run: crate::ports::github::RunAttempt,
        _name: &str,
    ) -> Result<Option<ArtifactFiles>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "run_artifact",
        })
    }

    /// Post the CI verdict on `commit` as the commit status `yard/ci`,
    /// through the reviewer App: `state` is `pending`, `success` or
    /// `failure`.
    fn post_ci_status(
        &self,
        _repo: &str,
        _commit: &CommitSha,
        _state: &str,
        _description: &str,
    ) -> Result<(), PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "post_ci_status",
        })
    }

    /// The jobs of one attempt of a run, with their conclusions. An adapter
    /// that cannot read them fails.
    fn run_jobs(&self, _repo: &str, _run: RunAttempt) -> Result<Vec<RunJob>, PortError> {
        Err(PortError::NotImplemented {
            port: "github",
            operation: "run_jobs",
        })
    }

    /// Name the ticket the next calls are made for, so the call log can count
    /// calls per ticket. `None` clears it. Only [`ForTicket`] calls this; an
    /// adapter with no call log keeps the default.
    fn set_ticket(&self, _ticket: Option<TicketId>) {}

    /// The credentials this adapter holds now, which no text sent to GitHub
    /// may contain. Only a live adapter holds any.
    fn held_tokens(&self) -> Vec<String> {
        Vec::new()
    }
}

impl dyn GitHub + '_ {
    /// This port with every call tagged with `ticket` in the call log.
    pub(crate) fn for_ticket(&self, ticket: TicketId) -> ForTicket<'_> {
        ForTicket {
            code_host: self,
            ticket,
        }
    }
}

/// A [`GitHub`] whose calls are made for one ticket.
pub(crate) struct ForTicket<'a> {
    code_host: &'a dyn GitHub,
    ticket: TicketId,
}

impl ForTicket<'_> {
    fn scoped<T>(&self, call: impl FnOnce(&dyn GitHub) -> T) -> T {
        self.code_host.set_ticket(Some(self.ticket));
        let result = call(self.code_host);
        self.code_host.set_ticket(None);
        result
    }
}

impl GitHub for ForTicket<'_> {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        self.scoped(|github| github.open_pr(request))
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.scoped(|github| github.find_pr(repo, branch, created_since))
    }

    fn pr_state(&self, repo: &str, pr: PrNumber) -> Result<PrState, PortError> {
        self.scoped(|github| github.pr_state(repo, pr))
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.scoped(|github| github.fetch_pr(repo, pr))
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.scoped(|github| github.fetch_pr_within(repo, pr, within))
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_status(repo, commit, status))
    }

    fn pr_body(&self, repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        self.scoped(|github| github.pr_body(repo, pr))
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.scoped(|github| github.set_pr_body(repo, pr, body))
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.scoped(|github| github.set_pr_title(repo, pr, title))
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.scoped(|github| github.mark_ready(repo, pr))
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        self.scoped(|github| github.merge(repo, pr, head, squash))
    }

    fn merge_held(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.scoped(|github| github.merge_held(repo, pr))
    }

    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        watch: &Arc<LockWatch>,
    ) -> Result<CommitSha, PortError> {
        self.scoped(|github| github.merge_unless_lost(repo, pr, head, squash, watch))
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_resolution(repo, issue, marker, body))
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.close_issue(repo, issue, how))
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.close_pr(repo, pr, marker, body))
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.scoped(|github| github.rerun_failed(repo, commit))
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.scoped(|github| github.past_reruns(repo, commit))
    }

    fn job_failures(&self, repo: &str, commit: &CommitSha) -> Result<Vec<JobFailure>, PortError> {
        self.scoped(|github| github.job_failures(repo, commit))
    }

    fn failed_runs(&self, repo: &str, commit: &CommitSha) -> Result<FailedRuns, PortError> {
        self.scoped(|github| github.failed_runs(repo, commit))
    }

    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Rerun, PortError> {
        self.scoped(|github| github.rerun_failed_jobs(repo, commit, runs))
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.scoped(|github| github.failed_logs(repo, commit))
    }

    fn main_reading(&self, repo: &str) -> MainReading {
        self.scoped(|github| github.main_reading(repo))
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Vec<RunAttempt>, PortError> {
        self.scoped(|github| github.ended_runs(repo, commit, runs))
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.scoped(|github| github.ended_failed_logs(repo, commit))
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.scoped(|github| github.base_ci(repo))
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.scoped(|github| github.open_issues(repo))
    }

    fn closed_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.scoped(|github| github.closed_issues(repo))
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<IssueComment>, PortError> {
        self.scoped(|github| github.issue_comments(repo, issue))
    }

    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<ExternalIssue, PortError> {
        self.scoped(|github| github.external_issue(as_repo, repo, number))
    }

    fn repo_comments(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
        self.scoped(|github| github.repo_comments(repo, instead_of))
    }

    fn issue_state(&self, repo: &str, issue: IssueNumber) -> Result<IssueState, PortError> {
        self.scoped(|github| github.issue_state(repo, issue))
    }

    fn issue_labels(&self, repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        self.scoped(|github| github.issue_labels(repo, issue))
    }

    fn reopen_issue(&self, repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        self.scoped(|github| github.reopen_issue(repo, issue))
    }

    fn base_runs_since(&self, repo: &str, since: Timestamp) -> Result<u32, PortError> {
        self.scoped(|github| github.base_runs_since(repo, since))
    }

    fn issues_since(&self, repo: &str, since: Option<&str>) -> Result<Vec<PolledIssue>, PortError> {
        self.scoped(|github| github.issues_since(repo, since))
    }

    fn polled_issue(&self, repo: &str, issue: IssueNumber) -> Result<PolledIssue, PortError> {
        self.scoped(|github| github.polled_issue(repo, issue))
    }

    fn create_issue(&self, issue: &NewIssue) -> Result<IssueNumber, PortError> {
        self.scoped(|github| github.create_issue(issue))
    }

    fn write_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        write: &IssueWrite,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.write_issue(repo, issue, write))
    }

    fn set_milestones_closed(
        &self,
        repo: &str,
        closed: &BTreeMap<String, bool>,
    ) -> Result<BTreeSet<String>, PortError> {
        self.scoped(|github| github.set_milestones_closed(repo, closed))
    }

    fn upsert_comment(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<CommentWrite, PortError> {
        self.scoped(|github| github.upsert_comment(repo, issue, marker, body))
    }

    fn add_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.scoped(|github| github.add_label(repo, issue, label))
    }

    fn remove_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.scoped(|github| github.remove_label(repo, issue, label))
    }

    fn base_finished_run(&self, repo: &str) -> Result<Vec<FinishedMainRun>, PortError> {
        self.scoped(|github| github.base_finished_run(repo))
    }

    fn last_finished_run(&self, repo: &str) -> Result<Option<Vec<FinishedMainRun>>, PortError> {
        self.scoped(|github| github.last_finished_run(repo))
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        run: i64,
        attempt: u32,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.scoped(|github| github.finished_run_logs(repo, commit, run, attempt))
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        self.scoped(|github| github.base_failed(repo))
    }

    fn base_head(&self, repo: &str) -> Result<Option<CommitSha>, PortError> {
        self.scoped(|github| github.base_head(repo))
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        self.scoped(|github| github.allows_auto_merge(repo))
    }

    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<PrNumber>,
    ) -> Result<Option<PrText>, PortError> {
        self.scoped(|github| github.merged_pr(repo, commit, pr))
    }

    fn active_runs(&self, repo: &str) -> Result<Vec<ActiveRun>, PortError> {
        self.scoped(|github| github.active_runs(repo))
    }

    fn cancel_run(&self, repo: &str, run: RunAttempt) -> Result<RunAttempt, PortError> {
        self.scoped(|github| github.cancel_run(repo, run))
    }

    fn rerun_run(&self, repo: &str, run: RunAttempt) -> Result<(), PortError> {
        self.scoped(|github| github.rerun_run(repo, run))
    }

    fn pending_runs(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.scoped(|github| github.pending_runs(repo, reference))
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<WorkflowRun>, PortError> {
        self.scoped(|github| github.workflow_runs(repo, workflow, branch))
    }

    fn workflow_run(&self, repo: &str, run: i64) -> Result<Option<WorkflowRun>, PortError> {
        self.scoped(|github| github.workflow_run(repo, run))
    }

    fn run_jobs(&self, repo: &str, run: RunAttempt) -> Result<Vec<RunJob>, PortError> {
        self.scoped(|github| github.run_jobs(repo, run))
    }

    fn main_state_cache(&self) -> Option<(&main_state_cache::MainStateCache, &str)> {
        self.code_host.main_state_cache()
    }

    fn base_reading(&self, repo: &str) -> Result<main_state_cache::BaseReading, PortError> {
        self.scoped(|github| github.base_reading(repo))
    }

    fn main_run_cache(&self) -> Option<&main_run_cache::MainRunCache> {
        self.code_host.main_run_cache()
    }

    fn commit_runs(&self, repo: &str, commit: &str) -> Result<Vec<CommitRun>, PortError> {
        self.scoped(|github| github.commit_runs(repo, commit))
    }

    fn open_prs(&self, repo: &str, base: &str) -> Result<Vec<OpenPull>, PortError> {
        self.scoped(|github| github.open_prs(repo, base))
    }

    fn run_artifact(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
        name: &str,
    ) -> Result<Option<ArtifactFiles>, PortError> {
        self.scoped(|github| github.run_artifact(repo, run, name))
    }

    fn post_ci_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_ci_status(repo, commit, state, description))
    }

    fn base_commits(&self, repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        self.scoped(|github| github.base_commits(repo, n))
    }

    fn base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        self.scoped(|github| github.base_commits_from(repo, commit))
    }

    fn commit_ci(&self, repo: &str, commit: &str) -> Result<CommitCi, PortError> {
        self.scoped(|github| github.commit_ci(repo, commit))
    }

    fn commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<BaseCi, PortError> {
        self.scoped(|github| github.commit_main_state(repo, commit, counted))
    }

    fn commit_check_passed(&self, repo: &str, commit: &str, name: &str) -> Result<bool, PortError> {
        self.scoped(|github| github.commit_check_passed(repo, commit, name))
    }

    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        self.scoped(|github| github.commit_passed(repo, commit, counted))
    }

    fn commit_failed(&self, repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        self.scoped(|github| github.commit_failed(repo, commit))
    }
}

/// The tests a CI job log names as failed: with the repo's
/// `failed_test_pattern` when it has one, else the libtest line. GitHub puts
/// a timestamp before each line; a pattern is matched against the line
/// without it. Colour codes (SGR, `ESC [ … m`) are removed from each line
/// first, as a runner under `CARGO_TERM_COLOR=always` puts them inside names.
pub(crate) fn log_failed_tests(pattern: Option<&FailedTestPattern>, log: &str) -> Vec<String> {
    let Some(pattern) = pattern else {
        let plain: Vec<String> = log.lines().map(without_colour).collect();
        return failed_tests(&plain.join("\n"));
    };
    let plain: Vec<String> = log
        .lines()
        .map(|line| {
            let line = without_colour(line);
            match line.split_once(' ') {
                Some((stamp, rest)) if is_log_timestamp(stamp) => rest.to_string(),
                _ => line,
            }
        })
        .collect();
    pattern.failed_tests(&plain.join("\n"))
}

/// `line` without its SGR colour sequences (`ESC [`, then digits, `;`
/// and the `:` of subparameters such as `38:2::255:0:0`, then `m`). Any other
/// `ESC [` is kept as it is.
fn without_colour(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find("\x1b[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('m') {
            Some(end)
                if after[..end]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b == b';' || b == b':') =>
            {
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str("\x1b[");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether `word` is the timestamp GitHub puts before each line of a job log
/// (`2026-12-01T10:00:01.1234567Z`).
fn is_log_timestamp(word: &str) -> bool {
    let b = word.as_bytes();
    b.len() >= 20
        && b.ends_with(b"Z")
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[..4].iter().all(u8::is_ascii_digit)
}

/// The tests a test log says failed, in the order it names them, each once.
/// Reads the libtest line `test <name> ... FAILED`, with or without the
/// timestamp prefix GitHub puts on each line of a job log.
pub(crate) fn failed_tests(log: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(start) = line.find("test ") else {
            continue;
        };
        let Some(name) = line[start + 5..].trim_end().strip_suffix(" ... FAILED") else {
            continue;
        };
        // libtest names have no space; a line that has one is not a test.
        if !name.trim().contains(' ') {
            push_name(&mut names, name);
        }
    }
    names
}

fn push_name(names: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if !name.is_empty() && !names.iter().any(|known| known == name) {
        names.push(name.to_string());
    }
}

/// A repo's `failed_test_pattern`: one regex, or a list of them, whose
/// first group is a failed test's name, as the config gives it. One is kept
/// as a string on the wire, so a worker that predates lists still reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TestPatterns {
    One(String),
    Many(Vec<String>),
}

impl TestPatterns {
    /// The regexes, in the order given.
    pub(crate) fn list(&self) -> &[String] {
        match self {
            TestPatterns::One(one) => std::slice::from_ref(one),
            TestPatterns::Many(many) => many,
        }
    }

    /// The patterns compiled, refused as [`FailedTestPattern::new`] refuses
    /// one, and refused when the list is empty.
    pub(crate) fn compile(&self) -> Result<FailedTestPattern, String> {
        FailedTestPattern::all(self.list())
    }

    /// As [`TestPatterns::compile`], with config key `key` named in an error.
    pub(crate) fn compile_for(&self, key: &str) -> Result<FailedTestPattern, String> {
        FailedTestPattern::keyed(key, self.list())
    }
}

/// A repo's `failed_test_pattern` or `running_test_pattern`: regexes whose
/// first group is a test's name, each matched against each line of a check's
/// log.
#[derive(Debug, Clone)]
pub(crate) struct FailedTestPattern(Vec<regex::Regex>);

/// The default `running_test_pattern`: libtest's line for a test still
/// running after 60 seconds.
pub(crate) const RUNNING_TEST_PATTERN: &str = r"test (\S+) has been running for over 60 seconds";

impl FailedTestPattern {
    /// The pattern, refused when it does not compile or has no group.
    #[cfg(test)]
    pub(crate) fn new(pattern: &str) -> Result<FailedTestPattern, String> {
        FailedTestPattern::for_key("failed_test_pattern", pattern)
    }

    /// The pattern of config key `key`, refused as [`FailedTestPattern::new`]
    /// refuses one, with `key` named in the error.
    pub(crate) fn for_key(key: &str, pattern: &str) -> Result<FailedTestPattern, String> {
        FailedTestPattern::keyed(key, std::slice::from_ref(&pattern.to_string()))
    }

    /// Every pattern of `patterns`, each refused as [`FailedTestPattern::new`]
    /// refuses one; an empty list is refused too.
    pub(crate) fn all(patterns: &[String]) -> Result<FailedTestPattern, String> {
        FailedTestPattern::keyed("failed_test_pattern", patterns)
    }

    fn keyed(key: &str, patterns: &[String]) -> Result<FailedTestPattern, String> {
        if patterns.is_empty() {
            return Err(format!("{key} is an empty list"));
        }
        let mut compiled = Vec::new();
        for pattern in patterns {
            let regex = regex::Regex::new(pattern).map_err(|error| format!("{key}: {error}"))?;
            if regex.captures_len() < 2 {
                return Err(format!("{key} {pattern:?} has no group"));
            }
            compiled.push(regex);
        }
        Ok(FailedTestPattern(compiled))
    }

    /// The tests `log` names as failed, in order, each once. A line is read
    /// by the first pattern that matches it.
    pub(crate) fn failed_tests(&self, log: &str) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for line in log.lines() {
            let found = self
                .0
                .iter()
                .find_map(|regex| regex.captures(line).and_then(|found| found.get(1)));
            if let Some(name) = found {
                push_name(&mut names, name.as_str());
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(head: &str, checks: Vec<Check>) -> PrSnapshot {
        PrSnapshot {
            head: CommitSha(head.to_string()),
            state: PrState::Open,
            checks,
            mergeable: Mergeable::Mergeable,
            merge_commit: None,
            behind: false,
            draft: false,
        }
    }

    fn check(state: CheckState) -> Check {
        Check {
            name: "ci".to_string(),
            state,
            run: None,
            queued: false,
            platform: None,
            conclusion: state.conclusion(),
        }
    }

    #[test]
    fn failed_tests_are_read_from_libtest_lines_once_each() {
        let log = "2026-12-01T10:00:00.0Z test store::a ... ok\n\
                   2026-12-01T10:00:00.1Z test store::b ... FAILED\n\
                   test conductor::c ... FAILED\n\
                   test result: FAILED. 1 passed; 2 failed\n\
                   test store::b ... FAILED\n";
        assert_eq!(failed_tests(log), ["store::b", "conductor::c"]);
        assert!(failed_tests("error: could not compile").is_empty());
    }

    #[test]
    fn a_pattern_for_another_runner_names_its_failed_tests() {
        // nextest's line: `        FAIL [   0.004s] crate::module::test`.
        let pattern = FailedTestPattern::new(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$").unwrap();
        let log = "        PASS [   0.003s] widgets store::a\n\
                   \x20       FAIL [   0.004s] widgets store::b\n\
                   test store::c ... FAILED\n";
        assert_eq!(pattern.failed_tests(log), ["store::b"]);
    }

    #[test]
    fn a_coloured_nextest_line_in_a_ci_log_names_the_plain_test() {
        let pattern = FailedTestPattern::new(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$").unwrap();
        // nextest under `CARGO_TERM_COLOR=always`.
        let log = "2026-12-01T10:00:00.1Z \x1b[31;1m        FAIL\x1b[0m [   0.004s] \
                   \x1b[35;1mwidgets\x1b[0m \x1b[36mstore\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1mb\x1b[0m\n";
        assert_eq!(log_failed_tests(Some(&pattern), log), ["store::b"]);
    }

    #[test]
    fn a_colon_separated_colour_in_a_ci_log_names_the_plain_test() {
        let pattern = FailedTestPattern::new(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$").unwrap();
        let log = "2026-12-01T10:00:00.1Z \x1b[1;38:2::255:0:0m        FAIL\x1b[0m [   0.004s] \
                   widgets \x1b[38:5:6mstore\x1b[0m::\x1b[38:2::255:0:0mb\x1b[0m\n";
        assert_eq!(log_failed_tests(Some(&pattern), log), ["store::b"]);
    }

    #[test]
    fn a_coloured_libtest_line_in_a_ci_log_names_the_plain_test() {
        let log = "2026-12-01T10:00:00.1Z test \x1b[36mstore::b\x1b[0m ... \x1b[31mFAILED\x1b[0m\n";
        assert_eq!(log_failed_tests(None, log), ["store::b"]);
    }

    #[test]
    fn colour_codes_are_removed_but_other_escapes_are_kept() {
        assert_eq!(without_colour("\x1b[31;1mred\x1b[0m plain"), "red plain");
        assert_eq!(without_colour("no codes here"), "no codes here");
        assert_eq!(without_colour("\x1b[2Kkept\x1b[x"), "\x1b[2Kkept\x1b[x");
    }

    #[test]
    fn a_pattern_keeps_a_test_name_with_spaces() {
        let pattern = FailedTestPattern::new(r"^FAIL (.+)$").unwrap();
        let log = "FAIL tests/test_widget.py::test_label[hello world]\nFAIL adds two numbers\n";
        assert_eq!(
            pattern.failed_tests(log),
            [
                "tests/test_widget.py::test_label[hello world]",
                "adds two numbers"
            ]
        );
    }

    /// One repo can read several runners: each line is read by the first
    /// pattern that matches it. Yard's own console check is one.
    #[test]
    fn a_list_of_patterns_reads_each_runner() {
        let patterns: TestPatterns = serde_json::from_value(serde_json::json!([
            r"^test (\S+) \.\.\. FAILED$",
            r"^app\.test\.js: FAIL (.+)$",
            r"^FAIL (headless Chrome):",
        ]))
        .unwrap();
        let log = "test store::a ... FAILED\n\
                   app.test.js: FAIL the role sheet shows a day\n\
                   \x20 expected 1\n\
                   FAIL headless Chrome: timed out waiting for the bar\n";
        assert_eq!(
            patterns.compile().unwrap().failed_tests(log),
            ["store::a", "the role sheet shows a day", "headless Chrome"]
        );
        let one: TestPatterns = serde_json::from_value(serde_json::json!("^FAIL (.+)$")).unwrap();
        assert_eq!(serde_json::to_value(&one).unwrap(), "^FAIL (.+)$");
        let empty = TestPatterns::Many(Vec::new());
        assert!(empty.compile().is_err());
        let bad = TestPatterns::Many(vec!["^ok (.+)$".to_string(), "FAIL .*".to_string()]);
        assert!(bad.compile().unwrap_err().contains("no group"));
    }

    #[test]
    fn the_default_running_pattern_names_libtests_slow_tests() {
        let pattern =
            FailedTestPattern::for_key("running_test_pattern", RUNNING_TEST_PATTERN).unwrap();
        let log = "test worker::a has been running for over 60 seconds\n\
                   test worker::b ... FAILED\n\
                   test worker::c has been running for over 60 seconds\n";
        assert_eq!(pattern.failed_tests(log), ["worker::a", "worker::c"]);
        let error = FailedTestPattern::for_key("running_test_pattern", "x").unwrap_err();
        assert!(error.starts_with("running_test_pattern"), "{error}");
    }

    #[test]
    fn a_pattern_that_does_not_compile_or_has_no_group_is_refused() {
        assert!(FailedTestPattern::new("(").is_err());
        let error = FailedTestPattern::new("FAIL .*").unwrap_err();
        assert!(error.contains("no group"), "{error}");
    }

    #[test]
    fn a_head_other_than_the_pushed_commit_means_wait() {
        let pushed = CommitSha("c2".to_string());
        let read = PrRead::judge(snapshot("c1", vec![check(CheckState::Passed)]), &pushed);
        assert_eq!(
            read,
            PrRead::Wait(PrWait::StaleHead {
                seen: CommitSha("c1".to_string()),
                pushed,
            })
        );
    }

    #[test]
    fn an_empty_check_list_means_wait() {
        let pushed = CommitSha("c1".to_string());
        let read = PrRead::judge(snapshot("c1", Vec::new()), &pushed);
        assert_eq!(
            read,
            PrRead::Wait(PrWait::NoChecks {
                mergeable: Mergeable::Mergeable
            })
        );
    }

    #[test]
    fn a_conflicting_pr_at_the_pushed_head_is_ready_with_no_checks() {
        let pushed = CommitSha("c1".to_string());
        let seen = PrSnapshot {
            mergeable: Mergeable::Conflicting,
            ..snapshot("c1", Vec::new())
        };
        assert_eq!(PrRead::judge(seen.clone(), &pushed), PrRead::Ready(seen));
        let stale = PrSnapshot {
            mergeable: Mergeable::Conflicting,
            ..snapshot("c0", Vec::new())
        };
        assert!(matches!(
            PrRead::judge(stale, &pushed),
            PrRead::Wait(PrWait::StaleHead { .. })
        ));
    }

    #[test]
    fn a_merged_or_closed_pr_is_ready_whatever_its_head_and_checks() {
        let pushed = CommitSha("c2".to_string());
        for state in [PrState::Merged, PrState::Closed] {
            for checks in [Vec::new(), vec![check(CheckState::Pending)]] {
                let seen = PrSnapshot {
                    state,
                    ..snapshot("c1", checks)
                };
                assert_eq!(PrRead::judge(seen.clone(), &pushed), PrRead::Ready(seen));
            }
        }
    }

    #[test]
    fn the_pushed_head_with_checks_is_ready_whatever_their_state() {
        let pushed = CommitSha("c1".to_string());
        let seen = snapshot("c1", vec![check(CheckState::Pending)]);
        assert_eq!(PrRead::judge(seen.clone(), &pushed), PrRead::Ready(seen));
    }
}
