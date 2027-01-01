//! The append-only event record.
//!
//! Holds: `append_held` (the conductor's append), `append_event` (for anyone
//! else), `events`, and the histories a dispatcher pass keeps.
//!
//! Edit it for: Event queries.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::OptionalExtension;
use rusqlite::params;
use serde_json::Value;

use super::{Held, NewPost, Store, StoreError};
use crate::values::constants::PASS_HISTORY_LIMIT_BYTES;
use crate::values::ids::{FindingId, JobId, RunId, TicketId, Timestamp};

pub use crate::values::ticket::EventRow;

/// The histories one dispatcher pass has loaded, each with its text's size.
#[derive(Default)]
pub(super) struct Histories {
    bytes: usize,
    tickets: HashMap<TicketId, (Arc<Vec<EventRow>>, usize)>,
    /// The tickets whose history did not fit.
    too_large: HashSet<TicketId>,
    /// A console write's one ticket, cached only until that write returns.
    write_ticket: Option<TicketId>,
}

/// What a ticket's past evidence is found by: a field of an event's payload
/// that has its own index, `events_key_<name>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKey {
    Job,
    AfterJob,
    Head,
    Commit,
    Review,
}

impl EventKey {
    fn name(self) -> &'static str {
        match self {
            EventKey::Job => "job",
            EventKey::AfterJob => "after_job",
            EventKey::Head => "head",
            EventKey::Commit => "commit",
            EventKey::Review => "review",
        }
    }
}

/// A test as a verdict names it.
#[derive(Debug, Clone, Copy)]
pub struct TestKey<'a> {
    pub workflow: &'a str,
    pub job: &'a str,
    pub binary: &'a str,
    pub test: &'a str,
}

/// The verdicts of ticket `?1` on head `?2`.
const VERDICTS_ON_HEAD: &str = "events INDEXED BY events_key_head
     WHERE events.ticket_id = ?1 AND json_extract(events.payload, '$.head') = ?2
     AND events.name = 'verdict.posted'";

/// Whether the listed `test` is the [`TestKey`] in `?3` to `?6`.
const THE_TEST: &str = "json_extract(test.value, '$.workflow') = ?3
     AND json_extract(test.value, '$.job') = ?4
     AND json_extract(test.value, '$.binary') = ?5
     AND json_extract(test.value, '$.test') = ?6";

/// The events [`Store::lane_records`] reads.
const LANE_RECORDS: [&str; 11] = [
    "placed",
    "placement.moved",
    "parked",
    "spend.stopped",
    "unparked",
    "close.requested",
    "claim.done",
    "push.done",
    "worktree.rerooted",
    "wip.saved",
    "ticket.evicted",
];

impl Store {
    /// Tickets whose latest placement on this host was followed by host loss.
    pub fn forgotten_on(&self, host: &str) -> Result<Vec<TicketId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT lost.ticket_id FROM events AS lost INDEXED BY events_host_lost
             JOIN events AS placement ON placement.seq = (
                 SELECT seq FROM events
                 WHERE ticket_id = lost.ticket_id AND name IN ('placed', 'placement.moved')
                 ORDER BY seq DESC LIMIT 1)
             WHERE lost.name = 'parked' AND json_extract(lost.payload, '$.reason') = 'host_lost'
               AND lost.seq > placement.seq
               AND CASE placement.name WHEN 'placed' THEN json_extract(placement.payload, '$.host')
                   ELSE json_extract(placement.payload, '$.to') END = ?1
             ORDER BY lost.ticket_id",
        )?;
        Ok(stmt
            .query_map([host], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Tickets ever moved off this host, except those currently placed on it.
    pub fn moved_from(&self, host: &str) -> Result<Vec<TicketId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT moved.ticket_id FROM events AS moved
             WHERE moved.name = 'placement.moved' AND json_extract(moved.payload, '$.from') = ?1
             AND NOT EXISTS (
               SELECT 1 FROM events AS placement
               WHERE placement.seq = (SELECT seq FROM events
                   WHERE ticket_id = moved.ticket_id AND name IN ('placed', 'placement.moved')
                   ORDER BY seq DESC LIMIT 1)
                 AND CASE placement.name WHEN 'placed' THEN json_extract(placement.payload, '$.host')
                     ELSE json_extract(placement.payload, '$.to') END = ?1
                 AND NOT EXISTS (SELECT 1 FROM events AS lost WHERE lost.ticket_id = moved.ticket_id
                     AND lost.name = 'parked' AND json_extract(lost.payload, '$.reason') = 'host_lost'
                     AND lost.seq > placement.seq)
             ) ORDER BY moved.ticket_id",
        )?;
        Ok(stmt
            .query_map([host], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Keep each history read from here on, up to
    /// [`PASS_HISTORY_LIMIT_BYTES`], until
    /// [`Store::drop_histories`]. A kept history is never stale: the record is
    /// append-only, so each read asks for the events past the last one kept.
    pub fn keep_histories(&self) {
        *self.histories.borrow_mut() = Some(Histories::default());
    }

    /// Cache one ticket's history for the duration of a console write. The
    /// caller owns the transaction; discarding the cache before it ends keeps
    /// uncommitted events from surviving a rollback.
    pub fn with_write_history<T>(&self, ticket: TicketId, f: impl FnOnce() -> T) -> T {
        struct Restore<'a> {
            cell: &'a std::cell::RefCell<Option<Histories>>,
            previous: Option<Histories>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                *self.cell.borrow_mut() = self.previous.take();
            }
        }
        let previous = self.histories.replace(Some(Histories {
            write_ticket: Some(ticket),
            ..Histories::default()
        }));
        let _restore = Restore {
            cell: &self.histories,
            previous,
        };
        f()
    }

    /// Drop the kept histories. Returns how many tickets' histories did not
    /// fit.
    pub fn drop_histories(&self) -> usize {
        self.histories
            .borrow_mut()
            .take()
            .map_or(0, |histories| histories.too_large.len())
    }

    /// Append one event to a ticket's record, and fire every open commitment
    /// whose trigger it matches, in one transaction: the caller's when it has
    /// one. Events are never changed or deleted: the schema refuses both.
    pub fn append_event(
        &self,
        ticket: TicketId,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        if !self.conn.is_autocommit() {
            return self.append_and_fire(ticket, name, payload);
        }
        let tx = self.transaction()?;
        let row = self.append_and_fire(ticket, name, payload)?;
        tx.commit()?;
        Ok(row)
    }

    fn append_and_fire(
        &self,
        ticket: TicketId,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        self.ticket(ticket)?;
        // A merge into the tools repo asks for its deploy in the same
        // transaction as `merge.done` (`docs/design/worker.md`, section 9).
        let tx = match name == "merge.done" && self.tools_repo.is_some() {
            true => self.join()?,
            false => None,
        };
        // A review record carries its real actor, and only the review worker,
        // or admin for a record that never counts, may write one (identities.md
        // ticket 6).
        if super::is_review_record(name) {
            super::may_write_review_record(super::record_actor(payload))
                .map_err(|reason| StoreError::Refused { ticket, reason })?;
        }
        // A park gets its taker in `for`, and its topic, here: every park,
        // whoever writes it, has one (`docs/design/parks.md`, section 2).
        let mut payload = payload.clone();
        let after = self.before_append(ticket, name, &mut payload)?;
        let at = self.now();
        let seq = self.conn.query_row(
            "INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, ?2, ?3, ?4)
             RETURNING seq",
            params![ticket.0, name, payload.to_string(), at.0],
            |row| row.get(0),
        )?;
        let row = EventRow {
            seq,
            ticket,
            name: name.to_string(),
            payload,
            at,
        };
        // Before anything reads the ticket's state in this transaction.
        self.note_state(&row)?;
        // A merge hold and its release are one event name: the note says which.
        let action = match name == super::merge_holds::TICKET_MERGE_HOLD {
            true => super::merge_holds::hold_action(&row.payload),
            false => name,
        };
        self.note_event_action(ticket, action, Some(row.seq))?;
        self.after_append(&row, after)?;
        self.note_round_alert(ticket)?;
        self.want_merged_tools(ticket, name, &row.payload)?;
        self.fire_on_event(&row)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// [`Store::append_event`] after `check`, in one transaction. `check`
    /// reads inside it, so what it saw still holds when the event is
    /// written; when it refuses, nothing is written.
    pub fn append_event_checked(
        &self,
        ticket: TicketId,
        name: &str,
        payload: &Value,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let tx = self.transaction()?;
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        let row = self.append_event(ticket, name, payload)?;
        tx.commit()?;
        Ok(row)
    }

    /// Append one event as the holder of the ticket's claim, renewing the
    /// claim in the same transaction. Fails with [`StoreError::ClaimLost`],
    /// and appends nothing, when the holder has no live claim. Every append
    /// the conductor makes goes through here or through a call that says it
    /// writes under the claim.
    pub fn append_held(
        &self,
        held: Held<'_>,
        name: &str,
        payload: &Value,
    ) -> Result<EventRow, StoreError> {
        self.while_held(held, || self.append_event(held.ticket, name, payload))
    }

    /// [`Store::append_held`] for several events, in one transaction.
    pub fn append_held_all(
        &self,
        held: Held<'_>,
        events: &[(String, Value)],
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            for (name, payload) in events {
                self.append_event(held.ticket, name, payload)?;
            }
            Ok(())
        })
    }

    /// [`Store::append_held_all`] with `yardd`'s notice `notice` written in
    /// the same transaction ([`Store::yardd_notice`]): both land or neither
    /// does.
    pub fn append_held_all_noticing(
        &self,
        held: Held<'_>,
        events: &[(String, Value)],
        notice: &NewPost,
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            for (name, payload) in events {
                self.append_event(held.ticket, name, payload)?;
            }
            self.yardd_notice(notice)?;
            Ok(())
        })
    }

    /// A job's start, under the claim: `start` reads the ticket, and `job`'s
    /// own starts ([`Store::job_starts`]), inside the write transaction and
    /// returns what the caller keeps and the event to append, or `None` to
    /// append nothing. An edit of the ticket commits wholly before it, and
    /// `start` reads the new text, or wholly after.
    pub fn append_held_at_start<T>(
        &self,
        held: Held<'_>,
        job: JobId,
        start: impl FnOnce(
            &super::Ticket,
            &[EventRow],
        ) -> Result<(T, Option<(String, Value)>), StoreError>,
    ) -> Result<T, StoreError> {
        self.while_held(held, || {
            let starts = self.job_starts(held.ticket, job)?;
            let (kept, event) = start(&self.ticket(held.ticket)?, &starts)?;
            if let Some((name, payload)) = event {
                self.append_event(held.ticket, &name, &payload)?;
            }
            Ok(kept)
        })
    }

    /// The events of `ticket` that record a start of `job`, oldest first. It
    /// returns those rows and none of the ticket's others.
    pub fn job_starts(&self, ticket: TicketId, job: JobId) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, name, payload, at FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name IN (?2, ?3)
             AND json_extract(payload, '$.job') = ?4 ORDER BY seq",
        )?;
        let [started, picked] = super::overrides::JOB_STARTS;
        let mut rows = statement.query(params![ticket.0, started, picked, job.0])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(EventRow {
                seq: row.get(0)?,
                ticket,
                name: row.get(1)?,
                payload: serde_json::from_str(&row.get::<_, String>(2)?)?,
                at: Timestamp(row.get(3)?),
            });
        }
        Ok(events)
    }

    /// [`Store::append_held`] for an event that depends on current state.
    /// `decide` runs inside the write transaction, reads what it needs from
    /// the store there, and returns the event to append, or `None` to append
    /// nothing; the claim is renewed either way. A write another connection
    /// commits before the transaction starts is in what `decide` reads; one
    /// it commits after waits for the write lock and lands after this append.
    pub fn append_held_if(
        &self,
        held: Held<'_>,
        decide: impl FnOnce() -> Result<Option<(String, Value)>, StoreError>,
    ) -> Result<(), StoreError> {
        self.append_held_if_then(held, decide, |_| Ok(()))
    }

    /// [`Store::append_held_if`], and `then` with the event appended, in
    /// the same transaction.
    pub fn append_held_if_then(
        &self,
        held: Held<'_>,
        decide: impl FnOnce() -> Result<Option<(String, Value)>, StoreError>,
        then: impl FnOnce(&EventRow) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            if let Some((name, payload)) = decide()? {
                let row = self.append_event(held.ticket, &name, &payload)?;
                then(&row)?;
            }
            Ok(())
        })
    }

    /// Append under a transaction after a guard reads its own kept state.
    pub fn append_events_checked(
        &self,
        ticket: TicketId,
        check: impl FnOnce() -> Result<(), String>,
        events: &[(String, Value)],
    ) -> Result<Vec<EventRow>, StoreError> {
        let tx = self.transaction()?;
        self.ticket(ticket)?;
        check().map_err(|reason| StoreError::Refused { ticket, reason })?;
        let rows = events
            .iter()
            .map(|(name, payload)| self.append_event(ticket, name, payload))
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit()?;
        Ok(rows)
    }

    /// A ticket's events, oldest first.
    pub(super) fn events(&self, ticket: TicketId) -> Result<Vec<EventRow>, StoreError> {
        self.history(ticket).map(Arc::unwrap_or_clone)
    }

    /// [`Store::events`], shared with the histories kept for a pass, so a
    /// reader that only looks does not copy them.
    pub(super) fn history(&self, ticket: TicketId) -> Result<Arc<Vec<EventRow>>, StoreError> {
        self.ticket(ticket)?;
        let kept = self
            .histories
            .borrow()
            .as_ref()
            .and_then(|histories| histories.tickets.get(&ticket).cloned());
        let after = kept
            .as_ref()
            .and_then(|(events, _)| events.last())
            .map_or(0, |event| event.seq);
        let (new, bytes) = self.events_after(ticket, after)?;
        let (mut events, kept_bytes) = match kept {
            Some(kept) if new.is_empty() => return Ok(kept.0),
            Some(kept) => kept,
            None => Default::default(),
        };
        let mut histories = self.histories.borrow_mut();
        let Some(histories) = histories.as_mut() else {
            return Ok(Arc::new(new));
        };
        // The kept copy goes first, so extending it copies nothing unless a
        // reader still holds it.
        let held = histories.tickets.remove(&ticket);
        // Ordinary pass histories cannot retain uncommitted data. A write's
        // private cache is discarded before its transaction can finish.
        if histories.write_ticket.is_some_and(|id| id != ticket)
            || (!self.conn.is_autocommit() && histories.write_ticket != Some(ticket))
        {
            if let Some(held) = held {
                histories.tickets.insert(ticket, held);
            }
            Arc::make_mut(&mut events).extend(new);
            return Ok(events);
        }
        drop(held);
        histories.bytes -= kept_bytes;
        Arc::make_mut(&mut events).extend(new);
        let bytes = kept_bytes + bytes;
        if histories.write_ticket == Some(ticket)
            || histories.bytes + bytes <= PASS_HISTORY_LIMIT_BYTES
        {
            histories.bytes += bytes;
            histories.tickets.insert(ticket, (events.clone(), bytes));
        } else {
            histories.too_large.insert(ticket);
        }
        Ok(events)
    }

    /// The event at a globally unique sequence, if one exists.
    pub fn event_at(&self, seq: i64) -> Result<Option<EventRow>, StoreError> {
        let found: Option<(i64, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT ticket_id, name, payload, at FROM events WHERE seq = ?1",
                [seq],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        found
            .map(|(ticket, name, payload, at)| {
                Ok(EventRow {
                    seq,
                    ticket: TicketId(ticket),
                    name,
                    payload: serde_json::from_str(&payload)?,
                    at: Timestamp(at),
                })
            })
            .transpose()
    }

    /// Ticket events after a sequence, in order, for a history excerpt.
    pub fn ticket_events_after(
        &self,
        ticket: TicketId,
        seq: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        self.ticket(ticket)?;
        Ok(self.events_after(ticket, seq)?.0)
    }

    /// A ticket's events past `seq`, and about the memory they hold.
    fn events_after(
        &self,
        ticket: TicketId,
        seq: i64,
    ) -> Result<(Vec<EventRow>, usize), StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, name, payload, at FROM events
             WHERE ticket_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let mut rows = statement.query([ticket.0, seq])?;
        let mut events = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            let payload: String = row.get(2)?;
            let event = EventRow {
                seq: row.get(0)?,
                ticket,
                name,
                payload: serde_json::from_str(&payload)?,
                at: Timestamp(row.get(3)?),
            };
            bytes += std::mem::size_of::<EventRow>() + event.name.capacity();
            bytes += decoded_bytes(&event.payload);
            events.push(event);
        }
        Ok((events, bytes))
    }

    /// `ticket`'s events called one of `names`, oldest first. It costs those
    /// events and not the ticket's others.
    pub fn events_named(
        &self,
        ticket: TicketId,
        names: &[&str],
    ) -> Result<Vec<EventRow>, StoreError> {
        self.events_named_between(ticket, names, i64::MIN, i64::MAX)
    }

    /// [`Store::events_named`] of those after `after` and before `before`.
    pub fn events_named_between(
        &self,
        ticket: TicketId,
        names: &[&str],
        after: i64,
        before: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, name, payload, at FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name IN (SELECT value FROM json_each(?2))
             AND seq > ?3 AND seq < ?4 ORDER BY seq",
        )?;
        let names = serde_json::to_string(names)?;
        let mut rows = statement.query(params![ticket.0, names, after, before])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(EventRow {
                seq: row.get(0)?,
                ticket,
                name: row.get(1)?,
                payload: serde_json::from_str(
                    row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?,
                )?,
                at: Timestamp(row.get(3)?),
            });
        }
        Ok(events)
    }

    /// One sequence-ordered page of the named records, strictly after `after`.
    pub(super) fn named_page(
        &self,
        ticket: TicketId,
        names: &[&str],
        after: i64,
        limit: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, name, payload, at FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name IN (SELECT value FROM json_each(?2))
             AND seq > ?3 ORDER BY seq LIMIT ?4",
        )?;
        let names = serde_json::to_string(names)?;
        let mut rows = statement.query(params![ticket.0, names, after, limit])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(EventRow {
                seq: row.get(0)?,
                ticket,
                name: row.get(1)?,
                payload: serde_json::from_str(
                    row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?,
                )?,
                at: Timestamp(row.get(3)?),
            });
        }
        Ok(events)
    }

    /// `ticket`'s events that say where it is placed, whether it is stopped
    /// and since when it waits: what admission, placement and the lane counts
    /// decide by. Their rules read these alone, so they give what they would
    /// for the whole history.
    pub fn lane_records(&self, ticket: TicketId) -> Result<Vec<EventRow>, StoreError> {
        self.ticket(ticket)?;
        self.events_named(ticket, &LANE_RECORDS)
    }

    /// The events that say whether `ticket` was moved to another host and has
    /// its worktree there: all the application’s unrooted-move reader reads.
    pub fn placement_moves(&self, ticket: TicketId) -> Result<Vec<EventRow>, StoreError> {
        self.newest_named(
            ticket,
            &[
                crate::values::constants::PLACEMENT_MOVED,
                "worktree.rerooted",
            ],
            i64::MAX,
        )
    }

    /// The newest of `ticket`'s events before `before` under each of `names`,
    /// oldest first: one index seek a name, whatever the history holds.
    pub fn newest_named(
        &self,
        ticket: TicketId,
        names: &[&str],
        before: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, payload, at FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name = ?2 AND seq < ?3 ORDER BY seq DESC LIMIT 1",
        )?;
        let mut events = Vec::new();
        for name in names {
            let mut rows = statement.query(params![ticket.0, name, before])?;
            if let Some(row) = rows.next()? {
                events.push(EventRow {
                    seq: row.get(0)?,
                    ticket,
                    name: (*name).to_string(),
                    payload: serde_json::from_str(
                        row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?,
                    )?,
                    at: Timestamp(row.get(2)?),
                });
            }
        }
        events.sort_by_key(|event| event.seq);
        Ok(events)
    }

    /// `ticket`'s events called one of `names` whose payload has `value` at
    /// `key`, oldest first: one index seek a name. SQLite steps over none of
    /// the ticket's other events.
    pub fn events_keyed(
        &self,
        ticket: TicketId,
        names: &[&str],
        key: EventKey,
        value: impl rusqlite::ToSql,
    ) -> Result<Vec<EventRow>, StoreError> {
        self.keyed_rows(ticket, names, key, value, i64::MAX, "ASC")
    }

    /// The newest of [`Store::events_keyed`] before `before`.
    pub fn newest_keyed(
        &self,
        ticket: TicketId,
        names: &[&str],
        key: EventKey,
        value: impl rusqlite::ToSql,
        before: i64,
    ) -> Result<Option<EventRow>, StoreError> {
        Ok(self
            .keyed_rows(ticket, names, key, value, before, "DESC LIMIT 1")?
            .pop())
    }

    /// The keyed rows of each name in `order`, all oldest first.
    fn keyed_rows(
        &self,
        ticket: TicketId,
        names: &[&str],
        key: EventKey,
        value: impl rusqlite::ToSql,
        before: i64,
        order: &str,
    ) -> Result<Vec<EventRow>, StoreError> {
        // The key is written into the SQL: SQLite uses an index on an
        // expression only for that same expression, never for a bound path.
        let key = key.name();
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT seq, payload, at FROM events INDEXED BY events_key_{key}
             WHERE ticket_id = ?1 AND json_extract(payload, '$.{key}') = ?2
             AND name = ?3 AND seq < ?4 ORDER BY seq {order}"
        ))?;
        let mut events = Vec::new();
        for name in names {
            let mut rows = statement.query(params![ticket.0, value, name, before])?;
            while let Some(row) = rows.next()? {
                events.push(EventRow {
                    seq: row.get(0)?,
                    ticket,
                    name: (*name).to_string(),
                    payload: serde_json::from_str(
                        row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?,
                    )?,
                    at: Timestamp(row.get(2)?),
                });
            }
        }
        events.sort_by_key(|event| event.seq);
        Ok(events)
    }

    /// Whether a verdict on `head` has `test` failing in an attempt of `run`
    /// before `attempt`. No verdict is loaded, however many the head has.
    pub fn failed_in_earlier_attempt(
        &self,
        ticket: TicketId,
        head: &str,
        test: TestKey<'_>,
        (run, attempt): (i64, u32),
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT EXISTS (SELECT 1 FROM {VERDICTS_ON_HEAD}
                 AND EXISTS (SELECT 1 FROM json_each(events.payload, '$.failed_in') AS run
                     WHERE json_extract(run.value, '$[0]') = ?7
                     AND json_extract(run.value, '$[1]') < ?8
                     AND EXISTS (SELECT 1 FROM json_each(run.value, '$[2]') AS test
                         WHERE {THE_TEST})))"
            ))?
            .query_row(
                params![
                    ticket.0,
                    head,
                    test.workflow,
                    test.job,
                    test.binary,
                    test.test,
                    run,
                    attempt
                ],
                |row| row.get(0),
            )?)
    }

    /// Whether a verdict on `head` has `test` failing, or passing only on a
    /// retry, and not because its build failed. No verdict is loaded.
    pub fn test_failed_on(
        &self,
        ticket: TicketId,
        head: &str,
        test: TestKey<'_>,
    ) -> Result<bool, StoreError> {
        let listed = |list: &str| {
            format!(
                "EXISTS (SELECT 1 FROM json_each(events.payload, '$.failures.{list}') AS test
                 WHERE {THE_TEST})"
            )
        };
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT EXISTS (SELECT 1 FROM {VERDICTS_ON_HEAD}
                 AND ({} OR {}) AND NOT {})",
                listed("tests"),
                listed("flaky"),
                listed("build_failed")
            ))?
            .query_row(
                params![
                    ticket.0,
                    head,
                    test.workflow,
                    test.job,
                    test.binary,
                    test.test
                ],
                |row| row.get(0),
            )?)
    }

    /// Whether a verdict on `head` says the build of a test called `name`
    /// failed. No verdict is loaded.
    pub fn test_build_failed_on(
        &self,
        ticket: TicketId,
        head: &str,
        name: &str,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT EXISTS (SELECT 1 FROM {VERDICTS_ON_HEAD}
                 AND EXISTS (SELECT 1
                     FROM json_each(events.payload, '$.failures.build_failed') AS test
                     WHERE json_extract(test.value, '$.test') = ?3))"
            ))?
            .query_row(params![ticket.0, head, name], |row| row.get(0))?)
    }

    /// Whether an event of `ticket` not called `but` names `job` or a later
    /// one as its job. No event is loaded.
    pub fn job_named_since(
        &self,
        ticket: TicketId,
        job: JobId,
        but: &str,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_key_job
                 WHERE ticket_id = ?1 AND name <> ?2
                 AND json_type(payload, '$.job') = 'integer'
                 AND json_extract(payload, '$.job') >= ?3)",
            )?
            .query_row(params![ticket.0, but, job.0], |row| row.get(0))?)
    }

    /// Whether `ticket` has an event not called `but` after `after` and
    /// before `before`. No event is loaded.
    pub fn event_between_but(
        &self,
        ticket: TicketId,
        after: i64,
        before: i64,
        but: &str,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM events
                 WHERE ticket_id = ?1 AND seq > ?2 AND seq < ?3 AND name <> ?4)",
            )?
            .query_row(params![ticket.0, after, before, but], |row| row.get(0))?)
    }

    /// Whether a fix before event `before` was sent `finding`. No event is
    /// loaded.
    pub fn fix_sent_before(
        &self,
        ticket: TicketId,
        finding: FindingId,
        before: i64,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_ticket_name
                 WHERE ticket_id = ?1 AND name = 'fix.done' AND seq < ?2
                 AND EXISTS (SELECT 1 FROM json_each(payload, '$.findings') WHERE value = ?3))",
            )?
            .query_row(params![ticket.0, before, finding.0], |row| row.get(0))?)
    }

    /// The sequence and time of `ticket`'s first event after `after` called
    /// one of `names`: one index seek a name, whatever follows it.
    pub(crate) fn first_named(
        &self,
        ticket: TicketId,
        names: &[&str],
        after: i64,
    ) -> Result<Option<(i64, i64)>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, at FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name = ?2 AND seq > ?3 ORDER BY seq LIMIT 1",
        )?;
        let mut first: Option<(i64, i64)> = None;
        for name in names {
            let found = statement
                .query_row(params![ticket.0, name, after], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            first = [first, found].into_iter().flatten().min();
        }
        Ok(first)
    }

    /// `ticket`'s last event not called one of `names`: one index seek a
    /// name its events have, however many of `names` follow it.
    pub fn last_event_but(
        &self,
        ticket: TicketId,
        names: &[&str],
    ) -> Result<Option<EventRow>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "WITH RECURSIVE used(name) AS (
                 SELECT MIN(name) FROM events WHERE ticket_id = ?1
                 UNION ALL
                 SELECT (SELECT MIN(e.name) FROM events e
                         WHERE e.ticket_id = ?1 AND e.name > used.name)
                 FROM used WHERE used.name IS NOT NULL)
             SELECT seq, name, payload, at FROM events WHERE seq = (
                 SELECT MAX((SELECT seq FROM events INDEXED BY events_ticket_name
                             WHERE ticket_id = ?1 AND name = used.name
                             ORDER BY seq DESC LIMIT 1))
                 FROM used WHERE used.name NOT IN (SELECT value FROM json_each(?2)))",
        )?;
        let mut rows = statement.query(params![ticket.0, serde_json::to_string(names)?])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Ok(Some(EventRow {
            seq: row.get(0)?,
            ticket,
            name: row.get(1)?,
            payload: serde_json::from_str(
                row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?,
            )?,
            at: Timestamp(row.get(3)?),
        }))
    }

    /// The names `ticket`'s events have, each once: one index seek a name.
    pub fn event_names(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "WITH RECURSIVE used(name) AS (
                 SELECT MIN(name) FROM events WHERE ticket_id = ?1
                 UNION ALL
                 SELECT (SELECT MIN(e.name) FROM events e
                         WHERE e.ticket_id = ?1 AND e.name > used.name)
                 FROM used WHERE used.name IS NOT NULL)
             SELECT name FROM used WHERE name IS NOT NULL",
        )?;
        let names = statement.query_map([ticket.0], |row| row.get(0))?;
        Ok(names.collect::<Result<_, _>>()?)
    }

    /// The payload of a ticket's latest event called `name`.
    pub fn last_event_named(
        &self,
        ticket: TicketId,
        name: &str,
    ) -> Result<Option<serde_json::Value>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT payload FROM events WHERE ticket_id = ?1 AND name = ?2
             ORDER BY seq DESC LIMIT 1",
        )?;
        let mut rows = statement.query(rusqlite::params![ticket.0, name])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let payload: String = row.get(0)?;
        Ok(Some(serde_json::from_str(&payload)?))
    }

    /// [`crate::values::admission_history::placed`] for one ticket, read from the events
    /// it turns on alone: the dispatcher asks on every tick, so the read may
    /// not grow with the rest of the ticket's history.
    pub fn placed_on(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .placement_status(ticket)?
            .and_then(|(host, forgotten)| (!forgotten).then_some(host)))
    }

    /// The last placement's host, only when a later host-loss park took it.
    pub fn forgotten_placement(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .placement_status(ticket)?
            .and_then(|(host, forgotten)| forgotten.then_some(host)))
    }

    fn placement_status(&self, ticket: TicketId) -> Result<Option<(String, bool)>, StoreError> {
        use crate::values::admission_history::HOST_LOST;
        use crate::values::constants::{PLACED, PLACEMENT_MOVED};
        let mut latest = self.conn.prepare_cached(
            "SELECT seq, name, payload FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name IN (?2, ?3) ORDER BY seq DESC LIMIT 1",
        )?;
        let mut rows = latest.query(rusqlite::params![ticket.0, PLACED, PLACEMENT_MOVED])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let seq: i64 = row.get(0)?;
        let name: String = row.get(1)?;
        let payload: serde_json::Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let forgotten = self.parked_for_after(ticket, HOST_LOST, seq)?;
        let field = if name == PLACED { "host" } else { "to" };
        Ok(payload[field]
            .as_str()
            .map(|host| (host.to_string(), forgotten)))
    }

    /// Whether the ticket was parked for `reason` after event `after`. No
    /// park is loaded, so more of them load no more rows.
    pub fn parked_for_after(
        &self,
        ticket: TicketId,
        reason: &str,
        after: i64,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_ticket_name
                 WHERE ticket_id = ?1 AND name = 'parked' AND seq > ?2
                 AND json_extract(payload, '$.reason') = ?3)",
            )?
            .query_row(params![ticket.0, after, reason], |row| row.get(0))?)
    }

    /// Whether a park of the ticket for `reason` names `log` among its logs.
    /// No park is loaded.
    pub fn parked_naming(
        &self,
        ticket: TicketId,
        reason: &str,
        log: &str,
    ) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_ticket_name
                 WHERE ticket_id = ?1 AND name = 'parked'
                 AND json_extract(payload, '$.reason') = ?2
                 AND EXISTS (SELECT 1 FROM json_each(payload, '$.logs') WHERE value = ?3))",
            )?
            .query_row(params![ticket.0, reason, log], |row| row.get(0))?)
    }

    /// The last `most` of a ticket's events, oldest first.
    pub fn last_events(&self, ticket: TicketId, most: usize) -> Result<Vec<EventRow>, StoreError> {
        self.ticket(ticket)?;
        let most = i64::try_from(most).unwrap_or(-1);
        let mut statement = self.conn.prepare(
            "SELECT seq, name, payload, at FROM events WHERE ticket_id = ?1
             ORDER BY seq DESC LIMIT ?2",
        )?;
        let rows = statement
            .query_map(rusqlite::params![ticket.0, most], |row| {
                let payload: String = row.get(2)?;
                Ok((row.get(0)?, row.get(1)?, payload, Timestamp(row.get(3)?)))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .rev()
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

    /// The `seq` of `ticket`'s latest park, unpark, close, reopening or
    /// move to another host, 0 for none: its place in the build-slot order
    /// ends when this changes.
    pub fn last_stop_change(&self, ticket: TicketId) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM events WHERE ticket_id = ?1
             AND name IN ('parked', ?2, 'close.requested', 'ticket.closed', 'ticket.reopened', ?3)",
            rusqlite::params![
                ticket.0,
                crate::values::constants::UNPARKED,
                crate::values::constants::PLACEMENT_MOVED
            ],
            |row| row.get(0),
        )?)
    }

    /// The `seq` of the latest event by which `ticket` left the merge step
    /// without stopping, 0 for none.
    pub fn last_merge_leave(&self, ticket: TicketId) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM events WHERE ticket_id = ?1
             AND name IN ('push.done', 'merge.done', 'merge.repair_started',
                          'merge.overlap_wait', 'check.failed', 'worktree.moved')",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// The tickets whose last worktree has not been removed, by id: one was
    /// made (`placed`, `claim.done` or `worktree.rerooted`) and no
    /// `after_merge.worktree_removed` has come since. Read from the partial
    /// index `events_worktrees` alone, never from the events themselves, so
    /// the dispatcher can ask on every tick (t-1748).
    pub fn tickets_with_worktrees(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket_id FROM events INDEXED BY events_worktrees
             WHERE name IN ('placed', 'claim.done', 'worktree.rerooted',
                            'after_merge.worktree_removed')
             GROUP BY ticket_id
             HAVING MAX(CASE WHEN name <> 'after_merge.worktree_removed' THEN seq END)
                  > MAX(CASE WHEN name = 'after_merge.worktree_removed' THEN seq ELSE 0 END)
             ORDER BY ticket_id",
        )?;
        let rows = statement.query_map([], |row| Ok(TicketId(row.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The navigation counter, without materialising event payloads.
    pub fn merged_count_since(&self, since: Timestamp) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE name = 'merge.done' AND at >= ?1",
            [since.0],
            |row| row.get(0),
        )?)
    }

    /// Events with one of `names` from `since` on, in record order.
    pub fn events_named_since(
        &self,
        since: Timestamp,
        names: &[&str],
    ) -> Result<Vec<EventRow>, StoreError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; names.len()].join(", ");
        let sql = format!(
            "SELECT seq, ticket_id, name, payload, at FROM events \
             WHERE at >= ? AND substr(name, 1) IN ({placeholders}) \
             AND name = substr(name, 1) ORDER BY seq"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let mut parameters: Vec<&dyn rusqlite::ToSql> = vec![&since.0];
        parameters.extend(names.iter().map(|name| name as &dyn rusqlite::ToSql));
        let rows = statement
            .query_map(rusqlite::params_from_iter(parameters), |row| {
                let payload: String = row.get(3)?;
                Ok((
                    row.get(0)?,
                    TicketId(row.get(1)?),
                    row.get(2)?,
                    payload,
                    Timestamp(row.get(4)?),
                ))
            })?
            .collect::<Result<Vec<(i64, TicketId, String, String, Timestamp)>, _>>()?;
        rows.into_iter()
            .map(|(seq, ticket, name, payload, at)| {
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

    /// Owner ticket field changes and close requests, selected by the Activity index.
    pub fn owner_ticket_changes_since(
        &self,
        since: Timestamp,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT seq, ticket_id, name, payload, at FROM events INDEXED BY owner_ticket_changes_at \
             WHERE name IN ('ticket.owner_change', 'ticket.priority', 'ticket.merge_hold', 'close.requested') \
             AND json_extract(payload, '$.by') = 'owner' AND at >= ?1 ORDER BY seq",
        )?;
        let rows = statement
            .query_map([since.0], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    TicketId(row.get(1)?),
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    Timestamp(row.get(4)?),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(seq, ticket, name, payload, at)| {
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

    /// Owner ticket edits since `since`, selected by the partial Activity index.
    pub fn owner_ticket_edits_since(&self, since: Timestamp) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT seq, ticket_id, payload, at FROM events INDEXED BY owner_ticket_edits_at WHERE name = 'ticket.edited' AND json_extract(payload, '$.by') = 'owner' AND at >= ?1 ORDER BY seq",
        )?;
        let rows = statement
            .query_map([since.0], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    TicketId(row.get(1)?),
                    row.get::<_, String>(2)?,
                    Timestamp(row.get(3)?),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(seq, ticket, payload, at)| {
                Ok(EventRow {
                    seq,
                    ticket,
                    name: "ticket.edited".into(),
                    payload: serde_json::from_str(&payload)?,
                    at,
                })
            })
            .collect()
    }

    /// The pass currently running for the ticket.
    pub fn latest_pass(&self, ticket: TicketId) -> Result<RunId, StoreError> {
        Ok(RunId(self.conn.query_row(
            "SELECT id FROM runs WHERE ticket_id = ?1 ORDER BY id DESC LIMIT 1",
            params![ticket.0],
            |row| row.get(0),
        )?))
    }

    /// Whether `before` is the immediately preceding pass of `ticket`.
    pub fn consecutive_passes(
        &self,
        ticket: TicketId,
        before: RunId,
        current: RunId,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE id = ?2 AND ticket_id = ?1) AND NOT EXISTS(SELECT 1 FROM runs WHERE ticket_id = ?1 AND id > ?2 AND id < ?3)",
            params![ticket.0, before.0, current.0], |row| row.get(0),
        )?)
    }

    /// Every ticket's events from `since` on, oldest first.
    pub fn events_since(&self, since: Timestamp) -> Result<Vec<EventRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT seq, ticket_id, name, payload, at FROM events WHERE at >= ?1 ORDER BY seq",
        )?;
        let rows = statement
            .query_map([since.0], |row| {
                let payload: String = row.get(3)?;
                Ok((
                    row.get(0)?,
                    TicketId(row.get(1)?),
                    row.get(2)?,
                    payload,
                    Timestamp(row.get(4)?),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(seq, ticket, name, payload, at)| {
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

/// About the heap `value` holds, erring high: short text with many values
/// decodes to many times its own length.
fn decoded_bytes(value: &Value) -> usize {
    /// What the allocator adds to, or rounds up, one allocation.
    const ALLOCATION: usize = 32;
    /// The entries one node of an object's tree has room for.
    const NODE: usize = 11;
    match value {
        Value::String(text) => text.capacity() + ALLOCATION,
        Value::Array(values) => {
            ALLOCATION
                + values.capacity() * std::mem::size_of::<Value>()
                + values.iter().map(decoded_bytes).sum::<usize>()
        }
        Value::Object(map) if !map.is_empty() => {
            let entry = std::mem::size_of::<String>() + std::mem::size_of::<Value>();
            ALLOCATION
                + NODE.max(2 * map.len()) * entry
                + map
                    .iter()
                    .map(|(key, value)| key.capacity() + ALLOCATION + decoded_bytes(value))
                    .sum::<usize>()
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn owner_ticket_changes_exclude_other_actors_and_old_events() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .append_event(id, "close.requested", &json!({"by":"owner"}))
            .unwrap();
        clock.advance(Duration::from_millis(1));
        let mut expected = Vec::new();
        for name in [
            "ticket.owner_change",
            "ticket.priority",
            "ticket.merge_hold",
            "close.requested",
        ] {
            store
                .append_event(id, name, &json!({"by":"flywheel"}))
                .unwrap();
            expected.push(
                store
                    .append_event(id, name, &json!({"by":"owner"}))
                    .unwrap(),
            );
        }
        store
            .append_event(id, "other", &json!({"by":"owner"}))
            .unwrap();
        assert_eq!(
            store.owner_ticket_changes_since(Timestamp(1_001)).unwrap(),
            expected
        );
    }

    /// A lookup that steps over a ticket's other evidence slows every pass of
    /// a busy ticket, though it returns no more rows.
    #[test]
    fn a_keyed_lookup_does_no_more_work_with_a_longer_history() {
        use crate::store::testing::count_work;

        let steps = |others: i64| {
            let (mut store, _) = store();
            let id = ticket(&store, "one", &[]).id;
            let add = |name: &str, payload| store.append_event(id, name, &payload).unwrap();
            let keyed = |value: i64| {
                json!({"job": value, "after_job": value, "head": format!("c{value}"),
                       "commit": format!("c{value}"), "review": value})
            };
            let evidence = add("verdict.posted", keyed(0)).seq;
            for other in 1..=others {
                add("verdict.posted", keyed(other));
            }
            let work = count_work(&mut store);
            let names = ["verdict.posted"];
            for key in [EventKey::Job, EventKey::AfterJob, EventKey::Review] {
                let found = store.events_keyed(id, &names, key, 0).unwrap();
                assert_eq!(found.len(), 1, "{key:?}");
                assert_eq!(found[0].seq, evidence, "{key:?}");
            }
            for key in [EventKey::Head, EventKey::Commit] {
                let found = store.newest_keyed(id, &names, key, "c0", i64::MAX).unwrap();
                assert_eq!(found.unwrap().seq, evidence, "{key:?}");
            }
            let test = TestKey {
                workflow: "ci",
                job: "test",
                binary: "bin",
                test: "holds",
            };
            assert!(!store.test_failed_on(id, "c0", test).unwrap());
            assert!(!store.test_build_failed_on(id, "c0", "holds").unwrap());
            assert!(
                !store
                    .failed_in_earlier_attempt(id, "c0", test, (5, 2))
                    .unwrap()
            );
            assert!(store.fix_ci_handoffs(id, "fix_ci").unwrap().is_empty());
            work.taken().1
        };
        assert_eq!(steps(1000), steps(10));
    }

    /// A test wrongly said to have failed before keeps its flake ticket
    /// closed; however often CI ran on the head, no verdict is loaded.
    #[test]
    fn a_heads_verdicts_say_which_test_failed_without_loading_one() {
        use crate::store::testing::count_operation;

        let (mut store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let test = |name: &'static str| TestKey {
            workflow: "ci",
            job: "test",
            binary: "bin",
            test: name,
        };
        let listed =
            |name: &str| json!({"workflow": "ci", "job": "test", "binary": "bin", "test": name});
        for attempt in 2..=30 {
            store
                .append_event(
                    id,
                    "verdict.posted",
                    &json!({"head": "c1", "failed_in": [[5, attempt, [listed("fails")]]],
                            "failures": {"tests": [listed("fails"), listed("unbuilt")],
                                         "flaky": [listed("flaky")],
                                         "build_failed": [listed("unbuilt")]}}),
                )
                .unwrap();
        }
        let operation = count_operation(&mut store);
        let failed_on = |head: &str, name| store.test_failed_on(id, head, test(name)).unwrap();
        assert!(failed_on("c1", "fails"));
        assert!(failed_on("c1", "flaky"));
        // Its build failed, not the test.
        assert!(!failed_on("c1", "unbuilt"));
        assert!(!failed_on("c1", "passes"));
        assert!(!failed_on("c2", "fails"));
        assert!(store.test_build_failed_on(id, "c1", "unbuilt").unwrap());
        assert!(!store.test_build_failed_on(id, "c1", "fails").unwrap());
        let earlier = |run, attempt| {
            store
                .failed_in_earlier_attempt(id, "c1", test("fails"), (run, attempt))
                .unwrap()
        };
        assert!(earlier(5, 3));
        // The first attempt it failed in, and another run.
        assert!(!earlier(5, 2));
        assert!(!earlier(6, 3));
        assert_eq!(operation.taken().event_rows, 0);
    }

    #[test]
    fn named_events_keep_record_order_and_exclude_other_names_and_older_rows() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        store.append_event(id, "merge.done", &json!({})).unwrap();
        clock.advance(Duration::from_millis(1));
        let first = store.append_event(id, "parked", &json!({})).unwrap();
        store.append_event(id, "ticket.edited", &json!({})).unwrap();
        let second = store.append_event(id, "merge.done", &json!({})).unwrap();
        assert_eq!(
            store
                .events_named_since(Timestamp(1_001), &["merge.done", "parked"])
                .unwrap(),
            vec![first, second]
        );
        assert!(
            store
                .events_named_since(Timestamp(0), &[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn placement_lookup_keeps_a_forgotten_worktree_off_its_old_host() {
        let (mut store, _) = store();
        let id = ticket(&store, "placed", &[]).id;
        store
            .append_event(id, "placed", &json!({"host": "first"}))
            .unwrap();
        assert_eq!(store.placed_on(id).unwrap().as_deref(), Some("first"));
        assert_eq!(store.forgotten_placement(id).unwrap(), None);
        store
            .append_event(id, "parked", &json!({"reason": "host_lost"}))
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        assert_eq!(store.placed_on(id).unwrap(), None);
        assert_eq!(
            store.forgotten_placement(id).unwrap().as_deref(),
            Some("first")
        );
        assert!(operation.taken().event_rows <= 2);
        drop(operation);
        store
            .append_event(id, "placement.moved", &json!({"to": "second"}))
            .unwrap();
        assert_eq!(store.placed_on(id).unwrap().as_deref(), Some("second"));
        assert_eq!(store.forgotten_placement(id).unwrap(), None);
    }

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
        assert_eq!(store.event_at(first.seq).unwrap(), Some(first.clone()));
        assert_eq!(
            store.ticket_events_after(one, first.seq).unwrap(),
            vec![third.clone()]
        );
        assert_eq!(store.events(one).unwrap(), vec![first, third]);
    }

    #[test]
    fn an_append_under_a_lost_claim_is_refused_and_a_held_one_renews_the_lease() {
        let (store, clock) = store();
        let id = ticket(&store, "one", &[]).id;
        let lease = Duration::from_secs(60);
        let held = |holder| Held {
            ticket: id,
            holder,
            lease,
        };
        store.claim(id, "lane-a", lease).unwrap();

        // Each append renews: two 59-second gaps do not lose the claim.
        for _ in 0..2 {
            clock.advance(Duration::from_secs(59));
            store
                .append_held(held("lane-a"), "build.done", &json!({}))
                .unwrap();
        }

        // The lease runs out and another lane takes the ticket.
        clock.advance(lease);
        let lost = |result| {
            assert!(matches!(
                result,
                Err(StoreError::ClaimLost { ticket, holder }) if ticket == id && holder == "lane-a"
            ));
        };
        lost(store.append_held(held("lane-a"), "check.done", &json!({})));
        store.claim(id, "lane-b", lease).unwrap();
        lost(store.append_held(held("lane-a"), "check.done", &json!({})));
        assert_eq!(store.events(id).unwrap().len(), 2);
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
        assert!(matches!(
            store.append_events_checked(TicketId(9), || Err("guard ran".into()), &[]),
            Err(StoreError::NoTicket(TicketId(9)))
        ));
    }

    #[test]
    fn the_last_stop_change_moves_only_when_a_ticket_stops_or_starts_again() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        store.append_event(id, "build.done", &json!({})).unwrap();
        store.append_event(other, "parked", &json!({})).unwrap();
        assert_eq!(store.last_stop_change(id).unwrap(), 0);

        let mut last = 0;
        for name in [
            "parked",
            "unparked",
            "close.requested",
            "ticket.closed",
            "ticket.reopened",
            "placement.moved",
        ] {
            store.append_event(id, name, &json!({})).unwrap();
            let changed = store.last_stop_change(id).unwrap();
            assert!(changed > last, "{name}");
            store.append_event(id, "build.done", &json!({})).unwrap();
            assert_eq!(store.last_stop_change(id).unwrap(), changed, "{name}");
            last = changed;
        }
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

    #[test]
    fn a_kept_history_takes_in_later_events_and_nothing_rolled_back() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store.keep_histories();
        store.append_event(id, "build.done", &json!({})).unwrap();
        let first = store.history(id).unwrap();
        assert!(Arc::ptr_eq(&first, &store.history(id).unwrap()));

        store.append_event(id, "check.done", &json!({})).unwrap();
        assert_eq!(store.history(id).unwrap().len(), first.len() + 1);

        let tx = store.transaction().unwrap();
        store.append_event(id, "rolled.back", &json!({})).unwrap();
        assert_eq!(store.history(id).unwrap().len(), first.len() + 2);
        drop(tx);
        // The next event may reuse the number the rolled-back one had.
        store.append_event(id, "kept", &json!({})).unwrap();
        let names: Vec<String> = store
            .events(id)
            .unwrap()
            .into_iter()
            .map(|event| event.name)
            .collect();
        assert_eq!(names.last().unwrap(), "kept");
        assert!(!names.contains(&"rolled.back".to_string()));
        store.drop_histories();
    }

    #[test]
    fn write_history_does_not_keep_rolled_back_events() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store.append_event(id, "kept", &json!({})).unwrap();
        store.keep_histories();
        let before = store.history(id).unwrap();
        let tx = store.transaction().unwrap();
        store.with_write_history(id, || {
            let first = store.history(id).unwrap();
            assert!(Arc::ptr_eq(&first, &store.history(id).unwrap()));
            store.append_event(id, "rolled.back", &json!({})).unwrap();
            assert_eq!(store.history(id).unwrap().len(), first.len() + 1);
        });
        drop(tx);
        assert_eq!(store.history(id).unwrap().as_ref(), before.as_ref());
        store.drop_histories();
    }

    #[test]
    fn a_history_past_the_pass_limit_is_not_kept() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let text = "x".repeat(crate::values::constants::PASS_HISTORY_LIMIT_BYTES);
        store
            .append_event(id, "padding", &json!({ "text": text }))
            .unwrap();
        store.keep_histories();
        let first = store.history(id).unwrap();
        assert!(!Arc::ptr_eq(&first, &store.history(id).unwrap()));
        // Read twice, counted once.
        assert_eq!(store.drop_histories(), 1);
        let small = ticket(&store, "two", &[]).id;
        store.keep_histories();
        store.history(small).unwrap();
        assert_eq!(store.drop_histories(), 0);
    }

    #[test]
    fn a_history_that_decodes_past_the_pass_limit_is_not_kept() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let values = vec![json!({"a": 1}); 100_000];
        let payload = json!({ "values": values });
        assert!(payload.to_string().len() < crate::values::constants::PASS_HISTORY_LIMIT_BYTES / 8);
        store.append_event(id, "padding", &payload).unwrap();
        store.keep_histories();
        let first = store.history(id).unwrap();
        assert!(!Arc::ptr_eq(&first, &store.history(id).unwrap()));
        store.drop_histories();
    }
}
