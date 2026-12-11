//! Blocked time, by the ticket that blocks (`docs/design/parks.md`, section
//! 5a): `ticket_blocks` holds each stretch a ticket spent blocked by another,
//! written in the transaction of the change that opens or ends it, so
//! `blocked[]` of `GET /api/rounds` can say which blocker held up the most.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError, TicketState, text};
use crate::types::{TicketId, Timestamp};

/// The migration that adds `ticket_blocks`: applying it opens a row for each
/// edge whose two tickets are open, starting then.
/// A row of `ticket_blocks`: `(ticket, blocked_by, started_at, ended_at)`.
pub type BlockRow = (TicketId, TicketId, Timestamp, Option<Timestamp>);

pub(super) const MIGRATION: &str = "202612102330_ticket_blocks";

/// One blocking ticket's line of `blocked[]`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockedStat {
    pub ticket: TicketId,
    pub title: String,
    pub state: String,
    /// Distinct tickets it blocked in the window.
    pub tickets: u32,
    /// Whole seconds of its rows, each cut to the window from `blocked_from`.
    pub total_secs: i64,
    /// The part of `total_secs` in which it was the blocked ticket's only
    /// open blocker: an upper bound on what a new cut would win back.
    pub sole_secs: i64,
}

/// `blocked[]` and `blocked_from` of `GET /api/rounds`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedReport {
    pub blocked: Vec<BlockedStat>,
    /// Where the record starts for the window: the latest of the window's
    /// start, the migration's time and the daily delete's cut.
    pub blocked_from: Timestamp,
}

impl Store {
    /// The writes of the migration [`MIGRATION`], in its transaction: a row
    /// from now for each edge whose two tickets are open, and the record's
    /// start at now.
    pub(super) fn backfill_blocks(&self) -> Result<(), StoreError> {
        let now = self.now().0;
        let open = text(&TicketState::Open)?;
        self.conn.execute(
            "INSERT INTO ticket_blocks (ticket, blocked_by, started_at)
             SELECT deps.ticket_id, deps.blocked_by, ?1 FROM deps
             JOIN tickets blocked ON blocked.id = deps.ticket_id
             JOIN tickets blocker ON blocker.id = deps.blocked_by
             WHERE blocked.state = ?2 AND blocker.state = ?2
             ORDER BY deps.ticket_id, deps.blocked_by",
            params![now, open],
        )?;
        self.conn.execute(
            "INSERT INTO ticket_blocks_from (id, from_at) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET from_at = MAX(from_at, excluded.from_at)",
            [now],
        )?;
        Ok(())
    }

    /// Open the row for the edge "`ticket` is blocked by `by`", for a
    /// caller's transaction: only when both tickets are open and the edge
    /// has no open row.
    pub(super) fn open_block(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        let open = text(&TicketState::Open)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO ticket_blocks (ticket, blocked_by, started_at)
             SELECT ?1, ?2, ?3
             WHERE (SELECT state FROM tickets WHERE id = ?1) = ?4
               AND (SELECT state FROM tickets WHERE id = ?2) = ?4",
            params![ticket.0, by.0, self.now().0, open],
        )?;
        Ok(())
    }

    /// Open the rows of every edge `ticket` is in, blocked or blocking,
    /// whose other ticket is open, for the transaction that opens `ticket`
    /// again.
    pub(super) fn open_blocks_of(&self, ticket: TicketId) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket_id, blocked_by FROM deps WHERE ticket_id = ?1 OR blocked_by = ?1",
        )?;
        let edges: Vec<(i64, i64)> = statement
            .query_map([ticket.0], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (blocked, by) in edges {
            self.open_block(TicketId(blocked), TicketId(by))?;
        }
        Ok(())
    }

    /// End the open row of the edge "`ticket` is blocked by `by`", for a
    /// caller's transaction.
    pub(super) fn end_block(&self, ticket: TicketId, by: TicketId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE ticket_blocks SET ended_at = MAX(started_at, ?3)
             WHERE ticket = ?1 AND blocked_by = ?2 AND ended_at IS NULL",
            params![ticket.0, by.0, self.now().0],
        )?;
        Ok(())
    }

    /// End every open row `ticket` is in, blocked or blocking, for the
    /// transaction that closes it.
    pub(super) fn end_blocks_of(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE ticket_blocks SET ended_at = MAX(started_at, ?2)
             WHERE (ticket = ?1 OR blocked_by = ?1) AND ended_at IS NULL",
            params![ticket.0, self.now().0],
        )?;
        Ok(())
    }

    /// Every row of `ticket_blocks`, oldest first.
    pub fn block_rows(&self) -> Result<Vec<BlockRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket, blocked_by, started_at, ended_at FROM ticket_blocks ORDER BY id",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    TicketId(row.get(1)?),
                    Timestamp(row.get(2)?),
                    row.get::<_, Option<i64>>(3)?.map(Timestamp),
                ))
            })?
            .collect::<Result<_, _>>()?)
    }

    /// The daily delete: rows that ended before `before` go, and the
    /// record's start moves forward to `before`, never back. Returns the
    /// rows deleted.
    pub fn prune_blocks(&self, before: Timestamp) -> Result<usize, StoreError> {
        self.joined(|| {
            let deleted = self.conn.execute(
                "DELETE FROM ticket_blocks WHERE ended_at IS NOT NULL AND ended_at < ?1",
                [before.0],
            )?;
            self.conn.execute(
                "INSERT INTO ticket_blocks_from (id, from_at) VALUES (1, ?1)
                 ON CONFLICT (id) DO UPDATE SET from_at = MAX(from_at, excluded.from_at)",
                [before.0],
            )?;
            Ok(deleted)
        })
    }

    /// `blocked[]` of `GET /api/rounds` over the window from `since` to now
    /// (parks.md section 5a): per blocking ticket, its rows cut to the window
    /// from `blocked_from`, an open one counted to now, and the part of that
    /// time it was the blocked ticket's only open blocker. Most sole time
    /// first.
    pub fn blocked_report(&self, since: Timestamp) -> Result<BlockedReport, StoreError> {
        self.blocked_report_between(since, || {})
    }

    /// [`Store::blocked_report`], calling `between` after the record's start
    /// is read and before the rows are: the one place a test lets another
    /// connection prune. The mark, the rows and the titles come from one
    /// snapshot, so a prune that commits meanwhile changes none of them.
    fn blocked_report_between(
        &self,
        since: Timestamp,
        between: impl FnOnce(),
    ) -> Result<BlockedReport, StoreError> {
        // A read transaction (deferred: no write lock), or the caller's own.
        let _snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        let now = self.now().0;
        let mark: i64 = self
            .conn
            .query_row("SELECT from_at FROM ticket_blocks_from", [], |row| {
                row.get(0)
            })
            .optional()?
            .unwrap_or(i64::MIN);
        let from = since.0.max(mark).min(now);
        between();
        let mut statement = self.conn.prepare(
            "SELECT ticket, blocked_by, started_at, ended_at FROM ticket_blocks
             WHERE ended_at IS NULL OR ended_at > ?1 ORDER BY id",
        )?;
        let rows: Vec<(i64, i64, i64, Option<i64>)> = statement
            .query_map([from], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        // Each blocked ticket's spans, cut to [from, now], by blocker.
        let mut spans: BTreeMap<i64, Vec<(i64, i64, i64)>> = BTreeMap::new();
        for (ticket, by, started, ended) in rows {
            let start = started.max(from);
            let end = ended.unwrap_or(now).min(now);
            if end > start {
                spans.entry(ticket).or_default().push((by, start, end));
            }
        }
        #[derive(Default)]
        struct Line {
            tickets: u32,
            total_ms: i64,
            sole_ms: i64,
        }
        let mut lines: BTreeMap<i64, Line> = BTreeMap::new();
        for spans in spans.values() {
            let mut blockers: Vec<i64> = spans.iter().map(|(by, _, _)| *by).collect();
            blockers.sort_unstable();
            blockers.dedup();
            for by in blockers {
                lines.entry(by).or_default().tickets += 1;
            }
            for (by, start, end) in spans {
                lines.entry(*by).or_default().total_ms += end - start;
            }
            // Between two consecutive edges of any span, the time is sole
            // when exactly one span covers it.
            let mut cuts: Vec<i64> = spans.iter().flat_map(|(_, s, e)| [*s, *e]).collect();
            cuts.sort_unstable();
            cuts.dedup();
            for pair in cuts.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let mut covering = spans.iter().filter(|(_, s, e)| *s <= a && *e >= b);
                if let (Some((by, _, _)), None) = (covering.next(), covering.next()) {
                    lines.entry(*by).or_default().sole_ms += b - a;
                }
            }
        }
        let mut blocked = Vec::with_capacity(lines.len());
        for (by, line) in lines {
            let (title, state): (String, String) = self.conn.query_row(
                "SELECT title, state FROM tickets WHERE id = ?1",
                [by],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            blocked.push(BlockedStat {
                ticket: TicketId(by),
                title,
                state,
                tickets: line.tickets,
                total_secs: line.total_ms / 1000,
                sole_secs: line.sole_ms / 1000,
            });
        }
        blocked.sort_by(|a, b| {
            b.sole_secs
                .cmp(&a.sole_secs)
                .then(b.total_secs.cmp(&a.total_secs))
                .then(a.ticket.0.cmp(&b.ticket.0))
        });
        Ok(BlockedReport {
            blocked,
            blocked_from: Timestamp(from),
        })
    }
}

#[cfg(test)]
mod tests;
