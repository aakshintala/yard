//! A repo's `alert_workflows` (order.md, "A failed listed workflow starts
//! the repo's role"): what the newest counting run of each says, on the read
//! `release` makes. A red run alerts once per attempt and holds nothing; a
//! later one that passes closes the workflow's alerts. Edit it for which
//! runs alert or close; writing the alert is `store::workflow_alerts`'s.

use super::Dispatcher;
use super::release::{Counting, Decided, detail, failed_jobs};
use crate::conductor::ConductorError;
use crate::config::AlertWorkflow;
use crate::ports::github::RunAttempt;
use crate::service::hold::RedRun;

impl Dispatcher {
    /// Read `entry`'s runs on `branch` of `repo` and alert or close by the
    /// one that decides.
    pub(super) fn read_workflow(
        &mut self,
        repo: &str,
        branch: &str,
        entry: &AlertWorkflow,
        listed: &mut Vec<RunAttempt>,
    ) -> Result<(), ConductorError> {
        let workflow = &entry.workflow;
        let runs = self.list_runs(repo, workflow, branch, listed)?;
        let counting = Counting {
            events: &entry.events,
            jobs: &entry.jobs,
            red_needs_jobs: false,
        };
        let decided = counting.decide(branch, &runs, |run| self.jobs_of(repo, run))?;
        match decided {
            None => {}
            Some(Decided { run, red: false }) => {
                self.store
                    .workflow_passed(repo, workflow, run.id, run.created_at)?;
            }
            Some(Decided { run, red: true }) => {
                let failed = failed_jobs(&self.jobs_of(repo, &run)?);
                let text = detail(&RedRun {
                    run: run.id,
                    url: run.url,
                    failed,
                    since: self.clock.now(),
                });
                self.store.workflow_failed(
                    repo,
                    workflow,
                    (run.id, run.attempt),
                    run.created_at,
                    &text,
                )?;
            }
        }
        Ok(())
    }

    /// Close the alerts of a workflow the config no longer lists.
    pub(super) fn close_unlisted_workflows(&self) {
        let listed = |repo: &str, workflow: &str| {
            self.config.repos.get(repo).is_some_and(|settings| {
                !settings.access_only
                    && settings
                        .alert_workflows
                        .iter()
                        .any(|entry| entry.workflow == workflow)
            })
        };
        if let Err(error) = self.store.close_unlisted_workflow_alerts(listed) {
            eprintln!("yardd: closing alerts of unlisted workflows: {error}");
        }
    }
}
