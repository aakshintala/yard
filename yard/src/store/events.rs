//! The append-only event record.

use rusqlite::params;
use serde::Serialize;
use serde_json::Value;

use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EventRow {
    /// The event's place in the record. Later events have higher numbers.
    pub seq: i64,
    pub ticket: TicketId,
    pub name: String,
    pub payload: Value,
    pub at: Timestamp,
}

impl Store {
    /// Append one event to a ticket's record. Events are never changed or
    /// deleted: the schema refuses both.
    pub fn append_event(
        &self,
        ticket: TicketId,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        self.ticket(ticket)?;
        let at = self.now();
        let seq = self.conn.query_row(
            "INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, ?2, ?3, ?4)
             RETURNING seq",
            params![ticket.0, name, payload.to_string(), at.0],
            |row| row.get(0),
        )?;
        Ok(EventRow {
            seq,
            ticket,
            name: name.to_string(),
            payload: payload.clone(),
            at,
        })
    }

    /// A ticket's events, oldest first.
    pub fn events(&self, ticket: TicketId) -> Result<Vec<EventRow>, StoreError> {
        self.ticket(ticket)?;
        let mut statement = self.conn.prepare(
            "SELECT seq, name, payload, at FROM events WHERE ticket_id = ?1 ORDER BY seq",
        )?;
        let rows = statement
            .query_map([ticket.0], |row| {
                let payload: String = row.get(2)?;
                Ok((row.get(0)?, row.get(1)?, payload, Timestamp(row.get(3)?)))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(seq, name, payload, at)| {
                Ok(EventRow {
                    seq,
                    ticket,
                    name,
                    payload: serde_json::from_str(&payload)?,
                    at,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn events_read_back_in_order_for_their_ticket_only() {
        let (store, clock) = store();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;

        let first = store
            .append_event(one, "build.done", &json!({"job": 1}))
            .unwrap();
        clock.advance(Duration::from_millis(5));
        store.append_event(two, "claim.done", &json!({})).unwrap();
        let third = store
            .append_event(one, "check.done", &json!({"job": 2}))
            .unwrap();

        assert_eq!(first.at, Timestamp(1_000));
        assert_eq!(third.at, Timestamp(1_005));
        assert!(first.seq < third.seq);
        assert_eq!(store.events(one).unwrap(), vec![first, third]);
    }

    #[test]
    fn an_event_needs_a_ticket() {
        let (store, _) = store();
        assert!(matches!(
            store.append_event(TicketId(9), "build.done", &json!({})),
            Err(StoreError::NoTicket(_))
        ));
        assert!(matches!(
            store.events(TicketId(9)),
            Err(StoreError::NoTicket(_))
        ));
    }

    #[test]
    fn the_schema_refuses_to_change_or_delete_an_event() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let event = store.append_event(id, "build.done", &json!({})).unwrap();

        for sql in ["UPDATE events SET name = 'x'", "DELETE FROM events"] {
            let error = store.conn.execute(sql, []).unwrap_err();
            assert!(error.to_string().contains("append-only"), "{sql}: {error}");
        }
        assert_eq!(store.events(id).unwrap(), vec![event]);
    }
}
