//! Build output does not outlive the need for it (repos.md section 3,
//! "Keeping the directories small", and section 5, `clear_below_gb`).
//!
//! A worktree with no job running is idle. Its build output goes at once
//! when its ticket is closing, and a day after the ticket parked. Before a
//! launch, a host whose lanes disk is under `clear_below_gb` clears idle
//! worktrees, closing first, then parked, then waiting, each oldest first,
//! until it is back above; the disk guard then decides as before.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::json;

use super::{Dispatcher, RELEASES, STOPS, connected, forgotten, pinned};
use crate::config::Config;
use crate::store::{BUILD_CLEARED, EventRow, Store, StoreError, TicketState};
use crate::types::{TicketId, Timestamp};

/// How long a parked ticket keeps its build output (D-435-1): fixed.
pub const PARK_KEEPS_BUILD: Duration = Duration::from_secs(24 * 60 * 60);

/// What an idle worktree's ticket is doing, in the order a low disk clears
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Idle {
    /// Closed or merged, its worktree not yet removed.
    Closing,
    Parked,
    /// Waiting on CI, a review or its next step.
    Waiting,
}

/// A worktree whose build output has not been cleared since its last job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IdleWorktree {
    pub ticket: TicketId,
    pub host: String,
    pub idle: Idle,
    /// When it closed or parked; for a waiting one, its last job's end.
    pub since: Timestamp,
    /// When its last job ended, or the worktree was made if none has.
    pub last_end: Timestamp,
}

impl IdleWorktree {
    /// Why the timed rule clears it now, if it does.
    fn due(&self, now: Timestamp) -> Option<&'static str> {
        match self.idle {
            Idle::Closing => Some("closed"),
            Idle::Parked if now.0 - self.since.0 >= PARK_KEEPS_BUILD.as_millis() as i64 => {
                Some("parked a day")
            }
            _ => None,
        }
    }
}

/// The open tickets with a worktree, no pass at work (`busy`), no job
/// unfinished, and no clear since their last job ended.
pub(super) fn idle_worktrees(
    store: &Store,
    config: &Config,
    busy: &BTreeSet<TicketId>,
) -> Result<Vec<IdleWorktree>, StoreError> {
    let mut idle = Vec::new();
    for ticket in store.list_tickets()? {
        if ticket.state != TicketState::Open || busy.contains(&ticket.id) {
            continue;
        }
        let events = store.events(ticket.id)?;
        let Some(made) = events
            .iter()
            .rposition(|event| ["claim.done", "worktree.rerooted"].contains(&event.name.as_str()))
        else {
            continue;
        };
        if events[made..]
            .iter()
            .any(|event| event.name == "after_merge.worktree_removed")
            || forgotten(&events).is_some()
        {
            continue;
        }
        let Some(host) = pinned(&events, config) else {
            continue;
        };
        let jobs = store.jobs(ticket.id)?;
        if jobs.iter().any(|job| job.ended_at.is_none()) {
            continue;
        }
        let last_end = jobs
            .iter()
            .filter_map(|job| job.ended_at)
            .max()
            .unwrap_or(events[made].at)
            .max(events[made].at);
        let cleared = events
            .iter()
            .any(|event| event.name == BUILD_CLEARED && event.at >= last_end);
        if cleared {
            continue;
        }
        let (idle_as, since) = standing(&events, last_end);
        idle.push(IdleWorktree {
            ticket: ticket.id,
            host,
            idle: idle_as,
            since,
            last_end,
        });
    }
    Ok(idle)
}

/// Whether the ticket is closing, parked or waiting, and since when.
fn standing(events: &[EventRow], last_end: Timestamp) -> (Idle, Timestamp) {
    let reopened = events
        .iter()
        .rposition(|event| event.name == "ticket.reopened");
    let closing = events
        .iter()
        .rposition(|event| ["close.requested", "merge.done"].contains(&event.name.as_str()))
        .filter(|at| reopened.is_none_or(|reopened| *at > reopened));
    if let Some(at) = closing {
        return (Idle::Closing, events[at].at);
    }
    if super::stopped(events).is_some() {
        // The first stop since the last release: a park the next pass
        // repeats is the same park.
        let from = events
            .iter()
            .rposition(|event| RELEASES.contains(&event.name.as_str()))
            .map_or(0, |at| at + 1);
        let since = events[from..]
            .iter()
            .find(|event| STOPS.contains(&event.name.as_str()))
            .map_or(last_end, |event| event.at);
        return (Idle::Parked, since);
    }
    (Idle::Waiting, last_end)
}

impl Dispatcher {
    /// Clear the build output the timed rule says is due, then, on each
    /// host whose lanes disk is under `clear_below_gb`, clear idle worktrees
    /// until it is back above. Runs before the launch, which the disk guard
    /// then decides on the reading the clears left.
    pub(super) fn clear_builds(&self, now: Timestamp) {
        let busy: BTreeSet<TicketId> = self
            .shared
            .lock()
            .running
            .iter()
            .copied()
            .chain(self.running_jobs())
            .collect();
        let idle = match idle_worktrees(&self.store, &self.config, &busy) {
            Ok(idle) => idle,
            Err(error) => {
                eprintln!("yardd: reading idle worktrees: {error}");
                return;
            }
        };
        let reachable = |host: &str| connected(&self.config, &self.shared, host);
        let mut left = Vec::new();
        for worktree in idle {
            match worktree.due(now) {
                Some(why) if reachable(&worktree.host) => {
                    self.clear_build(worktree.ticket, why);
                }
                _ => left.push(worktree),
            }
        }
        left.sort_by_key(|worktree| (worktree.idle, worktree.last_end));
        for host in self.config.hosts.keys() {
            let slots = self.shared.slots(host);
            let Some(mut gauges) = slots.gauges().filter(|gauges| gauges.below_clear()) else {
                continue;
            };
            if !reachable(host) {
                continue;
            }
            for worktree in left.iter().filter(|worktree| &worktree.host == host) {
                if let Some(bytes) = self.clear_build(worktree.ticket, "low disk") {
                    gauges.freed(bytes);
                }
                if !gauges.below_clear() {
                    break;
                }
            }
            slots.set_gauges(Some(gauges));
        }
    }

    /// Clear one ticket's build output and record it; the bytes freed, or
    /// `None` when it failed, which is logged and tried again next tick.
    fn clear_build(&self, ticket: TicketId, why: &str) -> Option<u64> {
        let cleared = self
            .lanes
            .clear_build(ticket)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                let payload = json!({ "bytes": bytes, "why": why });
                self.store
                    .append_event(ticket, BUILD_CLEARED, &payload)
                    .map(|_| bytes)
                    .map_err(|error| error.to_string())
            });
        match cleared {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                eprintln!("yardd: clearing {ticket}'s build output: {error}");
                None
            }
        }
    }
}
