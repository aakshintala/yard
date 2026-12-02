//! Tickets the conductor files on its own (a flaky test, a host that fails a
//! test the base passes), each once per test name across every record.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{Held, NewTicket, Store, StoreError};
use crate::types::TicketId;

impl Store {
    /// Whether any ticket's record has an event `name` whose payload's `test`
    /// is `test`.
    pub fn sighted(&self, name: &str, test: &str) -> Result<bool, StoreError> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM events
                 WHERE name = ?1 AND json_extract(payload, '$.test') = ?2 LIMIT 1",
                params![name, test],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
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
            let mut created = Vec::new();
            for (test, new) in file {
                if self.sighted(filed, test)? {
                    continue;
                }
                let ticket = self.insert_ticket(new)?.id;
                let payload = json!({ "test": test, "ticket": ticket });
                self.append_event(held.ticket, filed, &payload)?;
                created.push(ticket);
            }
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
