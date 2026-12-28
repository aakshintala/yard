//! The subject entries and the ask of one sweep's timed reminders.
use super::*;
use crate::store::{Commitment, TicketState};

pub(super) fn lead(batch: i64) -> String {
    format!("Timed reminders due, sweep batch {batch}.\n\n")
}

/// The members of `batch` that its subject has no room to list whole, in
/// order: a run lists the others. The first is always listed, cut when it is
/// larger than the budget alone.
pub(crate) fn reminders_over(
    store: &Store,
    role: &Role,
    batch: i64,
) -> Result<Vec<i64>, BriefError> {
    let mut used = heading("Subject").len() + lead(batch).len();
    let mut kept = 0;
    let entries = entries(store, batch)?;
    for entry in &entries {
        used += entry.len();
        if kept > 0 && used >= role.subject_max_bytes {
            break;
        }
        kept += 1;
    }
    let members = store.current_reminders(batch)?;
    Ok(members.iter().skip(kept).map(|one| one.id).collect())
}

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    store
        .current_reminders(batch)?
        .iter()
        .map(|one| entry(store, one))
        .collect()
}

pub(super) fn entry(store: &Store, one: &Commitment) -> Result<String, BriefError> {
    let repeating = match one.repeat {
        true => " (repeating)",
        false => "",
    };
    Ok(format!(
        "{}{repeating} when {}: {}\n{}\n",
        one.name(),
        crate::store::shown_trigger(&one.trigger),
        plain(one.text.trim_end()),
        ticket_facts(store, one)?
    ))
}

/// The line of the ticket a timed reminder is about: its state, step and last
/// event. A closed ticket's step is where it stood when it closed. Empty for a
/// reminder about none.
pub(super) fn ticket_facts(store: &Store, one: &Commitment) -> Result<String, BriefError> {
    let Some(id) = one.about_ticket else {
        return Ok(String::new());
    };
    let events = store.events(id)?;
    let state = match store.ticket(id)?.state {
        TicketState::Closed => "closed",
        TicketState::Open => match crate::dispatcher::stopped(&events) {
            Some(_) => "parked",
            None => "open",
        },
    };
    let step = store.step_words(id)?;
    let last = match events.last() {
        Some(event) => format!(
            "last event E-{} {} {}: {}",
            event.seq,
            when(event.at),
            event.name,
            cut(&event.payload.to_string(), 200)
        ),
        None => "no events".to_string(),
    };
    Ok(format!("Ticket {id}: {state}, {step}; {}\n", plain(&last)))
}

pub(super) const ASK: &str = "Do what each listed reminder asks, then close it: `yard commitment done C-<n>`, or `yard commitment drop C-<n> --why <reason>` when it no longer applies. A repeating one stays open and `yard commitment done` is refused: drop it only to end it. Stop after the listed ones. One left open comes back with a later sweep, at most once after a clean run.";
