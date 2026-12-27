//! The append-only event record.
//!
//! Holds: `append_held` (the conductor's append), `append_event` (for anyone
//! else), `events`, and the histories a dispatcher pass keeps.
//!
//! Edit it for: Event queries.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rusqlite::params;
use serde::Serialize;
use serde_json::Value;

use super::{Held, NewPost, Store, StoreError};
use crate::memory::PASS_HISTORY_LIMIT_BYTES;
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

/// Decoded histories shared by the dispatcher and its passes.
#[derive(Default)]
pub(crate) struct Histories {
    bytes: usize,
    tickets: HashMap<TicketId, (Arc<Vec<EventRow>>, usize, u64)>,
    clock: u64,
    seen: HashSet<TicketId>,
    evicted: HashSet<TicketId>,
    too_large: HashSet<TicketId>,
}

impl Store {
    /// Attach the process's bounded cache. SQL is never run while it is locked.
    pub(crate) fn attach_histories(&self, histories: Arc<Mutex<Histories>>) {
        *self.histories.borrow_mut() = Some(histories);
    }

    #[cfg(test)]
    pub(crate) fn keep_histories(&self) {
        self.attach_histories(Arc::default());
    }

    /// Start a tick's accounting, without discarding the shared histories.
    pub(crate) fn begin_histories(&self) {
        if let Some(cache) = self.histories.borrow().as_ref() {
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.seen.clear();
            cache.evicted.clear();
            cache.too_large.clear();
        }
    }

    /// Count histories too large to keep or reread after eviction this tick.
    pub(crate) fn drop_histories(&self) -> usize {
        self.histories.borrow().as_ref().map_or(0, |cache| {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .too_large
                .len()
        })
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

    /// A job's start, under the claim: `start` reads the ticket and its
    /// events inside the write transaction and returns what the caller keeps
    /// and the event to append, or `None` to append nothing. An edit of the
    /// ticket commits wholly before it, and `start` reads the new text, or
    /// wholly after.
    pub fn append_held_at_start<T>(
        &self,
        held: Held<'_>,
        start: impl FnOnce(
            &super::Ticket,
            &[EventRow],
        ) -> Result<(T, Option<(String, Value)>), StoreError>,
    ) -> Result<T, StoreError> {
        self.while_held(held, || {
            let events = self.events(held.ticket)?;
            let (kept, event) = start(&self.ticket(held.ticket)?, &events)?;
            if let Some((name, payload)) = event {
                self.append_event(held.ticket, &name, &payload)?;
            }
            Ok(kept)
        })
    }

    /// [`Store::append_held`] for an event that depends on the record. `decide`
    /// reads the ticket's events inside the write transaction and returns the
    /// event to append, or `None` to append nothing; the claim is renewed
    /// either way. An event another connection commits before the transaction
    /// starts is among the events `decide` reads; one it commits after waits
    /// for the write lock and lands after this append.
    pub fn append_held_if(
        &self,
        held: Held<'_>,
        decide: impl FnOnce(&[EventRow]) -> Result<Option<(String, Value)>, StoreError>,
    ) -> Result<(), StoreError> {
        self.append_held_if_then(held, decide, |_| Ok(()))
    }

    /// [`Store::append_held_if`], and `then` with the event appended, in
    /// the same transaction.
    pub fn append_held_if_then(
        &self,
        held: Held<'_>,
        decide: impl FnOnce(&[EventRow]) -> Result<Option<(String, Value)>, StoreError>,
        then: impl FnOnce(&EventRow) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.while_held(held, || {
            if let Some((name, payload)) = decide(&self.events(held.ticket)?)? {
                let row = self.append_event(held.ticket, &name, &payload)?;
                then(&row)?;
            }
            Ok(())
        })
    }

    /// Append `events` to a ticket's record in one transaction, after `check`
    /// reads the record inside it. When `check` refuses, nothing is written
    /// and the call fails with [`StoreError::Refused`]. For a role's write
    /// that depends on the record, made without the claim (`yard adopt`).
    pub fn append_events_if(
        &self,
        ticket: TicketId,
        check: impl FnOnce(&[EventRow]) -> Result<(), String>,
        events: &[(String, Value)],
    ) -> Result<Vec<EventRow>, StoreError> {
        let tx = self.transaction()?;
        check(&self.events(ticket)?).map_err(|reason| StoreError::Refused { ticket, reason })?;
        let rows = events
            .iter()
            .map(|(name, payload)| self.append_event(ticket, name, payload))
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit()?;
        Ok(rows)
    }

    /// A ticket's events, oldest first.
    pub fn events(&self, ticket: TicketId) -> Result<Vec<EventRow>, StoreError> {
        self.history(ticket).map(Arc::unwrap_or_clone)
    }

    /// [`Store::events`], shared with the histories kept for a pass, so a
    /// reader that only looks does not copy them.
    pub(crate) fn history(&self, ticket: TicketId) -> Result<Arc<Vec<EventRow>>, StoreError> {
        self.ticket(ticket)?;
        // A transaction may have an older snapshot or uncommitted events.
        // Reading it directly neither leaks newer cached rows nor caches writes.
        if !self.conn.is_autocommit() {
            return self.events_after(ticket, 0).map(|(rows, _)| Arc::new(rows));
        }
        let cache = self.histories.borrow().clone();
        let Some(cache) = cache else {
            return self.events_after(ticket, 0).map(|(rows, _)| Arc::new(rows));
        };
        let kept = {
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.evicted.contains(&ticket) {
                cache.too_large.insert(ticket);
            }
            cache.seen.insert(ticket);
            cache.clock += 1;
            let clock = cache.clock;
            cache.tickets.get_mut(&ticket).map(|(rows, bytes, used)| {
                *used = clock;
                (rows.clone(), *bytes)
            })
        };
        let after = kept
            .as_ref()
            .and_then(|(rows, _)| rows.last())
            .map_or(0, |e| e.seq);
        let (new, bytes) = self.events_after(ticket, after)?;
        let mut result = kept
            .as_ref()
            .map_or_else(Vec::new, |(rows, _)| (**rows).clone());
        result.extend(new);
        let result = if let Some((rows, _)) = &kept {
            if result.len() == rows.len() {
                rows.clone()
            } else {
                Arc::new(result)
            }
        } else {
            Arc::new(result)
        };
        let size = kept.as_ref().map_or(0, |(_, bytes)| *bytes) + bytes;
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        // Another reader may have advanced the same history during SQL. Never
        // replace newer rows with the older snapshot returned to this caller.
        let latest = cache
            .tickets
            .get(&ticket)
            .and_then(|(rows, _, _)| rows.last())
            .map_or(0, |e| e.seq);
        let ours = result.last().map_or(0, |e| e.seq);
        if latest > ours {
            return Ok(result);
        }
        if let Some((_, old, _)) = cache.tickets.remove(&ticket) {
            cache.bytes -= old;
        }
        if size > PASS_HISTORY_LIMIT_BYTES {
            cache.too_large.insert(ticket);
            return Ok(result);
        }
        while cache.bytes + size > PASS_HISTORY_LIMIT_BYTES {
            let Some(victim) = cache
                .tickets
                .iter()
                .min_by_key(|(_, (_, _, used))| *used)
                .map(|(id, _)| *id)
            else {
                break;
            };
            if let Some((_, bytes, _)) = cache.tickets.remove(&victim) {
                cache.bytes -= bytes;
            }
            if cache.seen.contains(&victim) {
                cache.evicted.insert(victim);
            }
        }
        cache.clock += 1;
        let clock = cache.clock;
        cache.bytes += size;
        cache.tickets.insert(ticket, (result.clone(), size, clock));
        Ok(result)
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

    /// The `seq` of `ticket`'s latest park, unpark, close or reopening, 0
    /// for none: its place in the build-slot order ends when this changes.
    pub fn last_stop_change(&self, ticket: TicketId) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM events WHERE ticket_id = ?1
             AND name IN ('parked', ?2, 'close.requested', 'ticket.closed', 'ticket.reopened')",
            rusqlite::params![ticket.0, crate::dispatcher::UNPARKED],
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
    pub(crate) fn merged_count_since(&self, since: Timestamp) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE name = 'merge.done' AND at >= ?1",
            [since.0],
            |row| row.get(0),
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
    fn shared_histories_preserve_snapshots_and_concurrent_reads() {
        let dir = crate::testing::TempDir::new("events", "shared-history");
        let path = dir.path().join("events.db");
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let first = Store::open(&path, clock.clone()).unwrap();
        let second = Store::open(&path, clock.clone()).unwrap();
        let cache = Arc::new(Mutex::new(Histories::default()));
        first.attach_histories(cache.clone());
        second.attach_histories(cache.clone());
        let id = ticket(&first, "shared", &[]).id;
        let original = first.events(id).unwrap();
        first.conn.execute_batch("BEGIN DEFERRED").unwrap();
        assert_eq!(first.events(id).unwrap(), original);
        second.append_event(id, "second", &json!({})).unwrap();
        assert_eq!(second.events(id).unwrap().len(), original.len() + 1);
        assert_eq!(first.events(id).unwrap(), original);
        first.conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(first.events(id).unwrap().len(), original.len() + 1);
        let tx = first.transaction().unwrap();
        first.append_event(id, "rolled.back", &json!({})).unwrap();
        assert_eq!(first.events(id).unwrap().len(), original.len() + 2);
        drop(tx);
        assert_eq!(second.events(id).unwrap().len(), original.len() + 1);
        let original_len = original.len() + 1;
        let barrier = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let barrier = barrier.clone();
                let cache = cache.clone();
                let clock = clock.clone();
                let path = &path;
                scope.spawn(move || {
                    let store = Store::open(path, clock).unwrap();
                    store.attach_histories(cache);
                    barrier.wait();
                    let rows = store.events(id).unwrap();
                    assert_eq!(rows.len(), original_len);
                    assert!(rows.windows(2).all(|pair| pair[0].seq < pair[1].seq));
                });
            }
        });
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
    fn least_recent_history_is_evicted_under_the_cap() {
        let (store, _) = store();
        let ids: Vec<_> = (0..3).map(|_| ticket(&store, "large", &[]).id).collect();
        let text = "x".repeat(PASS_HISTORY_LIMIT_BYTES / 2 - 4096);
        for id in &ids {
            store
                .append_event(*id, "padding", &json!({"text": text}))
                .unwrap();
        }
        store.keep_histories();
        let one = store.history(ids[0]).unwrap();
        let two = store.history(ids[1]).unwrap();
        assert!(Arc::ptr_eq(&one, &store.history(ids[0]).unwrap()));
        store.history(ids[2]).unwrap();
        assert!(Arc::ptr_eq(&one, &store.history(ids[0]).unwrap()));
        assert!(!Arc::ptr_eq(&two, &store.history(ids[1]).unwrap()));
        let cache = store.histories.borrow().clone().unwrap();
        assert!(cache.lock().unwrap().bytes <= PASS_HISTORY_LIMIT_BYTES);
        assert!(store.drop_histories() > 0);
    }

    #[test]
    fn a_history_past_the_pass_limit_is_not_kept() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let text = "x".repeat(crate::memory::PASS_HISTORY_LIMIT_BYTES);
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
        assert!(payload.to_string().len() < crate::memory::PASS_HISTORY_LIMIT_BYTES / 8);
        store.append_event(id, "padding", &payload).unwrap();
        store.keep_histories();
        let first = store.history(id).unwrap();
        assert!(!Arc::ptr_eq(&first, &store.history(id).unwrap()));
        store.drop_histories();
    }
}
