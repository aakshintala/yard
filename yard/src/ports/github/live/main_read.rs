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

use super::{
    BaseCi, BaseRun, BaseRuns, Check, CheckState, CommitSha, GitHub, LiveGitHub, PortError, query,
};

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
        let branch = &self.config.base_branch;
        let runs = self.every_page(
            repo,
            "/repos/{owner}/{repo}/actions/runs",
            &format!(
                "/repos/{repo}/actions/runs?{}",
                query(&[("branch", branch), ("event", "push"), ("head_sha", &head.0)])
            ),
            &format!("list the push runs on {branch} at {}", head.0),
            |runs: BaseRuns| runs.workflow_runs,
        )?;
        Ok(Some((head, runs)))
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
