//! Tickets the conductor files on its own (a flaky test, a host that fails a
//! test the base passes), each once per test name across every record.

use rusqlite::{OptionalExtension, ToSql, params};
use serde_json::{Value, json};

use super::{Held, NewTicket, Store, StoreError};
use crate::types::TicketId;

impl Store {
    /// Whether any ticket's record has an event `name` whose payload's `test`
    /// is `test`.
    pub fn sighted(&self, name: &str, test: &str) -> Result<bool, StoreError> {
        self.sighted_by(name, "test", &test)
    }

    /// Whether any ticket's record has an event `name` whose payload's
    /// `field` is `value`.
    fn sighted_by(&self, name: &str, field: &str, value: &dyn ToSql) -> Result<bool, StoreError> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM events
                 WHERE name = ?1 AND json_extract(payload, '$.' || ?2) = ?3 LIMIT 1",
                params![name, field, value],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Inside the caller's transaction: for each `(key, ticket)` in `file`
    /// whose key no event `filed` names in its payload's `field` yet, create
    /// the ticket and append `filed` with `{field: key, ticket}` to `on`'s
    /// record. Returns the tickets created.
    pub(super) fn file_each<K: ToSql + serde::Serialize>(
        &self,
        on: TicketId,
        filed: &str,
        field: &str,
        file: &[(K, NewTicket)],
    ) -> Result<Vec<TicketId>, StoreError> {
        let mut created = Vec::new();
        for (key, new) in file {
            if self.sighted_by(filed, field, key)? {
                continue;
            }
            let ticket = self.insert_ticket(new, super::YARDD)?.id;
            let payload = json!({ field: key, "ticket": ticket });
            self.append_event(on, filed, &payload)?;
            created.push(ticket);
        }
        Ok(created)
    }

    /// One transaction under the claim: for each `(test, ticket)` in `file`
    /// whose test no event `filed` names yet on any record, create the ticket
    /// and append `filed` with `{test, ticket}` to the held ticket's record;
    /// then append each of `then`. Returns the tickets created. Checking and
    /// filing in one transaction means no test is filed twice, by a pass that
    /// died partway or by two lanes at once.
    pub fn file_once(
        &self,
        held: Held<'_>,
        filed: &str,
        file: &[(String, NewTicket)],
        then: &[(String, Value)],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let created = self.file_each(held.ticket, filed, "test", file)?;
            for (name, payload) in then {
                self.append_event(held.ticket, name, payload)?;
            }
            Ok(created)
        })
    }

    /// [`Store::file_once`] for the tests in `file` that some record's event
    /// `seen` already names in its payload's `test`: a repeat sighting. The
    /// earlier sightings are read inside the same transaction, before `then`
    /// is appended, so of two first sightings of one test the later one sees
    /// the earlier and files.
    pub fn file_seen_before(
        &self,
        held: Held<'_>,
        seen: &str,
        filed: &str,
        file: &[(String, NewTicket)],
        then: &[(String, Value)],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let mut repeats = Vec::new();
            for (test, ticket) in file {
                if self.sighted(seen, test)? {
                    repeats.push((test.clone(), ticket.clone()));
                }
            }
            let created = self.file_each(held.ticket, filed, "test", &repeats)?;
            for (name, payload) in then {
                self.append_event(held.ticket, name, payload)?;
            }
            Ok(created)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::{new_ticket, store, ticket};

    #[test]
    fn a_test_is_filed_once_across_records_and_the_rest_is_written_with_it() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        store.claim(two, "lane-b", lease).unwrap();
        let held = |ticket, holder| Held {
            ticket,
            holder,
            lease,
        };
        let file = |test: &str| (test.to_string(), new_ticket(&format!("Flaky: {test}"), &[]));
        let done = ("wait_ci.done".to_string(), json!({"commit": "c1"}));

        let first = store
            .file_once(
                held(one, "lane-a"),
                "flake.filed",
                &[file("a")],
                std::slice::from_ref(&done),
            )
            .unwrap();
        assert_eq!(first.len(), 1);
        assert!(store.sighted("flake.filed", "a").unwrap());
        let again = store
            .file_once(
                held(two, "lane-b"),
                "flake.filed",
                &[file("a"), file("b")],
                &[],
            )
            .unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(store.list_tickets().unwrap().len(), 4);
        let names: Vec<String> = store
            .events(one)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["flake.filed", "wait_ci.done"]);
    }

    #[test]
    fn of_two_first_sightings_of_one_test_the_later_files_one_ticket() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        store.claim(two, "lane-b", lease).unwrap();
        let held = |ticket, holder| Held {
            ticket,
            holder,
            lease,
        };
        let file = [("a".to_string(), new_ticket("Flaky: a", &[]))];
        let seen = |commit: &str| {
            [(
                "flake.seen".to_string(),
                json!({"test": "a", "commit": commit}),
            )]
        };

        // Each ticket's pass decided nothing before its transaction: the
        // sighting is read inside it.
        let first = store
            .file_seen_before(
                held(one, "lane-a"),
                "flake.seen",
                "flake.filed",
                &file,
                &seen("c1"),
            )
            .unwrap();
        let second = store
            .file_seen_before(
                held(two, "lane-b"),
                "flake.seen",
                "flake.filed",
                &file,
                &seen("c2"),
            )
            .unwrap();

        assert!(first.is_empty());
        assert_eq!(second.len(), 1);
        let flakes = store.list_tickets().unwrap();
        let flakes = flakes.iter().filter(|t| t.title == "Flaky: a");
        assert_eq!(flakes.count(), 1);
    }

    /// The earlier sighting is committed after the later pass has started
    /// and before it holds the write lock. A sighting read before the
    /// transaction misses it and files nothing; one read inside it files.
    /// The later pass's wait for the lock is the sync point, so no sleep
    /// orders the two.
    #[test]
    fn a_sighting_committed_while_the_later_pass_waits_for_the_lock_is_seen() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};

        use crate::ports::clock::SystemClock;

        static WAITING: AtomicBool = AtomicBool::new(false);
        let path =
            std::env::temp_dir().join(format!("yard-filings-race-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let earlier = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let one = ticket(&earlier, "one", &[]).id;
        let two = ticket(&earlier, "two", &[]).id;
        let lease = Duration::from_secs(60);

        let (claimed, claimed_rx) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let later = std::thread::spawn({
            let path = path.clone();
            move || {
                let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
                store.claim(two, "lane-b", lease).unwrap();
                claimed.send(()).unwrap();
                go_rx.recv().unwrap();
                store
                    .conn
                    .busy_handler(Some(|_| {
                        WAITING.store(true, Ordering::SeqCst);
                        std::thread::yield_now();
                        true
                    }))
                    .unwrap();
                let held = Held {
                    ticket: two,
                    holder: "lane-b",
                    lease,
                };
                let file = [("a".to_string(), new_ticket("Flaky: a", &[]))];
                let seen = [(
                    "flake.seen".to_string(),
                    json!({"test": "a", "commit": "c2"}),
                )];
                store
                    .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen)
                    .unwrap()
            }
        });

        claimed_rx.recv().unwrap();
        earlier.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let payload = json!({"test": "a", "commit": "c1"});
        earlier.append_event(one, "flake.seen", &payload).unwrap();
        go.send(()).unwrap();
        while !WAITING.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        earlier.conn.execute_batch("COMMIT").unwrap();

        let created = later.join().unwrap();
        assert_eq!(created.len(), 1);
        drop(earlier);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn nothing_is_filed_under_a_lost_claim() {
        let (store, _) = store();
        let one = ticket(&store, "one", &[]).id;
        let held = Held {
            ticket: one,
            holder: "lane-a",
            lease: Duration::from_secs(60),
        };
        let file = [("a".to_string(), new_ticket("Flaky: a", &[]))];
        assert!(matches!(
            store.file_once(held, "flake.filed", &file, &[]),
            Err(StoreError::ClaimLost { .. })
        ));
        assert_eq!(store.list_tickets().unwrap().len(), 1);
    }
}
