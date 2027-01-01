//! Each ticket's folded state, kept beside its events so that a reader or an
//! append does not load the history (`docs/design/ticket-state.md`, section
//! 3). The events stay the record: everything here can be filled again from
//! them.
//!
//! Holds: the rows of `ticket_state`, `ticket_state_members` and
//! `ticket_state_version`, and of `ticket_counted_state` and
//! `ticket_counted_members`, the state of the reviews that count for a ticket
//! with one left out; the update that runs with each append; the strict and
//! the unreadable read; the fill and the check. What an event does
//! to the state is `ticket_state::position`'s, and is not decided here.
//!
//! Edit it for: how the kept state is stored, filled, checked or refused.

use std::collections::HashSet;

use rusqlite::{ErrorCode, OptionalExtension, params};
use serde_json::Value;

use super::review_trust::{REVIEW_ASKED_AGAIN, REVIEW_RECEIPT, REVIEW_RECORDS, is_review_record};
use super::{EventRow, Store, StoreError, is_annotation};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::position::EventState;
use crate::values::position::kept::{self, KeptError, Row, Rows, VERSION};
use crate::values::{Event, Facts};

#[cfg(test)]
mod tests;

/// A ticket's kept state, as one read of the store.
pub struct KeptTicket {
    /// The last event, 0 for none.
    pub seq: i64,
    /// When the last event was written.
    pub last_at: Option<Timestamp>,
    /// [`super::last_record`] of the ticket's events.
    pub record: Option<EventRow>,
    /// The state, or [`StoreError::BadEvent`] when the history holds an event
    /// it cannot be read past.
    pub state: Result<EventState, StoreError>,
}

/// A ticket's state for a reader that must not fail on it.
pub struct Lenient {
    /// When the last event was written; `None` for no event.
    pub last_at: Option<Timestamp>,
    /// [`super::last_record`] of the ticket's events.
    pub record: Option<EventRow>,
    pub facts: Facts,
}

/// A ticket whose kept state is not what its events say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Differs {
    pub ticket: TicketId,
    pub why: String,
}

/// What a check of the kept state found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StateCheck {
    pub checked: usize,
    pub differs: Vec<Differs>,
}

/// The event a state cannot be read past, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bad {
    seq: i64,
    name: String,
    reason: String,
}

/// What a fold of a ticket's whole history gives.
struct Folded {
    seq: i64,
    record: Option<i64>,
    state: Result<Box<EventState>, Bad>,
}

/// The table of the kept state's members.
const MEMBERS: &str = "ticket_state_members";
/// The table of the members of the state of the reviews that count.
const COUNTED: &str = "ticket_counted_members";

/// The member rows of one ticket in `table`: [`MEMBERS`] or [`COUNTED`].
struct Members<'a> {
    store: &'a Store,
    ticket: TicketId,
    table: &'static str,
}

/// How far a read of the kept members goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Whole,
    Head,
    /// The whole state of the reviews and verifies that count.
    Counted,
}

impl Members<'_> {
    fn rows(&self, sql: &str, parameters: impl rusqlite::Params) -> Result<Vec<Row>, StoreError> {
        let mut statement = self.store.conn.prepare_cached(sql)?;
        let mut found = statement.query(parameters)?;
        let mut rows = Vec::new();
        while let Some(row) = found.next()? {
            rows.push(Row {
                ordinal: row.get(0)?,
                key: row.get(1)?,
                value: serde_json::from_str(
                    row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?,
                )?,
            });
        }
        Ok(rows)
    }

    fn write(&self, sql: &str, parameters: impl rusqlite::Params) -> Result<(), StoreError> {
        self.store.conn.prepare_cached(sql)?.execute(parameters)?;
        Ok(())
    }
}

impl Rows for Members<'_> {
    type Error = StoreError;

    fn all(&self, collection: &str) -> Result<Vec<Row>, StoreError> {
        self.rows(
            &format!(
                "SELECT ordinal, key, value FROM {table}
             WHERE ticket = ?1 AND collection = ?2 ORDER BY ordinal",
                table = self.table
            ),
            params![self.ticket.0, collection],
        )
    }

    fn keyed(&self, collection: &str, keys: &[String]) -> Result<Vec<Row>, StoreError> {
        self.rows(
            &format!(
                "SELECT ordinal, key, value FROM {table}
             INDEXED BY {table}_key
             WHERE ticket = ?1 AND collection = ?2
               AND key IN (SELECT value FROM json_each(?3)) ORDER BY +ordinal",
                table = self.table
            ),
            params![self.ticket.0, collection, serde_json::to_string(keys)?],
        )
    }

    fn tail(&self, collection: &str) -> Result<Option<Row>, StoreError> {
        let rows = self.rows(
            &format!(
                "SELECT ordinal, key, value FROM {table}
             WHERE ticket = ?1 AND collection = ?2 ORDER BY ordinal DESC LIMIT 1",
                table = self.table
            ),
            params![self.ticket.0, collection],
        )?;
        Ok(rows.into_iter().next())
    }

    fn put(&mut self, collection: &str, row: &Row) -> Result<(), StoreError> {
        self.write(
            &format!(
                "INSERT INTO {table} (ticket, collection, ordinal, key, value)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT DO UPDATE SET key = excluded.key, value = excluded.value",
                table = self.table
            ),
            params![
                self.ticket.0,
                collection,
                row.ordinal,
                row.key,
                row.value.to_string()
            ],
        )
    }

    fn remove(&mut self, collection: &str, ordinal: i64) -> Result<(), StoreError> {
        self.write(
            &format!(
                "DELETE FROM {table}
             WHERE ticket = ?1 AND collection = ?2 AND ordinal = ?3",
                table = self.table
            ),
            params![self.ticket.0, collection, ordinal],
        )
    }

    fn clear(&mut self, collection: &str) -> Result<(), StoreError> {
        self.write(
            &format!(
                "DELETE FROM {table} WHERE ticket = ?1 AND collection = ?2",
                table = self.table
            ),
            params![self.ticket.0, collection],
        )
    }
}

/// Whether `error` is the database failing the whole write, and not this
/// ticket's state failing to be kept.
fn fails_the_write(error: &StoreError) -> bool {
    let StoreError::Sqlite(error) = error else {
        return false;
    };
    matches!(
        error.sqlite_error_code(),
        Some(
            ErrorCode::DiskFull
                | ErrorCode::DatabaseBusy
                | ErrorCode::DatabaseLocked
                | ErrorCode::SystemIoFailure
                | ErrorCode::DatabaseCorrupt
                | ErrorCode::ReadOnly
                | ErrorCode::CannotOpen
                | ErrorCode::OutOfMemory
                | ErrorCode::NotADatabase
                | ErrorCode::FileLockingProtocolFailed
                | ErrorCode::OperationInterrupted
        )
    )
}

/// The version the state is kept by, for a store whose migration has just
/// made the tables: this build's when no event is there to fold.
pub(super) fn start_version(conn: &rusqlite::Connection) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO ticket_state_version (id, version)
         SELECT 1, CASE WHEN EXISTS (SELECT 1 FROM events) THEN 0 ELSE ?1 END",
        [VERSION],
    )?;
    Ok(())
}

/// Whether a start of `yardd` on this store fills any state: another version
/// kept it, or an append marked a ticket. False for a store without the
/// tables, whose migration is pending.
pub(super) fn fill_due(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let kept: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'ticket_state_version')",
        [],
        |row| row.get(0),
    )?;
    if !kept {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM ticket_state_version WHERE version = ?1)
             OR EXISTS (SELECT 1 FROM ticket_state WHERE rebuild = 1)",
        [VERSION],
        |row| row.get(0),
    )?)
}

impl Store {
    /// Bring `row`'s ticket's kept state forward by it, in the transaction
    /// that stored it. The event is never lost to this: when the state cannot
    /// be kept, what was written of it is undone and the ticket is marked
    /// unreadable. Only a database error that fails the whole write is
    /// returned.
    pub(super) fn note_state(&self, row: &EventRow) -> Result<(), StoreError> {
        type Kept = (Option<i64>, Option<i64>, Option<String>, bool, bool, i64);
        let (version, seq, state, bad, rebuild, before): Kept = self
            .conn
            .prepare_cached(
                "SELECT v.version, s.seq, s.state, s.bad_seq IS NOT NULL, COALESCE(s.rebuild, 0),
                        COALESCE((SELECT MAX(seq) FROM events
                                  WHERE ticket_id = ?1 AND seq < ?2), 0)
                 FROM (SELECT 1) LEFT JOIN ticket_state_version v ON v.id = 1
                                 LEFT JOIN ticket_state s ON s.ticket = ?1",
            )?
            .query_row(params![row.ticket.0, row.seq], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?;
        if version != Some(VERSION) {
            // Not this build's to change: `yardd` fills it at its start.
            self.conn
                .prepare_cached(
                    "INSERT INTO ticket_state (ticket, seq, state, rebuild) VALUES (?1, 0, '', 1)
                     ON CONFLICT DO UPDATE SET rebuild = 1",
                )?
                .execute([row.ticket.0])?;
            return Ok(());
        }
        if rebuild || seq.unwrap_or(0) != before {
            return self.fill_state(row.ticket);
        }
        let record = (!is_annotation(&row.name)).then_some(row.seq);
        if bad {
            return self.pass_state(row, record, None);
        }
        let event = match Event::from_row(row) {
            Ok(event) => event,
            Err(error) => return self.pass_state(row, record, Some(&error.to_string())),
        };
        self.keeping(row, record, || {
            let scalar: Value = match &state {
                Some(state) => serde_json::from_str(state)?,
                None => kept::empty()?,
            };
            // First, while the kept state is still the one before this event.
            self.note_counted(row, &event, &scalar)?;
            let next = self.advanced(row.ticket, MEMBERS, &scalar, &event)?;
            self.conn
                .prepare_cached(
                    "INSERT INTO ticket_state (ticket, seq, record, state) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT DO UPDATE SET seq = excluded.seq, state = excluded.state,
                         record = COALESCE(excluded.record, record)",
                )?
                .execute(params![row.ticket.0, row.seq, record, next.to_string()])?;
            Ok(())
        })
    }

    /// Bring `ticket`'s rows in `table` forward by `event`: the new scalar.
    fn advanced(
        &self,
        ticket: TicketId,
        table: &'static str,
        scalar: &Value,
        event: &Event,
    ) -> Result<Value, StoreError> {
        let mut members = Members {
            store: self,
            ticket,
            table,
        };
        kept::advance(scalar, &mut members, event).map_err(|error| match error {
            KeptError::Rows(error) => error,
            KeptError::Json(error) => StoreError::Json(error),
        })
    }

    /// Bring the state of the reviews that count forward by `row`. `before`
    /// is the kept state's scalar without `row`, and its member rows are
    /// without it still. A ticket starts to have the rows at its first review
    /// left out, as a copy of the kept state. Only what changes whether an
    /// earlier review counts has the history folded again.
    fn note_counted(
        &self,
        row: &EventRow,
        event: &Event,
        before: &Value,
    ) -> Result<(), StoreError> {
        if (row.name == REVIEW_ASKED_AGAIN && self.review_trusted()?)
            || (row.name == REVIEW_RECEIPT && self.receipt_is_late(row)?)
        {
            return self.fill_counted(row.ticket);
        }
        let counted = self.counted_scalar(row.ticket)?;
        if is_review_record(&row.name) && self.counting(vec![row.clone()])?.is_empty() {
            if counted.is_none() {
                self.conn
                    .prepare_cached(
                        "INSERT INTO ticket_counted_members
                         SELECT ticket, collection, ordinal, key, value
                         FROM ticket_state_members WHERE ticket = ?1",
                    )?
                    .execute([row.ticket.0])?;
                self.put_counted(row.ticket, before)?;
            }
            return Ok(());
        }
        let Some(counted) = counted else {
            return Ok(());
        };
        let next = self.advanced(row.ticket, COUNTED, &serde_json::from_str(&counted)?, event)?;
        self.put_counted(row.ticket, &next)
    }

    /// Whether the job of the receipt `row` has a review record already,
    /// which the receipt may make count.
    fn receipt_is_late(&self, row: &EventRow) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_ticket_name
                 WHERE ticket_id = ?1 AND name IN (?2, ?3)
                   AND json_extract(payload, '$.job') = ?4)",
            )?
            .query_row(
                params![
                    row.ticket.0,
                    REVIEW_RECORDS[0],
                    REVIEW_RECORDS[1],
                    row.payload["job"].as_i64()
                ],
                |row| row.get(0),
            )?)
    }

    /// The scalar of the state of the reviews that count; `None` when none
    /// is left out, and the kept state says it.
    fn counted_scalar(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .prepare_cached("SELECT state FROM ticket_counted_state WHERE ticket = ?1")?
            .query_row([ticket.0], |row| row.get(0))
            .optional()?)
    }

    fn put_counted(&self, ticket: TicketId, scalar: &Value) -> Result<(), StoreError> {
        self.conn
            .prepare_cached(
                "INSERT INTO ticket_counted_state (ticket, state) VALUES (?1, ?2)
                 ON CONFLICT DO UPDATE SET state = excluded.state",
            )?
            .execute(params![ticket.0, scalar.to_string()])?;
        Ok(())
    }

    /// The reviews and verifies of `ticket` that review trust leaves out.
    fn left_out(&self, ticket: TicketId) -> Result<HashSet<i64>, StoreError> {
        if !self.review_trusted()? {
            return Ok(HashSet::new());
        }
        let names = [REVIEW_RECORDS[0], REVIEW_RECORDS[1], REVIEW_ASKED_AGAIN];
        let rows = self.events_named(ticket, &names)?;
        let mut out: HashSet<i64> = rows.iter().map(|row| row.seq).collect();
        for row in self.counting(rows)? {
            out.remove(&row.seq);
        }
        Ok(out)
    }

    /// Fill `ticket`'s state of the reviews that count from its history, in
    /// the caller's transaction: no rows when none is left out, or when the
    /// history does not read.
    fn fill_counted(&self, ticket: TicketId) -> Result<(), StoreError> {
        for table in ["ticket_counted_members", "ticket_counted_state"] {
            self.conn
                .prepare_cached(&format!("DELETE FROM {table} WHERE ticket = ?1"))?
                .execute([ticket.0])?;
        }
        let out = self.left_out(ticket)?;
        if out.is_empty() {
            return Ok(());
        }
        let Ok(state) = self.fold_history(ticket, &out)?.state else {
            return Ok(());
        };
        let scalar = self.put_whole(ticket, COUNTED, &state)?;
        self.put_counted(ticket, &scalar)
    }

    /// [`Store::fill_counted`] for every ticket with a review or verify, as
    /// review trust turns on, in the caller's transaction.
    pub(super) fn fill_every_counted(&self) -> Result<(), StoreError> {
        let reviewed = self.ticket_ids(
            "SELECT DISTINCT ticket_id FROM events
             WHERE name IN ('review.done', 'verify.done') ORDER BY ticket_id",
        )?;
        for ticket in reviewed {
            self.fill_counted(ticket)?;
        }
        Ok(())
    }

    /// Write every member of `state` to `table`: its scalar.
    fn put_whole(
        &self,
        ticket: TicketId,
        table: &'static str,
        state: &EventState,
    ) -> Result<Value, StoreError> {
        let (scalar, rows) = kept::whole(state)?;
        let mut members = Members {
            store: self,
            ticket,
            table,
        };
        for (collection, row) in &rows {
            members.put(collection, row)?;
        }
        Ok(scalar)
    }

    /// Run `keep` in a savepoint: undone, with the ticket marked unreadable at
    /// `row`, when it fails for this ticket alone.
    fn keeping(
        &self,
        row: &EventRow,
        record: Option<i64>,
        keep: impl FnOnce() -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.conn.execute_batch("SAVEPOINT ticket_state")?;
        let kept = keep();
        match kept {
            Ok(()) => Ok(self.conn.execute_batch("RELEASE ticket_state")?),
            Err(error) => {
                let undone = self
                    .conn
                    .execute_batch("ROLLBACK TO ticket_state; RELEASE ticket_state");
                if fails_the_write(&error) {
                    return Err(error);
                }
                undone?;
                eprintln!(
                    "yardd: ticket {}'s state cannot be kept past event {} ({}): {error}",
                    row.ticket, row.seq, row.name
                );
                self.pass_state(row, record, Some(&error.to_string()))
            }
        }
    }

    /// Count `row` as seen by an unreadable ticket; `bad` marks it unreadable
    /// from this event on.
    fn pass_state(
        &self,
        row: &EventRow,
        record: Option<i64>,
        bad: Option<&str>,
    ) -> Result<(), StoreError> {
        let name = bad.map(|_| &row.name);
        let seq = bad.map(|_| row.seq);
        self.conn
            .prepare_cached(
                "INSERT INTO ticket_state (ticket, seq, record, state, bad_seq, bad_name, bad_reason)
                 VALUES (?1, ?2, ?3, '', ?4, ?5, ?6)
                 ON CONFLICT DO UPDATE SET seq = excluded.seq, rebuild = 0,
                     record = COALESCE(excluded.record, record),
                     bad_seq = COALESCE(bad_seq, excluded.bad_seq),
                     bad_name = COALESCE(bad_name, excluded.bad_name),
                     bad_reason = COALESCE(bad_reason, excluded.bad_reason)",
            )?
            .execute(params![row.ticket.0, row.seq, record, seq, name, bad])?;
        Ok(())
    }

    /// Fold `ticket`'s whole history without the events in `out`, one event
    /// in memory at a time.
    fn fold_history(&self, ticket: TicketId, out: &HashSet<i64>) -> Result<Folded, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, name, payload, at FROM events WHERE ticket_id = ?1 ORDER BY seq",
        )?;
        let mut rows = statement.query([ticket.0])?;
        let mut folded = Folded {
            seq: 0,
            record: None,
            state: Ok(Box::default()),
        };
        while let Some(row) = rows.next()? {
            let (seq, name): (i64, String) = (row.get(0)?, row.get(1)?);
            folded.seq = seq;
            if !is_annotation(&name) {
                folded.record = Some(seq);
            }
            if out.contains(&seq) {
                continue;
            }
            let Ok(state) = &mut folded.state else {
                continue;
            };
            let payload = row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
            let at = Timestamp(row.get(3)?);
            let event = serde_json::from_str(payload).and_then(|payload| {
                Event::from_row(&EventRow {
                    seq,
                    ticket,
                    name: name.clone(),
                    payload,
                    at,
                })
            });
            match event {
                Ok(event) => state.advance(&event),
                Err(error) => {
                    folded.state = Err(Bad {
                        seq,
                        name,
                        reason: error.to_string(),
                    });
                }
            }
        }
        Ok(folded)
    }

    /// Fill `ticket`'s kept state from its history, in the caller's
    /// transaction. Clears an unreadable mark when the history folds.
    fn fill_state(&self, ticket: TicketId) -> Result<(), StoreError> {
        let folded = self.fold_history(ticket, &HashSet::new())?;
        self.conn
            .prepare_cached("DELETE FROM ticket_state_members WHERE ticket = ?1")?
            .execute([ticket.0])?;
        self.conn
            .prepare_cached("DELETE FROM ticket_state WHERE ticket = ?1")?
            .execute([ticket.0])?;
        if folded.seq == 0 {
            return Ok(());
        }
        let last = EventRow {
            seq: folded.seq,
            ticket,
            name: String::new(),
            payload: Value::Null,
            at: Timestamp(0),
        };
        let state = match folded.state {
            Ok(state) => state,
            Err(bad) => {
                let row = EventRow {
                    seq: bad.seq,
                    name: bad.name,
                    ..last.clone()
                };
                self.pass_state(&row, folded.record, Some(&bad.reason))?;
                return self.pass_state(&last, folded.record, None);
            }
        };
        self.keeping(&last, folded.record, || {
            self.fill_counted(ticket)?;
            let scalar = self.put_whole(ticket, MEMBERS, &state)?;
            self.conn
                .prepare_cached(
                    "INSERT INTO ticket_state (ticket, seq, record, state) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![
                    ticket.0,
                    folded.seq,
                    folded.record,
                    scalar.to_string()
                ])?;
            Ok(())
        })
    }

    /// What `yardd` does at its start, before anything reads a state: fill
    /// every ticket when another version kept them, else those an append
    /// marked, in one transaction. Returns how many it filled. A start that
    /// fills none reads no history.
    pub fn fill_states(&self) -> Result<usize, StoreError> {
        if !fill_due(&self.conn)? {
            return Ok(0);
        }
        let tx = self.transaction()?;
        let same: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM ticket_state_version WHERE version = ?1)",
            [VERSION],
            |row| row.get(0),
        )?;
        let tickets = self.ticket_ids(match same {
            true => "SELECT ticket FROM ticket_state WHERE rebuild = 1 ORDER BY ticket",
            false => "SELECT id FROM tickets ORDER BY id",
        })?;
        if !same {
            self.conn.execute_batch(
                "DELETE FROM ticket_state_members; DELETE FROM ticket_state;
                 DELETE FROM ticket_counted_members; DELETE FROM ticket_counted_state;",
            )?;
        }
        for ticket in &tickets {
            self.fill_state(*ticket)?;
        }
        self.conn.execute(
            "INSERT INTO ticket_state_version (id, version, unchecked) VALUES (1, ?1, ?2)
             ON CONFLICT DO UPDATE SET version = excluded.version,
                 unchecked = MAX(unchecked, excluded.unchecked)",
            params![VERSION, !tickets.is_empty()],
        )?;
        tx.commit()?;
        Ok(tickets.len())
    }

    /// Fill `ticket`'s state again, or every ticket's, each in its own
    /// transaction: other writers get their turn between two tickets.
    pub fn rebuild_states(&self, ticket: Option<TicketId>) -> Result<usize, StoreError> {
        self.rebuild_states_unless(ticket, &|| false)
    }

    /// [`Store::rebuild_states`] for a caller that can be cancelled: `stop`
    /// is asked inside each ticket's write transaction, once it holds the
    /// lock and again before it commits, and rolls that ticket back.
    pub fn rebuild_states_unless(
        &self,
        ticket: Option<TicketId>,
        stop: &dyn Fn() -> bool,
    ) -> Result<usize, StoreError> {
        let go_on = || match stop() {
            true => Err(StoreError::StateCheckStopped),
            false => Ok(()),
        };
        if !self.state_version_current()? {
            return Err(StoreError::StateNotReady { ticket });
        }
        let tickets = match ticket {
            Some(ticket) => {
                self.ticket(ticket)?;
                vec![ticket]
            }
            None => self.ticket_ids("SELECT id FROM tickets ORDER BY id")?,
        };
        for ticket in &tickets {
            self.joined(|| {
                go_on()?;
                self.fill_state(*ticket)?;
                self.note_round_alert(*ticket)?;
                go_on()
            })?;
        }
        Ok(tickets.len())
    }

    fn state_version_current(&self) -> Result<bool, StoreError> {
        let version: Option<i64> = self
            .conn
            .query_row("SELECT version FROM ticket_state_version", [], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(version == Some(VERSION))
    }

    fn ticket_ids(&self, sql: &str) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(sql)?;
        let ids = statement.query_map([], |row| Ok(TicketId(row.get(0)?)))?;
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// `ticket`'s kept state. Refused with [`StoreError::StateNotReady`] when
    /// it is not this build's or not up to the ticket's last event, so a
    /// state that is behind is never read as true.
    pub fn kept(&self, ticket: TicketId) -> Result<KeptTicket, StoreError> {
        self.reading(|| self.kept_now(ticket, &[], Reach::Whole))
    }

    /// `ticket`'s state as the conductor counts it: [`Store::kept`]'s, without
    /// the reviews and verifies that [`Store::counting`] leaves out. Refused
    /// as that is. Reads none of the ticket's reviews.
    pub fn counted_state(&self, ticket: TicketId) -> Result<EventState, StoreError> {
        self.reading(|| self.kept_now(ticket, &[], Reach::Counted))?
            .state
    }

    /// `only` names the collections to read, none for every one: those left
    /// out come back empty.
    fn kept_now(
        &self,
        ticket: TicketId,
        only: &[&str],
        reach: Reach,
    ) -> Result<KeptTicket, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT COALESCE(v.version = ?2, 0) AND COALESCE(s.rebuild, 0) = 0
                    AND COALESCE(s.seq, 0) = COALESCE(
                        (SELECT MAX(seq) FROM events WHERE ticket_id = t.id), 0),
                    COALESCE(s.seq, 0), s.state, s.bad_seq, s.bad_name, s.bad_reason,
                    (SELECT at FROM events WHERE seq = s.seq),
                    r.seq, r.name, r.payload, r.at
             FROM tickets t LEFT JOIN ticket_state_version v ON v.id = 1
                            LEFT JOIN ticket_state s ON s.ticket = t.id
                            LEFT JOIN events r ON r.seq = s.record
             WHERE t.id = ?1",
        )?;
        let mut rows = statement.query([ticket.0, VERSION])?;
        let Some(row) = rows.next()? else {
            return Err(StoreError::NoTicket(ticket));
        };
        if !row.get::<_, bool>(0)? {
            return Err(StoreError::StateNotReady {
                ticket: Some(ticket),
            });
        }
        let record = match row.get::<_, Option<i64>>(7)? {
            Some(seq) => Some(EventRow {
                seq,
                ticket,
                name: row.get(8)?,
                payload: serde_json::from_str(&row.get::<_, String>(9)?)?,
                at: Timestamp(row.get(10)?),
            }),
            None => None,
        };
        let state = match (row.get(3)?, row.get::<_, Option<String>>(2)?) {
            (Some(seq), _) => Err(self.bad_event(
                ticket,
                Bad {
                    seq,
                    name: row.get(4)?,
                    reason: row.get(5)?,
                },
            )?),
            (None, None) => Ok(EventState::default()),
            (None, Some(scalar)) => match reach {
                Reach::Counted => match self.counted_scalar(ticket)? {
                    Some(counted) => self.restored(ticket, COUNTED, &counted, only, reach),
                    None => self.restored(ticket, MEMBERS, &scalar, only, reach),
                },
                _ => self.restored(ticket, MEMBERS, &scalar, only, reach),
            },
        };
        Ok(KeptTicket {
            seq: row.get(1)?,
            last_at: row.get::<_, Option<i64>>(6)?.map(Timestamp),
            record,
            state,
        })
    }

    /// The state in the rows. Rows that do not read back are this ticket's
    /// own fault, so they are an error in the state and not of the read.
    fn restored(
        &self,
        ticket: TicketId,
        table: &str,
        scalar: &str,
        only: &[&str],
        reach: Reach,
    ) -> Result<EventState, StoreError> {
        let named: Vec<&str> = match (reach, only) {
            (Reach::Whole | Reach::Counted, []) => Vec::new(),
            (Reach::Whole | Reach::Counted, names) => names.to_vec(),
            // Named one by one, so that the rows left out are never visited.
            (Reach::Head, only) => kept::names()
                .filter(|name| only.is_empty() || only.contains(name))
                .filter(|name| *name != kept::PUBLISHED && !kept::AT_HEAD.contains(name))
                .collect(),
        };
        let named = match named.as_slice() {
            [] => String::new(),
            names => format!("AND collection IN ('{}')", names.join("', '")),
        };
        let scalar: serde_json::Value = serde_json::from_str(scalar)?;
        let mut members = Vec::new();
        self.members_where(
            table,
            &format!("WHERE ticket = ?1 {named} ORDER BY collection, ordinal"),
            [ticket.0],
            &mut members,
        )?;
        // The pushed head counts as well: a second review's approval is of it,
        // and a commit not yet pushed may be ahead of it.
        let head = scalar["facts"]["head"].as_str();
        let pushed = scalar["facts"]["pushed"].as_str();
        if reach == Reach::Head && (head.is_some() || pushed.is_some()) {
            for name in kept::AT_HEAD {
                if only.is_empty() || only.contains(name) {
                    self.members_where(
                        MEMBERS,
                        // The planner prefers the primary key, which visits every
                        // head's members.
                        "INDEXED BY ticket_state_members_key
                         WHERE ticket = ?1 AND collection = ?2 AND key IN (?3, ?4)
                         ORDER BY +ordinal",
                        (ticket.0, name, head, pushed),
                        &mut members,
                    )?;
                }
            }
        }
        Ok(kept::restore(&scalar, members)?)
    }

    /// The member rows of `table` that `filter` picks, added to `members`.
    fn members_where(
        &self,
        table: &str,
        filter: &str,
        params: impl rusqlite::Params,
        members: &mut Vec<(String, Row)>,
    ) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT collection, ordinal, key, value FROM {table} {filter}"
        ))?;
        let mut found = statement.query(params)?;
        while let Some(row) = found.next()? {
            members.push((
                row.get(0)?,
                Row {
                    ordinal: row.get(1)?,
                    key: row.get(2)?,
                    value: serde_json::from_str(
                        row.get_ref(3)?.as_str().map_err(rusqlite::Error::from)?,
                    )?,
                },
            ));
        }
        Ok(())
    }

    /// The error a strict fold of the history gives at `bad`.
    fn bad_event(&self, ticket: TicketId, bad: Bad) -> Result<StoreError, StoreError> {
        let payload: Option<String> = self
            .conn
            .prepare_cached("SELECT payload FROM events WHERE seq = ?1")?
            .query_row([bad.seq], |row| row.get(0))
            .optional()?;
        let parsed = payload.map(|payload| {
            serde_json::from_str(&payload).and_then(|payload| {
                Event::from_row(&EventRow {
                    seq: bad.seq,
                    ticket,
                    name: bad.name.clone(),
                    payload,
                    at: Timestamp(0),
                })
            })
        });
        let source = match parsed {
            Some(Err(error)) => error,
            // The event reads: it was the state that could not be kept.
            _ => serde::de::Error::custom(&bad.reason),
        };
        Ok(StoreError::BadEvent {
            ticket,
            seq: bad.seq,
            name: bad.name,
            source,
        })
    }

    /// What `Facts::fold` gives for `ticket`'s events, without reading them;
    /// [`StoreError::BadEvent`] when one of them does not parse. The review
    /// epoch is not in it: a caller that needs it reads it live.
    pub fn facts(&self, ticket: TicketId) -> Result<Facts, StoreError> {
        Ok(self.kept(ticket)?.state?.facts)
    }

    /// [`Store::facts`] as far as where the ticket stands needs them: no
    /// [`kept::PUBLISHED`], and of [`kept::AT_HEAD`] the head's members
    /// alone. What a scheduler or a page reads.
    pub fn facts_at_head(&self, ticket: TicketId) -> Result<Facts, StoreError> {
        let kept = self.reading(|| self.kept_now(ticket, &[], Reach::Head))?;
        Ok(kept.state?.facts)
    }

    /// `ticket`'s facts with an event that does not read counted as one this
    /// build does not know: what a page shows, so as far as
    /// [`Store::facts_at_head`] reaches. Only a ticket that is
    /// unreadable, or waits to be rebuilt, has its history read for it.
    pub fn lenient(&self, ticket: TicketId) -> Result<Lenient, StoreError> {
        self.lenient_with(ticket, &[])
    }

    /// [`Store::lenient`] with only what the review rounds are worked out
    /// from ([`kept::ROUNDS_READ`]) sure to be in the facts.
    pub(super) fn lenient_rounds(&self, ticket: TicketId) -> Result<Lenient, StoreError> {
        self.lenient_with(ticket, kept::ROUNDS_READ)
    }

    fn lenient_with(&self, ticket: TicketId, only: &[&str]) -> Result<Lenient, StoreError> {
        match self.reading(|| self.kept_now(ticket, only, Reach::Head)) {
            Ok(KeptTicket {
                last_at,
                record,
                state: Ok(state),
                ..
            }) => {
                return Ok(Lenient {
                    last_at,
                    record,
                    facts: state.facts,
                });
            }
            Ok(_) | Err(StoreError::StateNotReady { .. }) => {}
            Err(error) => return Err(error),
        }
        let mut rows = self.events(ticket)?;
        let events: Vec<Event> = rows.iter().map(Event::lenient).collect();
        let record = rows.iter().rposition(|row| !is_annotation(&row.name));
        Ok(Lenient {
            last_at: rows.last().map(|row| row.at),
            record: record.map(|at| rows.swap_remove(at)),
            facts: super::event_read::replay(&events),
        })
    }

    /// Compare the kept state of `ticket`, or of every open ticket, with a
    /// fold of its whole history, in one snapshot. Writes nothing. `stop`
    /// is asked between two tickets and ends the check with an error.
    pub fn check_states(
        &self,
        ticket: Option<TicketId>,
        stop: &dyn Fn() -> bool,
    ) -> Result<StateCheck, StoreError> {
        self.reading(|| {
            if !self.state_version_current()? {
                return Err(StoreError::StateNotReady { ticket });
            }
            let tickets = match ticket {
                Some(ticket) => vec![ticket],
                None => {
                    self.ticket_ids("SELECT id FROM tickets WHERE state <> 'closed' ORDER BY id")?
                }
            };
            let mut check = StateCheck::default();
            for ticket in tickets {
                if stop() {
                    return Err(StoreError::StateCheckStopped);
                }
                check.checked += 1;
                if let Some(why) = self.state_differs(ticket)? {
                    check.differs.push(Differs { ticket, why });
                }
            }
            Ok(check)
        })
    }

    fn state_differs(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let kept = match self.kept_now(ticket, &[], Reach::Whole) {
            Ok(kept) => kept,
            Err(StoreError::StateNotReady { .. }) => {
                return Ok(Some("its kept state waits to be rebuilt".to_string()));
            }
            Err(error) => return Err(error),
        };
        let folded = self.fold_history(ticket, &HashSet::new())?;
        let readable = kept.state.is_ok();
        let why = match (kept.state, folded.state) {
            (Ok(kept), Ok(folded)) => (kept != *folded)
                .then(|| "its kept state is not what its events fold to".to_string()),
            (
                Err(StoreError::BadEvent {
                    seq, name, source, ..
                }),
                Err(bad),
            ) => {
                let same = seq == bad.seq && name == bad.name && source.to_string() == bad.reason;
                (!same).then(|| {
                    format!(
                        "it is marked unreadable at event {seq} ({name}), and its events \
                         cannot be read past {} ({}): {}",
                        bad.seq, bad.name, bad.reason
                    )
                })
            }
            (
                Err(StoreError::BadEvent {
                    seq, name, source, ..
                }),
                Ok(_),
            ) => Some(format!(
                "it is marked unreadable at event {seq} ({name}: {source}), and its events read"
            )),
            (Err(error), _) if fails_the_write(&error) => return Err(error),
            (Err(error), _) => Some(format!("its kept state does not read: {error}")),
            (Ok(_), Err(bad)) => Some(format!(
                "its event {} ({}) does not read and it is not marked: {}",
                bad.seq, bad.name, bad.reason
            )),
        };
        let place = (kept.seq, kept.record.map(|row| row.seq)) != (folded.seq, folded.record);
        if why.is_some() || place {
            return Ok(why.or(Some("its last event is not the one kept".to_string())));
        }
        match readable {
            true => self.counted_differs(ticket),
            false => Ok(None),
        }
    }

    /// [`Store::state_differs`] of the reviews that count, for a ticket whose
    /// kept state is right.
    fn counted_differs(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let out = self.left_out(ticket)?;
        let same = match self.counted_scalar(ticket)? {
            None => out.is_empty(),
            Some(_) if out.is_empty() => false,
            Some(_) => match (
                self.kept_now(ticket, &[], Reach::Counted)?.state,
                self.fold_history(ticket, &out)?.state,
            ) {
                (Ok(kept), Ok(folded)) => kept == *folded,
                (Err(error), _) if fails_the_write(&error) => return Err(error),
                (kept, folded) => kept.is_err() && folded.is_err(),
            },
        };
        Ok((!same).then(|| {
            "the kept state of its counted reviews is not what those events fold to".to_string()
        }))
    }

    /// Whether a start filled state that no check has passed since.
    pub fn state_unchecked(&self) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM ticket_state_version WHERE unchecked = 1)",
            [],
            |row| row.get(0),
        )?)
    }

    /// A check passed: a later deploy does not owe one for this fill.
    pub fn note_state_checked(&self) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE ticket_state_version SET unchecked = 0", [])?;
        Ok(())
    }
}
