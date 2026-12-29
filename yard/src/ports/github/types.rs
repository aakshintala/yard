//! GitHub request and response types and their helpers.
//! Edit this module when the data exchanged with GitHub changes.

use serde::{Deserialize, Serialize};

use super::PortError;
use crate::types::{CommitSha, IssueNumber, PrNumber, Timestamp};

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

/// The most runs of a release workflow [`GitHub::workflow_runs`](super::GitHub::workflow_runs) lists, and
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

/// One published release, as [`GitHub::releases`](super::GitHub::releases)
/// lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// The commit the tag points at now.
    pub sha: String,
    pub prerelease: bool,
    pub published_at: Option<Timestamp>,
}

/// One run of a named workflow, at its newest attempt, as
/// [`GitHub::workflow_runs`](super::GitHub::workflow_runs) lists it (order.md, Amendment 2026-12-09).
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

/// A run of the repo's PRs in progress, as [`GitHub::active_runs`](super::GitHub::active_runs) lists it:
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

/// One Actions run a commit started, as [`GitHub::commit_runs`](super::GitHub::commit_runs) lists it:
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

/// One open PR against a base branch, as [`GitHub::open_prs`](super::GitHub::open_prs) lists it.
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

/// The files of one artifact, by name, as [`GitHub::run_artifact`](super::GitHub::run_artifact) reads
/// them: only the text files a verdict reads.
pub(crate) type ArtifactFiles = std::collections::BTreeMap<String, String>;

/// One job of one attempt of a run, as [`GitHub::run_jobs`](super::GitHub::run_jobs) lists it.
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

/// [`GitHub::external_issue`](super::GitHub::external_issue)'s answer.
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

/// What [`GitHub::upsert_comment`](super::GitHub::upsert_comment) did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentWrite {
    Posted,
    Edited,
    /// The comment was there with the same text.
    Unchanged,
}

/// A pull request's title and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrText {
    pub(crate) title: String,
    pub(crate) body: String,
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
