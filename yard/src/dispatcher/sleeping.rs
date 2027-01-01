//! Placing a ready ticket on a rented host that sleeps (machines.md section
//! 3, "When it wakes").
//!
//! Edit it for: which rented hosts are resting, which of them may be woken,
//! which have no money for a ticket (section 4, "At the limit"), and which one
//! a ticket no connected host has a lane for goes to. Connected
//! hosts are placed on in `hosts.rs`; the row the ticket gets is in
//! `rented_need.rs`; the wake itself is `service/machines/pass/idle.rs`.

use std::collections::BTreeSet;

use super::hosts::{caps, in_flight, repo_lanes};
use super::kinds::KindRule;
use super::reserve::held_from;
use super::waits::{self, Unplaced};
use crate::config::{Config, HostKind};
use crate::service::Shared;
use crate::service::deploy::HostUpdate;
use crate::service::machines::cost::Money;
use crate::service::machines::pass::{KEEP_DISK, start_was_refused};
use crate::service::machines::setup::setup_stopped;
use crate::store::machine_asks::{DELETED, UP};
use crate::store::machines::RentedMachine;
use crate::store::{KeepItem, Reason, Store, StoreError, Ticket};
use crate::types::TicketId;

/// Whether `config` rents `host`'s machine.
pub(crate) fn rented(config: &Config, host: &str) -> bool {
    config.hosts.get(host).is_some_and(|h| h.rented.is_some())
}

/// Whether new work stays off `machine` even while its worker is connected:
/// it sleeps or is going to, is being set up or left, or is up only to keep
/// its disk.
pub(crate) fn rests(machine: &RentedMachine) -> bool {
    machine.wanted != UP
        || machine.setup_step.is_some()
        || machine.leaving_step.is_some()
        || machine.why == KEEP_DISK
}

/// Whether a rented host's machine rests by its row as it is now, or has no
/// row left.
pub(super) fn rests_now(store: &Store, config: &Config, host: &str) -> Result<bool, StoreError> {
    if !rented(config, host) {
        return Ok(false);
    }
    let machine = store.live_rented_machine(host)?;
    Ok(machine.is_none_or(|machine| rests(&machine)))
}

/// Read which rented hosts rest. Done at the start of a tick; the pass over
/// a machine notes its own changes at once.
pub(crate) fn note_resting(
    store: &Store,
    config: &Config,
    shared: &Shared,
) -> Result<(), StoreError> {
    if !config.hosts.values().any(|host| host.rented.is_some()) {
        return Ok(());
    }
    for machine in store.live_rented_machines()? {
        shared.rest(&machine.host, rests(&machine));
    }
    Ok(())
}

/// Whether a ticket may wake `machine`: the one rule of placement, of the
/// row a ticket gets, and of the wake itself. Waking one whose update failed
/// would only have its worker refused again.
pub(crate) fn may_wake(
    store: &Store,
    shared: &Shared,
    machine: &RentedMachine,
) -> Result<bool, StoreError> {
    Ok(!machine.gone
        && machine.wanted != DELETED
        && machine.leaving_step.is_none()
        && !start_was_refused(&machine.why)
        && !setup_stopped(&machine.why)
        && shared.helpers.update_of(&machine.host) != Some(HostUpdate::Failed)
        && !store.machine_watch(machine.id)?.held
        && store
            .open_machine_ask(KeepItem::Deletion, &machine.host)?
            .is_none())
}

/// Why `machine` has no money for a ticket: [`waits::LIMIT`] or
/// [`waits::PRICE`]. `new` is the repo of a ticket not placed yet, which must
/// be able to finish there; one placed there goes on while any is left.
pub(super) fn held(
    store: &Store,
    config: &Config,
    shared: &Shared,
    machine: &RentedMachine,
    new: Option<&str>,
) -> Result<Option<&'static str>, StoreError> {
    let watch = store.machine_watch(machine.id)?;
    let money = Money::of(store, config, machine, &watch, store.now().0)?;
    let runs = store.open_machine_run(machine.id)?.is_some();
    // The count holds the charge of a start once it is sent, not before.
    let for_new = match runs && machine.wanted == UP {
        true => money.clone(),
        false => money.clone().after_start(),
    };
    let enough = money.wakes()
        && match new {
            Some(repo) => for_new.takes_new(shared.host_hours(store, repo)?),
            None => true,
        };
    if !enough {
        return Ok(Some(waits::LIMIT));
    }
    let goes_on = new.is_none() && runs;
    Ok((watch.no_price && !goes_on).then_some(waits::PRICE))
}

/// [`held`] for a new ticket of `repo` on a connected `host`; never one that
/// is not rented.
pub(super) fn connected_held(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    repo: &str,
) -> Result<Option<&'static str>, StoreError> {
    if !rented(config, host) {
        return Ok(None);
    }
    match store.live_rented_machine(host)? {
        Some(machine) => held(store, config, shared, &machine, Some(repo)),
        None => Ok(None),
    }
}

/// A host whose machine a ticket may wake, and the facts its worker last
/// reported.
struct Sleeper {
    machine: RentedMachine,
    lanes: u32,
    kind: Option<HostKind>,
    only_marked: bool,
    /// Why it has no money for a new ticket of the repo.
    held: Option<&'static str>,
}

/// `host` as a sleeping host that serves `repo`, if it is one that may wake.
/// One whose worker never reported is not: what it can run is unknown.
fn sleeper(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    repo: &str,
) -> Result<Option<Sleeper>, StoreError> {
    if !rented(config, host) || super::hosts::connected(config, shared, host) {
        return Ok(None);
    }
    let Some(machine) = store.live_rented_machine(host)? else {
        return Ok(None);
    };
    // Its setup has steps left: no start of the machine ends in a lane.
    if machine.setup_step.is_some() || !may_wake(store, shared, &machine)? {
        return Ok(None);
    }
    let watch = store.machine_watch(machine.id)?;
    // Up, and down: its host raised an alert, and waking it does nothing.
    if watch.down_since.is_some() {
        return Ok(None);
    }
    let Some(reported) = store.machine_capacity(machine.id)? else {
        return Ok(None);
    };
    if !reported.repos.iter().any(|served| served == repo) {
        return Ok(None);
    }
    let lanes = caps(store, config, shared, host)?.lanes;
    Ok(Some(Sleeper {
        lanes: reported.lanes.map_or(lanes, |most| lanes.min(most)),
        kind: reported.system.as_deref().and_then(HostKind::of),
        only_marked: watch.only_marked,
        held: held(store, config, shared, &machine, Some(repo))?,
        machine,
    }))
}

/// The lanes `repo` has on hosts that sleep and may wake: what counts beside
/// the connected ones in the repo's limit on open pull requests.
pub(super) fn lanes_asleep(
    store: &Store,
    config: &Config,
    shared: &Shared,
    repo: &str,
) -> Result<u32, StoreError> {
    let mut lanes = 0;
    for host in config.hosts.keys() {
        if let Some(sleeper) = sleeper(store, config, shared, host, repo)?
            && sleeper.held.is_none()
        {
            lanes += sleeper.lanes;
        }
    }
    Ok(lanes)
}

/// The sleeping host `ticket` goes to when no connected one has a lane for
/// it: the one it already waits for, else one on its way up, else the one
/// with most lanes free, else the first in the config. `Err` names one that
/// would take it and has no money, when no other may.
pub(super) fn sleeping_host(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    rule: &KindRule,
) -> Result<Option<Result<String, Unplaced>>, StoreError> {
    if !config.hosts.values().any(|host| host.rented.is_some()) {
        return Ok(None);
    }
    let in_flight = in_flight(store, config, shared, Some(ticket.id))?;
    let waits = store.open_waits()?;
    let mut best: Option<((bool, bool, bool, i64), String)> = None;
    let mut no_money = None;
    for host in config.host_order() {
        let Some(sleeper) = sleeper(store, config, shared, host, &ticket.repo)? else {
            continue;
        };
        if !rule.admits(sleeper.kind)
            || crate::store::mark_bar(ticket, host, sleeper.only_marked, false).is_some()
        {
            continue;
        }
        let mut waiting: BTreeSet<TicketId> = waits
            .iter()
            .filter(|open| {
                open.reason == Reason::HostWaking.name() && open.host.as_deref() == Some(host)
            })
            .map(|open| open.ticket)
            .collect();
        let its_own = waiting.remove(&ticket.id);
        waiting.retain(|id| !in_flight.iter().any(|(_, held)| held.id == *id));
        // A ticket that waits for the machine has a lane there: no other
        // counts on the same one.
        let used = waiting.len() + in_flight.iter().filter(|(on, _)| on == host).count();
        let held = held_from(store, config, shared, host, &ticket.repo, &in_flight)?;
        let mut free = i64::from(sleeper.lanes) - used as i64 - i64::from(held);
        let settings = config.repos.get(&ticket.repo);
        if let Some(most) = settings.and_then(|settings| settings.lanes) {
            let mut repo = repo_lanes(&in_flight, host, &ticket.repo);
            for other in &waiting {
                repo += usize::from(store.ticket(*other)?.repo == ticket.repo);
            }
            free = free.min(i64::from(most) - repo as i64);
        }
        if free <= 0 {
            continue;
        }
        if let Some(cause) = sleeper.held {
            let host = host.clone();
            no_money.get_or_insert(Unplaced::HostSpend { host, cause });
            continue;
        }
        let rank = (
            !rule.spares(sleeper.kind),
            its_own,
            sleeper.machine.wanted == UP,
            free,
        );
        if best.as_ref().is_none_or(|(most, _)| rank > *most) {
            best = Some((rank, host.clone()));
        }
    }
    Ok(best.map(|(_, host)| Ok(host)).or(no_money.map(Err)))
}
