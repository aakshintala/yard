//! Closing a requested close whose repo the config no longer names (t-1776,
//! D-1776-1). Its unfinished jobs are stopped on the hosts they were placed
//! on and recorded stopped, or ended lost when the host has left `[hosts]`;
//! the ticket closes once none is unfinished, and a stop that did not get
//! through leaves it open for the next tick. No git or GitHub call is made:
//! the worktree, branch, PR and issue are left as they are.
//!
//! Edit it for: how a ticket without its repo's table closes. A pass of a
//! ticket whose repo is configured is `passes.rs`.

use serde_json::json;

use super::Dispatcher;
use super::passes::stop_jobs;
use crate::ports::job_runner::Usage;
use crate::store::StoreError;
use crate::types::TicketId;

impl Dispatcher {
    /// Close each ticket with a close requested whose repo is not in the
    /// config, as far as this tick can. A pass of one still at work in yardd
    /// ends first, so nothing closes beside it (D-1776-1, 4).
    pub(super) fn close_without_repos(&self) {
        let closing = match self.store.close_requested() {
            Ok(closing) => closing,
            Err(error) => {
                eprintln!("yardd: reading the requested closes: {error}");
                return;
            }
        };
        for id in closing {
            let ticket = match self.store.ticket(id) {
                Ok(ticket) => ticket,
                Err(error) => {
                    eprintln!("yardd: reading {id}: {error}");
                    continue;
                }
            };
            if self
                .config
                .repos
                .get(&ticket.repo)
                .is_some_and(|repo| !repo.access_only)
            {
                continue;
            }
            let running = self.shared.lock().running.contains(&id);
            if running {
                continue;
            }
            if let Err(error) = self.close_unconfigured(id) {
                eprintln!(
                    "yardd: closing {id}, whose repo {} is not in the config: {error}",
                    ticket.repo
                );
            }
        }
    }

    /// One pass of the close of `id`: stop or lose each unfinished job, then
    /// close it if none is left unfinished.
    fn close_unconfigured(&self, id: TicketId) -> Result<(), StoreError> {
        let closer = self
            .store
            .events(id)?
            .iter()
            .rev()
            .find(|row| row.name == "close.requested")
            .and_then(|row| row.payload["by"].as_str().map(str::to_string))
            .unwrap_or_else(|| "yardd".to_string());
        let recorded = self.store.stopped_job_ids(id)?;
        let mut stopping = Vec::new();
        for job in self.store.unfinished_jobs(id)? {
            let review = self.store.job_to_review_worker(job.id)?;
            let Some(host) = self.store.job_host(&job.key)? else {
                continue;
            };
            if !review && !self.config.hosts.contains_key(&host) {
                // Nothing can reach the host, so nothing can stop the job:
                // it ends lost, or the ticket could never close.
                let log = format!("lost: host {host} is not in [hosts]; the ticket closed");
                self.store
                    .end_job_unfenced(&job.key, &log, (None, Usage::default()))?;
                self.shared.stopped(&job.key);
                continue;
            }
            // Recorded before the stop, so a stop that dies in between is
            // not lost from the record; one already recorded is not twice.
            if !recorded.contains(&job.id) {
                self.store.append_event(
                    id,
                    "job.stopped",
                    &json!({ "job": job.id.0, "by": closer, "why": "ticket closed" }),
                )?;
            }
            stopping.push(job.key.clone());
        }
        if !stopping.is_empty() {
            stop_jobs(&*self.lanes, &self.shared, id, Some(&stopping));
        }
        // A stop that failed leaves its job unfinished: the ticket stays open
        // with its close requested, and the next tick tries again.
        if self.store.unfinished_jobs(id)?.is_empty() {
            self.store.close_without_repo(id)?;
        }
        Ok(())
    }
}
