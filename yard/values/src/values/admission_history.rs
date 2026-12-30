//! Shared placement, stop and saved-work history rules. Inputs are ordered event rows;
//! scheduling and SQL stay with their callers.

use super::constants::{PLACED, PLACEMENT_MOVED, RELEASES, STOPS, UNPARKED};
use super::ids::Timestamp;
use super::ticket::EventRow;

/// The host the ticket's latest `placed` or `placement.moved` names, if
/// any and if `yard host forget` has not taken the ticket from it since.
pub fn placed(events: &[EventRow]) -> Option<&str> {
    match forgotten(events) {
        Some(_) => None,
        None => last_placed(events).map(|(_, host)| host),
    }
}

/// The host `yard host forget` took the ticket from: the last `placed`
/// one, when a `host_lost` park follows it. Such a ticket is placed nowhere,
/// so its passes and its git run on the service host.
pub fn forgotten(events: &[EventRow]) -> Option<&str> {
    let (at, host) = last_placed(events)?;
    events[at + 1..]
        .iter()
        .any(|event| event.name == "parked" && event.payload["reason"] == HOST_LOST)
        .then_some(host)
}

/// The reason `yard host forget` parks a ticket with.
pub const HOST_LOST: &str = "host_lost";

/// Whether the ticket's newest `placement.moved` gave its saved work up
/// (`--from-branch`, `saved: "branch"`) and no `wip.saved` has come since:
/// the new host then starts from the branch's head, not the wip ref
/// (parks.md section 3). A later move with no save between records `branch`
/// again, so the boundary holds across moves.
pub fn saved_given_up(events: &[EventRow]) -> bool {
    let Some(at) = events
        .iter()
        .rposition(|event| event.name == PLACEMENT_MOVED)
    else {
        return false;
    };
    events[at].payload["saved"] == "branch"
        && !events[at..]
            .iter()
            .any(|event| event.name == crate::values::ticket::WIP_SAVED)
}

/// The ticket's newest `placement.moved`, when no `worktree.rerooted` has
/// followed it: the new host has not yet made its worktree for the ticket,
/// so one it holds is left from an earlier stay and is not current
/// (parks.md section 3, "The old host").
pub fn unrooted_move(events: &[EventRow]) -> Option<&EventRow> {
    let at = events
        .iter()
        .rposition(|event| event.name == PLACEMENT_MOVED)?;
    (!events[at..]
        .iter()
        .any(|event| event.name == "worktree.rerooted"))
    .then(|| &events[at])
}

fn last_placed(events: &[EventRow]) -> Option<(usize, &str)> {
    let at = events
        .iter()
        .rposition(|event| event.name == PLACED || event.name == PLACEMENT_MOVED)?;
    let field = match events[at].name.as_str() {
        PLACED => "host",
        _ => "to",
    };
    events[at].payload[field].as_str().map(|host| (at, host))
}

/// Since when a placed ticket has waited to resume: its last unpark, else
/// its last placement (worker.md section 6a). A ticket with neither, placed
/// before placement was recorded, has waited since its first claim's
/// worktree.
pub fn waited_since(events: &[EventRow]) -> Timestamp {
    let named = |name: &str| events.iter().rev().find(|event| event.name == name);
    named(UNPARKED)
        .or_else(|| named(PLACED))
        .or_else(|| events.iter().find(|event| event.name == "claim.done"))
        .map_or(Timestamp(0), |event| event.at)
}

/// The name of the last stop in `events` when no release follows it: any
/// other record after a park (a tier change, an ack, a settle) leaves the
/// ticket stopped.
pub fn stopped(events: &[EventRow]) -> Option<&str> {
    let at = events
        .iter()
        .rposition(|event| STOPS.contains(&event.name.as_str()))?;
    let released = events[at + 1..]
        .iter()
        .any(|event| RELEASES.contains(&event.name.as_str()));
    (!released).then(|| events[at].name.as_str())
}
