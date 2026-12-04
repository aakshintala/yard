//! Tickets, their dependency edges and the ready list.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::{EventRow, Held, OWNER, Store, StoreError, parsed, text};
use crate::types::{IssueNumber, Priority, TicketId, Tier, Timestamp};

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
    /// Who filed the ticket (`docs/design/descriptions.md`, section 3): the
    /// caller of `yard ticket new`, `yardd` for a ticket the conductor filed,
    /// `unknown` for one filed before the column or with no caller named.
    pub filed_by: String,
    /// The level a role or the owner set (`docs/design/order.md`, section
    /// 2). The level the ready list sorts by also takes what the ticket
    /// inherits; see [`Effective`].
    pub priority: Priority,
    /// Who set `priority`, and why; `None` for a level nobody set.
    pub priority_by: Option<String>,
    pub priority_why: Option<String>,
    /// When the ticket's current unbroken `urgent` stretch began; `None`
    /// when it is not `urgent`.
    pub priority_at: Option<Timestamp>,
    /// 1 when filed, raised by each `yard ticket edit`. An edit names the
    /// revision it read, so two edits from one revision cannot both win.
    pub revision: i64,
}

/// The longest `why` a priority takes, in bytes.
pub const PRIORITY_WHY_MAX: usize = 200;

/// A ticket's priority as the ready list reads it (`docs/design/order.md`,
/// section 3): the highest of its own and that of every open ticket it
/// blocks, through any number of edges. Computed at read, stored nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Effective {
    pub level: Priority,
    /// When `urgent` was set: the earliest of the ticket's own time and
    /// every inherited one, so a blocker never sorts after the ticket it
    /// blocks. `None` unless `level` is `urgent`.
    pub urgent_at: Option<Timestamp>,
    /// The ticket whose level or time is the one in effect, when that is
    /// not the ticket's own.
    pub from: Option<TicketId>,
}

/// The event `yard ticket edit` appends: `ticket`, `by`, `revision` (the
/// one the edit made) and the `title` and `body` it replaced.
pub const TICKET_EDITED: &str = "ticket.edited";

/// What `yard ticket edit` changes, and the revision its caller read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketEdit<'a> {
    /// The revision the edit was written from; `None` is refused.
    pub at: Option<i64>,
    pub title: Option<&'a str>,
    pub body: Option<&'a str>,
    pub by: &'a str,
    /// Edit while a job of the ticket has not ended. That job keeps the
    /// brief it started with; the next reads the new text.
    pub running: bool,
}

/// The filer of a ticket filed before `filed_by`, or with no caller named.
pub const UNKNOWN_FILER: &str = "unknown";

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

const COLUMNS: &str = "id, github_issue, repo, title, body, state, kind, internal, created_at, \
     tier, filed_by, priority, priority_by, priority_why, priority_at, revision";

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
        filed_by: row
            .get::<_, Option<String>>(10)?
            .unwrap_or_else(|| UNKNOWN_FILER.to_string()),
        priority: parsed(row, 11)?,
        priority_by: row.get(12)?,
        priority_why: row.get(13)?,
        priority_at: row.get::<_, Option<i64>>(14)?.map(Timestamp),
        revision: row.get(15)?,
    })
}

/// Why `why` is not a priority's reason: more than one line, or over
/// [`PRIORITY_WHY_MAX`] bytes.
fn bad_why(why: &str) -> Option<String> {
    if why.contains(['\n', '\r']) {
        return Some("--why is one line".to_string());
    }
    (why.len() > PRIORITY_WHY_MAX).then(|| {
        format!(
            "--why is at most {PRIORITY_WHY_MAX} bytes, not {}",
            why.len()
        )
    })
}

impl Store {
    /// Create an open ticket. The store picks the id.
    pub fn new_ticket(&self, new: &NewTicket) -> Result<Ticket, StoreError> {
        self.new_ticket_by(None, new)
    }

    /// [`Store::new_ticket`], recording `filed_by` as the ticket's filer:
    /// the default taker of its `questions` and `spec_gap` parks and the
    /// addressee of a missing-part note. `None` records `unknown`.
    pub fn new_ticket_by(
        &self,
        filed_by: Option<&str>,
        new: &NewTicket,
    ) -> Result<Ticket, StoreError> {
        let tx = self.join()?;
        let ticket = self.insert_ticket(new, filed_by.unwrap_or(UNKNOWN_FILER))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ticket)
    }

    /// The writes of [`Store::new_ticket`], for a caller's transaction.
    pub(super) fn insert_ticket(
        &self,
        new: &NewTicket,
        filed_by: &str,
    ) -> Result<Ticket, StoreError> {
        let tx = &self.conn;
        let ticket = tx.query_row(
            &format!(
                "INSERT INTO tickets (github_issue, repo, title, body, state, kind, internal, created_at, tier, filed_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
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
                filed_by,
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

    /// Change an open ticket's title or body, raise its revision and append
    /// [`TICKET_EDITED`] holding the text it replaced, in one transaction.
    /// Refused when `edit.at` is not the ticket's revision, and while a job
    /// of the ticket has not ended unless `edit.running`: that job's brief
    /// was built from the old text. Blockers, holds and marks are not text
    /// and keep their own commands.
    pub fn edit_ticket(
        &self,
        id: TicketId,
        edit: &TicketEdit<'_>,
    ) -> Result<(Ticket, EventRow), StoreError> {
        let tx = self.transaction()?;
        let before = self.ticket(id)?;
        if before.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        let refuse = |reason: String| StoreError::Refused { ticket: id, reason };
        if edit.at != Some(before.revision) {
            let given = match edit.at {
                Some(at) => format!("not {at}"),
                None => "and the edit names none".to_string(),
            };
            return Err(refuse(format!(
                "{id} is at revision {}, {given}: read it again with `yard ticket show {id}` and \
                 give --at {}",
                before.revision, before.revision
            )));
        }
        if let Some(job) = self.unfinished_jobs(id)?.first()
            && !edit.running
        {
            return Err(refuse(format!(
                "{id} has {} job {} running, whose brief was built from the old text: give \
                 --running to edit it anyway; that job keeps its brief and the next job reads \
                 the new text",
                job.kind, job.id
            )));
        }
        let revision = before.revision + 1;
        let title = edit.title.unwrap_or(&before.title);
        let body = edit.body.unwrap_or(&before.body);
        self.conn.execute(
            "UPDATE tickets SET title = ?1, body = ?2, revision = ?3 WHERE id = ?4",
            params![title, body, revision, id.0],
        )?;
        let row = self.append_event(
            id,
            TICKET_EDITED,
            &serde_json::json!({
                "ticket": id,
                "by": edit.by,
                "revision": revision,
                "title": before.title,
                "body": before.body,
            }),
        )?;
        let ticket = self.ticket(id)?;
        tx.commit()?;
        Ok((ticket, row))
    }

    /// The title and body `id` had at `revision`: the ticket's own at its
    /// present revision, else the text the edit that ended `revision` kept.
    /// `None` for a revision the ticket never had.
    pub fn ticket_text_at(
        &self,
        id: TicketId,
        revision: i64,
    ) -> Result<Option<(String, String)>, StoreError> {
        let ticket = self.ticket(id)?;
        if revision == ticket.revision {
            return Ok(Some((ticket.title, ticket.body)));
        }
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        Ok(self
            .events(id)?
            .into_iter()
            .find(|row| row.name == TICKET_EDITED && row.payload["revision"] == revision + 1)
            .map(|row| (text(&row.payload["title"]), text(&row.payload["body"]))))
    }

    /// Set a ticket's priority and append `ticket.priority` {`level`, `by`,
    /// `why`}, in one transaction (`docs/design/order.md`, section 2).
    /// Refused: a `by` naming a lane, a `why` of more than one line or over
    /// [`PRIORITY_WHY_MAX`] bytes as given (before any trimming), `urgent`
    /// with no `why`, and a level `owner` set when `by` is not `owner`. Marking an urgent
    /// ticket `urgent` again keeps the time its stretch began and replaces
    /// only the reason.
    pub fn set_priority(
        &self,
        id: TicketId,
        level: Priority,
        by: &str,
        why: Option<&str>,
    ) -> Result<EventRow, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket: id, reason };
        if by.starts_with("lane:") {
            return Err(refuse(format!("{by} may not set a ticket's priority")));
        }
        // The limits hold for the text as given: trimming first would pass a
        // `why` of 200 bytes and a space, or one with a trailing newline.
        if let Some(reason) = why.and_then(bad_why) {
            return Err(refuse(reason));
        }
        let why = why.map(str::trim).filter(|why| !why.is_empty());
        if level == Priority::Urgent && why.is_none() {
            return Err(refuse(
                "urgent needs --why: one line on what is failing for want of it".to_string(),
            ));
        }
        let tx = self.join()?;
        let ticket = self.ticket(id)?;
        if ticket.priority_by.as_deref() == Some(OWNER) && by != OWNER {
            return Err(refuse(format!(
                "{id}'s priority {} was set by {OWNER}; only {OWNER} changes it",
                ticket.priority
            )));
        }
        let at = match (level, ticket.priority, ticket.priority_at) {
            (Priority::Urgent, Priority::Urgent, Some(at)) => Some(at),
            (Priority::Urgent, _, _) => Some(self.now()),
            _ => None,
        };
        self.conn.execute(
            "UPDATE tickets SET priority = ?1, priority_by = ?2, priority_why = ?3, priority_at = ?4
             WHERE id = ?5",
            params![text(&level)?, by, why, at.map(|at| at.0), id.0],
        )?;
        let row = self.append_event(
            id,
            "ticket.priority",
            &serde_json::json!({ "level": level, "by": by, "why": why }),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// The [`Effective`] priority of every open ticket.
    pub fn effective_priorities(&self) -> Result<BTreeMap<TicketId, Effective>, StoreError> {
        let open = text(&TicketState::Open)?;
        let mut own: BTreeMap<TicketId, (Priority, Option<Timestamp>)> = BTreeMap::new();
        {
            let mut statement = self
                .conn
                .prepare("SELECT id, priority, priority_at FROM tickets WHERE state = ?1")?;
            let rows = statement.query_map([&open], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    parsed::<Priority>(row, 1)?,
                    row.get::<_, Option<i64>>(2)?.map(Timestamp),
                ))
            })?;
            for row in rows {
                let (id, level, at) = row?;
                own.insert(id, (level, at.filter(|_| level == Priority::Urgent)));
            }
        }
        // Each open ticket's open dependents: the tickets it blocks.
        let mut blocks: BTreeMap<TicketId, Vec<TicketId>> = BTreeMap::new();
        {
            let mut statement = self.conn.prepare(
                "SELECT deps.blocked_by, deps.ticket_id FROM deps
                 JOIN tickets blocker ON blocker.id = deps.blocked_by
                 JOIN tickets blocked ON blocked.id = deps.ticket_id
                 WHERE blocker.state = ?1 AND blocked.state = ?1",
            )?;
            let rows = statement.query_map([&open], |row| {
                Ok((TicketId(row.get(0)?), TicketId(row.get(1)?)))
            })?;
            for row in rows {
                let (blocker, blocked) = row?;
                blocks.entry(blocker).or_default().push(blocked);
            }
        }
        let mut effective = BTreeMap::new();
        for (&id, &(level, at)) in &own {
            // The source in effect among the tickets `id` blocks: the
            // highest level, then the earliest urgent time, then the lowest id.
            let mut best: Option<(Priority, Option<Timestamp>, TicketId)> = None;
            let mut seen = BTreeSet::from([id]);
            let mut next: Vec<TicketId> = blocks.get(&id).cloned().unwrap_or_default();
            while let Some(other) = next.pop() {
                if !seen.insert(other) {
                    continue;
                }
                let (other_level, other_at) = own[&other];
                let key = |(level, at, id): (Priority, Option<Timestamp>, TicketId)| {
                    (level, at.map_or(i64::MAX, |at| at.0), id)
                };
                let candidate = (other_level, other_at, other);
                if best.is_none_or(|best| key(candidate) < key(best)) {
                    best = Some(candidate);
                }
                next.extend(blocks.get(&other).into_iter().flatten());
            }
            let found = match best {
                Some((other_level, _, other)) if other_level < level => Effective {
                    level: other_level,
                    urgent_at: best.and_then(|(_, at, _)| at),
                    from: Some(other),
                },
                Some((Priority::Urgent, Some(other_at), other))
                    if level == Priority::Urgent && at.is_none_or(|at| other_at < at) =>
                {
                    Effective {
                        level,
                        urgent_at: Some(other_at),
                        from: Some(other),
                    }
                }
                _ => Effective {
                    level,
                    urgent_at: at,
                    from: None,
                },
            };
            effective.insert(id, found);
        }
        Ok(effective)
    }

    /// A ticket's [`Effective`] priority. A closed ticket has its own level.
    pub fn effective_priority(&self, id: TicketId) -> Result<Effective, StoreError> {
        if let Some(effective) = self.effective_priorities()?.remove(&id) {
            return Ok(effective);
        }
        let ticket = self.ticket(id)?;
        Ok(Effective {
            level: ticket.priority,
            urgent_at: ticket.priority_at,
            from: None,
        })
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
    /// claim, in the order of [`Store::ready_ordered`].
    pub fn ready_list(&self) -> Result<Vec<Ticket>, StoreError> {
        Ok(self
            .ready_ordered()?
            .into_iter()
            .map(|(ticket, _)| ticket)
            .collect())
    }

    /// The ready list with each ticket's [`Effective`] priority, in the
    /// order the dispatcher starts them (`docs/design/order.md`, section
    /// 3): effective priority, then among `urgent` tickets the time
    /// `urgent` was set, earliest first, then id.
    pub fn ready_ordered(&self) -> Result<Vec<(Ticket, Effective)>, StoreError> {
        let effective = self.effective_priorities()?;
        let mut ready: Vec<(Ticket, Effective)> = self
            .ready_by_id()?
            .into_iter()
            .map(|ticket| {
                let found = effective.get(&ticket.id).copied().unwrap_or(Effective {
                    level: ticket.priority,
                    urgent_at: ticket.priority_at,
                    from: None,
                });
                (ticket, found)
            })
            .collect();
        ready.sort_by_key(|(ticket, effective)| (effective.level, effective.urgent_at, ticket.id));
        Ok(ready)
    }

    /// The ready list, oldest first.
    fn ready_by_id(&self) -> Result<Vec<Ticket>, StoreError> {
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

    /// Open tickets with a `close.requested` and no `after_merge.done`,
    /// blocked or not: the dispatcher launches these to run the close. A
    /// close that parked after the last request (its work could not be
    /// saved) waits for another request: an unpark ends the request.
    pub fn close_requested(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM tickets
             WHERE state = ?1
               AND EXISTS (SELECT 1 FROM events
                   WHERE ticket_id = tickets.id AND name = 'close.requested')
               AND NOT EXISTS (SELECT 1 FROM events
                   WHERE ticket_id = tickets.id AND name = 'after_merge.done')
               AND NOT EXISTS (SELECT 1 FROM events p
                   WHERE p.ticket_id = tickets.id AND p.name = 'parked'
                     AND p.seq > (SELECT MAX(seq) FROM events
                         WHERE ticket_id = tickets.id AND name = 'close.requested'))
             ORDER BY id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Open)?], |row| {
                Ok(TicketId(row.get(0)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Closed tickets whose work a close saved to a ref, and whose close
    /// (`after_merge.done`) was before `before`, with the ref not deleted
    /// since its last save: yardd deletes these. The 30 days run from the
    /// close, not from the save, which can come days earlier.
    pub fn closed_saves_before(&self, before: Timestamp) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT tickets.id FROM tickets
             WHERE tickets.state = ?1
               AND EXISTS (SELECT 1 FROM events c
                   WHERE c.ticket_id = tickets.id AND c.name = 'after_merge.done'
                     AND c.at < ?2)
               AND (SELECT MAX(seq) FROM events s
                    WHERE s.ticket_id = tickets.id AND s.name = 'close.saved')
                   > COALESCE((SELECT MAX(seq) FROM events d
                       WHERE d.ticket_id = tickets.id
                         AND d.name = 'close.saved_deleted'), 0)
             ORDER BY tickets.id",
        )?;
        let ids = statement
            .query_map(params![text(&TicketState::Closed)?, before.0], |row| {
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
        // A ticket that ends parked (a settled round-limit park merges with
        // no `unparked`) has no park left to take.
        self.close_park(id, "closed: the ticket closed")?;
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

    fn edit<'a>(at: i64, by: &'a str) -> TicketEdit<'a> {
        TicketEdit {
            at: Some(at),
            title: None,
            body: None,
            by,
            running: false,
        }
    }

    #[test]
    fn an_edit_by_a_role_that_did_not_file_the_ticket_keeps_the_old_text_in_its_event() {
        let (store, _) = store();
        let blocker = ticket(&store, "blocker", &[]).id;
        let filed = store
            .new_ticket_by(Some("owner"), &new_ticket("Old title", &[blocker]))
            .unwrap();
        assert_eq!(filed.revision, 1);

        let (edited, row) = store
            .edit_ticket(
                filed.id,
                &TicketEdit {
                    title: Some("New title"),
                    ..edit(1, "flywheel")
                },
            )
            .unwrap();
        assert_eq!(
            (edited.title.as_str(), edited.body.as_str(), edited.revision),
            ("New title", filed.body.as_str(), 2)
        );
        assert_eq!(row.name, TICKET_EDITED);
        assert_eq!(
            row.payload,
            serde_json::json!({
                "ticket": filed.id, "by": "flywheel", "revision": 2,
                "title": "Old title", "body": filed.body,
            })
        );
        // The filer and the blockers are not text: an edit keeps them.
        assert_eq!(edited.filed_by, "owner");
        assert_eq!(store.open_blockers(filed.id).unwrap(), vec![blocker]);

        let (edited, _) = store
            .edit_ticket(
                filed.id,
                &TicketEdit {
                    body: Some("A new body."),
                    ..edit(2, "surveyor")
                },
            )
            .unwrap();
        assert_eq!(
            (edited.title.as_str(), edited.body.as_str(), edited.revision),
            ("New title", "A new body.", 3)
        );
        // Each revision's text can be had again.
        let at = |revision| store.ticket_text_at(filed.id, revision).unwrap();
        assert_eq!(at(1), Some(("Old title".to_string(), filed.body.clone())));
        assert_eq!(at(2), Some(("New title".to_string(), filed.body.clone())));
        assert_eq!(
            at(3),
            Some(("New title".to_string(), "A new body.".to_string()))
        );
        assert_eq!(at(4), None);
    }

    #[test]
    fn an_edit_from_an_older_revision_is_refused_and_names_the_current_one() {
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        let title = |title| TicketEdit {
            title: Some(title),
            ..edit(1, "surveyor")
        };
        store.edit_ticket(id, &title("first")).unwrap();
        // A second editor who read revision 1 does not also win.
        let refused = store.edit_ticket(id, &title("second")).unwrap_err();
        assert!(matches!(refused, StoreError::Refused { .. }), "{refused}");
        assert!(refused.to_string().contains("revision 2"), "{refused}");
        assert!(refused.to_string().contains("--at 2"), "{refused}");
        let missing = TicketEdit {
            at: None,
            ..title("second")
        };
        let refused = store.edit_ticket(id, &missing).unwrap_err().to_string();
        assert!(refused.contains("revision 2"), "{refused}");
        let ticket = store.ticket(id).unwrap();
        assert_eq!((ticket.title.as_str(), ticket.revision), ("first", 2));
        assert_eq!(store.events(id).unwrap().len(), 1);

        store.close_ticket(id).unwrap();
        assert!(matches!(
            store.edit_ticket(id, &edit(2, "surveyor")),
            Err(StoreError::Closed(_))
        ));
    }

    #[test]
    fn an_edit_while_a_job_runs_needs_running_and_one_with_none_in_flight_does_not() {
        use crate::ports::job_runner::{JobKind, JobState};
        let (store, _) = store();
        let id = ticket(&store, "base", &[]).id;
        let lease = Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        // A live claim with no job in flight: the next job reads the new text.
        store.edit_ticket(id, &edit(1, "surveyor")).unwrap();

        let run = store.start_run(id, "mac").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let refused = store.edit_ticket(id, &edit(2, "surveyor")).unwrap_err();
        let refused = refused.to_string();
        assert!(
            refused.contains(&format!("build job {}", job.id)),
            "{refused}"
        );
        assert!(refused.contains("--running"), "{refused}");
        assert_eq!(store.ticket(id).unwrap().revision, 2);

        let running = TicketEdit {
            running: true,
            ..edit(2, "surveyor")
        };
        assert_eq!(store.edit_ticket(id, &running).unwrap().0.revision, 3);

        store
            .finish_job(job.id, JobState::Succeeded, "log", None)
            .unwrap();
        assert_eq!(
            store
                .edit_ticket(id, &edit(3, "surveyor"))
                .unwrap()
                .0
                .revision,
            4
        );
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

    fn ready_ids(store: &Store) -> Vec<TicketId> {
        store.ready_list().unwrap().iter().map(|t| t.id).collect()
    }

    fn urgent(store: &Store, id: TicketId) {
        store
            .set_priority(id, Priority::Urgent, "surveyor", Some("checks fail"))
            .unwrap();
    }

    #[test]
    fn an_urgent_ticket_comes_before_older_normal_ones_and_low_after_them() {
        let (store, _) = store();
        let low = ticket(&store, "low", &[]).id;
        let old = ticket(&store, "old", &[]).id;
        let fix = ticket(&store, "fix", &[]).id;
        store
            .set_priority(low, Priority::Low, "flywheel", None)
            .unwrap();
        urgent(&store, fix);
        assert_eq!(ready_ids(&store), vec![fix, old, low]);
    }

    #[test]
    fn urgent_tickets_start_in_the_order_they_were_marked_whatever_their_ids() {
        let (store, clock) = store();
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        urgent(&store, second);
        clock.advance(Duration::from_secs(1));
        urgent(&store, first);
        assert_eq!(ready_ids(&store), vec![second, first]);

        // Marking it again keeps its time and replaces the reason only.
        clock.advance(Duration::from_secs(1));
        store
            .set_priority(second, Priority::Urgent, "flywheel", Some("still failing"))
            .unwrap();
        assert_eq!(ready_ids(&store), vec![second, first]);
        let again = store.ticket(second).unwrap();
        assert_eq!(again.priority_why.as_deref(), Some("still failing"));
        // Cleared and marked again, a new stretch starts.
        store
            .set_priority(second, Priority::Normal, "flywheel", None)
            .unwrap();
        assert_eq!(store.ticket(second).unwrap().priority_at, None);
        urgent(&store, second);
        assert_eq!(ready_ids(&store), vec![first, second]);
    }

    #[test]
    fn a_blocker_of_an_urgent_ticket_reads_urgent_until_the_edge_or_the_ticket_goes() {
        let (store, clock) = store();
        let old = ticket(&store, "old", &[]).id;
        let deeper = ticket(&store, "deeper", &[]).id;
        let blocker = ticket(&store, "blocker", &[deeper]).id;
        let target = ticket(&store, "target", &[blocker]).id;
        urgent(&store, target);
        // Two edges away, `deeper` inherits too.
        assert_eq!(ready_ids(&store), vec![deeper, old]);
        let effective = store.effective_priority(deeper).unwrap();
        assert_eq!(effective.level, Priority::Urgent);
        assert_eq!(effective.from, Some(target));
        assert_eq!(
            effective.urgent_at,
            store.ticket(target).unwrap().priority_at
        );

        // A blocker marked urgent later than what it blocks takes the
        // earlier time, so it never sorts after the ticket it blocks.
        let other = ticket(&store, "other", &[]).id;
        clock.advance(Duration::from_secs(1));
        urgent(&store, other);
        clock.advance(Duration::from_secs(1));
        urgent(&store, deeper);
        assert_eq!(ready_ids(&store), vec![deeper, other, old]);
        assert_eq!(store.effective_priority(deeper).unwrap().from, Some(target));
        store
            .set_priority(deeper, Priority::Normal, "surveyor", None)
            .unwrap();
        store
            .set_priority(other, Priority::Normal, "surveyor", None)
            .unwrap();

        // With the edge gone it is normal again and sorts by id; the
        // blocker, now ready, still blocks the urgent ticket.
        store.unblock(blocker, deeper).unwrap();
        let effective = store.effective_priority(deeper).unwrap();
        assert_eq!((effective.level, effective.from), (Priority::Normal, None));
        assert_eq!(ready_ids(&store), vec![blocker, old, deeper, other]);
        store.block(blocker, deeper).unwrap();
        assert_eq!(ready_ids(&store), vec![deeper, old, other]);

        // Once the urgent ticket closes, its blockers are normal again.
        store.close_ticket(target).unwrap();
        assert_eq!(ready_ids(&store), vec![old, deeper, other]);
        assert_eq!(store.effective_priority(blocker).unwrap().from, None);
    }

    #[test]
    fn a_why_is_checked_as_given_not_as_trimmed() {
        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        let long_then_space = format!("{} ", "x".repeat(PRIORITY_WHY_MAX));
        for why in [long_then_space.as_str(), "reason\n", "reason\n\n", "a\nb"] {
            assert!(
                matches!(
                    store.set_priority(id, Priority::Urgent, "surveyor", Some(why)),
                    Err(StoreError::Refused { .. })
                ),
                "{why:?}"
            );
        }
        let exact = "x".repeat(PRIORITY_WHY_MAX);
        store
            .set_priority(id, Priority::Urgent, "surveyor", Some(&exact))
            .unwrap();
    }

    #[test]
    fn a_closed_ticket_takes_a_priority_change() {
        let (store, _) = store();
        let id = ticket(&store, "done", &[]).id;
        store.close_ticket(id).unwrap();
        store
            .set_priority(id, Priority::Low, "surveyor", None)
            .unwrap();
        assert_eq!(store.ticket(id).unwrap().priority, Priority::Low);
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
