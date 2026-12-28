//! The runs a red main's fix may cancel to free a runner, and the cancel and
//! the requeue (ci-throughput.md, section 6).

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;

use super::{App, LiveGitHub, PortError, failed, query};
use crate::ports::github::{ActiveRun, RunAttempt};

/// How many of a workflow's last successful runs its median is taken over.
const MEDIAN_OF: usize = 20;

/// What a failed cancel's message starts with when the cancel was accepted
/// but its attempt was not read back.
const CANCEL_UNCONFIRMED: &str = "cancel unconfirmed";

#[derive(Deserialize)]
struct Listed {
    id: i64,
    #[serde(default)]
    run_attempt: Option<u32>,
    #[serde(default)]
    head_branch: Option<String>,
    workflow_id: i64,
    #[serde(default)]
    run_started_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Listed>,
}

/// The seconds from `from` to `to`, both GitHub's stamps.
fn secs(from: Option<&str>, to: Option<&str>) -> Option<u64> {
    let from = crate::store::parse_stamp(from?)?;
    let to = crate::store::parse_stamp(to?)?;
    u64::try_from(to.0 - from.0).ok().map(|ms| ms / 1000)
}

impl LiveGitHub {
    /// The repo's runs in progress, each with its workflow's median time:
    /// one call for the runs and one for each workflow among them.
    pub(super) fn in_progress_runs(&self, repo: &str) -> Result<Vec<ActiveRun>, PortError> {
        let what = "list the runs in progress";
        let runs: Runs = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/runs",
                &format!(
                    "/repos/{repo}/actions/runs?{}",
                    query(&[("status", "in_progress"), ("per_page", "100")])
                ),
                None,
            )?
            .expect_ok(what)?
            .json(what)?;
        let mut medians: HashMap<i64, Option<u64>> = HashMap::new();
        let mut active = Vec::new();
        for run in runs.workflow_runs {
            let Some(started_at) = run
                .run_started_at
                .as_deref()
                .and_then(crate::store::parse_stamp)
            else {
                continue;
            };
            let median_secs = match medians.get(&run.workflow_id) {
                Some(median) => *median,
                None => {
                    let median = self.workflow_median(repo, run.workflow_id)?;
                    medians.insert(run.workflow_id, median);
                    median
                }
            };
            active.push(ActiveRun {
                run: RunAttempt {
                    run: run.id,
                    attempt: run.run_attempt.unwrap_or(1),
                },
                branch: run.head_branch.unwrap_or_default(),
                started_at,
                median_secs,
            });
        }
        Ok(active)
    }

    /// The median time of the workflow's last successful runs, from start
    /// to last update; `None` with none.
    fn workflow_median(&self, repo: &str, workflow: i64) -> Result<Option<u64>, PortError> {
        let what = format!("list the finished runs of workflow {workflow}");
        let runs: Runs = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/workflows/{workflow_id}/runs",
                &format!(
                    "/repos/{repo}/actions/workflows/{workflow}/runs?{}",
                    query(&[("status", "success"), ("per_page", &MEDIAN_OF.to_string())])
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        let mut times: Vec<u64> = runs
            .workflow_runs
            .iter()
            .filter_map(|run| secs(run.run_started_at.as_deref(), run.updated_at.as_deref()))
            .collect();
        times.sort_unstable();
        Ok(times.get(times.len() / 2).copied())
    }

    /// Cancel `run` by its id, which GitHub does for whichever attempt is
    /// current and cannot be pinned to one: post the cancel, then read the
    /// run back, up to three times, and answer the attempt it reports now.
    /// A run whose attempt cannot be read is a [`PortError::Failed`] that starts with [`CANCEL_UNCONFIRMED`]:
    /// the cancel is done, but the listed attempt is not known to be it.
    pub(super) fn cancel_current_attempt(
        &self,
        repo: &str,
        run: RunAttempt,
    ) -> Result<RunAttempt, PortError> {
        self.act_on_run(repo, run, "cancel")?;
        let id = run.run;
        let what = format!("read CI run {id}");
        let mut last = String::new();
        for _ in 0..3 {
            let read = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    "/repos/{owner}/{repo}/actions/runs/{run_id}",
                    &format!("/repos/{repo}/actions/runs/{id}"),
                    None,
                )
                .and_then(|answer| answer.expect_ok(&what))
                .and_then(|answer| answer.json::<Listed>(&what));
            match read {
                Ok(Listed {
                    run_attempt: Some(attempt),
                    ..
                }) => return Ok(RunAttempt { run: id, attempt }),
                Ok(_) => last = "the run has no attempt".to_string(),
                Err(error) => last = error.to_string(),
            }
        }
        Err(PortError::Failed {
            port: "github",
            message: format!(
                "{CANCEL_UNCONFIRMED}: run {id} was cancelled, its attempt not read: {last}"
            ),
        })
    }

    /// POST `action` (`cancel`, `rerun`) on `run`.
    pub(super) fn act_on_run(
        &self,
        repo: &str,
        run: RunAttempt,
        action: &'static str,
    ) -> Result<(), PortError> {
        let route = match action {
            "cancel" => "/repos/{owner}/{repo}/actions/runs/{run_id}/cancel",
            "rerun" => "/repos/{owner}/{repo}/actions/runs/{run_id}/rerun",
            _ => return Err(failed(format!("no run action {action}"))),
        };
        let id = run.run;
        let answer = self.call(
            App::Agents,
            repo,
            "POST",
            route,
            &format!("/repos/{repo}/actions/runs/{id}/{action}"),
            Some(&json!({})),
        )?;
        if action == "cancel" && (400..500).contains(&answer.status) {
            return Err(crate::ports::github::cancel_refused(&format!(
                "GitHub answered {}: {}",
                answer.status,
                answer.message()
            )));
        }
        answer.expect_ok(&format!("{action} CI run {id}"))?;
        Ok(())
    }
}
