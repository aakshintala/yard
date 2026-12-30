//! Build output does not outlive the need for it (repos.md section 3,
//! "Keeping the directories small", and section 5, `clear_below_gb`).
//!
//! A worktree with no job running is idle. Its build output, the repo's
//! `park_clean` directories, goes at once when its ticket is closing or
//! closed, and `park_clean_after` after the ticket parked.
//! Each tick, before its launches, and again before a build takes its
//! slot, a host whose lanes disk is under the higher of `clear_below_gb`
//! and its `min_free_gb` clears idle worktrees, closing first, then
//! parked, then waiting, each oldest first, until it is back above; the
//! disk guard then decides as before. A held host therefore always clears
//! what it can before it is held (D-438-2).
//!
//! A clear holds the ticket's start fence ([`Shared::starts`]) and looks at
//! the ticket again under it, so a job that starts meanwhile either is seen
//! or waits for the clear to end.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::json;

use crate::config::park_clean::ParkCleanAfter;
use crate::ports::git::ClearedPath;

use super::{
    Dispatcher, PLACED, PLACEMENT_MOVED, RELEASES, SPEND_STOPPED, STOPS, UNPARKED, connected,
    forgotten, pinned, running_jobs,
};
use crate::config::Config;
use crate::service::Shared;
use crate::store::{BUILD_CLEARED, EventRow, Store, StoreError, Ticket, TicketState};
use crate::types::{TicketId, Timestamp};

/// What an idle worktree's ticket is doing, in the order a low disk clears
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Idle {
    /// Closed, closing or merged, its worktree not yet removed.
    Closing,
    Parked,
    /// Waiting on CI, a review or its next step.
    Waiting,
}

/// A worktree whose build output has not been cleared since its last job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IdleWorktree {
    pub(crate) ticket: TicketId,
    pub(crate) host: String,
    pub(crate) idle: Idle,
    /// When it closed or parked; for a waiting one, its last job's end.
    pub(crate) since: Timestamp,
    /// When its last job ended, or the worktree was made if none has.
    pub(crate) last_end: Timestamp,
    /// Its repo's `park_clean`: the directories a clear deletes; unset, every
    /// tagged `target` at any depth.
    pub(crate) paths: Option<Vec<String>>,
    /// Its repo's `park_clean_after`: how long a park keeps them.
    pub(crate) after: Duration,
    /// Each `build.cleared` since its last job ended: its `why`, when, and
    /// how many listed paths it left whole (`left`, absent when none), and
    /// whether it came after the park record of the current run of stops.
    pub(crate) cleared: Vec<(String, Timestamp, u64, bool)>,
}

impl IdleWorktree {
    /// Why the timed rule clears it now, if it does. A clear that left a
    /// path whole is tried again once at close and once after the delay: a
    /// close is not settled by a park's clear, nor a park by a low-disk one.
    fn due(&self, now: Timestamp) -> Option<&'static str> {
        let done = |why: &str| self.cleared.iter().any(|(c, ..)| c == why);
        let after = self.after.as_millis() as i64;
        // A park's clear that left a path whole is repeated each delay.
        let settled = |at: Timestamp| (now.0 - at.0) < after;
        // Only a park clear of the current run of stops counts: an unpark
        // ends the run, and a later park starts a new clock.
        let park_done = self
            .cleared
            .iter()
            .filter(|(why, _, _, in_run)| why == "park" && *in_run)
            .any(|(_, at, left, _)| *left == 0 || settled(*at));
        match self.idle {
            Idle::Closing if !done("closed") => Some("closed"),
            Idle::Parked if !done("closed") && !park_done && now.0 - self.since.0 >= after => {
                Some("park")
            }
            _ => None,
        }
    }
}

impl IdleWorktree {
    /// Whether a low disk has nothing more to take here at `now`: a clear
    /// since its last job left no path whole, or one that did is not yet a
    /// delay old (a path it left may become eligible, and is tried again then).
    fn low_disk_done(&self, now: Timestamp) -> bool {
        let after = self.after.as_millis() as i64;
        self.cleared
            .iter()
            .any(|(_, at, left, _)| *left == 0 || (now.0 - at.0) < after)
    }
}

/// The tickets with a worktree, no pass at work (`busy`), no job
/// unfinished, and and the clears since their last job ended.
pub(super) fn idle_worktrees(
    store: &Store,
    config: &Config,
    busy: &BTreeSet<TicketId>,
) -> Result<Vec<IdleWorktree>, StoreError> {
    let mut idle = Vec::new();
    // Each candidate's records are read, so only those that still have a
    // worktree are: most closed tickets' are gone (t-1748).
    for id in store.tickets_with_worktrees()? {
        idle.extend(idle_worktree(store, config, &store.ticket(id)?, busy)?);
    }
    Ok(idle)
}

/// The events that say where a ticket's worktree is, why it is idle and what
/// was cleared of it.
const WORKTREE_RECORDS: [&str; 12] = [
    PLACED,
    PLACEMENT_MOVED,
    "claim.done",
    "worktree.rerooted",
    "after_merge.worktree_removed",
    "parked",
    SPEND_STOPPED,
    UNPARKED,
    "close.requested",
    "merge.done",
    "ticket.reopened",
    BUILD_CLEARED,
];

/// `ticket` as an idle worktree, if it is one. A closed ticket counts: a
/// return closes it and keeps its worktree. A ticket placed on a host may
/// have made its worktree before its claim was done.
fn idle_worktree(
    store: &Store,
    config: &Config,
    ticket: &Ticket,
    busy: &BTreeSet<TicketId>,
) -> Result<Option<IdleWorktree>, StoreError> {
    if busy.contains(&ticket.id) {
        return Ok(None);
    }
    // Its repo's git is not reached for a ticket the config no longer names:
    // its close does not touch the repo (t-1776).
    if config
        .repos
        .get(&ticket.repo)
        .is_none_or(|repo| repo.access_only)
    {
        return Ok(None);
    }
    let events = store.events_named(ticket.id, &WORKTREE_RECORDS)?;
    let Some(made) = events.iter().rposition(|event| {
        [PLACED, "claim.done", "worktree.rerooted"].contains(&event.name.as_str())
    }) else {
        return Ok(None);
    };
    if events[made..]
        .iter()
        .any(|event| event.name == "after_merge.worktree_removed")
        || forgotten(&events).is_some()
    {
        return Ok(None);
    }
    let Some(host) = pinned(&events, config) else {
        return Ok(None);
    };
    let jobs = store.jobs(ticket.id)?;
    if jobs.iter().any(|job| job.ended_at.is_none()) {
        return Ok(None);
    }
    let last_end = jobs
        .iter()
        .filter_map(|job| job.ended_at)
        .max()
        .unwrap_or(events[made].at)
        .max(events[made].at);
    let (idle, since, run) = standing(&events, last_end, ticket.state == TicketState::Closed);
    let cleared = events
        .iter()
        .enumerate()
        .filter(|(_, event)| event.name == BUILD_CLEARED && event.at >= last_end)
        .filter_map(|(at, event)| {
            let why = event.payload.get("why")?.as_str()?.to_string();
            let left = event.payload.get("left").and_then(|n| n.as_u64());
            Some((
                why,
                event.at,
                left.unwrap_or(0),
                run.is_some_and(|run| at > run),
            ))
        })
        .collect();
    let repo = config.repos.get(&ticket.repo);
    Ok(Some(IdleWorktree {
        ticket: ticket.id,
        host,
        idle,
        since,
        last_end,
        paths: repo.and_then(|repo| repo.park_clean.clone()),
        after: repo
            .map_or_else(ParkCleanAfter::default, |repo| repo.park_clean_after)
            .0,
        cleared,
    }))
}

/// Whether the ticket is closing, parked or waiting, and since when. A close
/// request ends when the close itself parks or the owner stops it, as
/// [`Store::close_requested`] reads it:
/// an unpark after that is ordinary work again.
fn standing(
    events: &[EventRow],
    last_end: Timestamp,
    closed: bool,
) -> (Idle, Timestamp, Option<usize>) {
    let reopened = events
        .iter()
        .rposition(|event| event.name == "ticket.reopened");
    let last = |name: &str| {
        events
            .iter()
            .rposition(|event| event.name == name)
            .filter(|at| reopened.is_none_or(|reopened| *at > reopened))
    };
    let request = last("close.requested").filter(|at| {
        !events[at + 1..].iter().any(|event| {
            event.name == "parked"
                && (event.payload["step"] == "after_merge" || event.payload["reason"] == "stopped")
        })
    });
    let closing = request.into_iter().chain(last("merge.done")).max();
    if closed || closing.is_some() {
        return (
            Idle::Closing,
            closing.map_or(last_end, |at| events[at].at),
            None,
        );
    }
    if super::stopped(events).is_some() {
        // The first stop since the last release: a park the next pass
        // repeats is the same park.
        let from = events
            .iter()
            .rposition(|event| RELEASES.contains(&event.name.as_str()))
            .map_or(0, |at| at + 1);
        let first = events[from..]
            .iter()
            .position(|event| STOPS.contains(&event.name.as_str()))
            .map(|at| from + at);
        let since = first.map_or(last_end, |at| events[at].at);
        return (Idle::Parked, since, first);
    }
    (Idle::Waiting, last_end, None)
}

/// Deletes the build output at the given paths in a ticket's worktree:
/// each path cleared or skipped.
pub(crate) type ClearFn<'a> =
    dyn Fn(TicketId, Option<&[String]>) -> Result<Vec<ClearedPath>, String> + 'a;

/// Deletes idle worktrees' build output at the paths given, through
/// `clear` (each path cleared or skipped), and records each clear.
pub(crate) struct Clearing<'a> {
    pub(crate) store: &'a Store,
    pub(crate) config: &'a Config,
    pub(crate) shared: &'a Shared,
    pub(crate) clear: &'a ClearFn<'a>,
}

impl Clearing<'_> {
    /// The tickets with a pass or a model job at work.
    fn busy(&self) -> BTreeSet<TicketId> {
        let running = self.shared.lock().running.clone();
        running
            .into_iter()
            .chain(running_jobs(self.config, self.shared))
            .collect()
    }

    /// Clear what the timed rule says is due at `now`.
    pub(crate) fn timed(&self, now: Timestamp) {
        let idle = match idle_worktrees(self.store, self.config, &self.busy()) {
            Ok(idle) => idle,
            Err(error) => {
                eprintln!("yardd: reading idle worktrees: {error}");
                return;
            }
        };
        for worktree in idle {
            if connected(self.config, self.shared, &worktree.host) {
                self.clear_one(worktree.ticket, |now_idle| now_idle.due(now));
            }
        }
    }

    /// While `host`'s lanes disk is under the higher of `clear_below_gb`
    /// and its `min_free_gb`, clear its idle
    /// worktrees, closing first, then parked, then waiting, each oldest
    /// first. Each clear counts its bytes in the reading of each host on
    /// the same disk ([`sharing_disk`]), which a heartbeat replaces, so it
    /// stops as soon as the disk is back above.
    pub(crate) fn low_disk(&self, host: &str) {
        let slots = self.shared.slots(host);
        let low = || slots.gauges().is_some_and(|gauges| gauges.below_clear());
        if !low() || !connected(self.config, self.shared, host) {
            return;
        }
        let mut idle = match idle_worktrees(self.store, self.config, &self.busy()) {
            Ok(idle) => idle,
            Err(error) => {
                eprintln!("yardd: reading idle worktrees: {error}");
                return;
            }
        };
        let now = self.store.now();
        idle.retain(|worktree| worktree.host == host && !worktree.low_disk_done(now));
        idle.sort_by_key(|worktree| (worktree.idle, worktree.last_end));
        for worktree in idle {
            if !low() {
                break;
            }
            // Asked again under the disk lock, so a clear on a host sharing
            // the disk that finished meanwhile counts.
            self.clear_one(worktree.ticket, |now_idle| {
                (!now_idle.low_disk_done(self.store.now()) && low()).then_some("low disk")
            });
        }
    }

    /// Clear one ticket's build output, once `why` says it is due of the
    /// ticket as it is under the ticket's start fence, and record it. A
    /// failure is logged and tried again next time.
    fn clear_one(&self, ticket: TicketId, why: impl Fn(&IdleWorktree) -> Option<&'static str>) {
        let _fence = self.shared.starts.stop(ticket);
        let _disk = self.shared.disk.lock().unwrap_or_else(|e| e.into_inner());
        let now = self
            .store
            .ticket(ticket)
            .and_then(|row| idle_worktree(self.store, self.config, &row, &self.busy()));
        let (worktree, why) = match now {
            Ok(Some(worktree)) => match why(&worktree) {
                Some(why) => (worktree, why),
                None => return,
            },
            Ok(None) => return,
            Err(error) => {
                eprintln!("yardd: reading {ticket}'s worktree: {error}");
                return;
            }
        };
        let cleared = (self.clear)(ticket, worktree.paths.as_deref()).and_then(|paths| {
            self.record(ticket, why, &paths)
                .map_err(|error| error.to_string())
        });
        match cleared {
            Ok(bytes) => {
                for host in sharing_disk(self.config, &worktree.host) {
                    self.shared.slots(&host).freed(bytes);
                }
            }
            Err(error) => eprintln!("yardd: clearing {ticket}'s build output: {error}"),
        }
    }

    /// One `build.cleared` per path deleted, or one with no path when none
    /// was, so the worktree is not cleared again until its next job; one
    /// log line per path skipped. The bytes freed in all.
    fn record(
        &self,
        ticket: TicketId,
        why: &str,
        paths: &[ClearedPath],
    ) -> Result<u64, StoreError> {
        let mut bytes = 0;
        for path in paths {
            if let Some(skipped) = &path.skipped {
                eprintln!("yardd: {ticket}: left {} whole: {skipped}", path.path);
            }
        }
        let left = paths.iter().filter(|p| p.skipped.is_some()).count();
        let deleted: Vec<&ClearedPath> = paths.iter().filter(|p| p.skipped.is_none()).collect();
        if deleted.is_empty() {
            let payload = with_left(json!({ "bytes": 0, "why": why, "path": null }), left);
            self.store.append_event(ticket, BUILD_CLEARED, &payload)?;
        }
        for path in deleted {
            let payload = with_left(
                json!({ "bytes": path.bytes, "why": why, "path": path.path }),
                left,
            );
            self.store.append_event(ticket, BUILD_CLEARED, &payload)?;
            bytes += path.bytes;
        }
        Ok(bytes)
    }
}

/// `payload` with `left`, the paths a clear left whole, when there were any.
fn with_left(mut payload: serde_json::Value, left: usize) -> serde_json::Value {
    if left > 0 {
        payload["left"] = json!(left);
    }
    payload
}

/// The hosts whose lanes disk is `host`'s: each host that runs in `yardd`
/// reads the one `worktrees` filesystem, so bytes a clear frees there count
/// for all of them; a worker's host has its own.
fn sharing_disk(config: &Config, host: &str) -> Vec<String> {
    if config.remote(host) {
        return vec![host.to_string()];
    }
    let mut hosts: Vec<String> = config
        .hosts
        .keys()
        .filter(|name| !config.remote(name))
        .cloned()
        .collect();
    if !hosts.iter().any(|name| name == host) {
        hosts.push(host.to_string());
    }
    hosts
}

impl Dispatcher {
    /// Clear the build output the timed rule says is due, then run the
    /// low-disk clear ([`Clearing::low_disk`]) on each host, before the
    /// tick's launches: a host held by its disk guard admits nothing, so
    /// no build would reach the clear that also runs before each build
    /// takes its slot.
    pub(super) fn clear_builds(&self, now: Timestamp) {
        let clear = |ticket, paths: Option<&[String]>| {
            self.lanes
                .clear_build(ticket, paths)
                .map_err(|error| error.to_string())
        };
        let clearing = Clearing {
            store: &self.store,
            config: &self.config,
            shared: &self.shared,
            clear: &clear,
        };
        clearing.timed(now);
        for host in self.config.hosts.keys() {
            clearing.low_disk(host);
        }
    }
}
