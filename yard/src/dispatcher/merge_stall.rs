//! The merge stall (pipeline.md, "The watch"; t-2825): a repo with a ticket
//! ready to merge that has merged nothing for [`STALL_MINUTES`] raises
//! `merge-stall:<repo>` to its role once, naming the ticket with the merge
//! turn and why. A merge, or nothing ready, resolves it.

use std::collections::BTreeMap;

use super::*;
use crate::conductor::Step;
use crate::store::OpenWait;

/// How long a repo with a ready ticket merges nothing before its role is told.
const STALL_MINUTES: i64 = 30;

/// Each repo's ready tickets, with their open waits.
type Ready = BTreeMap<String, Vec<(TicketId, Option<OpenWait>)>>;

impl Dispatcher {
    pub(super) fn watch_merge_stall(&mut self, now: Timestamp) -> Result<(), StoreError> {
        let ready = self.merge_ready()?;
        self.close_merge_stalls(&ready)?;
        let open = self.store.open_conditions()?;
        let paused = self.store.pause()?.is_some();
        let paused_repos = self.store.repo_pauses()?;
        self.merge_ready_since
            .retain(|repo, _| ready.contains_key(repo));
        for (repo, tickets) in &ready {
            if paused || paused_repos.contains_key(repo) {
                self.merge_ready_since.remove(repo);
                continue;
            }
            // The first wait is kept in memory; a restart reads it from the
            // ready tickets' open waits.
            let first = tickets
                .iter()
                .filter_map(|(_, wait)| Some(wait.as_ref()?.since))
                .min_by_key(|since| since.0)
                .unwrap_or(now);
            let first = *self.merge_ready_since.entry(repo.clone()).or_insert(first);
            let merged = self.store.last_merge_at(repo)?;
            let from = merged.map_or(first.0, |at| at.0.max(first.0));
            let name = format!("merge-stall:{repo}");
            if now.0 - from < STALL_MINUTES * 60_000
                || open.iter().any(|open| open.name == name && open.alerted)
            {
                continue;
            }
            let detail = self.merge_turn(repo, tickets)?;
            self.store.condition_open(&name, Some(&detail))?;
            self.store.condition_alert(&name, 0, Some(&detail))?;
        }
        Ok(())
    }

    /// Close each open merge stall whose repo has merged since it opened or
    /// has nothing ready, raising none: also run before an activation.
    pub(super) fn recheck_merge_stalls(&self) -> Result<(), StoreError> {
        self.close_merge_stalls(&self.merge_ready()?)
    }

    fn close_merge_stalls(&self, ready: &Ready) -> Result<(), StoreError> {
        for condition in self.store.open_conditions()? {
            let Some(repo) = condition.name.strip_prefix("merge-stall:") else {
                continue;
            };
            let merged = self.store.last_merge_at(repo)?;
            if !ready.contains_key(repo) || merged.is_some_and(|at| at.0 >= condition.since.0) {
                self.store.condition_close(&condition.name)?;
            }
        }
        Ok(())
    }

    /// Each repo's tickets that are ready to merge, with their open waits: at
    /// the merge step, not stopped or held, and waiting on none of a merge
    /// hold, a second review, a blocker, a red main or release, or checks.
    fn merge_ready(&self) -> Result<Ready, StoreError> {
        let mut waits: BTreeMap<TicketId, OpenWait> = self
            .store
            .open_waits()?
            .into_iter()
            .map(|wait| (wait.ticket, wait))
            .collect();
        let release_held = self.store.release_held()?;
        let mut ready = Ready::new();
        for ticket in self.store.open_tickets()? {
            if release_held.contains(&ticket.repo) {
                continue;
            }
            let events = self.store.history(ticket.id)?;
            if stopped(&events).is_some()
                || self.next_step(&ticket, &events) != Some(Step::Merge)
                || self.store.is_held(ticket.id)?
                || self.store.merge_hold(ticket.id)?.is_some()
            {
                continue;
            }
            let wait = waits.remove(&ticket.id);
            let excepted = wait.as_ref().is_some_and(|wait| {
                matches!(wait.reason.as_str(), "main_red" | "ci" | "ci_queued")
                    || (wait.reason == "merge"
                        && matches!(
                            wait.cause.as_deref(),
                            Some(
                                "merge_hold"
                                    | "second_review"
                                    | "blocker"
                                    | "overlap"
                                    | "release_red"
                                    | "host_check"
                            )
                        ))
            });
            if !excepted {
                ready
                    .entry(ticket.repo.clone())
                    .or_default()
                    .push((ticket.id, wait));
            }
        }
        Ok(ready)
    }

    /// The alert's detail: the merge lock's holder, else the ready ticket
    /// that has waited longest, and what it waits on.
    fn merge_turn(
        &self,
        repo: &str,
        ready: &[(TicketId, Option<OpenWait>)],
    ) -> Result<String, StoreError> {
        let oldest = ready
            .iter()
            .min_by_key(|(_, wait)| wait.as_ref().map_or(i64::MAX, |wait| wait.since.0));
        let Some(turn) = self
            .store
            .merge_lock_holder(repo)?
            .or(oldest.map(|(ticket, _)| *ticket))
        else {
            return Ok(String::new());
        };
        let why = match self.store.open_wait(turn)? {
            Some(wait) => [Some(wait.reason), wait.cause, wait.detail]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(": "),
            None => "its merge step is running, with no wait recorded".to_string(),
        };
        Ok(format!("{turn} holds the merge turn: {why}"))
    }
}
