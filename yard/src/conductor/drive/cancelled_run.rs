//! A pull request run that ended `cancelled` with no newer run coming, such as
//! a job past its time limit, has its failed and cancelled jobs rerun once;
//! cancelled again, the ticket parks (`docs/design/pipeline.md`, "A cancelled
//! run"). Edit it for that rule alone: the cancels yard makes for a red main's
//! fix are `fix_cancel`'s.

use super::*;
use crate::conductor::CI_CANCELLED_RERUN;
use crate::ports::github::CommitRun;

impl Conductor<'_> {
    /// Ask once for each cancelled run on the pushed head of `ticket`'s PR,
    /// which is waiting on CI at `step`. The park when a rerun was cancelled
    /// too. `pr` shows another head, or none: nothing is asked.
    pub(super) fn rerun_cancelled(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
        step: Step,
    ) -> Result<Option<ParkReport>, ConductorError> {
        let (Some(head), Some(PrRead::Ready(snapshot))) = (&facts.pushed, pr) else {
            return Ok(None);
        };
        if snapshot.state != PrState::Open || snapshot.head != *head {
            return Ok(None);
        }
        let github = self.code_host.for_ticket(ticket.id);
        let mut newest: Vec<CommitRun> = Vec::new();
        for run in github.commit_runs(&ticket.repo, &head.0)? {
            if run.event != "pull_request" {
                continue;
            }
            match newest.iter_mut().find(|r| r.workflow == run.workflow) {
                Some(kept) if kept.run.run < run.run.run => *kept = run,
                Some(_) => {}
                None => newest.push(run),
            }
        }
        let mut again = Vec::new();
        for listed in newest {
            let cancelled =
                listed.status == "completed" && listed.conclusion.as_deref() == Some("cancelled");
            let ours = (facts.cancelled_runs.iter())
                .any(|c| c.hides(listed.run, listed.conclusion.as_deref()));
            if !cancelled || ours {
                continue;
            }
            let asked = (facts.cancelled_reruns.iter()).find(|run| run.run == listed.run.run);
            match asked {
                // The one rerun ran, and was cancelled too.
                Some(asked) if listed.run.attempt > asked.attempt => {
                    let jobs: Vec<String> = github
                        .run_jobs(&ticket.repo, listed.run)?
                        .into_iter()
                        .filter(|job| {
                            matches!(
                                job.conclusion.as_deref(),
                                Some("cancelled" | "failure" | "timed_out")
                            )
                        })
                        .map(|job| job.name)
                        .collect();
                    again.push(format!(
                        "CI run {} ({}) was cancelled again after its one rerun; jobs: {}",
                        listed.run.run,
                        listed.workflow,
                        jobs.join(", ")
                    ));
                    continue;
                }
                Some(_) => {}
                // Recorded before the request, which is not idempotent.
                None => {
                    let payload = serde_json::json!(listed.run);
                    self.store
                        .append_held(self.held(ticket.id), CI_CANCELLED_RERUN, &payload)?;
                }
            }
            // A request refused or lost leaves the run on the recorded
            // attempt, so the next pass asks again; one taken is not repeated,
            // since the port asks nothing of a run past that attempt.
            let answer = github.rerun_failed_jobs(&ticket.repo, head, &[listed.run]);
            if let Some(cache) = github.main_run_cache() {
                cache.forget(&ticket.repo, &head.0);
            }
            if let Rerun::Refused(reason) = answer? {
                eprintln!(
                    "{}: rerun of cancelled run {} refused: {reason}",
                    ticket.id, listed.run.run
                );
            }
        }
        Ok((!again.is_empty()).then(|| ParkReport {
            step,
            reason: ParkReason::CiFailed,
            seen: again.join("\n"),
            logs: Vec::new(),
        }))
    }
}
