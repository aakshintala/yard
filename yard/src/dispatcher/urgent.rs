//! An urgent ticket whose job gave up its lane for a build slot goes on over
//! the lane cap once the slot is its to use (order.md section 4): whether it
//! may, and the slot kept for it. Lanes and slots only, no other admission
//! rule.

use super::admits::capacity;
use super::*;
use crate::service::gate::{Need, takes_a_job};
use crate::store::REVIEW_WORKER;
use crate::types::Priority;

/// An active build-slot wait is eligible for the shared over-cap allowance
/// after this long, measured from its first unserved ask.
pub(super) const LONG_SLOT_WAIT: Duration = Duration::from_secs(2 * 3600);

/// The active wait's age, keeping its first ask across job retries. After a
/// yardd restart the in-memory place is gone, so use the persisted wait.
pub(super) fn wait_age(
    store: &Store,
    shared: Option<&Shared>,
    ticket: TicketId,
    host: &str,
) -> Result<Option<Duration>, StoreError> {
    let Some(wait) = store.slot_wait(ticket)? else {
        return Ok(None);
    };
    let Some(since) = wait.since_ms else {
        return Ok(None);
    };
    let slot_host = match store
        .jobs(ticket)?
        .into_iter()
        .find(|job| job.key == wait.job)
    {
        Some(job) if store.job_to_review_worker(job.id)? => REVIEW_WORKER,
        _ => host,
    };
    let fallback = Duration::from_millis(store.now().0.saturating_sub(since).max(0) as u64);
    Ok(Some(
        shared
            .and_then(|shared| shared.slots(slot_host).ticket_wait_age(ticket))
            .unwrap_or(fallback),
    ))
}

/// Whether `ticket`, placed on `host`, may take a lane there that the cap or
/// another repo's hold refuses it: it is urgent and in an active build-slot
/// wait, the host is under its worker's `capacity` and its repo under its
/// ceiling, and no other such ticket is over the cap. Gives the key of the
/// job that waited. Whether the slot goes to it is [`keep_slot`]'s.
pub(super) fn may_go(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    host: &str,
    in_flight: &[(String, Ticket)],
    lanes: u32,
) -> Result<Option<String>, StoreError> {
    let Some(wait) = store
        .slot_wait(ticket.id)?
        .filter(|wait| wait.since_ms.is_some())
    else {
        return Ok(None);
    };
    if store.effective_priority(ticket.id)?.level != Priority::Urgent
        && wait_age(store, Some(shared), ticket.id, host)?.is_none_or(|age| age < LONG_SLOT_WAIT)
    {
        return Ok(None);
    }
    let here = || in_flight.iter().filter(|(on, _)| on == host);
    let used = here().filter(|(_, other)| other.id != ticket.id).count();
    let within_worker = capacity(config, shared, host).is_none_or(|most| used < most as usize);
    let ceiling = config.repos.get(&ticket.repo).and_then(|repo| repo.lanes);
    let at_ceiling = ceiling.is_some_and(|most| {
        here()
            .filter(|(_, other)| other.id != ticket.id && other.repo == ticket.repo)
            .count()
            >= most as usize
    });
    let mut another_over = false;
    if used > lanes as usize {
        for (_, other) in here().filter(|(_, other)| other.id != ticket.id) {
            let over = store.last_event_named(other.id, LANE_OVER_CAP)?;
            another_over |= over.is_some_and(|event| event["host"] == host);
        }
    }
    Ok((within_worker && !at_ceiling && !another_over).then_some(wait.job))
}

/// What the build slots of its host say to a ticket [`may_go`] let by.
pub(super) enum Slot {
    /// A slot is kept for it: it goes on.
    Kept,
    /// The build slot order gives it none now; the next freed one is held
    /// for it in its turn.
    Refused,
    /// Its job has no job slot to start in.
    JobCap,
}

/// Keep the build slot the order gives `ticket` for the job that runs again
/// after `job`, on `host` or on the review worker it went to.
pub(super) fn keep_slot(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
    host: &str,
    job: &str,
) -> Result<Slot, StoreError> {
    let row = store
        .jobs(ticket.id)?
        .into_iter()
        .find(|row| row.key == job);
    let review = match &row {
        Some(row) => store.job_to_review_worker(row.id)?,
        None => false,
    };
    let kind = row.map_or(JobKind::Build, |row| row.kind);
    // Review work still cannot launch while the lane host is drained.
    if takes_a_job(kind) && shared.slots(host).job_cap_is_zero() {
        return Ok(Slot::JobCap);
    }
    let host = if review { REVIEW_WORKER } else { host };
    let mut need = Need {
        first: kind == JobKind::Check,
        ..Need::of_ticket(config, store, &ticket.repo, ticket.id)
    }
    .on_host(store, host);
    need.takes_job = takes_a_job(kind);
    let slots = shared.slots(host);
    Ok(match slots.job_room_now(ticket.id, &need) {
        false => Slot::JobCap,
        true if slots.keep_for(ticket.id, &need) => Slot::Kept,
        true => Slot::Refused,
    })
}
