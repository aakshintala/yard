//! Tickets, their dependency edges and the ready list.

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::{EventRow, Held, Store, StoreError, parsed, text};
use crate::types::{IssueNumber, TicketId, Tier, Timestamp};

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
    /// The tier a role set. The effective tier also takes any raise the
    /// conductor recorded; see [`crate::conductor::Facts`].
    pub tier: Tier,
    pub created_at: Timestamp,
    /// Labels carried for the repo (move.md section 2), sorted. Yard gives
    /// none a meaning.
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    /// The remote branch the ticket's work is on, when it is not yard's own
    /// `yard/t-<n>`. Written by an import only.
    pub branch: Option<String>,
    /// Fix rounds the ticket used before it came to yard.
    pub rounds_before: u32,
    /// The ticket gets the diagnose step before its build, whatever its kind.
    pub diagnose_first: bool,
}

/// What a ticket moved onto yard carries beside a [`NewTicket`]'s fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    pub branch: Option<String>,
    pub rounds_before: u32,
    pub diagnose_first: bool,
}

/// A condition that ends by itself, before which a ticket is not ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Hold {
    /// Until 00:00 UTC of a date: `until` is that instant.
    Date { until: Timestamp },
    /// Until a sighting comment lands on the ticket's issue.
    Sighting,
    /// Until the repo's issue `issue` closes on GitHub.
    Issue { issue: IssueNumber },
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
    pub tier: Tier,
}

const COLUMNS: &str = "id, github_issue, repo, title, body, state, kind, internal, created_at, tier, \
     labels, milestone, branch, rounds_before, diagnose_first";

/// A held ticket, as SQL over `tickets.id` with the clock at `?now`: a hold
/// row that is not a date already reached.
const HELD: &str = "EXISTS (SELECT 1 FROM holds
     WHERE holds.ticket_id = tickets.id AND (holds.until IS NULL OR holds.until > :now))";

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
        tier: parsed(row, 9)?,
        labels: serde_json::from_str(&row.get::<_, String>(10)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, error.into())
        })?,
        milestone: row.get(11)?,
        branch: row.get(12)?,
        rounds_before: row.get(13)?,
        diagnose_first: row.get(14)?,
    })
}

/// A label set as stored: sorted, each once.
fn labels_text(labels: &[String]) -> Result<String, StoreError> {
    let mut labels = labels.to_vec();
    labels.sort();
    labels.dedup();
    Ok(serde_json::to_string(&labels)?)
}

/// A hold as its row's key and date: kind, issue (0 unless an issue hold)
/// and `until`.
fn hold_row(hold: &Hold) -> (&'static str, i64, Option<i64>) {
    match hold {
        Hold::Date { until } => ("date", 0, Some(until.0)),
        Hold::Sighting => ("sighting", 0, None),
        Hold::Issue { issue } => ("issue", issue.0, None),
    }
}

impl Store {
    /// Create an open ticket. The store picks the id.
    pub fn new_ticket(&self, new: &NewTicket) -> Result<Ticket, StoreError> {
        self.new_ticket_moved(new, &Moved::default())
    }

    /// [`Store::new_ticket`] with what a moved ticket carries, in one
    /// transaction.
    pub fn new_ticket_moved(&self, new: &NewTicket, moved: &Moved) -> Result<Ticket, StoreError> {
        let tx = self.transaction()?;
        let id = self.insert_ticket(new)?.id;
        self.conn.execute(
            "UPDATE tickets SET labels = ?2, milestone = ?3, branch = ?4, rounds_before = ?5,
                 diagnose_first = ?6
             WHERE id = ?1",
            params![
                id.0,
                labels_text(&moved.labels)?,
                moved.milestone,
                moved.branch,
                moved.rounds_before,
                moved.diagnose_first,
            ],
        )?;
        let ticket = self.ticket(id)?;
        tx.commit()?;
        Ok(ticket)
    }

    /// Add `label` to an open ticket, or take it off with `remove`. Adding a
    /// label it has, or removing one it lacks, changes nothing.
    pub fn label(&self, id: TicketId, label: &str, remove: bool) -> Result<Ticket, StoreError> {
        let tx = self.transaction()?;
        let mut ticket = self.open_ticket(id)?;
        ticket.labels.retain(|have| have != label);
        if !remove {
            ticket.labels.push(label.to_string());
        }
        self.conn.execute(
            "UPDATE tickets SET labels = ?2 WHERE id = ?1",
            params![id.0, labels_text(&ticket.labels)?],
        )?;
        let ticket = self.ticket(id)?;
        tx.commit()?;
        Ok(ticket)
    }

    /// Set an open ticket's milestone, or clear it with `None`.
    pub fn set_milestone(
        &self,
        id: TicketId,
        milestone: Option<&str>,
    ) -> Result<Ticket, StoreError> {
        let tx = self.transaction()?;
        self.open_ticket(id)?;
        self.conn.execute(
            "UPDATE tickets SET milestone = ?2 WHERE id = ?1",
            params![id.0, milestone],
        )?;
        let ticket = self.ticket(id)?;
        tx.commit()?;
        Ok(ticket)
    }

    /// Whether the ticket has a hold that has not ended.
    pub fn is_held(&self, id: TicketId) -> Result<bool, StoreError> {
        self.is_held_at(id, self.now())
    }

    /// [`Store::is_held`] with the clock already read as `now`.
    pub(super) fn is_held_at(&self, id: TicketId, now: Timestamp) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM tickets WHERE id = :id AND {HELD})"),
            rusqlite::named_params! {":id": id.0, ":now": now.0},
            |row| row.get(0),
        )?)
    }

    /// Put `hold` on an open ticket that no live claim holds, checked in the
    /// same transaction as the insert, so a claim cannot land between the
    /// two ([`StoreError::AlreadyClaimed`] otherwise). A date hold replaces
    /// the ticket's date hold; a sighting or issue hold it has changes
    /// nothing.
    pub fn hold(&self, id: TicketId, hold: &Hold) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.open_ticket(id)?;
        let live = self
            .conn
            .query_row(
                "SELECT holder, expires_at FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                params![id.0, self.now().0],
                |row| Ok((row.get(0)?, Timestamp(row.get(1)?))),
            )
            .optional()?;
        if let Some((holder, expires_at)) = live {
            return Err(StoreError::AlreadyClaimed {
                ticket: id,
                holder,
                expires_at,
            });
        }
        let (kind, issue, until) = hold_row(hold);
        self.conn.execute(
            "INSERT INTO holds (ticket_id, kind, issue, until, set_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (ticket_id, kind, issue) DO UPDATE SET until = excluded.until,
                 set_at = excluded.set_at",
            params![id.0, kind, issue, until, self.now().0],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remove the ticket's hold of `hold`'s kind (for an issue hold, on that
    /// issue; a date hold's date is not compared), or every hold with `None`.
    /// Removing a hold the ticket lacks changes nothing.
    pub fn clear_hold(&self, id: TicketId, hold: Option<&Hold>) -> Result<(), StoreError> {
        self.ticket(id)?;
        match hold {
            None => self
                .conn
                .execute("DELETE FROM holds WHERE ticket_id = ?1", [id.0])?,
            Some(hold) => {
                let (kind, issue, _) = hold_row(hold);
                self.conn.execute(
                    "DELETE FROM holds WHERE ticket_id = ?1 AND kind = ?2 AND issue = ?3",
                    params![id.0, kind, issue],
                )?
            }
        };
        Ok(())
    }

    /// The ticket's holds that have not ended: a date hold whose date the
    /// clock has reached has ended by itself. Date first, then sighting, then
    /// issues by number.
    pub fn holds(&self, id: TicketId) -> Result<Vec<Hold>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT kind, issue, until FROM holds
             WHERE ticket_id = ?1 AND (until IS NULL OR until > ?2)
             ORDER BY CASE kind WHEN 'date' THEN 0 WHEN 'sighting' THEN 1 ELSE 2 END, issue",
        )?;
        let holds = statement
            .query_map(params![id.0, self.now().0], |row| {
                let kind: String = row.get(0)?;
                Ok(match kind.as_str() {
                    "date" => Hold::Date {
                        until: Timestamp(row.get(2)?),
                    },
                    "sighting" => Hold::Sighting,
                    _ => Hold::Issue {
                        issue: IssueNumber(row.get(1)?),
                    },
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(holds)
    }

    /// The ticket, refused when closed.
    fn open_ticket(&self, id: TicketId) -> Result<Ticket, StoreError> {
        let ticket = self.ticket(id)?;
        if ticket.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        Ok(ticket)
    }

    /// The writes of [`Store::new_ticket`], for a caller's transaction.
    pub(super) fn insert_ticket(&self, new: &NewTicket) -> Result<Ticket, StoreError> {
        let tx = &self.conn;
        let ticket = tx.query_row(
            &format!(
                "INSERT INTO tickets (github_issue, repo, title, body, state, kind, internal, created_at, tier)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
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
                text(&new.tier)?,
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

    /// Set a ticket's review tier and record who set it, in one transaction.
    /// A closed ticket keeps its tier, so it is refused.
    pub fn set_tier(&self, id: TicketId, tier: Tier, by: &str) -> Result<EventRow, StoreError> {
        let tx = self.transaction()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        self.conn.execute(
            "UPDATE tickets SET tier = ?1 WHERE id = ?2",
            params![text(&tier)?, id.0],
        )?;
        let row = self.append_event(
            id,
            "tier.set",
            &serde_json::json!({ "tier": tier, "by": by }),
        )?;
        tx.commit()?;
        Ok(row)
    }

    /// The tickets that carry every one of `labels` and, when given, the
    /// milestone `milestone`, oldest first. Exact matches.
    pub fn list_tickets_where(
        &self,
        labels: &[String],
        milestone: Option<&str>,
    ) -> Result<Vec<Ticket>, StoreError> {
        Ok(self
            .list_tickets()?
            .into_iter()
            .filter(|ticket| labels.iter().all(|label| ticket.labels.contains(label)))
            .filter(|ticket| milestone.is_none_or(|want| ticket.milestone.as_deref() == Some(want)))
            .collect())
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

    /// The ready list: every open ticket with no open blocker, no live claim
    /// and no hold that has not ended, oldest first.
    pub fn ready_list(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self.conn.prepare(
            &format!(
                "SELECT {COLUMNS} FROM tickets
             WHERE state = ?1
               AND NOT {HELD}
               AND NOT EXISTS (
                   SELECT 1 FROM deps
                   JOIN tickets blocker ON blocker.id = deps.blocked_by
                   WHERE deps.ticket_id = tickets.id AND blocker.state = ?1)
               AND NOT EXISTS (
                   SELECT 1 FROM claims
                   WHERE claims.ticket_id = tickets.id AND claims.expires_at > :now)
             ORDER BY id"
            )
            .replace("?1", ":open"),
        )?;
        let tickets = statement
            .query_map(
                rusqlite::named_params! {
                    ":open": text(&TicketState::Open)?,
                    ":now": self.now().0,
                },
                ticket_from,
            )?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Open tickets with a `close.requested` and no `after_merge.done`,
    /// blocked or not: the dispatcher launches these to run the close.
    pub fn close_requested(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM tickets
             WHERE state = ?1
               AND EXISTS (SELECT 1 FROM events
                   WHERE ticket_id = tickets.id AND name = 'close.requested')
               AND NOT EXISTS (SELECT 1 FROM events
                   WHERE ticket_id = tickets.id AND name = 'after_merge.done')
             ORDER BY id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Open)?], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Close a ticket and return the open tickets this leaves with no open
    /// blocker. Closing a closed ticket changes nothing and returns the same.
    pub fn close_ticket(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let tx = self.transaction()?;
        let unblocked = self.close(id)?;
        // No `after_merge.done` follows, so `closed` commitments fire too.
        self.fire_on_close(id, false)?;
        tx.commit()?;
        Ok(unblocked)
    }

    /// Ask for an open ticket to close with no merge: append the
    /// `close.requested` event `name`/`payload` and drop any claim, in one
    /// transaction. The holder's next fenced write fails with
    /// [`StoreError::ClaimLost`], so its pass stops; the next pass runs the
    /// after-merge step, which stops the ticket's unfinished job before it
    /// removes anything, then publishes the note and closes the ticket. The
    /// old holder's pass and the closing pass never run at once on one host:
    /// each holds the ticket's pass lock (see `Conductor::run`).
    pub fn request_close(
        &self,
        id: TicketId,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        self.request_close_checked(id, name, payload, || Ok(()))
    }

    /// [`Store::request_close`] after `check`, which reads inside the same
    /// transaction; when it refuses, nothing is written.
    pub fn request_close_checked(
        &self,
        id: TicketId,
        name: &str,
        payload: &Value,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let tx = self.transaction()?;
        check().map_err(|reason| StoreError::Refused { ticket: id, reason })?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let row = self.append_event(id, name, payload)?;
        tx.execute("DELETE FROM claims WHERE ticket_id = ?1", [id.0])?;
        tx.commit()?;
        Ok(row)
    }

    /// Add the edge "`ticket` is blocked by `by`". Refuses an edge that would
    /// close a cycle, including a ticket blocking itself. Adding an edge that
    /// exists changes nothing.
    pub fn block(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.ticket(ticket)?;
        self.ticket(by)?;
        let cycle = ticket == by
            || tx.query_row(
                "WITH RECURSIVE waits_on(id) AS (
                     SELECT blocked_by FROM deps WHERE ticket_id = ?1
                     UNION
                     SELECT deps.blocked_by FROM deps JOIN waits_on ON deps.ticket_id = waits_on.id)
                 SELECT EXISTS (SELECT 1 FROM waits_on WHERE id = ?2)",
                [by.0, ticket.0],
                |row| row.get::<_, bool>(0),
            )?;
        if cycle {
            return Err(StoreError::Cycle { ticket, by });
        }
        tx.execute(
            "INSERT OR IGNORE INTO deps (ticket_id, blocked_by) VALUES (?1, ?2)",
            [ticket.0, by.0],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remove the edge "`ticket` is blocked by `by`". Removing an edge that
    /// does not exist changes nothing.
    pub fn unblock(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        self.ticket(ticket)?;
        self.ticket(by)?;
        self.conn.execute(
            "DELETE FROM deps WHERE ticket_id = ?1 AND blocked_by = ?2",
            [ticket.0, by.0],
        )?;
        Ok(())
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
            // The close rule fires all but the `closed` commitments, which
            // `after_merge.done` fires; any it leaves open fire after it.
            self.fire_on_close(held.ticket, true)?;
            let (name, payload) = event(&unblocked)?;
            self.append_event(held.ticket, &name, &payload)?;
            self.fire_on_close(held.ticket, false)?;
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
    use std::time::Duration;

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
    fn edges_can_be_added_and_removed_but_never_close_a_cycle() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[a]).id;
        let c = ticket(&store, "c", &[b]).id;

        for (blocked, by) in [(a, a), (a, b), (a, c)] {
            assert!(
                matches!(store.block(blocked, by), Err(StoreError::Cycle { .. })),
                "{blocked} by {by}"
            );
        }
        assert_eq!(store.open_blockers(a).unwrap(), Vec::new());
        assert!(matches!(
            store.block(a, TicketId(9)),
            Err(StoreError::NoTicket(TicketId(9)))
        ));

        store.block(c, a).unwrap();
        store.block(c, a).unwrap();
        assert_eq!(store.open_blockers(c).unwrap(), vec![a, b]);
        store.unblock(c, b).unwrap();
        store.unblock(c, b).unwrap();
        assert_eq!(store.open_blockers(c).unwrap(), vec![a]);
        // With the edge b -> a gone, a may now wait on c.
        store.unblock(b, a).unwrap();
        store.unblock(c, a).unwrap();
        store.block(a, c).unwrap();
        assert_eq!(store.open_blockers(a).unwrap(), vec![c]);
    }

    #[test]
    fn a_role_sets_a_tier_and_the_event_names_the_role_and_a_closed_ticket_refuses() {
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        assert_eq!(store.ticket(id).unwrap().tier, Tier::Normal);

        let row = store.set_tier(id, Tier::Deep, "surveyor").unwrap();
        assert_eq!(row.name, "tier.set");
        assert_eq!(
            row.payload,
            serde_json::json!({"tier": "deep", "by": "surveyor"})
        );
        assert_eq!(store.ticket(id).unwrap().tier, Tier::Deep);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.set_tier(id, Tier::Small, "surveyor"),
            Err(StoreError::Closed(_))
        ));
        assert_eq!(store.ticket(id).unwrap().tier, Tier::Deep);
    }

    #[test]
    fn a_close_request_records_the_event_and_drops_the_claim() {
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        store.claim(id, "lane-a", Duration::from_secs(60)).unwrap();
        let payload = serde_json::json!({"reason": "duplicate of t-9", "by": "surveyor"});

        let row = store
            .request_close(id, "close.requested", &payload)
            .unwrap();
        assert_eq!(
            (row.name.as_str(), &row.payload),
            ("close.requested", &payload)
        );
        assert!(
            !store
                .renew_claim(id, "lane-a", Duration::from_secs(60))
                .unwrap()
        );
        assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.request_close(id, "close.requested", &payload),
            Err(StoreError::Closed(_))
        ));
        assert_eq!(store.events(id).unwrap().len(), 1);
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

    #[test]
    fn a_held_ticket_is_off_the_ready_list_and_a_date_hold_ends_by_itself() {
        let (store, clock) = store();
        let id = ticket(&store, "held", &[]).id;
        let ready = |store: &Store| store.ready_list().unwrap().len();
        let until = Timestamp(store.now().0 + 60_000);

        store.hold(id, &Hold::Date { until }).unwrap();
        // A second date replaces the first.
        let later = Timestamp(until.0 + 60_000);
        store.hold(id, &Hold::Date { until: later }).unwrap();
        store.hold(id, &Hold::Sighting).unwrap();
        for issue in [12, 7, 12] {
            let issue = IssueNumber(issue);
            store.hold(id, &Hold::Issue { issue }).unwrap();
        }
        let issue = |n| Hold::Issue {
            issue: IssueNumber(n),
        };
        assert_eq!(
            store.holds(id).unwrap(),
            vec![
                Hold::Date { until: later },
                Hold::Sighting,
                issue(7),
                issue(12)
            ]
        );
        assert_eq!(ready(&store), 0);

        store.clear_hold(id, Some(&Hold::Sighting)).unwrap();
        store.clear_hold(id, Some(&issue(7))).unwrap();
        assert_eq!(
            store.holds(id).unwrap(),
            vec![Hold::Date { until: later }, issue(12)]
        );
        store.clear_hold(id, Some(&issue(12))).unwrap();
        assert_eq!(ready(&store), 0);

        // The date hold ends when the clock reaches it: no one acts.
        clock.advance(Duration::from_secs(119));
        assert_eq!(ready(&store), 0);
        clock.advance(Duration::from_secs(1));
        assert_eq!(store.holds(id).unwrap(), Vec::new());
        assert_eq!(ready(&store), 1);

        // Clearing with no kind removes every hold.
        store.hold(id, &Hold::Sighting).unwrap();
        store.hold(id, &issue(3)).unwrap();
        store.clear_hold(id, None).unwrap();
        assert_eq!(store.holds(id).unwrap(), Vec::new());
        assert_eq!(ready(&store), 1);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.hold(id, &Hold::Sighting),
            Err(StoreError::Closed(_))
        ));
    }

    #[test]
    fn a_held_ticket_cannot_be_claimed_except_to_close_it_and_a_claimed_one_cannot_be_held() {
        let (store, _) = store();
        let id = ticket(&store, "a", &[]).id;
        let lease = std::time::Duration::from_secs(60);
        store.hold(id, &Hold::Sighting).unwrap();
        assert!(matches!(
            store.claim(id, "lane-a", lease),
            Err(StoreError::Held(held)) if held == id
        ));
        assert!(!store.is_claimed(id).unwrap());
        // The close path goes past a hold.
        store.claim_for_close(id, "lane-a", lease).unwrap();
        store.release_claim(id, "lane-a").unwrap();
        store.clear_hold(id, None).unwrap();
        store.claim(id, "lane-a", lease).unwrap();
        // The hold is refused in its own transaction while the claim lives.
        assert!(matches!(
            store.hold(id, &Hold::Sighting),
            Err(StoreError::AlreadyClaimed { .. })
        ));
        assert_eq!(store.holds(id).unwrap(), Vec::new());
    }

    #[test]
    fn labels_and_milestone_are_set_and_filter_the_list_by_exact_match() {
        let (store, _) = store();
        let moved = Moved {
            labels: vec!["bug".to_string(), "area:tui".to_string(), "bug".to_string()],
            milestone: Some("v0.0.1".to_string()),
            branch: Some("fix/thing".to_string()),
            rounds_before: 3,
            diagnose_first: true,
        };
        let a = store
            .new_ticket_moved(&new_ticket("a", &[]), &moved)
            .unwrap();
        assert_eq!(a.labels, ["area:tui", "bug"]);
        assert_eq!(a.milestone.as_deref(), Some("v0.0.1"));
        assert_eq!(a.branch.as_deref(), Some("fix/thing"));
        assert_eq!(a.rounds_before, 3);
        assert!(a.diagnose_first);
        assert_eq!(store.ticket(a.id).unwrap(), a);
        let b = ticket(&store, "b", &[]).id;
        assert_eq!(store.ticket(b).unwrap().labels, Vec::<String>::new());

        store.label(b, "area:tui", false).unwrap();
        store.label(b, "area:tui", false).unwrap();
        store.label(a.id, "bug", true).unwrap();
        assert_eq!(store.ticket(a.id).unwrap().labels, ["area:tui"]);

        let ids = |labels: &[&str], milestone: Option<&str>| {
            let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
            let found = store.list_tickets_where(&labels, milestone).unwrap();
            found.iter().map(|t| t.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&["area:tui"], None), vec![a.id, b]);
        assert_eq!(ids(&["area:*"], None), Vec::new());
        assert_eq!(ids(&["area:tui"], Some("v0.0.1")), vec![a.id]);
        store.label(b, "docs", false).unwrap();
        assert_eq!(ids(&["area:tui", "docs"], None), vec![b]);

        store.set_milestone(b, Some("v0.0.1")).unwrap();
        store.set_milestone(a.id, None).unwrap();
        assert_eq!(ids(&[], Some("v0.0.1")), vec![b]);
        assert_eq!(store.ticket(a.id).unwrap().milestone, None);
    }
}
