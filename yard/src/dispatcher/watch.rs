//! The watch (pipeline.md, "The watch"; D-1148-1): what no event triggers,
//! read by `yardd` itself with no model session, and raised as a wait
//! condition routed by `[alerts]` only while it holds.
//!
//! | Condition | Holds while |
//! |---|---|
//! | `stall:<ticket>` | the open ticket, not stopped, held by no other wait condition, with no hold, and not waiting with no running job at its merge on a merge hold, an overlap, a blocker or a second review's approval (nor with an open overlap under any stored wait, or a merge hold or open blocker with the merge next; nor on a `lane_cap` wait on a connected host with no lane or job slot free, its window counting from when one frees; t-2774), has a running job whose own activity (its job dir's last `events.jsonl` write, or its stored session log) is [`STALL_MINUTES`] old, whatever its ticket events (a job whose supervisor is gone has no activity, so its ticket events decide), or an open PR with no running job, no ticket event inside [`STALL_MINUTES`] and, inside the same time, no read of its head's checks that showed one running (a check still running once the wait is `[waits] ci_minutes` old holds nothing back) |
//! | `churn:<ticket>` | repeated parks except workflow edits or parks held by the alert's sole role; three green-main merges while no work runs and the newest event is at least five minutes old; or a test failing on three successive heads |
//! | `build-blockage:<host>` | the same holders fill all build slots for two hours |
//! | `idle:<host>` | the connected host has had a lane free [`IDLE_MINUTES`] while a ticket it may take has waited on a lane as long |
//!
//! Each holds no ticket: the watch opens one, alerts it at once, and closes
//! it with its clearing note the first pass it no longer holds. One alert per
//! condition until it clears; a pass with nothing holding writes nothing.
//!
//! Holds: the three reads and the pass that opens and closes them. Edit it
//! for: a threshold, or what one of the three counts.

use super::merge_stall::Histories;
use super::*;
use crate::ports::github::reader::reading;
use crate::store::{EventRow, OpenWait, Ticket, mark_bar};

/// Minutes with no activity before a running job or open PR is stalled.
pub(crate) const STALL_MINUTES: i64 = 45;
/// Minutes a ticket waits on a lane, and a lane stays free on a host it may
/// take, before the host's capacity counts as idle.
pub(crate) const IDLE_MINUTES: i64 = 10;
/// Main merges or repairs since the last green head that make churn.
pub(crate) const CHURN_MERGES: usize = 3;
/// Silence required before merge-count churn can alert.
const CHURN_QUIET_MS: i64 = 5 * 60_000;
/// Seconds between two passes of the watch: a tick may come every few.
const WATCH_SECS: u64 = 60;

/// The condition kinds the watch owns.
const KINDS: [&str; 4] = ["stall", "churn", "idle", "build-blockage"];

/// Whether condition `name` is one of the watch's.
pub(crate) fn watched(name: &str) -> bool {
    name.split_once(':')
        .is_some_and(|(kind, _)| KINDS.contains(&kind))
}

/// The events that merge main into a branch or start its repair.
pub(super) const MERGES: [&str; 3] = [
    "wait_ci.merged_main",
    "wait_ci.merged_main_before_rerun",
    "merge.repair_started",
];

/// The events that say whether a ticket's pull request is open.
const PR_RECORDS: [&str; 7] = [
    "open_pr.done",
    "merge.done",
    "after_merge.pr_closed",
    "pr.observed_closed",
    "pr.observed_open",
    "parked",
    "unparked",
];

/// Whether `events` leave a pull request open, including its last GitHub
/// observation, until a merge or yard close request ends it.
pub(super) fn pr_open(events: &[EventRow]) -> bool {
    let Some(at) = events
        .iter()
        .rposition(|event| event.name == "open_pr.done")
    else {
        return false;
    };
    let tail = &events[at + 1..];
    if tail
        .iter()
        .any(|event| matches!(event.name.as_str(), "merge.done" | "after_merge.pr_closed"))
    {
        return false;
    }
    tail.iter()
        .rev()
        .find(|event| {
            matches!(
                event.name.as_str(),
                "pr.observed_closed" | "pr.observed_open"
            )
        })
        .is_none_or(|event| event.name != "pr.observed_closed")
}

/// Refresh recorded PR state from a GitHub reading, retaining the last state
/// if a read fails. Only transitions are events, not each periodic read.
/// `pr.observed_closed` and `pr.observed_open` carry `{pr}` and describe
/// the latest external observation; neither is a conductor close request.
pub(super) fn reconcile_ticket_prs(
    store: &Store,
    mut read: impl FnMut(&str, crate::types::PrNumber) -> Option<crate::ports::github::PrState>,
) -> Result<(), StoreError> {
    use crate::ports::github::PrState;
    for ticket in store.open_tickets()? {
        let events = store.newest_named(ticket.id, &PR_RECORDS, i64::MAX)?;
        let Some(at) = events.iter().rposition(|e| e.name == "open_pr.done") else {
            continue;
        };
        let tail = &events[at + 1..];
        if tail
            .iter()
            .any(|e| matches!(e.name.as_str(), "merge.done" | "after_merge.pr_closed"))
        {
            continue;
        }
        let Some(pr) = events[at].payload.get("pr").and_then(|p| p.as_i64()) else {
            continue;
        };
        let observation = tail
            .iter()
            .rev()
            .find(|e| matches!(e.name.as_str(), "pr.observed_closed" | "pr.observed_open"));
        let park = tail
            .iter()
            .rev()
            .find(|e| matches!(e.name.as_str(), "parked" | "unparked"));
        let parked_closed = park.is_some_and(|park| {
            park.name == "parked"
                && park.payload.get("reason").and_then(|r| r.as_str()) == Some("pr_closed")
                && observation.is_none_or(|observed| observed.seq < park.seq)
        });
        let was_closed =
            parked_closed || observation.is_some_and(|event| event.name == "pr.observed_closed");
        let Some(state) = read(&ticket.repo, crate::types::PrNumber(pr)) else {
            continue;
        };
        let closed = state != PrState::Open;
        if closed != was_closed {
            store.append_event(
                ticket.id,
                if closed {
                    "pr.observed_closed"
                } else {
                    "pr.observed_open"
                },
                &json!({"pr": pr}),
            )?;
        }
    }
    Ok(())
}

impl Dispatcher {
    /// Refresh on startup and once a minute, before watching or admitting.
    pub(super) fn refresh_ticket_prs(&mut self) {
        // With no `[github]` a pull request an old ticket left open is not
        // read: it would be one failed read each minute.
        if self.config.github.is_none() {
            return;
        }
        let now = self.clock.monotonic();
        if self
            .last_pr_refresh
            .is_some_and(|last| now < last + Duration::from_secs(60))
        {
            return;
        }
        self.last_pr_refresh = Some(now);
        let mut open = HashMap::new();
        if let Err(error) = reconcile_ticket_prs(&self.store, |repo, pr| {
            if self
                .config
                .repos
                .get(repo)
                .is_some_and(|settings| settings.access_only)
            {
                return None;
            }
            let listed = open.entry(repo.to_string()).or_insert_with(|| {
                self.lanes.ticket_open_prs(repo).map_err(|error| {
                    eprintln!("yardd: listing ticket PRs of {repo}: {error}");
                })
            });
            match listed {
                Err(()) => return None,
                Ok(Some(prs)) if prs.contains(&pr) => {
                    return Some(crate::ports::github::PrState::Open);
                }
                _ => {}
            }
            let _reading = reading("dispatcher::refresh_ticket_prs");
            match self.lanes.ticket_pr_state(repo, pr) {
                Ok(state) => state,
                Err(error) => {
                    eprintln!("yardd: reading ticket PR: {error}");
                    None
                }
            }
        }) {
            eprintln!("yardd: refreshing ticket PRs: {error}");
        }
        self.end_unwaited_ci();
        self.wake_for_ended_ci();
        self.fire_main_waits();
        self.fire_run_waits();
        self.fire_release_waits();
    }
}

/// The stall's detail when the ticket has been quiet [`STALL_MINUTES`] at
/// `now`, by the one liveness rule (pipeline.md, "The watch"; t-1167): with
/// `job`, the newest activity of its running job (its job dir's last
/// `events.jsonl` write or its stored session log), that alone decides, and
/// ticket events never do; with none (an open PR with no running job, or a
/// running job whose activity cannot be read), `events`' last alone. Either
/// way the window starts no earlier than `floor`: the later of a lane wait's
/// free-since (t-2774) and the end of the last recorded outage of `yardd`
/// (t-3008), so a silence that only the outage caused is not a stall. `wait`
/// is the ticket's open wait.
pub(super) fn stall(
    events: &[EventRow],
    job: Option<Timestamp>,
    now: Timestamp,
    wait: Option<&OpenWait>,
    floor: Option<Timestamp>,
) -> Option<String> {
    let last = events.iter().rev().find(|event| {
        !matches!(
            event.name.as_str(),
            "pr.observed_closed" | "pr.observed_open"
        )
    })?;
    let minutes = (now.0 - last.at.0) / 60_000;
    let basis = job.unwrap_or(last.at);
    let since = floor.map_or(basis, |floor| floor.max(basis));
    let quiet = (now.0 - since.0) / 60_000;
    if quiet < STALL_MINUTES {
        return None;
    }
    let job = job.map_or(String::new(), |job| {
        format!(
            " Its running job last wrote {} minutes ago.",
            (now.0 - job.0) / 60_000
        )
    });
    let wait = wait.map_or(String::new(), |wait| {
        let host = wait.host.as_deref().map_or(String::new(), |host| {
            format!(" on {}", crate::config::shown_host(host))
        });
        format!(" It waits on {}{host}.", wait.reason)
    });
    Some(format!(
        "Its last event is {} at {minutes} minutes ago.{job}{wait}",
        last.name
    ))
}

/// The newest activity of `ticket`'s jobs still running in the store: the
/// time its job dir's `events.jsonl` was last written, for a job whose
/// handle (a key under `state`, the `[jobs] state` dir, as the runner returns
/// it) names a dir this process can read, or of the last event its session
/// log stored, for a job on a worker. A job whose supervisor is gone counts
/// no activity, however fresh its log (t-1266): see [`supervisor_gone`].
/// `None` when none can be read, or every running job's supervisor is gone,
/// so the ticket's own events decide.
pub(super) fn job_activity(
    store: &Store,
    state: &std::path::Path,
    ticket: TicketId,
) -> Result<Option<Timestamp>, StoreError> {
    let mut newest: Option<Timestamp> = None;
    for job in store
        .jobs(ticket)?
        .into_iter()
        .filter(|job| job.state.is_none())
    {
        let dir = job.handle.as_deref().map(|handle| state.join(handle));
        if dir.as_deref().is_some_and(supervisor_gone) {
            continue;
        }
        let written = dir.and_then(|dir| {
            let modified = std::fs::metadata(dir.join("events.jsonl"))
                .and_then(|meta| meta.modified())
                .ok()?;
            let ms = modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_millis();
            Some(Timestamp(i64::try_from(ms).ok()?))
        });
        let stored = store.session_last_at(&job.key)?;
        newest = newest.max(written).max(stored);
    }
    Ok(newest)
}

/// Whether the job dir `dir`, on this host, holds a job whose supervisor
/// died: a `lock` naming a process that no longer holds it and no `exit`
/// (t-1266). A dir with no lock, an empty one (a supervisor on its way to
/// writing its pid) or a stop's lock says nothing, nor does a dir this
/// process cannot read, as a worker's job's is: those count their activity.
pub(super) fn supervisor_gone(dir: &std::path::Path) -> bool {
    if dir.join("exit").exists() {
        return false;
    }
    let Ok(lock) = std::fs::read_to_string(dir.join("lock")) else {
        return false;
    };
    let lock = lock.trim();
    !lock.is_empty()
        && lock != crate::ports::job_runner::supervise::STOPPED
        && !crate::ports::job_runner::live::lock_held(lock)
}

/// Whether a ticket's open `wait` is a deliberate wait at its merge (t-1227):
/// another ticket's `merge_lock`, or reason `merge` caused by a merge hold,
/// an overlapping ticket ahead or a second review's approval. A self-lock
/// wait has no ticket ahead to watch and must still be checked for a stall.
/// A merge hold set before the merge, at CI or review, does not count.
pub(super) fn merge_held(wait: Option<&OpenWait>) -> bool {
    wait.is_some_and(|wait| {
        (wait.reason == "merge_lock"
            && wait
                .cause
                .as_deref()
                .is_some_and(|cause| cause != wait.ticket.to_string()))
            || (wait.reason == "merge"
                && matches!(
                    wait.cause.as_deref(),
                    Some(
                        "merge_hold"
                            | waits::OVERLAP
                            | waits::HOLD_OVER
                            | "second_review"
                            | "blocker"
                    )
                ))
    })
}

/// The events which record a new local or pushed head.
pub(super) const HEAD_EVENTS: [&str; 14] = [
    "build.main_refreshed",
    "build.done",
    "check.ceilings_raised",
    "check.fixed",
    "check.repaired",
    "fix.done",
    "worktree.moved",
    "push.done",
    "push.rebuilt",
    "head.adopted",
    "merge.head_moved",
    "wait_ci.merged_main",
    "wait_ci.merged_main_before_rerun",
    "merge.repaired",
];

/// The events churn counts a head's test failures from.
pub(super) const CHURN_FAILURES: [&str; 6] = [
    "wait_ci.failed",
    "wait_ci.rerun",
    "ci_fix.sent",
    "ci_failed.seen",
    "ci.tests_failed",
    "check.failed",
];

fn head_event(event: &EventRow) -> bool {
    HEAD_EVENTS.contains(&event.name.as_str())
}

/// The churn detail and the last contributing event for acknowledgment.
/// Repeated parks, green-main merges while nothing runs, or a test failing on
/// three successive heads independently hold the condition.
pub(super) fn churn(
    events: &[EventRow],
    now: Timestamp,
    moving: bool,
    park_at_alert_role: bool,
    red_at: impl Fn(&EventRow) -> bool,
) -> Option<(String, i64)> {
    // Only a park still standing: an unpark since it ends that episode, so
    // the condition clears and a later recurrence opens afresh.
    let parked = events
        .iter()
        .rposition(|event| matches!(event.name.as_str(), "parked" | "unparked"))
        .is_some_and(|at| events[at].name == "parked");
    let mut parks = events
        .iter()
        .rev()
        .filter(|event| event.name == "parked")
        .filter(|_| parked);
    let reason = |event: &EventRow| event.payload["reason"].as_str().map(str::to_string);
    let repeated = match (parks.next(), parks.next()) {
        (Some(last), Some(before)) => reason(last).filter(|why| {
            why != "workflow_edit" && !park_at_alert_role && Some(why) == reason(before).as_ref()
        }),
        _ => None,
    };
    let green = events
        .iter()
        .rposition(|event| event.name == "wait_ci.done")
        .map_or(0, |at| at + 1);
    let merges: Vec<_> = events[green..]
        .iter()
        .filter(|event| MERGES.contains(&event.name.as_str()) && !red_at(event))
        .collect();
    // Collect each recorded head once, including heads with no known failure:
    // such a head breaks a streak instead of silently skipping it.
    let mut heads: Vec<(String, BTreeMap<String, i64>)> = Vec::new();
    for event in &events[green..] {
        let is_head = head_event(event);
        let is_failure = CHURN_FAILURES.contains(&event.name.as_str());
        if !(is_head || is_failure) {
            continue;
        }
        let Some(commit) = event.payload["commit"].as_str() else {
            continue;
        };
        if heads.last().is_none_or(|(head, _)| head != commit) {
            heads.push((commit.to_owned(), BTreeMap::new()));
        }
        if is_failure && let Some((_, failures)) = heads.last_mut() {
            for key in ["tests", "new"] {
                if let Some(tests) = event.payload[key].as_array() {
                    let jobs = event.payload["jobs"].as_array();
                    for test in tests.iter().filter_map(|test| test.as_str()) {
                        if !test.starts_with("job:")
                            && !jobs.is_some_and(|jobs| {
                                jobs.iter().any(|job| job.as_str() == Some(test))
                            })
                        {
                            failures.insert(test.to_owned(), event.seq);
                        }
                    }
                }
            }
        }
    }
    let repeated_test = heads
        .windows(3)
        .flat_map(|tail| {
            tail[0].1.keys().filter_map(move |test| {
                tail[1]
                    .1
                    .contains_key(test)
                    .then_some((test, *tail[2].1.get(test)?))
            })
        })
        .max_by_key(|(_, seq)| *seq);
    let mut lines = Vec::new();
    let mut last = 0;
    if let Some(why) = repeated {
        lines.push(format!("its last two parks were both {why}."));
        last = events
            .iter()
            .rev()
            .find(|event| event.name == "parked")
            .map_or(last, |event| event.seq);
    }
    if merges.len() >= CHURN_MERGES
        && !moving
        && events
            .last()
            .is_some_and(|event| now.0.saturating_sub(event.at.0) >= CHURN_QUIET_MS)
    {
        lines.push(format!(
            "main was merged into it or a merge repaired {} times since its last green head.",
            merges.len()
        ));
        last = last.max(merges.last().map_or(0, |event| event.seq));
    }
    if let Some((test, seq)) = repeated_test {
        lines.push(format!("test {test} failed on three successive heads."));
        last = last.max(seq);
    }
    (!lines.is_empty()).then(|| (lines.join(" "), last))
}

/// The idle detail for a host with `free` lanes, free since `free_since`
/// (when its free count last rose from 0), when that is [`IDLE_MINUTES`] old
/// at `now` and a ticket of `waits`, each a ticket the host may take with
/// when it began waiting on a lane, has waited as long (t-1235: a lane a
/// merge freed seconds ago is refilled by the next placement, not idle).
pub(super) fn idle(
    free: usize,
    free_since: Timestamp,
    waits: &[(TicketId, Timestamp)],
    now: Timestamp,
) -> Option<String> {
    if (now.0 - free_since.0) / 60_000 < IDLE_MINUTES {
        return None;
    }
    let long: Vec<String> = waits
        .iter()
        .filter(|(_, since)| (now.0 - since.0) / 60_000 >= IDLE_MINUTES)
        .map(|(ticket, _)| ticket.to_string())
        .collect();
    (free > 0 && !long.is_empty())
        .then(|| format!("{free} lanes free; waiting on a lane: {}.", long.join(", ")))
}

impl Dispatcher {
    /// The watch's pass, at most once a [`WATCH_SECS`]: open and alert each
    /// condition that holds, close each that no longer does.
    pub(super) fn watch(&mut self) {
        let since = self.clock.monotonic();
        if self
            .last_watch
            .is_some_and(|last| since < last + Duration::from_secs(WATCH_SECS))
        {
            return;
        }
        match self.watch_selected(false, false) {
            Ok(()) => self.last_watch = Some(since),
            Err(error) => eprintln!("yardd: the watch: {error}"),
        }
    }

    /// Refresh existing watch conditions without raising any new alert.
    /// Called immediately before the activation engine, independently of
    /// the watch's once-a-minute throttle.
    pub(super) fn recheck_watch(&mut self) -> Result<(), StoreError> {
        let tickets = self.open_histories()?;
        self.recheck_merge_stalls(&tickets)?;
        let holds = self.watch_holds(self.clock.now(), &tickets)?;
        self.idle_pending.retain(|name| holds.contains_key(name));
        self.idle_ready.retain(|name| holds.contains_key(name));
        for open in self.store.open_conditions()? {
            if watched(&open.name)
                && (!holds.contains_key(&open.name)
                    || (open.name.starts_with("idle:") && !self.idle_ready.contains(&open.name)))
            {
                self.store.condition_close(&open.name)?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn watch_now(&mut self) -> Result<(), StoreError> {
        self.watch_selected(false, true)
    }

    /// Idle is published only after placement; the other conditions retain
    /// their pre-launch reading so placement bookkeeping is not job activity.
    pub(super) fn watch_idle(&mut self) -> Result<(), StoreError> {
        self.watch_selected(true, true)
    }

    fn watch_selected(&mut self, only_idle: bool, allow_idle: bool) -> Result<(), StoreError> {
        let now = self.clock.now();
        self.second_review_late(now)?;
        let tickets = self.open_histories()?;
        if !only_idle {
            self.watch_merge_stall(now, &tickets)?;
        }
        let holds = self.watch_holds(now, &tickets)?;
        let open = self.store.open_conditions()?;
        for (name, detail) in &holds {
            let idle = name.starts_with("idle:");
            if (only_idle && !idle) || (!allow_idle && idle) {
                continue;
            }
            if idle && !self.idle_ready.contains(name) {
                continue;
            }
            let alerted = open.iter().any(|open| &open.name == name && open.alerted);
            if !alerted {
                self.store.condition_open(name, Some(detail))?;
                self.store.condition_alert(name, 0, Some(detail))?;
            }
        }
        for open in open.iter().filter(|open| watched(&open.name)) {
            let idle = open.name.starts_with("idle:");
            if (only_idle && !idle) || (!allow_idle && idle) {
                continue;
            }
            if !holds.contains_key(&open.name) {
                self.store.condition_close(&open.name)?;
            }
        }
        Ok(())
    }

    /// A head that has waited [`LATE_HOURS`] on its second review's approval
    /// reminds the second-review role, never the lane or the coordinator
    /// (t-1227, P-9609). Posted once per head; an approval or a new head
    /// resolves it.
    fn second_review_late(&self, now: Timestamp) -> Result<(), StoreError> {
        use crate::store::second_review::{LATE_HOURS, SecondReviewAsk};
        for wait in self.store.open_waits()? {
            if wait.reason != "merge" || wait.cause.as_deref() != Some("second_review") {
                continue;
            }
            let ticket = self.store.ticket(wait.ticket)?;
            if ticket.state != TicketState::Open
                || self
                    .config
                    .repos
                    .get(&ticket.repo)
                    .is_some_and(|repo| repo.access_only)
            {
                continue;
            }
            let events = self.store.newest_named(
                wait.ticket,
                &["second_review.due", "open_pr.done"],
                i64::MAX,
            )?;
            let Some(due) = events
                .iter()
                .rev()
                .find(|event| event.name == "second_review.due")
            else {
                continue;
            };
            let list = |key: &str| -> Vec<String> {
                due.payload[key]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            // Timed from the head's `second_review.due`, written once per
            // head: a pass that rechecks the wait replaces its row, so the
            // row's `since` never reaches [`LATE_HOURS`].
            if (now.0 - due.at.0) / 3_600_000 < LATE_HOURS {
                continue;
            }
            let (Some(head), Some(role)) = (
                due.payload["head"].as_str(),
                due.payload["role"].as_str().filter(|role| !role.is_empty()),
            ) else {
                continue;
            };
            let pr = events.iter().rev().find_map(|event| {
                (event.name == "open_pr.done")
                    .then(|| event.payload["pr"].as_i64())
                    .flatten()
            });
            self.store.second_review_late_alert(&SecondReviewAsk {
                ticket: wait.ticket,
                title: &ticket.title,
                pr: pr.map(crate::types::PrNumber),
                head,
                paths: &list("paths"),
                check: &list("check"),
                role,
            })?;
        }
        Ok(())
    }

    /// The lanes `host` has free now, counted only up to its free job slots
    /// (t-1251): admission skips a host whose job cap is full.
    fn free_lanes(&self, host: &str) -> Result<usize, StoreError> {
        let lanes = caps(&self.store, &self.config, &self.shared, host)?.lanes;
        let taking = host_lanes(&self.store, &self.config, &self.shared, host)?
            .taking
            .len();
        let mut free = (lanes as usize).saturating_sub(taking);
        if let Some(cap) = job_caps(&self.store, &self.config, &self.shared, host, lanes)?.cap {
            let used = self.shared.slots(host).jobs_in_use();
            free = free.min((cap as usize).saturating_sub(used));
        }
        Ok(free)
    }

    /// Drop the free-since entry of each host a reload took out of `[hosts]`,
    /// at the reload itself and not at some later reading, so a host added
    /// back under the same name starts its clock again (t-1235).
    pub(super) fn forget_removed_hosts(&mut self) {
        self.lanes_free_since
            .retain(|host, _| self.config.hosts.contains_key(host));
    }

    /// Read each host's free lanes into `lanes_free_since`: a connected host
    /// with a free lane keeps its entry or gets `now`; a full or
    /// disconnected host loses it, and a connected host with a free lane or
    /// build slot fires its `host:<name>:free` commitments. The tick calls
    /// this after it launches, so a lane that frees and refills between two
    /// watch passes still clears the entry (t-1235).
    pub(super) fn note_lanes(&mut self, now: Timestamp) -> Result<(), StoreError> {
        let hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        for host in hosts {
            let up = connected(&self.config, &self.shared, &host);
            let free = match up {
                true => self.free_lanes(&host)?,
                false => 0,
            };
            // A free lane or build slot fires `host:<name>:free` (roles.md
            // section 2a).
            let slots = self.shared.slots(&host);
            if up && (free > 0 || slots.in_use() < slots.cap() as usize) {
                self.store.fire_host_free(&host)?;
            }
            match free {
                0 => {
                    self.lanes_free_since.remove(&host);
                }
                _ => {
                    self.lanes_free_since.entry(host).or_insert(now);
                }
            }
        }
        Ok(())
    }

    /// Remember idle conditions only after a dispatch claim attempt.
    pub(super) fn note_idle_tick(&mut self, now: Timestamp) -> Result<(), StoreError> {
        // This reading follows the tick's claim attempt. Only a condition
        // present at two consecutive such readings has survived a full tick.
        let tickets = self.open_histories()?;
        let idle_now: BTreeSet<String> = self
            .watch_holds(now, &tickets)?
            .into_keys()
            .filter(|name| name.starts_with("idle:"))
            .collect();
        self.idle_ready = self.idle_pending.intersection(&idle_now).cloned().collect();
        self.idle_pending = idle_now;
        Ok(())
    }

    /// Each watch condition that holds now, with its detail.
    fn watch_holds(
        &mut self,
        now: Timestamp,
        tickets: &Histories,
    ) -> Result<BTreeMap<String, String>, StoreError> {
        let mut holds = BTreeMap::new();
        self.build_blockages.retain(|host, _| {
            self.config.hosts.contains_key(host) || host == crate::store::REVIEW_WORKER
        });
        for host in self
            .config
            .hosts
            .keys()
            .map(String::as_str)
            .chain([crate::store::REVIEW_WORKER])
        {
            let slots = self.shared.slots(host);
            let cap = slots.cap() as usize;
            let numbers = slots.numbers();
            let name = format!("build-blockage:{host}");
            if cap == 0 || numbers.len() < cap {
                self.build_blockages.remove(host);
                continue;
            }
            let ledger = self.store.slot_holds(host)?;
            let snapshot: BTreeMap<_, _> = numbers
                .into_iter()
                .map(|(number, key)| {
                    let started = ledger
                        .iter()
                        .find(|hold| hold.key == key)
                        .and_then(|hold| hold.started_ms);
                    (number, (key, started))
                })
                .collect();
            let entry = self
                .build_blockages
                .entry(host.to_string())
                .or_insert_with(|| (snapshot.clone(), now));
            if entry.0 != snapshot {
                // End the old alert before starting a new holder set's clock.
                self.store.condition_close(&name)?;
                *entry = (snapshot, now);
            }
            if now.0.saturating_sub(entry.1.0) >= 120 * 60_000 {
                let detail = entry
                    .0
                    .iter()
                    .map(|(number, (key, started))| {
                        let since = started.unwrap_or(entry.1.0).min(entry.1.0);
                        format!(
                            "slot {number}: {key}, held {} minutes",
                            now.0.saturating_sub(since) / 60_000
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                holds.insert(name, detail);
            }
        }
        // A ticket another condition holds waits on what that one's alert
        // names: no stall of its own while that condition is young. Past
        // [`STALL_MINUTES`] the ticket is stuck beyond what the alert said.
        let waiting: BTreeSet<TicketId> = self
            .store
            .open_conditions()?
            .into_iter()
            .filter(|open| !watched(&open.name))
            .filter(|open| (now.0 - open.since.0) / 60_000 < STALL_MINUTES)
            .flat_map(|open| open.tickets)
            .collect();
        // Only a running job or an open PR can stall (t-1160): a claim row
        // alone proves no job runs, as a hand run, a run mark or a lapsed
        // claim leaves one.
        let running = running_jobs(&self.config, &self.shared);
        let mut main_states: BTreeMap<String, Vec<(i64, bool)>> = BTreeMap::new();
        for change in self.store.main_changes_since(Timestamp(0))? {
            main_states
                .entry(change.repo)
                .or_default()
                .push((change.at.0, change.red));
        }
        for states in main_states.values_mut() {
            states.sort_by_key(|(at, _)| *at);
        }
        let waits = self.store.open_waits()?;
        // The stall window starts no earlier than the end of the last outage
        // of `yardd`: nothing ran during it, so no silence in it is the
        // ticket's (t-3008).
        let outage_end = self.store.outage()?.map(|outage| outage.to);
        for (ticket, events) in tickets {
            let id = ticket.id;
            let sighting = self.store.check_sighting(id)?;
            let latest_head = events.iter().rev().find(|event| head_event(event));
            let folded = crate::conductor::event_read::lenient_facts(&self.store, id)?;
            let current_head = folded
                .head
                .as_ref()
                .or(folded.pushed.as_ref())
                .map(|head| head.0.as_str())
                .or_else(|| latest_head.and_then(|head| head.payload["commit"].as_str()));
            let ci_running = sighting.is_some_and(|seen| {
                seen.still_running && latest_head.is_none_or(|head| seen.running_at >= head.at)
            });
            let check_running = self.store.unfinished_jobs(id)?.iter().any(|job| {
                job.kind == crate::ports::job_runner::JobKind::Check
                    && job.handle.is_some()
                    && job
                        .commit
                        .as_ref()
                        .is_none_or(|commit| current_head.is_none_or(|head| commit.0 == head))
            });
            let moving = running.contains(&id) || check_running || ci_running;
            let states = main_states.get(&ticket.repo);
            let red_at = |event: &EventRow| {
                states.is_some_and(|states| {
                    let at = states.partition_point(|(at, _)| *at <= event.at.0);
                    at > 0 && states[at - 1].1
                })
            };
            let green_seq = events
                .iter()
                .rev()
                .find(|event| event.name == "wait_ci.done")
                .map_or(0, |event| event.seq);
            let park_at_alert_role = self.store.open_park(id)?.is_some_and(|park| {
                self.store
                    .condition_only_role(&format!("churn:{id}"), &park.addressee)
            });
            if let Some((detail, last)) = churn(events, now, moving, park_at_alert_role, red_at)
                && !self.store.churn_acknowledged_through(id, green_seq, last)?
            {
                holds.insert(format!("churn:{id}"), detail);
            }
            if stopped(events).is_some()
                || waiting.contains(&id)
                || !(running.contains(&id) || pr_open(events))
                || self.store.is_held(id)?
            {
                continue;
            }
            let wait = waits.iter().find(|wait| wait.ticket == id);
            // An unparked ticket waiting for a build slot is not stalled:
            // the host-level blockage is the only notice for this wait.
            if !running.contains(&id)
                && (wait.is_some_and(|wait| wait.reason == "build_slot")
                    || self
                        .store
                        .slot_wait(id)?
                        .is_some_and(|wait| wait.since_ms.is_some()))
            {
                continue;
            }
            // A ticket waiting only on a merge hold (ship order, an overlap
            // ahead) runs no job and waits on that hold: no stall (t-1227).
            // The hold's clear is a ticket event, so the clock restarts there.
            if !running.contains(&id)
                && (merge_held(wait) || self.open_merge_gate(ticket, events)?)
            {
                continue;
            }
            // The one liveness rule (t-1167): a running job is judged by its
            // own activity as well, never by the ticket's events alone.
            let job = match running.contains(&id) {
                true => job_activity(&self.store, &self.config.jobs.state, id)?,
                false => None,
            };
            if !running.contains(&id) && self.checks_hold_stall(id, events, now)? {
                continue;
            }
            // A ticket queued for a lane on a connected host runs no job
            // (t-2774): none while that host has no lane or job slot free.
            // A lane that frees starts the quiet clock, so a ticket not picked
            // up within the window after it is still reported.
            let mut floor = outage_end;
            if let Some(host) = wait
                .filter(|wait| wait.reason == "lane_cap" && !running.contains(&id))
                .and_then(|wait| wait.host.as_deref())
                .filter(|host| connected(&self.config, &self.shared, host))
            {
                if self.free_lanes(host)? == 0 {
                    continue;
                }
                // A lane not yet noted free this pass starts its clock now.
                let free = self.lanes_free_since.get(host).copied().unwrap_or(now);
                floor = Some(floor.map_or(free, |end| end.max(free)));
            }
            if let Some(detail) = stall(events, job, now, wait, floor) {
                holds.insert(format!("stall:{id}"), detail);
            }
        }
        self.note_lanes(now)?;
        for host in self.config.hosts.keys() {
            // No entry: the host is full or not connected, so nothing is idle.
            let Some(free_since) = self.lanes_free_since.get(host).copied() else {
                continue;
            };
            let free = self.free_lanes(host)?;
            let only = only_marked(&self.config, &self.shared, host);
            let kind = kinds::host_kind(&self.config, &self.shared, host);
            let mut placeable: Vec<(TicketId, Timestamp)> = Vec::new();
            for wait in waits
                .iter()
                .filter(|wait| matches!(wait.reason.as_str(), "lane_cap" | "outranked"))
            {
                let Some((ticket, _)) = tickets.iter().find(|(ticket, _)| ticket.id == wait.ticket)
                else {
                    continue;
                };
                // Only a ticket admission could run here: its marks, its repo
                // served, a host of its kind, and not pinned to another host.
                let pin = pinned(&self.store.lane_records(ticket.id)?, &self.config);
                if mark_bar(ticket, host, only, false).is_none()
                    && serves(&self.config, &self.shared, host, &ticket.repo)
                    && kinds::kind_rule(&self.config, ticket).admits(kind)
                    && pin.is_none_or(|pin| pin == *host)
                    && !(self.next_needs_build_slot(ticket, host)?
                        && self.shared.slots(host).in_use()
                            >= self.shared.slots(host).cap() as usize)
                {
                    placeable.push((wait.ticket, wait.since));
                }
            }
            if let Some(detail) = idle(free, free_since, &placeable, now) {
                holds.insert(format!("idle:{host}"), detail);
            }
        }
        Ok(holds)
    }
}

impl Dispatcher {
    /// Whether a read under [`STALL_MINUTES`] old showed a check of `ticket`'s
    /// head running (t-1767). One still running once the wait is `[waits]
    /// ci_minutes` old holds nothing back: `ci:<repo>` names it then.
    fn checks_hold_stall(
        &self,
        ticket: TicketId,
        events: &[EventRow],
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let Some(seen) = self.store.check_sighting(ticket)? else {
            return Ok(false);
        };
        let minutes = |since: Timestamp| (now.0 - since.0) / 60_000;
        let limit = i64::from(self.config.waits.ci_minutes);
        let hung = seen.still_running
            && crate::conductor::wait_since(events).is_some_and(|since| minutes(since) >= limit);
        Ok(!hung && minutes(seen.running_at) < STALL_MINUTES)
    }

    /// An open overlap holds regardless of the stored wait. A merge hold or
    /// blocker explains quiet only when the merge is the next step.
    fn open_merge_gate(&self, ticket: &Ticket, events: &[EventRow]) -> Result<bool, StoreError> {
        use crate::conductor::{Step, overlap_open};
        Ok(overlap_open(events)
            || (self.next_step(ticket)? == Some(Step::Merge)
                && (self.store.merge_hold(ticket.id)?.is_some()
                    || !self.store.open_blockers(ticket.id)?.is_empty())))
    }

    /// The step `ticket` runs or waits at next, by its record alone.
    pub(super) fn next_step(
        &self,
        ticket: &Ticket,
    ) -> Result<Option<crate::conductor::Step>, StoreError> {
        use crate::conductor::{Position, place};
        let facts = crate::conductor::event_read::lenient_facts(&self.store, ticket.id)?;
        Ok(
            match place(self.config.shape(ticket), &facts, None).position {
                Position::Run(step) | Position::Wait { step, .. } => Some(step),
                _ => None,
            },
        )
    }

    /// Whether the step `ticket` runs next takes a build slot on `host`: the
    /// check, a command node, or a merge that waits on one of the repo's host
    /// checks there. A job node (build, fix, review, verify...) needs only a
    /// lane and a job slot (t-1251).
    fn next_needs_build_slot(&self, ticket: &Ticket, host: &str) -> Result<bool, StoreError> {
        use crate::conductor::Step;
        let Some(step) = self.next_step(ticket)? else {
            return Ok(false);
        };
        Ok(match step {
            Step::Check | Step::Command => true,
            Step::Merge => self
                .config
                .repos
                .get(&ticket.repo)
                .is_some_and(|repo| repo.host_checks.iter().any(|check| check.host == host)),
            _ => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn churn(events: &[EventRow]) -> Option<String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        super::churn(events, Timestamp(now), false, false, |_| false).map(|(detail, _)| detail)
    }

    const MIN: i64 = 60_000;

    fn event(seq: i64, name: &str, payload: serde_json::Value, at: i64) -> EventRow {
        EventRow {
            seq,
            ticket: TicketId(1),
            name: name.to_string(),
            payload,
            at: Timestamp(at),
        }
    }

    fn named(names: &[&str]) -> Vec<EventRow> {
        names
            .iter()
            .enumerate()
            .map(|(seq, name)| event(seq as i64, name, json!({}), 0))
            .collect()
    }

    fn park(seq: i64, reason: &str) -> EventRow {
        event(seq, "parked", json!({"step": "build", "reason": reason}), 0)
    }

    #[test]
    fn repeated_test_churn_uses_local_and_ci_failures_but_not_verdict_jobs() {
        let events = vec![
            event(
                1,
                "check.failed",
                json!({"commit":"c1", "tests":["test_a"]}),
                0,
            ),
            event(
                2,
                "ci.tests_failed",
                json!({"commit":"c2", "tests":["test_a"]}),
                0,
            ),
            event(
                3,
                "wait_ci.failed",
                json!({"commit":"c3", "new":["test_a", "ci/build ended failure"], "jobs":["ci/build ended failure"]}),
                0,
            ),
        ];
        let (detail, last) = super::churn(&events, Timestamp(0), true, false, |_| false).unwrap();
        assert!(detail.contains("test_a"));
        assert_eq!(last, 3);
        let job_only: Vec<_> = (1..=3).map(|seq| event(seq, "wait_ci.failed", json!({"commit":seq.to_string(), "new":["ci/build ended failure"], "jobs":["ci/build ended failure"]}), 0)).collect();
        assert_eq!(
            super::churn(&job_only, Timestamp(0), true, false, |_| false),
            None
        );
        for name in ["head.adopted", "check.repaired"] {
            let mut interrupted = events.clone();
            interrupted.insert(2, event(4, name, json!({"commit":"other"}), 0));
            assert_eq!(
                super::churn(&interrupted, Timestamp(0), true, false, |_| false),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn a_ticket_with_no_event_for_45_minutes_is_stalled() {
        let events = vec![event(1, "claim.done", json!({}), 0)];
        assert_eq!(stall(&events, None, Timestamp(44 * MIN), None, None), None);
        let detail = stall(&events, None, Timestamp(45 * MIN), None, None).unwrap();
        assert!(detail.contains("claim.done at 45 minutes ago"), "{detail}");
        assert_eq!(stall(&[], None, Timestamp(99 * MIN), None, None), None);
    }

    /// t-1167: a running job's own activity inside the window keeps its
    /// ticket live; quiet past it, the stall holds and says so.
    #[test]
    fn a_running_jobs_own_activity_decides_its_stall() {
        let events = vec![event(1, "job.model_picked", json!({}), 0)];
        let live = Some(Timestamp(10 * MIN));
        assert_eq!(stall(&events, live, Timestamp(54 * MIN), None, None), None);
        // A recent ticket event does not keep a quiet running job live.
        let busy = vec![event(1, "job.model_picked", json!({}), 50 * MIN)];
        assert!(stall(&busy, live, Timestamp(55 * MIN), None, None).is_some());
        let detail = stall(&events, live, Timestamp(55 * MIN), None, None).unwrap();
        assert!(detail.contains("last wrote 45 minutes ago"), "{detail}");
    }

    #[test]
    fn repeated_workflow_edit_parks_do_not_raise_churn() {
        let events = vec![park(1, "workflow_edit"), park(2, "workflow_edit")];
        assert_eq!(churn(&events), None);
    }

    #[test]
    fn the_same_park_reason_twice_in_a_row_is_churn() {
        let twice = vec![
            park(1, "tests_failed"),
            event(2, "unparked", json!({}), 0),
            park(3, "tests_failed"),
        ];
        assert!(churn(&twice).unwrap().contains("both tests_failed"));
        let other = vec![park(1, "tests_failed"), park(2, "review_split")];
        assert_eq!(churn(&other), None);
        assert_eq!(churn(&[park(1, "tests_failed")]), None);
    }

    #[test]
    fn recent_review_completion_does_not_raise_merge_churn() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let events = vec![
            event(1, "wait_ci.merged_main", json!({}), now - 10 * MIN),
            event(2, "merge.repair_started", json!({}), now - 9 * MIN),
            event(
                3,
                "wait_ci.merged_main_before_rerun",
                json!({}),
                now - 8 * MIN,
            ),
            event(4, "review.done", json!({}), now - 1_000),
        ];
        assert_eq!(churn(&events), None);
    }

    #[test]
    fn three_main_merges_or_repairs_with_no_green_head_are_churn() {
        let three = named(&[
            "wait_ci.done",
            "wait_ci.merged_main",
            "merge.repair_started",
            "merge.repaired",
            "wait_ci.merged_main_before_rerun",
        ]);
        assert!(churn(&three).unwrap().contains("3 times"));
        let two = named(&["wait_ci.merged_main", "merge.repair_started"]);
        assert_eq!(churn(&two), None);
        // A green head starts the count again.
        let green = named(&[
            "wait_ci.merged_main",
            "wait_ci.merged_main",
            "wait_ci.done",
            "wait_ci.merged_main",
        ]);
        assert_eq!(churn(&green), None);
    }

    #[test]
    fn free_lanes_while_a_ticket_waits_10_minutes_are_idle() {
        let waits = [(TicketId(7), Timestamp(0))];
        assert_eq!(idle(1, Timestamp(0), &waits, Timestamp(9 * MIN)), None);
        assert_eq!(idle(0, Timestamp(0), &waits, Timestamp(10 * MIN)), None);
        // A lane freed 20 s ago is not idle, however old the queue.
        let fresh = Timestamp(30 * MIN - 20_000);
        assert_eq!(idle(1, fresh, &waits, Timestamp(30 * MIN)), None);
        let detail = idle(2, Timestamp(0), &waits, Timestamp(10 * MIN)).unwrap();
        assert!(
            detail.contains("2 lanes free") && detail.contains("t-7"),
            "{detail}"
        );
    }

    #[test]
    fn a_pr_is_open_from_its_open_until_a_merge_or_close() {
        assert!(!pr_open(&named(&["claim.done"])));
        assert!(pr_open(&named(&["open_pr.done", "wait_ci.done"])));
        assert!(!pr_open(&named(&["open_pr.done", "merge.done"])));
        assert!(!pr_open(&named(&["open_pr.done", "after_merge.pr_closed"])));
    }
}
