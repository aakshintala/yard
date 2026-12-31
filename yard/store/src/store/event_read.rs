//! Reading a ticket's event rows into [`Event`]s outside the conductor's own
//! strict fold (t-1090). A brake or a stop reads with [`strict`]: a row that
//! does not parse is an error for that ticket. A note, a tier or a summary
//! reads with [`lenient`]: a row that does not parse is logged with its
//! ticket, seq and name, counted, and left out. The count since `yardd`
//! started shows in `yard status` ([`status_line`]). No reader drops a row
//! silently.
//!
//! Edit it for: how an unparseable row is reported or counted.

use std::sync::Mutex;

use crate::store::{EventRow, Store, StoreError};
use crate::values::ids::TicketId;

use crate::values::{Event, Facts};

/// The rows dropped since start: how many, and the latest.
struct Dropped {
    count: u64,
    latest: Option<(TicketId, i64, String)>,
}

static DROPPED: Mutex<Dropped> = Mutex::new(Dropped {
    count: 0,
    latest: None,
});

// An explicitly opted-in test counts on its own thread. Merely compiling
// fixture APIs must leave production reporting process-wide.
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static DROPPED_HERE: Mutex<Dropped> = const { Mutex::new(Dropped { count: 0, latest: None }) };
}

/// Run `f` on the drop record.
fn with_dropped<T>(f: impl FnOnce(&mut Dropped) -> T) -> T {
    #[cfg(any(test, feature = "test-support"))]
    if super::test_runtime::enabled() {
        return DROPPED_HERE.with(|d| f(&mut d.lock().unwrap_or_else(|p| p.into_inner())));
    }
    f(&mut DROPPED.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Every row of `rows` read, or the error of the first that does not parse.
pub fn strict(rows: &[EventRow]) -> Result<Vec<Event>, StoreError> {
    rows.iter().map(strict_one).collect()
}

/// `row` read, or an error naming its ticket, seq and name.
pub fn strict_one(row: &EventRow) -> Result<Event, StoreError> {
    Event::from_row(row).map_err(|source| StoreError::BadEvent {
        ticket: row.ticket,
        seq: row.seq,
        name: row.name.clone(),
        source,
    })
}

/// Every row of `rows` that parses; each that does not is logged and counted.
pub fn lenient(rows: &[EventRow]) -> Vec<Event> {
    rows.iter().filter_map(lenient_one).collect()
}

/// `row` read; `None`, logged and counted, when it does not parse.
pub fn lenient_one(row: &EventRow) -> Option<Event> {
    match Event::from_row(row) {
        Ok(event) => Some(event),
        Err(error) => {
            eprintln!(
                "yardd: dropped unparseable event: {} seq {} {}: {error}",
                row.ticket, row.seq, row.name
            );
            with_dropped(|dropped| {
                dropped.count += 1;
                dropped.latest = Some((row.ticket, row.seq, row.name.clone()));
            });
            None
        }
    }
}

/// `ticket`'s facts as far as where it stands needs them
/// ([`Store::facts_at_head`]), or with each row that does not parse logged,
/// counted and left out: what [`lenient`] rows fold to.
pub fn lenient_facts(store: &Store, ticket: TicketId) -> Result<Facts, StoreError> {
    match store.facts_at_head(ticket) {
        Err(StoreError::BadEvent { .. } | StoreError::StateNotReady { .. }) => {
            Ok(Facts::fold(&lenient(&store.history(ticket)?)))
        }
        facts => facts,
    }
}

/// `ticket`'s whole facts, or the error of its first row that does not
/// parse: what [`strict`] rows fold to.
pub fn strict_facts(store: &Store, ticket: TicketId) -> Result<Facts, StoreError> {
    match store.facts(ticket) {
        Err(StoreError::StateNotReady { .. }) => Ok(Facts::fold(&strict(&store.history(ticket)?)?)),
        facts => facts,
    }
}

/// How many rows [`lenient`] dropped since start.
pub fn dropped_count() -> u64 {
    with_dropped(|dropped| dropped.count)
}

/// The `yard status` line for the rows dropped since start; `None` when none.
pub fn status_line() -> Option<String> {
    with_dropped(|dropped| {
        let (ticket, seq, name) = dropped.latest.as_ref()?;
        Some(format!(
            "dropped unparseable events since start: {} (latest: {ticket} seq {seq} {name})",
            dropped.count
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad_row(store: &crate::store::Store) -> EventRow {
        let ticket = crate::store::testing::ticket(store, "bad row", &[]);
        store
            .append_event(ticket.id, "claim.done", &serde_json::json!({"bogus": 1}))
            .unwrap();
        store.events(ticket.id).unwrap().pop().unwrap()
    }

    /// A bad row is an error naming its ticket, seq and name.
    #[test]
    fn strict_names_the_bad_row() {
        let (store, _clock) = crate::store::testing::store();
        let row = bad_row(&store);
        let error = strict(std::slice::from_ref(&row)).unwrap_err();
        let text = error.to_string();
        assert!(
            matches!(error, StoreError::BadEvent { ticket, seq, .. } if ticket == row.ticket && seq == row.seq)
        );
        assert!(text.contains("claim.done"), "{text}");
    }

    /// A bad row is left out, counted and shown in the status line.
    #[test]
    fn lenient_counts_the_drop() {
        let (store, _clock) = crate::store::testing::store();
        let row = bad_row(&store);
        let before = dropped_count();
        assert!(lenient(std::slice::from_ref(&row)).is_empty());
        assert!(dropped_count() > before);
        let line = status_line().unwrap();
        assert!(
            line.starts_with("dropped unparseable events since start: "),
            "{line}"
        );
    }
}
