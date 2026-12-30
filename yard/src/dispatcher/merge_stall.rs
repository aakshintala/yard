//! The merge stall (pipeline.md, "The watch"; t-2825): a repo with a ticket
//! ready to merge that has merged nothing for [`STALL_MINUTES`] raises
//! `merge-stall:<repo>` to its role once, naming the ticket with the merge
//! turn and why. A merge, or nothing ready, resolves it. When the 30 minutes
//! began is kept in the store (`merge_ready`), one row a repo.

use std::collections::BTreeMap;

use super::watch::{CHURN_FAILURES, HEAD_EVENTS, MERGES};
use super::*;
use crate::conductor::{Step, overlap_open};
use crate::store::{EventRow, OpenWait, Ticket};

/// How long a repo with a ready ticket merges nothing before its role is told.
const STALL_MINUTES: i64 = 30;

/// The events the watch's rules look at: stops, the pull request, the merges
/// of main, an overlap wait, and what begins a wait on checks.
const WATCH_RECORDS: [&str; 35] = [
    "parked",
    "spend.stopped",
    "unparked",
    "close.requested",
    "open_pr.done",
    "merge.done",
    "after_merge.pr_closed",
    "pr.observed_closed",
    "pr.observed_open",
    "wait_ci.done",
    "wait_ci.rerun",
    "wait_ci.merged_main",
    "wait_ci.merged_main_before_rerun",
    "merge.repair_started",
    "merge.overlap_wait",
    "merge.overlap_done",
    "push.done",
    "head.adopted",
    "merge.head_moved",
    "pr.ready",
    "merge.repaired",
    "merge.resolved",
    "check.repaired",
    "check.fixed",
    "review.done",
    "fix.done",
    "verify.done",
    "findings.settled",
    "ci.queued_seen",
    "ci.queued_gone",
    "build.main_refreshed",
    "build.done",
    "check.ceilings_raised",
    "worktree.moved",
    "push.rebuilt",
];

/// Each repo's ready tickets, with their open waits.
type Ready = BTreeMap<String, Vec<(TicketId, Option<OpenWait>)>>;

/// The open tickets with the events the watch judges them by
/// ([`Dispatcher::watch_records`]): one reading for a whole watch pass.
pub(super) type Histories = Vec<(Ticket, Vec<EventRow>)>;

impl Dispatcher {
    pub(super) fn open_histories(&self) -> Result<Histories, StoreError> {
        self.store
            .open_tickets()?
            .into_iter()
            .filter(|ticket| {
                !self
                    .config
                    .repos
                    .get(&ticket.repo)
                    .is_some_and(|repo| repo.access_only)
            })
            .map(|ticket| {
                let events = self.watch_records(ticket.id)?;
                Ok((ticket, events))
            })
            .collect()
    }

    /// The events of `id` the watch's rules read: the newest of each name,
    /// its last event but a PR observation, which a stall is timed from, and
    /// what churn counts: the park before a standing one, the merges and
    /// failures since the last green head and, with failures enough for a test
    /// to have failed on three heads, the heads between them. What older pushes
    /// and PR observations left is not read (ticket-state.md section 1).
    fn watch_records(&self, id: TicketId) -> Result<Vec<EventRow>, StoreError> {
        let store = &self.store;
        let mut events = store.newest_named(id, &WATCH_RECORDS, i64::MAX)?;
        let newest = |name: &str| events.iter().find(|e| e.name == name).map(|e| e.seq);
        let green = newest("wait_ci.done").unwrap_or(i64::MIN);
        let park = newest("parked").filter(|park| Some(*park) > newest("unparked"));
        if let Some(park) = park {
            events.extend(store.newest_named(id, &["parked"], park)?);
        }
        events.extend(store.events_named_between(id, &MERGES, green, i64::MAX)?);
        let failures = store.events_named_between(id, &CHURN_FAILURES, green, i64::MAX)?;
        if let [first, _, .., last] = failures.as_slice() {
            events.extend(store.events_named_between(id, &HEAD_EVENTS, first.seq, last.seq)?);
        }
        events.extend(failures);
        events.extend(store.last_event_but(id, &["pr.observed_closed", "pr.observed_open"])?);
        events.sort_by_key(|event| event.seq);
        events.dedup_by_key(|event| event.seq);
        Ok(events)
    }

    pub(super) fn watch_merge_stall(
        &self,
        now: Timestamp,
        tickets: &Histories,
    ) -> Result<(), StoreError> {
        let ready = self.merge_ready(tickets)?;
        self.close_merge_stalls(&ready)?;
        let open = self.store.open_conditions()?;
        let paused = self.store.pause()?.is_some();
        let paused_repos = self.store.repo_pauses()?;
        let eligible =
            |repo: &str| !paused && !paused_repos.contains_key(repo) && ready.contains_key(repo);
        // A hold, a pause or nothing ready ends the stretch: the next one
        // starts its own 30 minutes.
        self.store.forget_merge_ready(eligible)?;
        for (repo, tickets) in ready.iter().filter(|(repo, _)| eligible(repo)) {
            let first = self.store.merge_ready_since(repo, now)?;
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
    pub(super) fn recheck_merge_stalls(&self, tickets: &Histories) -> Result<(), StoreError> {
        self.close_merge_stalls(&self.merge_ready(tickets)?)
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
    fn merge_ready(&self, tickets: &Histories) -> Result<Ready, StoreError> {
        let mut waits: BTreeMap<TicketId, OpenWait> = self
            .store
            .open_waits()?
            .into_iter()
            .map(|wait| (wait.ticket, wait))
            .collect();
        let release_held = self.store.release_held()?;
        let mut ready = Ready::new();
        for (ticket, events) in tickets {
            if release_held.contains(&ticket.repo) {
                continue;
            }
            if stopped(events).is_some()
                || self.next_step(ticket)? != Some(Step::Merge)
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
            if !excepted && !self.gate_pending(ticket, events)? {
                ready
                    .entry(ticket.repo.clone())
                    .or_default()
                    .push((ticket.id, wait));
            }
        }
        Ok(ready)
    }

    /// Whether the record shows a merge gate of `ticket` still shut, though
    /// no wait is open for it: a restart ends the wait rows, and a full host
    /// replaces them.
    fn gate_pending(&self, ticket: &Ticket, events: &[EventRow]) -> Result<bool, StoreError> {
        let main = format!("main:{}", ticket.repo);
        if overlap_open(events)
            || !self.store.open_blockers(ticket.id)?.is_empty()
            || self.store.conditions_held(ticket.id)?.contains(&main)
        {
            return Ok(true);
        }
        // What the last pass to read the checks or the second review found:
        // the newest wait since CI last passed, lane and slot waits aside.
        let passed = events
            .iter()
            .rev()
            .find(|event| event.name == "wait_ci.done")
            .map_or(0, |event| event.at.0);
        let last = self.store.wait_rows(ticket.id)?.into_iter().rfind(|row| {
            row.started_at.0 >= passed && !matches!(row.reason.as_str(), "lane_cap" | "build_slot")
        });
        let last = last
            .as_ref()
            .map(|row| (row.reason.as_str(), row.cause.as_deref()));
        if matches!(
            last,
            Some(("ci" | "ci_queued", _) | ("merge", Some("host_check")))
        ) {
            return Ok(true);
        }
        // An approval can land with no pass to see it, so the record's
        // approvals decide the second review, not the wait alone.
        let facts = crate::conductor::event_read::lenient_facts(&self.store, ticket.id)?;
        Ok(facts.second_review.as_ref().is_some_and(|due| {
            Some(&due.head) == facts.pushed.as_ref()
                && !facts.approvals.iter().any(|(role, head)| {
                    (*role == due.role || role == crate::store::ADMIN) && *head == due.head
                })
                && (!due.check.is_empty() || last == Some(("merge", Some("second_review"))))
        }))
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
