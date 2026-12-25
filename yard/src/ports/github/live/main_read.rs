//! CI on the head of the base branch, which decides whether main is red
//! (repos.md section 4, order.md section 4).
//!
//! A push to main may start its workflow run late. Under yard's own light-gate
//! trial, main's runs go back to back: a push's run waits until the run
//! before it ends, and until then its jobs, and so their check runs, do not
//! exist. The head then lists only the checks of the other workflows, which
//! may all have passed already (t-717: on 12-13 main read green this way while
//! the run of nearly every commit failed). So a push run on the head that has
//! not finished keeps main pending, as a check still running does: main is
//! read from the head's push runs once all of them have finished.
//!
//! `yard deploy pick` reads any commit of main the same way (worker.md,
//! section 9a), so the red-main hold and a deploy agree on what green is.

use serde::Deserialize;

use super::{
    App, BaseCi, BaseRun, BaseRuns, Check, CheckState, CommitSha, GitHub, LiveGitHub, PAGE,
    PortError, query,
};
use crate::ports::github::{CommitCi, FinishedMainRun};

/// The workflow that is yard's full suite (`.github/workflows/yard.yml`):
/// a commit is deployable only with a push run of it, whatever the other
/// workflows (the app's) say.
const FULL_WORKFLOW: &str = "yard";

impl LiveGitHub {
    /// CI on the head of the base branch, read on one commit: pending while
    /// no push run on the head is listed or one has not finished, else its
    /// checks. The head is resolved first and the runs read before the
    /// checks, so a run that ends between the two reads is seen in the
    /// checks. A listed failure still reads red with no run listed yet.
    pub(super) fn read_base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        let Some((head, runs)) = self.base_runs(repo)? else {
            return Ok(BaseCi::Pending);
        };
        let checks = self.checks(repo, &head.0)?;
        Ok(match base_state(&checks) {
            BaseCi::Green if runs.is_empty() => BaseCi::Pending,
            _ if unfinished(&runs) => BaseCi::Pending,
            read => read,
        })
    }

    /// Read the newest completed, non-cancelled push run for each workflow
    /// among the most recent 10 pages, independently of the head's state.
    /// Also retain failures without a known run from the finished head.
    pub(super) fn read_base_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<FinishedMainRun>, PortError> {
        #[derive(Deserialize)]
        struct ListedRun {
            id: i64,
            workflow_id: i64,
            head_sha: String,
            status: String,
            conclusion: Option<String>,
        }
        #[derive(Deserialize)]
        struct ListedRuns {
            workflow_runs: Vec<ListedRun>,
        }
        let branch = &self.config.base_branch;
        let mut selected = Vec::new();
        let mut workflows = std::collections::HashSet::new();
        for page in 1..=10 {
            let path = format!(
                "/repos/{repo}/actions/runs?{}",
                query(&[
                    ("branch", branch),
                    ("event", "push"),
                    ("per_page", &PAGE.to_string()),
                    ("page", &page.to_string())
                ])
            );
            let runs: ListedRuns = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    "/repos/{owner}/{repo}/actions/runs",
                    &path,
                    None,
                )?
                .expect_ok("list push runs")?
                .json("list push runs")?;
            let last = runs.workflow_runs.len() < PAGE;
            for run in runs.workflow_runs {
                if run.status == "completed"
                    && run.conclusion.as_deref().is_some_and(|c| c != "cancelled")
                    && workflows.insert(run.workflow_id)
                {
                    selected.push(run);
                }
            }
            if last {
                break;
            }
        }
        let mut finished = Vec::new();
        for run in selected {
            let failed = self
                .checks(repo, &run.head_sha)?
                .into_iter()
                .filter(|check| {
                    check.state == CheckState::Failed && check.run.is_some_and(|r| r.run == run.id)
                })
                .collect();
            finished.push(FinishedMainRun {
                commit: CommitSha(run.head_sha),
                run: Some(run.id),
                failed,
            });
        }
        // Preserve the head-based read for statuses, other Apps' checks,
        // and Actions jobs whose run lookup is unavailable. They cannot be
        // assigned to a workflow, and need not have any Actions runs at all.
        if let Some((head, runs)) = self.base_runs(repo)?
            && !unfinished(&runs)
        {
            let failed: Vec<_> = self
                .checks(repo, &head.0)?
                .into_iter()
                .filter(|check| check.state == CheckState::Failed && check.run.is_none())
                .collect();
            if !failed.is_empty() {
                finished.push(FinishedMainRun {
                    commit: head,
                    run: None,
                    failed,
                });
            }
        }
        Ok(finished)
    }

    /// The failed checks on the head of the base branch: none while a push
    /// run on it has not finished, as its checks are not main's state yet and
    /// the dispatcher would read them as the whole of it.
    pub(super) fn read_base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        let Some((head, runs)) = self.base_runs(repo)? else {
            return Ok(Vec::new());
        };
        if unfinished(&runs) {
            return Ok(Vec::new());
        }
        let checks = self.checks(repo, &head.0)?;
        Ok(checks
            .into_iter()
            .filter(|check| check.state == CheckState::Failed)
            .collect())
    }

    /// The base branch's head and the push runs on it.
    fn base_runs(&self, repo: &str) -> Result<Option<(CommitSha, Vec<BaseRun>)>, PortError> {
        let Some(head) = self.base_head(repo)? else {
            return Ok(None);
        };
        let runs = self.push_runs(repo, &head.0)?;
        Ok(Some((head, runs)))
    }

    /// CI on one commit of the base branch (`yard deploy pick`): its push
    /// runs first, as the read of the head does, and its checks only once
    /// every run completed `success`, the full suite's among them. A run in
    /// any other state names it.
    pub(super) fn read_commit_ci(&self, repo: &str, commit: &str) -> Result<CommitCi, PortError> {
        let runs = self.push_runs(repo, commit)?;
        // The full suite's own run must be there: another workflow's
        // passing run and checks do not make the commit green while it is
        // not yet created.
        if !runs.iter().any(|run| run.name == FULL_WORKFLOW) {
            return Ok(CommitCi::Missing);
        }
        if let Some(run) = runs.iter().find(|run| run.status != "completed") {
            return Ok(CommitCi::Running(run.status.clone()));
        }
        if let Some(run) = runs
            .iter()
            .find(|run| run.conclusion.as_deref() != Some("success"))
        {
            let ended = run.conclusion.as_deref().unwrap_or("with no conclusion");
            return Ok(CommitCi::Ended(ended.to_string()));
        }
        let checks = self.checks(repo, commit)?;
        Ok(match base_state(&checks) {
            BaseCi::Green => CommitCi::Green,
            BaseCi::Pending => CommitCi::Running("pending".to_string()),
            BaseCi::Red => {
                let failed: Vec<&str> = checks
                    .iter()
                    .filter(|check| check.state == CheckState::Failed)
                    .map(|check| check.name.as_str())
                    .collect();
                CommitCi::Ended(format!("failure ({})", failed.join(", ")))
            }
        })
    }

    /// Main's colour at one commit by the checks that count (`counted`; all
    /// when empty): pending while no push run is listed or one has not
    /// finished, else read from its counted checks only. A failed workflow
    /// or check outside them does not make the commit red.
    pub(super) fn read_commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<BaseCi, PortError> {
        Ok(base_state(&self.counted_checks(repo, commit, counted)?))
    }

    /// Whether main passed at one commit: green as
    /// [`Self::read_commit_main_state`] reads it, with every check of
    /// `counted` there. Workflows of one push start apart, so the checks
    /// listed may be those of the first alone.
    pub(super) fn read_commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        let checks = self.counted_checks(repo, commit, counted)?;
        let there = |name: &String| checks.iter().any(|check| check.name == *name);
        Ok(base_state(&checks) == BaseCi::Green && counted.iter().all(there))
    }

    /// The checks of `counted` (all when empty) listed on one commit of the
    /// base branch: none while no push run is listed or one has not finished.
    fn counted_checks(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<Vec<Check>, PortError> {
        let runs = self.push_runs(repo, commit)?;
        if runs.is_empty() || unfinished(&runs) {
            return Ok(Vec::new());
        }
        let mut checks = self.checks(repo, commit)?;
        checks.retain(|check| counted.is_empty() || counted.contains(&check.name));
        Ok(checks)
    }

    /// The checks that failed on `commit`, each once.
    pub(super) fn read_commit_failed(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<Check>, PortError> {
        let mut failed: Vec<Check> = Vec::new();
        for check in self.checks(repo, commit)? {
            if check.state == CheckState::Failed && !failed.iter().any(|c| c.name == check.name) {
                failed.push(check);
            }
        }
        Ok(failed)
    }

    /// The newest `n` commits of the base branch, newest first.
    pub(super) fn read_base_commits(
        &self,
        repo: &str,
        n: usize,
    ) -> Result<Vec<CommitSha>, PortError> {
        #[derive(Deserialize)]
        struct Listed {
            sha: String,
        }
        let branch = &self.config.base_branch;
        let what = format!("list the newest {n} commits of {branch}");
        let listed: Vec<Listed> = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/commits",
                &format!(
                    "/repos/{repo}/commits?{}",
                    query(&[("sha", branch), ("per_page", &n.to_string())])
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(listed
            .into_iter()
            .take(n)
            .map(|c| CommitSha(c.sha))
            .collect())
    }

    /// `commit` and every commit of the base branch after it, newest first,
    /// from GitHub's comparison of the two: `None` when the head does not
    /// descend from it. The head is read first, so every page is of one
    /// history though main moves.
    pub(super) fn read_base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        #[derive(Deserialize)]
        struct Listed {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Comparison {
            status: String,
            base_commit: Listed,
            commits: Vec<Listed>,
        }
        let Some(head) = self.base_head(repo)? else {
            return Ok(None);
        };
        let what = format!("compare {commit} with {head}");
        // GitHub lists them oldest first.
        let mut commits = Vec::new();
        for page in 1.. {
            let paging = query(&[("per_page", &PAGE.to_string()), ("page", &page.to_string())]);
            let answer = self.call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/compare/{basehead}",
                &format!("/repos/{repo}/compare/{commit}...{head}?{paging}"),
                None,
            )?;
            // No such commit, or no history in common.
            if answer.status == 404 {
                return Ok(None);
            }
            let read: Comparison = answer.expect_ok(&what)?.json(&what)?;
            if !matches!(read.status.as_str(), "ahead" | "identical") {
                return Ok(None);
            }
            if page == 1 {
                commits.push(CommitSha(read.base_commit.sha));
            }
            let last = read.commits.len() < PAGE;
            commits.extend(read.commits.into_iter().map(|listed| CommitSha(listed.sha)));
            if last {
                break;
            }
        }
        commits.reverse();
        Ok(Some(commits))
    }

    /// The push runs on the base branch at `commit`.
    fn push_runs(&self, repo: &str, commit: &str) -> Result<Vec<BaseRun>, PortError> {
        let branch = &self.config.base_branch;
        self.every_page(
            repo,
            "/repos/{owner}/{repo}/actions/runs",
            &format!(
                "/repos/{repo}/actions/runs?{}",
                query(&[("branch", branch), ("event", "push"), ("head_sha", commit)])
            ),
            &format!("list the push runs on {branch} at {commit}"),
            |runs: BaseRuns| runs.workflow_runs,
        )
    }
}

/// Whether a run is queued, waiting or running.
fn unfinished(runs: &[BaseRun]) -> bool {
    runs.iter().any(|run| run.status != "completed")
}

/// Green when every check passed, red when all have finished and one
/// failed, pending while any is still running or there are none.
fn base_state(checks: &[Check]) -> BaseCi {
    let states = || checks.iter().map(|check| check.state);
    if checks.is_empty() || states().any(|s| s == CheckState::Pending) {
        BaseCi::Pending
    } else if states().any(|s| s == CheckState::Failed) {
        BaseCi::Red
    } else {
        BaseCi::Green
    }
}
