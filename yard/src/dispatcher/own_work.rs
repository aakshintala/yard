//! Hosts kept for their own work while new ordinary work is placed or moved.
//! This never reserves a build slot or displaces an already placed ticket.

use super::*;
use crate::types::Priority;

/// Whether a ticket is specifically for this host, by mark or label.
fn own(config: &Config, shared: &Shared, ticket: &Ticket, host: &str) -> bool {
    ticket.host_mark.as_deref() == Some(host)
        || matches!(kind_rule(config, ticket), KindRule::Needs { kind, .. }
            if Some(kind) == host_kind(config, shared, host))
}

/// Whether ordinary work must stay off `host` (order.md section 3). Both
/// placement and wait moves use this read; the build queue itself is unchanged.
pub(super) fn has_own_work(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    host: &str,
) -> Result<bool, StoreError> {
    let kind = host_kind(config, shared, host);
    let scoped = config.repos.values().any(|repo| {
        repo.host_checks.iter().any(|check| check.host == host)
            || kind.is_some_and(|kind| repo.host_for_label.values().any(|named| *named == kind))
    });
    let level = store.effective_priority(ticket.id)?.level;
    if !scoped
        || own(config, shared, ticket, host)
        || level == Priority::Urgent
        || (ticket.fixes_main && shared.lock().red.contains(&ticket.repo))
    {
        return Ok(false);
    }

    // The gate knows checks queued inside a running pass, including ones
    // whose ticket's lane is on another host. Do not infer them from lanes.
    let needs = shared.slots(host).work_needs();
    let active: BTreeSet<_> = needs.iter().filter_map(|need| need.ticket).collect();
    let jobs = shared.slots(host).job_tickets();
    let waits: BTreeSet<_> = store
        .open_waits()?
        .into_iter()
        .filter(|wait| {
            wait.host.as_deref() == Some(host)
                && (wait.reason == "build_slot"
                    || (wait.reason == "merge" && wait.cause.as_deref() == Some("host_check")))
        })
        .map(|wait| wait.ticket)
        .collect();
    let mut candidates: BTreeSet<_> = store
        .ready_ordered()?
        .into_iter()
        .map(|(t, _)| t.id)
        .collect();
    candidates.extend(store.held_by(&holder(host))?);
    candidates.extend(active.iter().copied());
    candidates.extend(jobs.iter().copied());
    candidates.extend(waits.iter().copied());
    candidates.extend(shared.slots(host).job_waiting());
    for id in candidates {
        if id == ticket.id || store.effective_priority(id)?.level > level {
            continue;
        }
        let other = store.ticket(id)?;
        let events = store.lane_records(id)?;
        if other.state != TicketState::Open
            || store.is_held(id)?
            || !store.open_blockers(id)?.is_empty()
            || stopped(&events).is_some()
        {
            continue;
        }
        let on = pinned(&events, config);
        let host_check = (active.contains(&id) || waits.contains(&id))
            && on.as_deref().unwrap_or(&config.service.host) != host
            && config
                .repos
                .get(&other.repo)
                .is_some_and(|repo| repo.host_checks.iter().any(|check| check.host == host));
        if host_check {
            if waits.contains(&id) {
                return Ok(true);
            }
            if needs
                .iter()
                .any(|need| need.ticket == Some(id) && need.first)
            {
                return Ok(true);
            }
            // Restored slot promises predate the live check's `first` flag.
            // Use the unfinished job's recorded kind and host in that case.
            for job in store.unfinished_jobs(id)? {
                if job.kind == JobKind::Check && store.job_host(&job.key)?.as_deref() == Some(host)
                {
                    return Ok(true);
                }
            }
        }
        if !own(config, shared, &other, host) || on.as_deref().is_some_and(|on| on != host) {
            continue;
        }
        if active.contains(&id) || jobs.contains(&id) {
            return Ok(true);
        }
        if !serves(config, shared, host, &other.repo) || shared.lock().launch_paused(&other.repo) {
            continue;
        }
        // A completed job waiting only for CI or merge is not work for the
        // host. A ready, unclaimed ticket may still carry that wait row.
        if let Some(wait) = store.open_wait(id)?
            && matches!(
                wait.reason.as_str(),
                "ci" | "ci_queued" | "merge" | "merge_lock" | "main_red"
            )
        {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}
