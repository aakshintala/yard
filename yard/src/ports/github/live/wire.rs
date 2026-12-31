//! The shapes GitHub's answers are read into, and what they mean.

use super::*;

/// An issue as GitHub's list and single-issue reads give it.
#[derive(Deserialize)]
pub(super) struct ListedIssue {
    pub(super) number: i64,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) labels: Vec<ListedName>,
    pub(super) milestone: Option<ListedMilestone>,
    pub(super) user: Option<ListedLogin>,
    pub(super) closed_by: Option<ListedLogin>,
    pub(super) pull_request: Option<Value>,
    #[serde(default)]
    pub(super) state: String,
    #[serde(default)]
    pub(super) updated_at: String,
}

#[derive(Deserialize)]
pub(super) struct ListedLogin {
    pub(super) login: String,
}

/// A comment as a listing gives it.
#[derive(Deserialize)]
pub(super) struct ListedComment {
    #[serde(default)]
    pub(super) id: u64,
    body: Option<String>,
    user: Option<ListedLogin>,
    pub(super) html_url: String,
    /// The issue or pull request it is on; its last part is the number.
    #[serde(default)]
    pub(super) issue_url: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    pub(super) updated_at: String,
}

impl ListedComment {
    pub(super) fn comment(self) -> IssueComment {
        IssueComment {
            author: self.user.map(|user| user.login).unwrap_or_default(),
            body: self.body.unwrap_or_default(),
            url: self.html_url,
            // A time that does not read is read as the newest there is: the
            // comment is taken as posted after anything it is compared with.
            created_at: crate::store::parse_stamp(&self.created_at).unwrap_or(Timestamp(i64::MAX)),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ListedName {
    pub(super) name: String,
}

#[derive(Deserialize)]
pub(super) struct ListedMilestone {
    pub(super) title: String,
}

impl ListedIssue {
    pub(super) fn polled(self) -> PolledIssue {
        PolledIssue {
            issue: Issue {
                number: IssueNumber(self.number),
                title: self.title,
                body: self.body.unwrap_or_default(),
                labels: self.labels.into_iter().map(|label| label.name).collect(),
                milestone: self.milestone.map(|milestone| milestone.title),
                author: self.user.map(|user| user.login).unwrap_or_default(),
            },
            state: match self.state.as_str() {
                "closed" => IssueState::Closed,
                _ => IssueState::Open,
            },
            closed_by: self.closed_by.map(|user| user.login),
            updated_at: self.updated_at,
        }
    }
}

/// GitHub stops a workflow run after 35 days.
pub(super) const LONGEST_RUN_MS: i64 = 35 * 24 * 60 * 60 * 1_000;

#[derive(Deserialize)]
pub(super) struct BaseRun {
    pub(super) head_sha: String,
    /// The workflow's name.
    #[serde(default)]
    pub(super) name: String,
    pub(super) status: String,
    pub(super) conclusion: Option<String>,
    #[serde(default)]
    pub(super) updated_at: String,
}

#[derive(Deserialize)]
pub(super) struct BaseRuns {
    pub(super) workflow_runs: Vec<BaseRun>,
}

/// How many different commits have a run that finished `success` or
/// `failure` at or after `since`. A run whose time does not read is left
/// out.
pub(super) fn commits_finished_since(runs: &[BaseRun], since: Timestamp) -> u32 {
    let commits: std::collections::BTreeSet<&str> = runs
        .iter()
        .filter(|run| {
            run.status == "completed"
                && matches!(run.conclusion.as_deref(), Some("success" | "failure"))
                && crate::store::parse_stamp(&run.updated_at).is_some_and(|at| at >= since)
        })
        .map(|run| run.head_sha.as_str())
        .collect();
    u32::try_from(commits.len()).unwrap_or(u32::MAX)
}

pub(super) fn query(pairs: &[(&str, &str)]) -> String {
    let pairs: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    pairs.join("&")
}

pub(super) fn header<T: std::str::FromStr>(
    response: &Response<ureq::Body>,
    name: &str,
) -> Option<T> {
    response
        .headers()
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The PR's mergeable state from REST's `mergeable` (`null` while GitHub
/// computes it) and `mergeable_state`, where `dirty` also means a conflict.
pub(super) fn mergeable(mergeable: Option<bool>, state: Option<&str>) -> Mergeable {
    match (mergeable, state) {
        (Some(false), _) | (_, Some("dirty")) => Mergeable::Conflicting,
        (Some(true), _) => Mergeable::Mergeable,
        (None, _) => Mergeable::Unknown,
    }
}

#[derive(Deserialize)]
pub(super) struct Pull {
    pub(super) number: i64,
    pub(super) state: String,
    pub(super) merged_at: Option<String>,
    /// Set once GitHub has merged the PR (and, before that, to a test
    /// merge commit, which is not read).
    #[serde(default)]
    pub(super) merge_commit_sha: Option<String>,
    #[serde(default)]
    pub(super) created_at: Option<String>,
    pub(super) head: Head,
    /// `null` while GitHub is still computing it.
    #[serde(default)]
    pub(super) mergeable: Option<bool>,
    /// `behind` when the branch lacks commits on its base; absent or another
    /// word otherwise.
    #[serde(default)]
    pub(super) mergeable_state: Option<String>,
    /// Whether the PR is a draft.
    #[serde(default)]
    pub(super) draft: bool,
    /// The id GraphQL names the PR by.
    #[serde(default)]
    pub(super) node_id: String,
}

#[derive(Deserialize)]
pub(super) struct Head {
    pub(super) sha: String,
}

/// GitHub's page size limit; a shorter page is the last one.
pub(super) const PAGE: usize = 100;

/// The last page GitHub gives of the repo-wide list of issue comments; it
/// answers 422 for the next.
pub(super) const LAST_COMMENTS_PAGE: usize = 300;

#[derive(Deserialize)]
pub(super) struct CheckRuns {
    pub(super) check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
pub(super) struct CheckRun {
    pub(super) id: i64,
    pub(super) name: String,
    pub(super) status: String,
    pub(super) conclusion: Option<String>,
    pub(super) details_url: Option<String>,
    pub(super) app: Option<CheckApp>,
    pub(super) check_suite: Option<CheckSuite>,
}

#[derive(Deserialize)]
pub(super) struct CheckSuite {
    pub(super) id: i64,
}

#[derive(Deserialize)]
pub(super) struct CheckApp {
    pub(super) slug: String,
}

/// The slug of the App GitHub Actions check runs belong to.
pub(super) const ACTIONS: &str = "github-actions";

#[derive(Deserialize)]
pub(super) struct Job {
    pub(super) id: i64,
    #[serde(default)]
    pub(super) name: String,
    pub(super) status: String,
    pub(super) conclusion: Option<String>,
    #[serde(default)]
    pub(super) started_at: Option<String>,
    #[serde(default)]
    pub(super) completed_at: Option<String>,
}

/// One Actions run on a commit, at its latest attempt.
#[derive(Deserialize)]
pub(super) struct CiRun {
    pub(super) id: i64,
    /// The workflow's name.
    #[serde(default)]
    pub(super) name: String,
    pub(super) run_attempt: u32,
    pub(super) status: String,
    pub(super) conclusion: Option<String>,
}

/// The one definition of finished for a check run, an Actions run and a job:
/// `completed`, or carrying a conclusion whatever its status says. GitHub
/// sometimes reports a finished job `in_progress` with a conclusion.
pub(super) fn finished(status: &str, conclusion: Option<&str>) -> bool {
    status == "completed" || conclusion.is_some()
}

/// The one definition of failed for a check run, an Actions run and a job:
/// [`finished`], with any conclusion but success, neutral or skipped. So
/// `timed_out`, `cancelled` and `startup_failure` are failures.
pub(super) fn failed_conclusion(status: &str, conclusion: Option<&str>) -> bool {
    finished(status, conclusion) && !matches!(conclusion, Some("success" | "neutral" | "skipped"))
}

impl Job {
    /// Whether this job failed. A job whose run has finished has finished
    /// too, whatever its own status says.
    pub(super) fn failed(&self, run_finished: bool) -> bool {
        let status = if run_finished {
            "completed"
        } else {
            self.status.as_str()
        };
        failed_conclusion(status, self.conclusion.as_deref())
    }
}

#[derive(Deserialize)]
pub(super) struct CombinedStatus {
    pub(super) statuses: Vec<Status>,
}

#[derive(Deserialize)]
pub(super) struct Status {
    pub(super) context: String,
    pub(super) state: String,
}

impl CheckRun {
    /// Not started: GitHub's `queued`, `waiting`, `pending` and `requested`.
    pub(super) fn queued(&self) -> bool {
        matches!(
            self.status.as_str(),
            "queued" | "waiting" | "pending" | "requested"
        )
    }

    pub(super) fn state(&self) -> CheckState {
        if failed_conclusion(&self.status, self.conclusion.as_deref()) {
            CheckState::Failed
        } else if finished(&self.status, self.conclusion.as_deref()) {
            CheckState::Passed
        } else {
            CheckState::Pending
        }
    }
}

impl Status {
    pub(super) fn state(&self) -> CheckState {
        match self.state.as_str() {
            "success" => CheckState::Passed,
            "pending" => CheckState::Pending,
            _ => CheckState::Failed,
        }
    }
}
