//! What runs next: effective priority and milestone, dependency edges and
//! the ready list (`docs/design/order.md`).
//!
//! Holds: `Effective`, the effective priorities and milestones, `blocked_by`,
//! `blocks`, `open_blockers`, `block`, `unblock`, `ready_list` and
//! `ready_ordered`.
//!
//! Edit it for: the order tickets start in, which tickets are ready, and
//! adding, removing or reading dependency edges.

use crate::values::runner::JobKind;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use serde::Serialize;

use super::super::{parsed, text};
use super::{COLUMNS, HELD, Store, StoreError, Ticket, TicketState, ticket_from};
use crate::values::ids::{Priority, TicketId, Timestamp};

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static AFTER_PRIORITY_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-support"))]
static READY_READS: std::sync::Mutex<Option<BTreeMap<String, usize>>> = std::sync::Mutex::new(None);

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
    /// When the ticket's own `fixes_main` mark was set, while the mark is in
    /// effect: the ticket is marked and its repo's main is red. Such a
    /// ticket sorts ahead of every other urgent one (`docs/design/order.md`,
    /// section 4). `None` otherwise.
    pub fixes_main_at: Option<Timestamp>,
}

impl Store {
    /// The [`Effective`] priority of every open ticket.
    pub fn effective_priorities(&self) -> Result<BTreeMap<TicketId, Effective>, StoreError> {
        self.reading(|| self.effective_priorities_in_snapshot())
    }

    fn effective_priorities_in_snapshot(
        &self,
    ) -> Result<BTreeMap<TicketId, Effective>, StoreError> {
        let open = text(&TicketState::Open)?;
        // A red release run holds as a red main does: a marked ticket is
        // urgent while either is on (order.md, Amendment 2026-12-09).
        let mut red = self.red_mains()?;
        red.extend(self.release_held()?);
        let mut own: BTreeMap<TicketId, (Priority, Option<Timestamp>)> = BTreeMap::new();
        // The tickets whose `fixes_main` mark is in effect, with its time.
        let mut fixing: BTreeMap<TicketId, Timestamp> = BTreeMap::new();
        {
            let mut statement = self.conn.prepare(
                "SELECT id, priority, priority_at, repo, fixes_main_at FROM tickets
                 WHERE state = ?1",
            )?;
            let rows = statement.query_map([&open], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    parsed::<Priority>(row, 1)?,
                    row.get::<_, Option<i64>>(2)?.map(Timestamp),
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?.map(Timestamp),
                ))
            })?;
            for row in rows {
                let (id, level, at, repo, mark) = row?;
                let at = at.filter(|_| level == Priority::Urgent);
                // While its repo's main is red a marked ticket is urgent
                // from the time it was marked, or earlier when it was
                // already urgent (section 4).
                match mark.filter(|_| red.contains(&repo)) {
                    Some(mark) => {
                        fixing.insert(id, mark);
                        let at = at.map_or(mark, |at| at.min(mark));
                        own.insert(id, (Priority::Urgent, Some(at)));
                    }
                    None => {
                        own.insert(id, (level, at));
                    }
                }
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        AFTER_PRIORITY_READ.with(|hook| {
            if let Some(action) = hook.borrow_mut().take() {
                action();
            }
        });
        let blocks = self.open_dependents()?;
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
                    fixes_main_at: None,
                },
                Some((Priority::Urgent, Some(other_at), other))
                    if level == Priority::Urgent && at.is_none_or(|at| other_at < at) =>
                {
                    Effective {
                        level,
                        urgent_at: Some(other_at),
                        from: Some(other),
                        fixes_main_at: fixing.get(&id).copied(),
                    }
                }
                _ => Effective {
                    level,
                    urgent_at: at,
                    from: None,
                    fixes_main_at: fixing.get(&id).copied(),
                },
            };
            effective.insert(id, found);
        }
        Ok(effective)
    }

    /// Each open ticket's open dependents: the tickets it blocks.
    fn open_dependents(&self) -> Result<BTreeMap<TicketId, Vec<TicketId>>, StoreError> {
        let open = text(&TicketState::Open)?;
        let mut blocks: BTreeMap<TicketId, Vec<TicketId>> = BTreeMap::new();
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
        Ok(blocks)
    }

    /// Each open ticket's effective milestone (`docs/design/order.md`,
    /// section 3): the earliest rank, counted from 0, in its repo's
    /// `milestones`, of its own milestone and that of every open ticket it
    /// blocks, through any number of edges. A ticket with no milestone in
    /// that set is absent.
    pub fn effective_milestones(&self) -> Result<BTreeMap<TicketId, usize>, StoreError> {
        let milestones = self.milestone_order()?;
        let mut own: BTreeMap<TicketId, Option<usize>> = BTreeMap::new();
        {
            let mut statement = self
                .conn
                .prepare("SELECT id, repo, milestone FROM tickets WHERE state = ?1")?;
            let rows = statement.query_map([text(&TicketState::Open)?], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                let (id, repo, milestone) = row?;
                let position = milestone.and_then(|milestone| {
                    milestones
                        .get(&repo)?
                        .iter()
                        .position(|listed| *listed == milestone)
                });
                own.insert(id, position);
            }
        }
        let blocks = self.open_dependents()?;
        let mut effective = BTreeMap::new();
        for &id in own.keys() {
            let mut seen = BTreeSet::from([id]);
            let mut next = vec![id];
            let mut earliest: Option<usize> = None;
            while let Some(other) = next.pop() {
                if let Some(position) = own.get(&other).copied().flatten() {
                    earliest = Some(earliest.map_or(position, |e| e.min(position)));
                }
                for &blocked in blocks.get(&other).into_iter().flatten() {
                    if seen.insert(blocked) {
                        next.push(blocked);
                    }
                }
            }
            if let Some(earliest) = earliest {
                effective.insert(id, earliest);
            }
        }
        Ok(effective)
    }

    /// A ticket's [`Effective`] priority. Only its open dependents can affect
    /// it; unrelated open tickets need not be read on a build-slot ask.
    pub fn effective_priority(&self, id: TicketId) -> Result<Effective, StoreError> {
        self.reading(|| {
            let ticket = self.ticket(id)?;
            if ticket.state != TicketState::Open {
                return Ok(Effective {
                    level: ticket.priority,
                    urgent_at: ticket.priority_at,
                    from: None,
                    fixes_main_at: None,
                });
            }
            let mut statement = self.conn.prepare(
                "WITH RECURSIVE dependents(id) AS (
                   SELECT ?1
                   UNION
                   SELECT d.ticket_id FROM dependents p
                   CROSS JOIN deps d ON d.blocked_by = p.id
                   CROSS JOIN tickets t ON t.id = d.ticket_id AND t.state = ?2
                 )
                 SELECT t.id, t.priority, t.priority_at, t.repo, t.fixes_main_at
                 FROM dependents d CROSS JOIN tickets t ON t.id = d.id",
            )?;
            let rows = statement
                .query_map(params![id.0, text(&TicketState::Open)?], |row| {
                    Ok((
                        TicketId(row.get(0)?),
                        parsed::<Priority>(row, 1)?,
                        row.get::<_, Option<i64>>(2)?.map(Timestamp),
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<i64>>(4)?.map(Timestamp),
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut red = BTreeSet::new();
            if rows.iter().any(|row| row.4.is_some()) {
                red = self.release_held()?;
                for (_, _, _, repo, mark) in &rows {
                    if mark.is_some() && !red.contains(repo) && self.red_main(repo)? {
                        red.insert(repo.clone());
                    }
                }
            }
            let mut own = None;
            let mut best = None;
            for (other, level, at, repo, mark) in rows {
                let at = at.filter(|_| level == Priority::Urgent);
                let fixing = mark.filter(|_| red.contains(&repo));
                let (level, at) = match fixing {
                    Some(mark) => (Priority::Urgent, Some(at.map_or(mark, |at| at.min(mark)))),
                    None => (level, at),
                };
                if other == id {
                    own = Some((level, at, fixing));
                } else {
                    let key = (level, at.map_or(i64::MAX, |at| at.0), other);
                    if best.as_ref().is_none_or(|(previous, _)| key < *previous) {
                        best = Some((key, at));
                    }
                }
            }
            let (level, at, fixing) = own.ok_or(StoreError::NoTicket(id))?;
            match best {
                Some(((other_level, _, other), other_at)) if other_level < level => Ok(Effective {
                    level: other_level,
                    urgent_at: other_at,
                    from: Some(other),
                    fixes_main_at: None,
                }),
                Some(((Priority::Urgent, _, other), Some(other_at)))
                    if level == Priority::Urgent && at.is_none_or(|at| other_at < at) =>
                {
                    Ok(Effective {
                        level,
                        urgent_at: Some(other_at),
                        from: Some(other),
                        fixes_main_at: fixing,
                    })
                }
                _ => Ok(Effective {
                    level,
                    urgent_at: at,
                    from: None,
                    fixes_main_at: fixing,
                }),
            }
        })
    }

    /// Every ticket `id` waits on, open or closed: the open ones first,
    /// then by id.
    pub fn blocked_by(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        self.edges(
            "SELECT deps.blocked_by FROM deps
             JOIN tickets other ON other.id = deps.blocked_by
             WHERE deps.ticket_id = ?1
             ORDER BY other.state != ?2, deps.blocked_by",
            id,
        )
    }

    /// Every ticket that waits on `id`, open or closed: the open ones first,
    /// then by id.
    pub fn blocks(&self, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        self.edges(
            "SELECT deps.ticket_id FROM deps
             JOIN tickets other ON other.id = deps.ticket_id
             WHERE deps.blocked_by = ?1
             ORDER BY other.state != ?2, deps.ticket_id",
            id,
        )
    }

    fn edges(&self, sql: &str, id: TicketId) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(sql)?;
        let found = statement
            .query_map(params![id.0, text(&TicketState::Open)?], |row| {
                row.get(0).map(TicketId)
            })?
            .collect::<Result<_, _>>()?;
        Ok(found)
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

    /// Count ready-list reads for this database across store connections in a test.
    #[cfg(any(test, feature = "test-support"))]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    pub fn count_ready_reads(&self, start: bool) -> usize {
        let mut counts = READY_READS.lock().unwrap();
        let counts = counts.get_or_insert_with(BTreeMap::new);
        let key = self.gate_key();
        if start {
            counts.insert(key, 0);
            0
        } else {
            counts.remove(&key).unwrap_or(0)
        }
    }

    /// The ready list: open tickets with no live claim and no hold. A blocker
    /// excludes a ticket unless it has a pushed head or a job not yet read. Ordered by
    /// [`Store::ready_ordered`].
    pub fn ready_list(&self) -> Result<Vec<Ticket>, StoreError> {
        #[cfg(any(test, feature = "test-support"))]
        #[allow(clippy::unwrap_used, clippy::expect_used)]
        if let Some(counts) = READY_READS.lock().unwrap().as_mut()
            && let Some(count) = counts.get_mut(&self.gate_key())
        {
            *count += 1;
        }
        Ok(self
            .ready_ordered()?
            .into_iter()
            .map(|(ticket, _)| ticket)
            .collect())
    }

    /// The ready list with each ticket's [`Effective`] priority, in the
    /// order the dispatcher starts them (`docs/design/order.md`, section
    /// 3): those whose `fixes_main` mark is in effect first, urgent tickets
    /// included, by the time each was marked (section 4, DECISION-t-863-1);
    /// then effectively `urgent` tickets, by the time `urgent` was set,
    /// earliest first; then a
    /// [started](Store::started) `normal` ticket before an unstarted one (the
    /// amendment of 2026-12-10 (2); a started `low` one is not first, so
    /// `normal` still goes before `low` in a milestone); then the effective milestone's rank (a
    /// ticket with none comes after every ranked one); then `normal` before
    /// `low`; then id. The ranks are read from `milestones` at each call, so
    /// a new rank applies at the next tick.
    pub fn ready_ordered(&self) -> Result<Vec<(Ticket, Effective)>, StoreError> {
        self.reading(|| self.ready_ordered_in_snapshot())
    }

    fn ready_ordered_in_snapshot(&self) -> Result<Vec<(Ticket, Effective)>, StoreError> {
        let effective = self.effective_priorities()?;
        let positions = self.effective_milestones()?;
        let started = self.started()?;
        let mut ready: Vec<(Ticket, Effective)> = self
            .ready_by_id()?
            .into_iter()
            .map(|ticket| {
                let found = effective.get(&ticket.id).copied().unwrap_or(Effective {
                    level: ticket.priority,
                    urgent_at: ticket.priority_at,
                    from: None,
                    fixes_main_at: None,
                });
                (ticket, found)
            })
            .collect();
        ready.sort_by_key(|(ticket, effective)| {
            let urgent = effective.level == Priority::Urgent;
            // A started `low` ticket does not lead: within a milestone
            // `normal` goes before `low`, started or not (order.md,
            // Amendment 2026-12-10 (2), as read with D-451-1).
            let leads = started.contains(&ticket.id) && effective.level != Priority::Low;
            // A red main's fix goes first, before every urgent ticket
            // (order.md section 3, DECISION-t-863-1).
            (
                effective.fixes_main_at.is_none(),
                effective.fixes_main_at,
                !urgent,
                effective.urgent_at,
                !leads,
                match urgent {
                    true => 0,
                    false => positions.get(&ticket.id).copied().unwrap_or(usize::MAX),
                },
                effective.level,
                ticket.id,
            )
        });
        Ok(ready)
    }

    /// The ready list, oldest first.
    fn ready_by_id(&self) -> Result<Vec<Ticket>, StoreError> {
        let mut statement = self.conn.prepare(
            &format!(
                "SELECT {COLUMNS} FROM tickets
             WHERE state = ?1
               AND NOT {HELD}
               AND run_mark = 0
               AND (NOT EXISTS (
                   SELECT 1 FROM deps
                   JOIN tickets blocker ON blocker.id = deps.blocked_by
                   WHERE deps.ticket_id = tickets.id AND blocker.state = ?1)
                   OR EXISTS (SELECT 1 FROM events WHERE ticket_id = tickets.id
                              AND name IN ('push.done', 'head.adopted')
                              AND seq > COALESCE((SELECT MAX(seq) FROM events r
                                  WHERE r.ticket_id = tickets.id AND r.name = 'ticket.reopened'), 0))
                   OR EXISTS (SELECT 1 FROM jobs JOIN runs ON runs.id = jobs.run_id
                              WHERE runs.ticket_id = tickets.id AND jobs.state IS NULL
                              AND jobs.handle IS NOT NULL AND jobs.kind != :helper))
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
                    ":helper": text(&JobKind::Helper)?,
                },
                ticket_from,
            )?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Add the edge "`ticket` is blocked by `by`". Refuses an edge that would
    /// close a cycle, including a ticket blocking itself, and an edge from or
    /// to a closed ticket: every reader counts only an open blocker on an open
    /// ticket, so that edge would be stored but show nowhere (t-521). A new
    /// edge appends `ticket.blocked`; adding an edge that exists changes
    /// nothing.
    pub fn block(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let blocked = self.ticket(ticket)?;
        let blocker = self.ticket(by)?;
        for (closed, side) in [(&blocked, "the ticket"), (&blocker, "its blocker")] {
            if closed.state == TicketState::Closed {
                return Err(StoreError::Refused {
                    ticket,
                    reason: format!(
                        "cannot block {ticket} by {by}: {side} {} is closed, \
                         so the block would record nothing",
                        closed.id
                    ),
                });
            }
        }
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
        let added = tx.execute(
            "INSERT OR IGNORE INTO deps (ticket_id, blocked_by) VALUES (?1, ?2)",
            [ticket.0, by.0],
        )?;
        self.open_block(ticket, by)?;
        // A block that takes is on the ticket's record (t-521); one that
        // exists already changes nothing, so it adds nothing.
        if added > 0 {
            // The event `ticket.blocked` {`blocker`}: `yard ticket block` added the edge "the
            // ticket is blocked by `blocker`", in the transaction that writes the edge. Written
            // only for a new edge, so a repeat adds none; a block on or by a closed ticket is
            // refused and writes nothing (t-521). Not a conductor event.
            self.append_event(
                ticket,
                "ticket.blocked",
                &serde_json::json!({ "blocker": by }),
            )?;
        }
        self.note_ticket_action(ticket, &format!("blocked by {by}"))?;
        // A ticket already at work continues to report its actual wait.
        if !self.blocker_allows_pass(ticket)? {
            self.end_open_wait(ticket)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove the edge "`ticket` is blocked by `by`". Removing an edge that
    /// does not exist changes nothing.
    pub fn unblock(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        self.joined(|| {
            self.ticket(ticket)?;
            self.ticket(by)?;
            self.conn.execute(
                "DELETE FROM deps WHERE ticket_id = ?1 AND blocked_by = ?2",
                [ticket.0, by.0],
            )?;
            self.end_block(ticket, by)?;
            self.note_ticket_action(ticket, &format!("unblocked from {by}"))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    use crate::store::testing::{new_ticket, ticket};
    use crate::values::clock::SystemClock;
    use std::sync::Arc;

    #[test]
    fn filing_a_dependent_during_priority_read_does_not_panic() {
        let dir = crate::store::testing::TempDir::new("order", "snapshot");
        let path = dir.path().join("yard.db");
        let reader = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let blocker = ticket(&reader, "blocker", &[]).id;
        let writer = Store::open(&path, Arc::new(SystemClock)).unwrap();
        AFTER_PRIORITY_READ.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                writer
                    .new_ticket(&new_ticket("dependent", &[blocker]))
                    .unwrap();
            }))
        });
        let ready = reader.ready_ordered().unwrap();
        assert!(ready.iter().any(|(ticket, _)| ticket.id == blocker));
    }
}
