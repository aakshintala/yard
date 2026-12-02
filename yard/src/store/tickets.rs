//! Tickets, their dependency edges and the ready list.

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::{Held, Store, StoreError, parsed, text};
use crate::types::{IssueNumber, TicketId, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketState {
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketKind {
    Task,
    /// The conductor diagnoses a bug before it builds.
    Bug,
    /// A scripted change across many files.
    Sweep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ticket {
    pub id: TicketId,
    pub github_issue: Option<IssueNumber>,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub state: TicketState,
    pub kind: TicketKind,
    /// An internal ticket is never published to GitHub.
    pub internal: bool,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTicket {
    pub github_issue: Option<IssueNumber>,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub kind: TicketKind,
    pub internal: bool,
    /// Tickets that must close before this one is ready.
    pub blocked_by: Vec<TicketId>,
}

const COLUMNS: &str = "id, github_issue, repo, title, body, state, kind, internal, created_at";

fn ticket_from(row: &Row<'_>) -> rusqlite::Result<Ticket> {
    Ok(Ticket {
        id: TicketId(row.get(0)?),
        github_issue: row.get::<_, Option<i64>>(1)?.map(IssueNumber),
        repo: row.get(2)?,
        title: row.get(3)?,
        body: row.get(4)?,
        state: parsed(row, 5)?,
        kind: parsed(row, 6)?,
        internal: row.get(7)?,
        created_at: Timestamp(row.get(8)?),
    })
}

impl Store {
    /// Create an open ticket. The store picks the id.
    pub fn new_ticket(&self, new: &NewTicket) -> Result<Ticket, StoreError> {
        let tx = self.transaction()?;
        let ticket = self.insert_ticket(new)?;
        tx.commit()?;
        Ok(ticket)
    }

    /// The writes of [`Store::new_ticket`], for a caller's transaction.
    pub(super) fn insert_ticket(&self, new: &NewTicket) -> Result<Ticket, StoreError> {
        let tx = &self.conn;
        let ticket = tx.query_row(
            &format!(
                "INSERT INTO tickets (github_issue, repo, title, body, state, kind, internal, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 RETURNING {COLUMNS}"
            ),
            params![
                new.github_issue.map(|issue| issue.0),
                new.repo,
                new.title,
                new.body,
                text(&TicketState::Open)?,
                text(&new.kind)?,
                new.internal,
                self.now().0,
            ],
            ticket_from,
        )?;
        for blocker in &new.blocked_by {
            let known = tx
                .query_row("SELECT 1 FROM tickets WHERE id = ?1", [blocker.0], |_| {
                    Ok(())
                })
                .optional()?;
            if known.is_none() {
                return Err(StoreError::NoTicket(*blocker));
            }
            tx.execute(
                "INSERT OR IGNORE INTO deps (ticket_id, blocked_by) VALUES (?1, ?2)",
                [ticket.id.0, blocker.0],
            )?;
        }
        Ok(ticket)
    }

    pub fn ticket(&self, id: TicketId) -> Result<Ticket, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM tickets WHERE id = ?1"),
                [id.0],
                ticket_from,
            )
            .optional()?
            .ok_or(StoreError::NoTicket(id))
    }

    /// Every ticket, oldest first.
    pub fn list_tickets(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM tickets ORDER BY id"))?;
        let tickets = statement
            .query_map([], ticket_from)?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// The open tickets that block `id`, lowest id first.
    pub fn open_blockers(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT deps.blocked_by FROM deps
             JOIN tickets blocker ON blocker.id = deps.blocked_by
             WHERE deps.ticket_id = ?1 AND blocker.state = ?2
             ORDER BY deps.blocked_by",
        )?;
        let blockers = statement
            .query_map(params![id.0, text(&TicketState::Open)?], |row| {
                row.get(0).map(TicketId)
            })?
            .collect::<Result<_, _>>()?;
        Ok(blockers)
    }

    /// The ready list: every open ticket with no open blocker and no live
    /// claim, oldest first.
    pub fn ready_list(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tickets
             WHERE state = ?1
               AND NOT EXISTS (
                   SELECT 1 FROM deps
                   JOIN tickets blocker ON blocker.id = deps.blocked_by
                   WHERE deps.ticket_id = tickets.id AND blocker.state = ?1)
               AND NOT EXISTS (
                   SELECT 1 FROM claims
                   WHERE claims.ticket_id = tickets.id AND claims.expires_at > ?2)
             ORDER BY id"
        ))?;
        let tickets = statement
            .query_map(
                params![text(&TicketState::Open)?, self.now().0],
                ticket_from,
            )?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Close a ticket and return the open tickets this leaves with no open
    /// blocker. Closing a closed ticket changes nothing and returns the same.
    pub fn close_ticket(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        let unblocked = self.close(id)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Finish a merged ticket: close it, append the event `event` builds from
    /// the tickets this unblocks, and release the claim. One transaction under
    /// the claim, so a closed ticket always has its event.
    pub fn finish_ticket(
        &self,
        held: Held<'_>,
        event: impl FnOnce(&[TicketId]) -> Result<(String, Value), serde_json::Error>,
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let unblocked = self.close(held.ticket)?;
            let (name, payload) = event(&unblocked)?;
            self.append_event(held.ticket, &name, &payload)?;
            self.release_claim(held.ticket, held.holder)?;
            Ok(unblocked)
        })
    }

    /// The writes of [`Store::close_ticket`], for a caller's transaction.
    fn close(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let open = text(&TicketState::Open)?;
        let tx = &self.conn;
        let changed = tx.execute(
            "UPDATE tickets SET state = ?2 WHERE id = ?1",
            params![id.0, text(&TicketState::Closed)?],
        )?;
        if changed == 0 {
            return Err(StoreError::NoTicket(id));
        }
        let unblocked = {
            let mut statement = tx.prepare(
                "SELECT deps.ticket_id FROM deps
                 JOIN tickets blocked ON blocked.id = deps.ticket_id
                 WHERE deps.blocked_by = ?1 AND blocked.state = ?2
                   AND NOT EXISTS (
                       SELECT 1 FROM deps other
                       JOIN tickets blocker ON blocker.id = other.blocked_by
                       WHERE other.ticket_id = deps.ticket_id AND blocker.state = ?2)
                 ORDER BY deps.ticket_id",
            )?;
            statement
                .query_map(params![id.0, open], |row| row.get(0).map(TicketId))?
                .collect::<Result<_, _>>()?
        };
        Ok(unblocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{new_ticket, store, ticket};

    #[test]
    fn a_new_ticket_gets_the_next_id_and_reads_back() {
        let (store, _) = store();
        let first = ticket(&store, "first", &[]);
        let second = store
            .new_ticket(&NewTicket {
                github_issue: Some(IssueNumber(41)),
                kind: TicketKind::Sweep,
                internal: true,
                ..new_ticket("second", &[])
            })
            .unwrap();
        assert_eq!(first.id, TicketId(1));
        assert_eq!(second.id, TicketId(2));
        assert_eq!(store.ticket(second.id).unwrap(), second);
        assert_eq!(second.github_issue, Some(IssueNumber(41)));
        assert_eq!(second.kind, TicketKind::Sweep);
        assert!(second.internal);
        assert_eq!(store.list_tickets().unwrap(), vec![first, second]);
    }

    #[test]
    fn a_missing_ticket_or_blocker_is_an_error() {
        let (store, _) = store();
        assert!(matches!(
            store.ticket(TicketId(9)),
            Err(StoreError::NoTicket(TicketId(9)))
        ));
        assert!(matches!(
            store.new_ticket(&new_ticket("blocked", &[TicketId(9)])),
            Err(StoreError::NoTicket(TicketId(9)))
        ));
        assert_eq!(store.list_tickets().unwrap(), Vec::new());
    }

    #[test]
    fn finishing_closes_the_ticket_records_it_and_frees_the_claim_or_does_none_of_them() {
        use std::time::Duration;

        let (store, clock) = store();
        let base = ticket(&store, "base", &[]).id;
        let blocked = ticket(&store, "blocked", &[base]).id;
        let lease = Duration::from_secs(60);
        let held = Held {
            ticket: base,
            holder: "lane-a",
            lease,
        };
        let event = |unblocked: &[TicketId]| {
            let payload = serde_json::json!({ "unblocked": unblocked });
            Ok(("after_merge.done".to_string(), payload))
        };

        // Without the claim nothing happens: the ticket stays open.
        store.claim(base, "lane-a", lease).unwrap();
        clock.advance(lease);
        assert!(matches!(
            store.finish_ticket(held, event),
            Err(StoreError::ClaimLost { .. })
        ));
        assert_eq!(store.ticket(base).unwrap().state, TicketState::Open);
        assert_eq!(store.events(base).unwrap(), Vec::new());

        // Nor when the event cannot be built.
        store.claim(base, "lane-a", lease).unwrap();
        let broken = |_: &[TicketId]| Err(serde::de::Error::custom("no event"));
        assert!(store.finish_ticket(held, broken).is_err());
        assert_eq!(store.ticket(base).unwrap().state, TicketState::Open);

        assert_eq!(store.finish_ticket(held, event).unwrap(), vec![blocked]);
        assert_eq!(store.ticket(base).unwrap().state, TicketState::Closed);
        let events = store.events(base).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].payload, serde_json::json!({"unblocked": ["t-2"]}));
        // The claim is gone, not merely left to expire.
        let claims: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM claims", [], |row| row.get(0))
            .unwrap();
        assert_eq!(claims, 0);
    }

    #[test]
    fn the_ready_list_leaves_out_blocked_and_closed_tickets() {
        let (store, _) = store();
        let base = ticket(&store, "base", &[]);
        let other = ticket(&store, "other", &[]);
        let blocked = ticket(&store, "blocked", &[base.id, other.id]);
        let ids = |tickets: Vec<Ticket>| tickets.iter().map(|t| t.id).collect::<Vec<_>>();

        assert_eq!(ids(store.ready_list().unwrap()), vec![base.id, other.id]);
        assert_eq!(
            store.open_blockers(blocked.id).unwrap(),
            vec![base.id, other.id]
        );

        assert_eq!(store.close_ticket(base.id).unwrap(), Vec::new());
        assert_eq!(ids(store.ready_list().unwrap()), vec![other.id]);

        assert_eq!(store.close_ticket(other.id).unwrap(), vec![blocked.id]);
        assert_eq!(ids(store.ready_list().unwrap()), vec![blocked.id]);
        assert_eq!(store.close_ticket(other.id).unwrap(), vec![blocked.id]);
    }
}
