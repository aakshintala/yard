//! What an activation's brief reads from the store beyond posts, lessons
//! and commitments (`docs/design/roles.md`, sections 3 and 6): earlier
//! activations, tickets joined by a blocker edge, decision times and the
//! factory's state.

use std::collections::BTreeMap;

use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// An ended activation on the same subject or ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierActivation {
    pub id: i64,
    pub subject: String,
    pub end_reason: String,
    pub ended_at: Timestamp,
    pub final_text: String,
}

impl Store {
    /// The ended activations of `role` on `subject` (`<kind>:<id>`) or, for
    /// a `park` or `due` subject, on `ticket`, newest first; with no
    /// subject, the role's newest. None until the `activations` table
    /// exists (ticket R5).
    pub fn earlier_activations(
        &self,
        _role: &str,
        _subject: Option<&str>,
        _ticket: Option<TicketId>,
    ) -> Result<Vec<EarlierActivation>, StoreError> {
        Ok(Vec::new())
    }

    /// The ticket of the event `seq`, if there is one.
    pub fn event_ticket(&self, seq: i64) -> Result<Option<i64>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT ticket_id FROM events WHERE seq = ?1",
                [seq],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The tickets joined to `ticket` by a blocker edge in either
    /// direction, by id.
    pub fn joined_tickets(&self, ticket: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT blocked_by FROM deps WHERE ticket_id = ?1
             UNION SELECT ticket_id FROM deps WHERE blocked_by = ?1 ORDER BY 1",
        )?;
        let rows = statement.query_map([ticket.0], |row| Ok(TicketId(row.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When each of `ticket`'s decisions was recorded, by number.
    pub fn decision_times(&self, ticket: TicketId) -> Result<BTreeMap<i64, Timestamp>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT n, at FROM decisions WHERE ticket_id = ?1")?;
        let rows =
            statement.query_map([ticket.0], |row| Ok((row.get(0)?, Timestamp(row.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The factory now, one line each, in the order of section 3, part 8:
    /// tickets running, parked tickets, each repo's main, each host's caps
    /// and lanes in use, and the blocker edges on `ticket`.
    pub fn factory_lines(&self, ticket: Option<TicketId>) -> Result<Vec<String>, StoreError> {
        let now = self.now().0;
        let mut lines = Vec::new();
        let mut running = self.conn.prepare(
            "SELECT c.ticket_id, c.holder,
                    (SELECT e.name FROM events e WHERE e.ticket_id = c.ticket_id
                     ORDER BY e.seq DESC LIMIT 1)
             FROM claims c WHERE c.expires_at > ?1 ORDER BY c.ticket_id",
        )?;
        for row in running.query_map([now], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })? {
            let (id, holder, step) = row?;
            let step = step.unwrap_or_else(|| "-".to_string());
            lines.push(format!(
                "running t-{id}: last event {step}, held by {holder}"
            ));
        }
        let mut parked = self.conn.prepare(
            "SELECT t.id, json_extract(e.payload, '$.reason'), e.at
             FROM tickets t JOIN events e ON e.seq =
                 (SELECT max(seq) FROM events WHERE ticket_id = t.id)
             WHERE t.state = 'open' AND e.name = 'parked' ORDER BY t.id",
        )?;
        for row in parked.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })? {
            let (id, reason, at) = row?;
            let reason = reason.unwrap_or_else(|| "-".to_string());
            let minutes = (now - at).max(0) / 60_000;
            lines.push(format!("parked t-{id}: {reason}, {minutes} min"));
        }
        let mut mains = self.conn.prepare(
            "SELECT repo, state FROM main_states m
             WHERE seq = (SELECT max(seq) FROM main_states WHERE repo = m.repo) ORDER BY repo",
        )?;
        for row in mains.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (repo, state) = row?;
            lines.push(format!("main {repo}: {state}"));
        }
        let mut hosts = self.conn.prepare(
            "SELECT host, lane_cap, build_cap,
                    (SELECT count(*) FROM claims c WHERE c.expires_at > ?1
                     AND c.holder = 'run@' || s.host)
             FROM slots s ORDER BY host",
        )?;
        for row in hosts.query_map([now], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })? {
            let (host, lanes, builds, used) = row?;
            lines.push(format!(
                "host {host}: lane cap {lanes}, build cap {builds}, {used} lanes in use"
            ));
        }
        if let Some(ticket) = ticket {
            let mut statement = self.conn.prepare(
                "SELECT ticket_id, blocked_by FROM deps
                 WHERE ticket_id = ?1 OR blocked_by = ?1 ORDER BY ticket_id, blocked_by",
            )?;
            for row in statement.query_map([ticket.0], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })? {
                let (blocked, by) = row?;
                lines.push(format!("t-{blocked} is blocked by t-{by}"));
            }
        }
        Ok(lines)
    }
}
