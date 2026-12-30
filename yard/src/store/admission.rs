//! Store-backed lane admission reads shared by scheduling and factory reports.
//! Preserve query order and short circuits: no scheduling or effects belong here.

use super::{Store, StoreError};
use crate::values::admission::{LaneFacts, Standing};
use crate::values::admission_history::stopped;
use crate::values::constants::{STOPS, UNPARKED};
use crate::values::ids::TicketId;

pub(crate) fn standing(store: &Store, id: TicketId) -> Result<Standing, StoreError> {
    let events = store.lane_records(id)?;
    let mut facts = LaneFacts {
        stopped: stopped(&events).is_some(),
        ..LaneFacts::default()
    };
    if facts.stopped {
        return Ok(facts.standing());
    }
    // The job ended and freed its lane while the host's build slots are
    // full. The persisted wait makes this survive a dispatcher restart,
    // even before the pass's display row has been written.
    facts.slot_waiting = store
        .slot_wait(id)?
        .is_some_and(|wait| wait.since_ms.is_some());
    if facts.slot_waiting {
        return Ok(facts.standing());
    }
    let open = store.open_wait(id)?;
    facts.released = open.as_ref().is_some_and(|open| {
        !open.holds_lane
            && (crate::values::admission::on_checks(&open.reason)
                || crate::values::admission::off_lane_at_merge(&open.reason, open.cause.as_deref()))
    }) && store.is_claimed(id)?;
    if facts.released {
        return Ok(facts.standing());
    }
    let unpark = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))
        .and_then(|stop| {
            events[stop + 1..]
                .iter()
                .find(|event| event.name == UNPARKED)
        });
    // A ticket that waits on a host's harness holds no lane (D-164-1): its
    // claim stays, and its pass takes a lane again when it starts.
    facts.harness_waiting = store
        .conditions_held(id)?
        .iter()
        .any(|name| crate::store::harness_host(name).is_some());
    // A pass that ended in a `no_model` wait gave its lane up (models.md
    // section 4), and keeps it given until admission lets the ticket in: a
    // refusal that replaces the row (`lane_cap`, `paused`) writes it
    // without a lane too. The stored row says so, so a restart of yardd, a
    // status and the console count it as admission does. Every row of a
    // ticket that takes a lane holds one.
    facts.no_lane = open.is_some_and(|open| !open.holds_lane);
    // Keep the reads lazy, in their original order. The shared rule owns the
    // classification; these guards only avoid reads whose answer is not needed.
    if !facts.harness_waiting && !facts.no_lane {
        facts.unpark_pending = match unpark {
            Some(unpark) => !store.ran_after(id, unpark.seq)?,
            None => false,
        };
        // A quota wait gives its lane up until a pass goes beyond the wait.
        if !facts.unpark_pending {
            facts.quota_waiting = store
                .conditions_held(id)?
                .iter()
                .any(|name| name.starts_with("quota:"));
        }
    }
    Ok(facts.standing())
}

/// Whether `id`, a held ticket, takes a lane now: it is not stopped, and
/// not waiting on a run after its unpark.
pub fn takes_lane(store: &Store, id: TicketId) -> Result<bool, StoreError> {
    Ok(standing(store, id)? == Standing::Taking)
}

/// The tickets in `held` that are stopped by a park or a spend stop: they
/// keep their claims but take no lane.
pub fn parked(store: &Store, held: &[TicketId]) -> Result<Vec<TicketId>, StoreError> {
    let mut parked = Vec::new();
    for id in held {
        if standing(store, *id)? == Standing::Parked {
            parked.push(*id);
        }
    }
    Ok(parked)
}
