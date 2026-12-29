//! The round alerts of needs-you and the inbox, kept in `round_alerts`: a
//! row for each ticket whose next review round must alert, as `place` says
//! it from the ticket's events. A read of the alerts costs the open tickets,
//! not their history.
//!
//! Edit it for: When a ticket's round alert is worked out, or what of it is
//! stored.

use rusqlite::params;

use super::{Store, StoreError};
use crate::ticket_state::{Event, Facts, Shape, place};
use crate::types::{TicketId, Timestamp};

/// An open ticket's round alert.
pub(crate) struct RoundAlert {
    pub(crate) ticket: TicketId,
    /// The round that is starting.
    pub(crate) round: u32,
    /// The round must not start until a role acknowledges.
    pub(crate) stop: bool,
    /// The time of the ticket's last event.
    pub(crate) at: Timestamp,
}

impl Store {
    /// Work out `ticket`'s round alert again, after a write to its events or
    /// to what gives its shape.
    pub(super) fn note_round_alert(&self, ticket: TicketId) -> Result<(), StoreError> {
        let shape = Shape::from(&self.ticket(ticket)?);
        let events: Vec<Event> = self
            .events(ticket)?
            .iter()
            .map(|row| {
                Event::from_row(row).unwrap_or_else(|_| Event::Other {
                    name: row.name.clone(),
                    payload: row.payload.clone(),
                })
            })
            .collect();
        let rounds = place(shape, &Facts::fold(&events), None).rounds;
        match rounds.alert && !events.is_empty() {
            true => self.conn.execute(
                "INSERT INTO round_alerts (ticket, round, stop) VALUES (?1, ?2, ?3)
                 ON CONFLICT (ticket) DO UPDATE SET round = ?2, stop = ?3",
                params![ticket.0, rounds.round, rounds.stop],
            )?,
            false => self
                .conn
                .execute("DELETE FROM round_alerts WHERE ticket = ?1", [ticket.0])?,
        };
        Ok(())
    }

    /// Work out every open ticket's round alert: yardd does it as it starts,
    /// so a ticket whose events an older release wrote, or folded another
    /// way, is right.
    pub(crate) fn refresh_round_alerts(&self) -> Result<(), StoreError> {
        self.joined(|| {
            let mut statement = self
                .conn
                .prepare("SELECT id FROM tickets WHERE state <> 'closed'")?;
            let open: Vec<TicketId> = statement
                .query_map([], |row| Ok(TicketId(row.get(0)?)))?
                .collect::<Result<_, _>>()?;
            for ticket in open {
                self.note_round_alert(ticket)?;
            }
            Ok(())
        })
    }

    /// The round alerts of the open tickets, by ticket.
    pub(crate) fn round_alerts(&self) -> Result<Vec<RoundAlert>, StoreError> {
        // CROSS JOIN keeps the open tickets outermost, so the rows closed
        // tickets left are not read.
        let mut statement = self.conn.prepare(
            "SELECT t.id, a.round, a.stop,
                    (SELECT at FROM events WHERE ticket_id = t.id ORDER BY seq DESC LIMIT 1)
             FROM tickets t CROSS JOIN round_alerts a ON a.ticket = t.id
             WHERE t.state <> 'closed'
             ORDER BY t.id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(RoundAlert {
                ticket: TicketId(row.get(0)?),
                round: row.get(1)?,
                stop: row.get(2)?,
                at: Timestamp(row.get(3)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
