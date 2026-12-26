//! Stopping the jobs of a ticket whose repo the config no longer names
//! (t-1776, D-1776-1): each on the host it was placed on, which may not be
//! the ticket's. It stops jobs only, with no git and no GitHub call.
//!
//! Edit it for: how [`LiveLanes`] stops the jobs of such a ticket. The stop
//! itself is `pass.rs`'s `stop_listed`.

use std::collections::BTreeMap;

use crate::ports::job_runner::remote::ReviewRouter;
use crate::store::{REVIEW_WORKER, Store};
use crate::types::TicketId;

use super::live_lanes::live_ports;
use super::pass::stop_listed;
use super::{LiveLanes, ServiceError, Shared};

impl LiveLanes {
    /// Stop `ticket`'s unfinished jobs, or only those under `keys`, each
    /// through its own host's runner. A host that cannot be reached leaves
    /// its jobs open and does not hold up the others; the first such error
    /// is returned.
    pub(super) fn stop_where_placed(
        &self,
        store: &Store,
        repo: &str,
        ticket: TicketId,
        keys: Option<&[String]>,
        shared: &Shared,
    ) -> Result<(), ServiceError> {
        let config = self.config.get();
        let mut by_host: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for job in store.unfinished_jobs(ticket)? {
            if keys.is_some_and(|keys| !keys.contains(&job.key)) {
                continue;
            }
            let host = if store.job_to_review_worker(job.id)? {
                Some(REVIEW_WORKER.to_string())
            } else {
                store.job_host(&job.key)?
            };
            if let Some(host) = host {
                by_host.entry(host).or_default().push(job.key);
            }
        }
        // A key whose job has ended gives up its slot, wherever it held one.
        for key in keys.unwrap_or_default() {
            if by_host.values().any(|listed| listed.contains(key)) {
                continue;
            }
            for host in config.hosts.keys().map(String::as_str) {
                shared.slots(host).free_key(key);
            }
            shared.slots(REVIEW_WORKER).free_key(key);
            shared.stopped(key);
        }
        let mut failed = None;
        for (host, keys) in by_host {
            let stopped = (|| -> Result<(), ServiceError> {
                if host == REVIEW_WORKER {
                    let jobs = self.review_jobs(&config, repo)?;
                    let listed = store.unfinished_review_jobs()?;
                    return stop_listed(store, &host, shared, &jobs, ticket, listed, Some(&keys));
                }
                let live = live_ports(&config, &self.yard, Some(repo), &self.tokens)?;
                let jobs = self.jobs(&host, live.jobs)?;
                let routed = ReviewRouter {
                    lanes: &*jobs,
                    review: self.review_jobs(&config, repo)?,
                    store,
                };
                let listed = store.unfinished_jobs_placed_on(&host)?;
                stop_listed(store, &host, shared, &routed, ticket, listed, Some(&keys))
            })();
            if let Err(error) = stopped {
                failed.get_or_insert(error);
            }
        }
        failed.map_or(Ok(()), Err)
    }
}
