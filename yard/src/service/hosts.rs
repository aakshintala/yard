//! A lane host that went away: when it counts as down, the alert once it
//! has been down `[service] host_alert_secs`, and `yard host forget`.
//! See `docs/design/worker.md`, section 5.

use std::collections::BTreeSet;

use crate::conductor::{ConductorError, ParkReason};
use crate::config::Config;
use crate::dispatcher;
use crate::ports::PortError;
use crate::ports::job_runner::Usage;
use crate::store::alerts::{ANY_REMOTE, AlertKind, Raise};
use crate::store::cards::{host_back, host_card, host_legacy_prefix, host_refused};
use crate::store::machine_asks::ASLEEP;
use crate::store::{REVIEW_WORKER, Reason, Store, StoreError, TicketState, UnfinishedJob};
use crate::types::{TicketId, Timestamp};

use super::{Shared, holder};

/// How long past a host's lease `yard host forget` waits: longer than the
/// supervisors' 10 s check, so every job there has stopped.
pub(crate) const FORGET_GRACE_MS: i64 = 60_000;

/// The open tickets placed on `host`, in id order.
pub(crate) fn placed_on(store: &Store, host: &str) -> Result<Vec<TicketId>, StoreError> {
    let mut found = Vec::new();
    for ticket in store.list_tickets()? {
        if ticket.state == TicketState::Open && store.placed_on(ticket.id)?.as_deref() == Some(host)
        {
            found.push(ticket.id);
        }
    }
    Ok(found)
}

/// Every ticket that waits on `host`, placed there or not, as `ticket_waits`
/// has it: a host check's ticket is placed elsewhere.
pub(crate) fn waiting_on(store: &Store, host: &str) -> Result<Vec<TicketId>, StoreError> {
    let reasons = [Reason::Host, Reason::HostWaking, Reason::HostSpend].map(Reason::name);
    let waits = store.open_waits()?.into_iter();
    Ok(waits
        .filter(|wait| {
            reasons.contains(&wait.reason.as_str()) && wait.host.as_deref() == Some(host)
        })
        .map(|wait| wait.ticket)
        .collect())
}

/// The tickets an outage of `host` holds: those placed on it and those
/// [`waiting_on`] it, each once.
pub(crate) fn held_up_by(store: &Store, host: &str) -> Result<BTreeSet<TicketId>, StoreError> {
    let mut held: BTreeSet<TicketId> = placed_on(store, host)?.into_iter().collect();
    held.extend(waiting_on(store, host)?);
    Ok(held)
}

/// Every ticket, open or closed, that `yard host forget` took from `host`.
pub(crate) fn forgotten_on(store: &Store, host: &str) -> Result<Vec<TicketId>, StoreError> {
    store.forgotten_on(host)
}

/// Every ticket, open or closed, that `yard ticket mark` moved off `host` and
/// that is not placed on it now: its worktree there is left over and not the
/// ticket's (parks.md section 3, "The old host"). A ticket moved back is
/// placed on `host` again, and the conductor replaces its worktree there.
pub fn moved_from(store: &Store, host: &str) -> Result<Vec<TicketId>, StoreError> {
    store.moved_from(host)
}

/// The tickets whose worktrees a registering worker on `host` removes,
/// each once, ahead of any other call: those [`forgotten_on`] it, those
/// [`moved_from`] it, and those [`check_worktrees_left_on`] it, which come
/// back apart too, as [`note_removed`] takes them.
pub(crate) fn left_on(
    store: &Store,
    config: &Config,
    host: &str,
) -> Result<(Vec<TicketId>, Vec<TicketId>), StoreError> {
    let mut tickets = forgotten_on(store, host)?;
    let checked = check_worktrees_left_on(store, config, host)?;
    for ticket in moved_from(store, host)?.into_iter().chain(checked.clone()) {
        if !tickets.contains(&ticket) {
            tickets.push(ticket);
        }
    }
    Ok((tickets, checked))
}

/// Record `ticket`'s check worktrees on `host` removed when it is one of
/// `checked`, the second list [`left_on`] gave, once its removal is done.
pub(crate) fn note_removed(
    store: &Store,
    checked: &[TicketId],
    ticket: TicketId,
    host: &str,
) -> Result<(), StoreError> {
    match checked.contains(&ticket) {
        true => check_worktree_removed(store, ticket, host),
        false => Ok(()),
    }
}

/// Every closed ticket whose worktrees on `host` a host check may have left
/// and no `after_merge.check_worktree_removed` says are gone: one a host
/// check made a checkout of on `host` (a recorded `host_check.worktree_made`,
/// or a receipt), and, for a ticket from before that event, any that ran a
/// check job in a repo whose `host_checks` name `host`, since a failed or
/// interrupted check left no receipt (repos.md section 2, t-1065). The close
/// removes them when the host answers; these are what a close could not
/// reach, what a return left, or what was closed before closes removed them.
/// A returned ticket keeps its own worktree where it is placed
/// ([`keeps_worktree_on`]), so only its scratch checkout is taken there.
pub(crate) fn check_worktrees_left_on(
    store: &Store,
    config: &Config,
    host: &str,
) -> Result<Vec<TicketId>, StoreError> {
    let mut found: Vec<TicketId> = store
        .closed_checked_on(host)?
        .into_iter()
        .map(|(ticket, _)| ticket)
        .collect();
    let legacy = config
        .repos
        .iter()
        .any(|(_, repo)| repo.host_checks.iter().any(|check| check.host == host));
    if legacy {
        for (ticket, repo) in store.closed_with_check_jobs_unswept_on(host)? {
            let named = config
                .repos
                .get(&repo)
                .is_some_and(|repo| repo.host_checks.iter().any(|check| check.host == host));
            if named && !found.contains(&ticket) {
                found.push(ticket);
            }
        }
    }
    Ok(found)
}

/// Whether `ticket` was returned and is placed on `host`: it keeps its own
/// worktree there, so only its scratch checkout is removed from that host.
pub(crate) fn keeps_worktree_on(
    store: &Store,
    ticket: TicketId,
    host: &str,
) -> Result<bool, StoreError> {
    let returned = store
        .last_event_named(ticket, crate::store::TICKET_RETURNED)?
        .is_some();
    Ok(returned && store.placed_on(ticket)?.as_deref() == Some(host))
}

/// The event that records a ticket's worktrees on a host check's host gone.
pub(crate) const CHECK_WORKTREE_REMOVED: &str = "after_merge.check_worktree_removed";

/// Record that `ticket`'s worktrees on `host` are gone, as its close would.
pub(crate) fn check_worktree_removed(
    store: &Store,
    ticket: TicketId,
    host: &str,
) -> Result<(), StoreError> {
    store
        .append_event(
            ticket,
            CHECK_WORKTREE_REMOVED,
            &serde_json::json!({"host": host}),
        )
        .map(|_| ())
}

/// When `host` went down, in ms since the epoch. `None` for a connected or
/// in-process host. A host whose worker has not connected since `yardd`
/// started counts as down from that start when its worker was refused or a
/// ticket is placed on it or waits on it, and shows `None` otherwise
/// (D-59-1, D-1471-1).
pub(crate) fn down_since(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Option<i64>, StoreError> {
    if !config.remote(host) || shared.workers.get(host).is_some() {
        return Ok(None);
    }
    // Only the pass over rented machines can tell one that sleeps from one
    // that is down (machines.md section 3).
    if config.hosts.get(host).is_some_and(|h| h.rented.is_some()) {
        return match store.live_rented_machine(host)? {
            Some(machine) => Ok(store.machine_watch(machine.id)?.down_since),
            None => Ok(None),
        };
    }
    if let Some(at) = shared.workers.down_since(host) {
        return Ok(Some(at));
    }
    let refused = shared
        .workers
        .sent(host)
        .is_some_and(|sent| sent.refused.is_some());
    let down = refused || !held_up_by(store, host)?.is_empty();
    Ok(down.then(|| shared.workers.started()))
}

/// When the review worker went down, as [`down_since`] for a host: `None`
/// before `yard review trust-on` or while it is connected, and from
/// `yardd`'s start while it has not connected since (D-63-1, item 2).
pub(crate) fn review_down_since(store: &Store, shared: &Shared) -> Result<Option<i64>, StoreError> {
    if !store.review_trusted()? || shared.workers.get(REVIEW_WORKER).is_some() {
        return Ok(None);
    }
    Ok(Some(
        shared
            .workers
            .down_since(REVIEW_WORKER)
            .unwrap_or_else(|| shared.workers.started()),
    ))
}

/// When `host`'s lease ends in `yardd`'s view, in ms since the epoch:
/// `worker_lease_secs` after the last ack it sent, or after `yardd` started
/// when it sent none since (D-59-1).
pub fn lease_end(config: &Config, shared: &Shared, host: &str) -> i64 {
    let from = shared
        .workers
        .last_ack(host)
        .unwrap_or_else(|| shared.workers.started());
    from + config.service.worker_lease_secs as i64 * 1000
}

/// `yard job stop` at `now` on a job of `host`, whose worker is not
/// connected (D-857-1): `Ok` with why the job has stopped once the host's
/// lease has ended, as every supervisor there stops its job then; `Err` with
/// the refusal before that, naming when the lease ends. A host whose jobs can
/// outlive the lease is refused until it registers, which ends a job it
/// lost: one whose worker's `capacity` said its jobs run as the worker's own
/// user (`split` false, D-1254-1), sent none with the field, or sent none in
/// this run. There a job is the worker's user and can write the lease file
/// its supervisor reads (worker.md section 7), so it may outlive the lease.
pub(crate) fn stop_while_down(
    config: &Config,
    shared: &Shared,
    host: &str,
    now: i64,
) -> Result<String, String> {
    let down = format!(
        "the worker for {host} is not connected",
        host = crate::config::shown_host(host)
    );
    if !shared.workers.split(host).unwrap_or(false) {
        return Err(format!(
            "{down}, and its jobs can outlive its lease: the job is stopped when it registers"
        ));
    }
    let end = lease_end(config, shared, host);
    let at = crate::store::cards::clock_words(Timestamp(end), Timestamp(now));
    match now >= end {
        true => Ok(format!(
            "the host is unreachable and its lease ended at {at}, so the job has stopped"
        )),
        false => Err(format!(
            "{down}: its lease ends at {at}, in {} s; a stop after then ends the job",
            (end - now + 999) / 1000
        )),
    }
}

/// A job stop's outcome `stopped`, with a host whose worker is not
/// connected judged by [`stop_while_down`] at `now`; its refusal is the
/// runner's error.
pub(crate) fn stop_or_lease(
    stopped: Result<crate::cli::JobStop, ConductorError>,
    config: &Config,
    shared: &Shared,
    now: i64,
) -> Result<crate::cli::JobStop, ConductorError> {
    match stopped {
        Err(ConductorError::Port(PortError::HostDown { host })) => {
            stop_while_down(config, shared, &host, now)
                .map(crate::cli::JobStop::Gone)
                .map_err(|message| {
                    ConductorError::Port(PortError::Failed {
                        port: "job_runner",
                        message,
                    })
                })
        }
        other => other,
    }
}

/// Whether `host` has been down past `host_alert_secs` at `now`.
pub(crate) fn alerting(config: &Config, down_since: Option<i64>, now: i64) -> bool {
    down_since.is_some_and(|at| now - at >= config.service.host_alert_secs as i64 * 1000)
}

/// The key of the card that `host` is down.
pub(crate) fn down_key(host: &str) -> String {
    format!("host {host}")
}

/// Post and log one alert for each host down past `host_alert_secs`, once
/// per time it went down, and close the card of each host whose worker
/// has registered since (console-api.md Amendment 14).
pub fn alert_down(store: &Store, config: &Config, shared: &Shared, now: i64) {
    store.set_runner_up(true); // Activations do not depend on the lane worker.
    let review = REVIEW_WORKER.to_string();
    let hosts = config.hosts.keys().chain(std::iter::once(&review));
    for host in hosts {
        if config.hosts.get(host).is_some_and(|h| h.rented.is_some()) {
            continue;
        }
        let is_review = host == &review;
        let since = match is_review {
            true => review_down_since(store, shared),
            false => down_since(store, config, shared, host),
        };
        let since = match since {
            Ok(since) => since,
            Err(error) => {
                eprintln!("yardd: reading whether {host} is down: {error}");
                continue;
            }
        };
        // The card closes when a worker is there, not when `since` is empty:
        // after a restart a host with no worker and no ticket placed on it
        // shows `None` too, and nothing has registered.
        let connected = !(is_review || config.remote(host)) || shared.workers.get(host).is_some();
        if connected {
            let back = host_back(host, is_review);
            let ended = store.end_alerts(&down_key(host), &back).and_then(|_| {
                store.close_card(
                    &down_key(host),
                    Some(&host_legacy_prefix(host, is_review)),
                    &back,
                )
            });
            if let Err(error) = ended {
                eprintln!("yardd: closing the alert for {host}: {error}");
            }
        }
        if !alerting(config, since, now) {
            continue;
        }
        let Some(since) = since else { continue };
        let refused = shared.workers.sent(host).and_then(|sent| sent.refused);
        if shared.lock().down_alerted.get(host) == Some(&since) {
            // The worker may have been refused after the card opened.
            tell_refused(store, shared, host, is_review, refused.as_deref());
            continue;
        }
        let waiting = match is_review {
            true => 0,
            false => held_up_by(store, host)
                .map(|tickets| tickets.len())
                .unwrap_or(0),
        };
        let forgetter = store.set_up_role(config.alerts.host.first(), None);
        let card = host_card(
            host,
            is_review,
            Timestamp(since),
            Timestamp(now),
            waiting,
            forgetter.as_deref(),
            &crate::store::Labels::marks(),
        );
        // A worker yardd refused (another version) is down for that reason.
        let card = match &refused {
            Some(reason) => host_refused(card, reason),
            None => card,
        };
        eprintln!("yardd: alert: {}", card.first);
        // An alert or a card already open for this host, from before a
        // restart, stands.
        let posted = match store
            .open_card_or_legacy(&down_key(host), Some(&host_legacy_prefix(host, is_review)))
        {
            Ok(Some(_)) => {
                tell_refused(store, shared, host, is_review, refused.as_deref());
                Ok(())
            }
            Ok(None) => store
                .raise_alert(Raise {
                    kind: AlertKind::Host,
                    key: down_key(host),
                    card,
                    ticket: None,
                    subject: None,
                    // After a restart, before the worker has registered, the
                    // host's address is not known: no waiter from an address
                    // counts.
                    away: shared
                        .workers
                        .addr(host)
                        .or_else(|| Some(ANY_REMOTE.to_string())),
                })
                .map(|_| ()),
            Err(error) => Err(error),
        };
        match posted {
            Ok(()) => {
                let mut state = shared.lock();
                state.down_alerted.insert(host.clone(), since);
                if let Some(reason) = refused {
                    state.down_refused.insert(host.clone(), reason);
                }
            }
            Err(error) => eprintln!("yardd: posting the alert for {host}: {error}"),
        }
    }
}

/// A worker refused after (or before a restart, while) the host's down card
/// opened: its reason goes into the card's thread once, so the card says what
/// to do and not only that the host is down (t-719).
fn tell_refused(
    store: &Store,
    shared: &Shared,
    host: &str,
    is_review: bool,
    refused: Option<&str>,
) {
    let Some(reason) = refused else { return };
    if shared.lock().down_refused.get(host).map(String::as_str) == Some(reason) {
        return;
    }
    let text = format!("Its worker was refused: {reason}.");
    match store.note_card(
        &down_key(host),
        Some(&host_legacy_prefix(host, is_review)),
        &text,
    ) {
        Ok(_) => {
            shared
                .lock()
                .down_refused
                .insert(host.to_string(), reason.to_string());
        }
        Err(error) => eprintln!("yardd: telling {host}'s alert it was refused: {error}"),
    }
}

/// `yard host forget <host>` at `now`: refused while `host`'s worker is
/// connected or before its lease has ended plus [`FORGET_GRACE_MS`]. Then
/// every open ticket placed on `host` parks with `host_lost`, its claim by
/// `host`'s passes is released, and every job `yardd` holds unfinished there
/// ends. Returns the tickets it parked.
pub(crate) fn forget(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    by: &str,
    now: i64,
) -> Result<Vec<TicketId>, String> {
    let read = |error: StoreError| error.to_string();
    if !config.remote(host) {
        return Err(format!(
            "{host} is not a worker host in [hosts]: there is nothing to forget"
        ));
    }
    let asleep = || {
        let machine = store.live_rented_machine(host)?;
        Ok::<_, StoreError>(machine.is_some_and(|machine| machine.wanted == ASLEEP))
    };
    let refused = || {
        format!(
            "{host} is asleep, not gone, and its disk holds its tickets' work: to give it up, \
             run yard host delete {host}"
        )
    };
    if asleep().map_err(read)? {
        return Err(refused());
    }
    // Held to the end: a worker that registers meanwhile waits, so none
    // renews the lease or takes a job while the tickets are parked.
    let registration = shared.workers.registering(host);
    let _registering = registration
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if shared.workers.get(host).is_some() {
        return Err(format!("{host}'s worker is connected"));
    }
    let allowed = lease_end(config, shared, host) + FORGET_GRACE_MS;
    if now < allowed {
        return Err(format!(
            "{host}'s lease has not ended: forget is allowed from {allowed} ms since the epoch, \
             in {} s",
            (allowed - now + 999) / 1000
        ));
    }
    let seen =
        format!("{by} ran yard host forget {host}: the host is gone, and its worktree with it");
    // Read again in the transaction that parks: a sleep asked for since the
    // first read is seen here, and one asked for from here on waits.
    let parked = store.atomically(|| match asleep()? {
        true => Ok(None),
        false => park_lost(store, host, &seen).map(Some),
    });
    let Some(tickets) = parked.map_err(read)? else {
        return Err(refused());
    };
    end_lost_jobs(store, shared, host, &format!("yard host forget {host}")).map_err(read)?;
    Ok(tickets)
}

/// Park every open ticket placed on `host` with `host_lost`, and release the
/// claims its passes hold. Returns the tickets it parked.
pub(crate) fn park_lost(
    store: &Store,
    host: &str,
    seen: &str,
) -> Result<Vec<TicketId>, StoreError> {
    let tickets = placed_on(store, host)?;
    for id in &tickets {
        dispatcher::park_here(store, *id, ParkReason::HostLost, seen.to_string())?;
        store.release_claim(*id, &holder(host))?;
    }
    Ok(tickets)
}

/// End every job `yardd` holds unfinished on `host` as lost, for `why`.
pub(crate) fn end_lost_jobs(
    store: &Store,
    shared: &Shared,
    host: &str,
    why: &str,
) -> Result<(), StoreError> {
    end_as_lost(store, shared, host, store.unfinished_jobs_on(host)?, why)
}

/// The unfinished jobs that run on `host` itself: not a review its lane sent
/// to the review worker, but a check another host's lane sent here.
pub(crate) fn jobs_there(store: &Store, host: &str) -> Result<Vec<UnfinishedJob>, StoreError> {
    let mut jobs = store.unfinished_jobs_placed_on(host)?;
    jobs.retain(|job| !job.to_review_worker);
    Ok(jobs)
}

/// End [`jobs_there`] as lost, for `why`.
pub(crate) fn end_jobs_there(
    store: &Store,
    shared: &Shared,
    host: &str,
    why: &str,
) -> Result<(), StoreError> {
    end_as_lost(store, shared, host, jobs_there(store, host)?, why)
}

fn end_as_lost(
    store: &Store,
    shared: &Shared,
    host: &str,
    jobs: Vec<UnfinishedJob>,
    why: &str,
) -> Result<(), StoreError> {
    let slots = shared.slots(host);
    for job in jobs {
        slots.free_key(&job.key);
        store.end_job_unfenced(&job.key, &format!("lost: {why}"), (None, Usage::default()))?;
        shared.stopped(&job.key);
    }
    Ok(())
}
