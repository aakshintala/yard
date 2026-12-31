//! What a rented host's machine is still needed for (machines.md section 3).
//!
//! Edit it for: which work keeps such a machine up, which waits do not, and
//! the row a ticket gets while its machine is not up. The idle rule and the
//! wake (`service/machines/pass/idle.rs`) and the dispatcher's wait rows all
//! read it here, so they cannot disagree.

use super::hosts::connected;
use super::passes::{merge_wait_stands, stands_down};
use super::sleeping::{held, may_wake};
use super::waits;
use crate::config::{Config, shown_host};
use crate::service::deploy::HostUpdate;
use crate::service::{Shared, State, hosts};
use crate::store::machine_asks::UP;
use crate::store::{OpenWait, Reason, Store, StoreError, Waiting};
use crate::types::TicketId;

/// How much a rented host is needed, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Need {
    Nothing,
    /// Only a pass looks at a ticket there. A ticket waiting elsewhere is
    /// looked at again and again, so one look at a pass says nothing.
    Passing,
    Work,
}

/// Whether `open` waits on something that ends without the ticket's host and
/// that yard sees end: checks, a read of GitHub, a red main, a pause, a merge
/// hold. Every other wait ends only when the step runs again.
pub(crate) fn waits_elsewhere(
    store: &Store,
    config: &Config,
    state: &State,
    open: &OpenWait,
) -> Result<bool, StoreError> {
    let is = |reason: Reason| open.reason == reason.name();
    if is(Reason::Ci) || is(Reason::CiQueued) || is(Reason::Github) {
        return Ok(true);
    }
    let repo = store.ticket(open.ticket)?.repo;
    if is(Reason::MainRed) {
        return Ok(state.red.contains(&repo));
    }
    if is(Reason::Paused) {
        return Ok(state.launch_paused(&repo));
    }
    if !is(Reason::Merge) {
        return Ok(false);
    }
    match open.cause.as_deref() {
        Some(waits::RELEASE_RED) => Ok(state.release_red(&repo).is_some()),
        Some(waits::MERGE_HOLD | waits::OVERLAP) => merge_wait_stands(store, config, open),
        _ => Ok(false),
    }
}

/// What the ticket `id`, placed on `host`, needs of it.
fn ticket_need(
    store: &Store,
    config: &Config,
    state: &State,
    id: TicketId,
    closing: bool,
) -> Result<Need, StoreError> {
    if closing {
        return Ok(Need::Work);
    }
    // One on `host` was already counted: these run elsewhere, a review say.
    if stands_down(store, id, false)? || !store.unfinished_jobs(id)?.is_empty() {
        return Ok(Need::Nothing);
    }
    let open = store.open_wait(id)?;
    if let Some(open) = &open
        && waits_elsewhere(store, config, state, open)?
    {
        return Ok(Need::Nothing);
    }
    let only_a_pass = open.is_none_or(|open| {
        [Reason::Tick, Reason::Pass]
            .iter()
            .any(|reason| open.reason == reason.name())
    });
    Ok(match only_a_pass && state.running.contains(&id) {
        true => Need::Passing,
        false => Need::Work,
    })
}

/// Whether anything needs `host`'s machine up: the rule for idle.
pub(crate) fn host_need(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
) -> Result<Need, StoreError> {
    let slots = shared.slots(host);
    if slots.in_use() + slots.jobs_in_use() + slots.queued() > 0
        || !slots.job_waiting().is_empty()
        || !hosts::jobs_there(store, host)?.is_empty()
        || store.deploy()?.is_some()
    {
        return Ok(Need::Work);
    }
    // Its worker is refused and stays so: being up gets no ticket further.
    if shared.helpers.update_of(host) == Some(HostUpdate::Failed) {
        return Ok(Need::Nothing);
    }
    let placed = hosts::placed_on(store, host)?;
    // A ready ticket that would be placed there, or a check another ticket's
    // merge runs there.
    // One held by the monthly limit gets no more of the machine.
    let from_outside = |open: &OpenWait| {
        open.host.as_deref() == Some(host)
            && !placed.contains(&open.ticket)
            && open.cause.as_deref() != Some(waits::LIMIT)
    };
    if store.open_waits()?.iter().any(from_outside) {
        return Ok(Need::Work);
    }
    let closing = store.close_requested()?;
    let state = shared.lock().clone();
    let mut need = Need::Nothing;
    for id in placed {
        need = need.max(ticket_need(
            store,
            config,
            &state,
            id,
            closing.contains(&id),
        )?);
    }
    Ok(need)
}

/// The first ticket whose recorded wait asks for `host`'s sleeping machine:
/// its worktree is there, or its merge runs a check there. One held by the
/// price asks too, since only the wake reads it again.
pub(crate) fn asks_to_wake(store: &Store, host: &str) -> Result<Option<TicketId>, StoreError> {
    let asks = |open: &OpenWait| {
        open.host.as_deref() == Some(host)
            && (open.reason == Reason::HostWaking.name()
                || (open.reason == Reason::HostSpend.name()
                    && open.cause.as_deref() == Some(waits::PRICE))
                || open.cause.as_deref() == Some(waits::HOST_CHECK))
    };
    Ok(store
        .open_waits()?
        .into_iter()
        .filter(asks)
        .map(|open| open.ticket)
        .min())
}

/// The row of a ticket its host refused because the host is not connected:
/// `row`, unless a rented machine is asleep or on its way up. `None` leaves
/// the open row, which waits on something elsewhere.
pub(super) fn refused_row(
    store: &Store,
    config: &Config,
    shared: &Shared,
    state: &State,
    id: TicketId,
    row: Waiting,
) -> Result<Option<Waiting>, StoreError> {
    let host = match &row.host {
        Some(host) if row.reason == Reason::Host => host.clone(),
        _ => return Ok(Some(row)),
    };
    let rented = config.hosts.get(&host).is_some_and(|h| h.rented.is_some());
    // A ticket placed nowhere is only offered the host once it is up.
    if !rented || store.placed_on(id)?.is_some_and(|on| on != host) {
        return Ok(Some(row));
    }
    let Some(machine) = store.live_rented_machine(&host)? else {
        return Ok(Some(row));
    };
    if connected(config, shared, &host) {
        return Ok(Some(row));
    }
    if !store.close_requested()?.contains(&id) {
        if !store.unfinished_jobs(id)?.is_empty() {
            return Ok(None);
        }
        if let Some(open) = store.open_wait(id)?
            && waits_elsewhere(store, config, state, &open)?
        {
            return Ok(None);
        }
    }
    // Nothing wakes it: the ticket waits on a host that is not there.
    if !may_wake(store, shared, &machine)? {
        return Ok(Some(row));
    }
    let repo = store.ticket(id)?.repo;
    let new = store.placed_on(id)?.is_none().then_some(repo.as_str());
    if let Some(cause) = held(store, config, shared, &machine, new)? {
        let wait = Waiting::new(Reason::HostSpend).on(&host).cause(cause);
        let text = waits::no_money(&host, cause);
        return Ok(Some(wait.detail(text).holding(row.holds_lane)));
    }
    let updating =
        machine.wanted == UP && shared.helpers.update_of(&host) == Some(HostUpdate::Going);
    let (cause, why) = match machine.setup_step {
        Some(_) => ("setup", machine.why.as_str()),
        None if updating => (waits::UPDATING, "its update helper installs yardd's build"),
        None => (waits::STARTING, machine.why.as_str()),
    };
    Ok(Some(
        waking(&host, cause)
            .detail(format!("{}: {why}", shown_host(&host)))
            .holding(row.holds_lane),
    ))
}

/// The wait of a ticket on `host`'s machine to come up.
pub(super) fn waking(host: &str, cause: &str) -> Waiting {
    Waiting::new(Reason::HostWaking).on(host).cause(cause)
}
