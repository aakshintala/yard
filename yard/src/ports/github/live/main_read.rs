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

use super::{BaseCi, BaseRuns, Check, CheckState, GitHub, LiveGitHub, PortError, query};

impl LiveGitHub {
    /// CI on the head of the base branch: its checks, and pending while a
    /// push run on the head has not finished. That costs two more calls, made
    /// only when the checks alone read red or green.
    pub(super) fn read_base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        let checks = self.checks(repo, &self.config.base_branch)?;
        Ok(match base_state(&checks) {
            BaseCi::Pending => BaseCi::Pending,
            _ if self.base_run_unfinished(repo)? => BaseCi::Pending,
            read => read,
        })
    }

    /// Whether a workflow run of a push to the base branch, on its head, is
    /// queued, waiting or running.
    fn base_run_unfinished(&self, repo: &str) -> Result<bool, PortError> {
        let Some(head) = self.base_head(repo)? else {
            return Ok(false);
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
        Ok(runs.iter().any(|run| run.status != "completed"))
    }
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
