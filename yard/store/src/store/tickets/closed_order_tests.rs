//! Done-page ordering, migration and bounded repository reads.
//!
//! Edit for tests of the derived closed-ticket order.

use super::*;
use crate::store::testing::{count_work, store, ticket};
use std::time::Duration;

fn ids(store: &Store, repo: Option<&str>) -> Vec<TicketId> {
    store
        .closed_page(None, repo, 100)
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect()
}

#[test]
fn closing_events_and_ticket_changes_keep_done_pages_current() {
    let (store, clock) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[]).id;
    store
        .append_event(a, "close.requested", &serde_json::json!({}))
        .unwrap();
    store.close_ticket(a).unwrap();
    clock.advance(Duration::from_secs(1));
    store
        .append_event(b, "close.requested", &serde_json::json!({}))
        .unwrap();
    store.close_ticket(b).unwrap();
    assert_eq!(ids(&store, Some("example/widgets")), [b, a]);
    clock.advance(Duration::from_secs(1));
    store
        .append_event(a, "after_merge.done", &serde_json::json!({}))
        .unwrap();
    assert_eq!(
        ids(&store, None),
        [a, b],
        "a late closing event moves the ticket"
    );
    store
        .conn
        .execute(
            "UPDATE tickets SET repo = 'example/other' WHERE id = ?1",
            [a.0],
        )
        .unwrap();
    assert_eq!(ids(&store, Some("example/widgets")), [b]);
    assert_eq!(ids(&store, Some("example/other")), [a]);
    store
        .conn
        .execute("UPDATE tickets SET state = 'open' WHERE id = ?1", [a.0])
        .unwrap();
    assert_eq!(ids(&store, None), [b]);
    store.close_ticket(a).unwrap();
    assert_eq!(ids(&store, None), [a, b]);
    assert_eq!(
        store
            .closed_page(Some(b), Some("example/other"), 50)
            .unwrap()
            .unwrap()
            .len(),
        0
    );
    assert!(
        store
            .closed_page(Some(TicketId(999999)), None, 50)
            .unwrap()
            .is_none()
    );
}

#[test]
fn cursor_reopened_during_lookup_is_not_found() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let path = crate::store::testing::temp_path("closed-cursor-race.db");
    let clock = Arc::new(crate::values::clock::fake::FakeClock::new(
        crate::values::ids::Timestamp(1000),
    ));
    let mut store = Store::open(&path, clock).unwrap();
    let id = ticket(&store, "cursor", &[]).id;
    store.close_ticket(id).unwrap();
    let writer = rusqlite::Connection::open(&path).unwrap();
    let reopened = Arc::new(AtomicBool::new(false));
    let did_reopen = reopened.clone();
    // Authorize the lookup only after any earlier cursor check has finished.
    // The second connection reopens the ticket before the lookup executes.
    store
        .conn
        .authorizer(Some(move |context: AuthContext<'_>| {
            if matches!(
                context.action,
                AuthAction::Read {
                    table_name: "closed_order",
                    ..
                }
            ) && !did_reopen.swap(true, Ordering::SeqCst)
            {
                writer
                    .execute("UPDATE tickets SET state = 'open' WHERE id = ?1", [id.0])
                    .unwrap();
            }
            Authorization::Allow
        }))
        .unwrap();
    assert!(store.closed_page(Some(id), None, 50).unwrap().is_none());
    assert!(reopened.load(Ordering::SeqCst));
}

#[test]
fn migration_backfills_last_event_by_sequence_and_unstamped_tickets() {
    let (store, _) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[]).id;
    store.close_ticket(a).unwrap();
    store.close_ticket(b).unwrap();
    store.conn.execute("INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, 'close.requested', '{}', 9000), (?1, 'after_merge.done', '{}', 2000)", [a.0]).unwrap();
    // Return this test store to the old derived schema, keeping its data, then
    // run the actual migration against the existing tickets and events.
    store.conn.execute_batch("DROP TRIGGER closed_order_inserted; DROP TRIGGER closed_order_closed; DROP TRIGGER closed_order_reopened; DROP TRIGGER closed_order_repo_changed; DROP TRIGGER closed_order_stamped; DROP TABLE closed_order; CREATE TABLE closed_unstamped (ticket_id INTEGER PRIMARY KEY) STRICT; CREATE TRIGGER closed_unstamped_closed AFTER UPDATE OF state ON tickets BEGIN SELECT 1; END; CREATE TRIGGER closed_unstamped_inserted AFTER INSERT ON tickets BEGIN SELECT 1; END; CREATE TRIGGER closed_unstamped_reopened AFTER UPDATE OF state ON tickets BEGIN SELECT 1; END; CREATE TRIGGER closed_unstamped_stamped AFTER INSERT ON events BEGIN SELECT 1; END;").unwrap();
    store
        .conn
        .execute_batch(include_str!(
            "../testdata/squashed/202612302000_closed_order.sql"
        ))
        .unwrap();
    assert_eq!(ids(&store, None), [a, b]);
    let at: i64 = store
        .conn
        .query_row(
            "SELECT at FROM closed_order WHERE ticket = ?1",
            [a.0],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(at, 2000);
    store.conn.execute("INSERT INTO tickets (repo, title, body, state, kind, internal, created_at) VALUES ('example/widgets', 'inserted closed', '', 'closed', 'task', 0, 1000)", []).unwrap();
    let inserted = store.conn.last_insert_rowid();
    assert_eq!(ids(&store, None), [a, TicketId(inserted), b]);
}

#[test]
fn repository_filtered_done_page_cost_is_independent_of_other_repositories() {
    fn work(other: usize, stamped: bool) -> (usize, usize) {
        let (mut store, _) = store();
        for n in 0..60 {
            let id = ticket(&store, &format!("target {n}"), &[]).id;
            if stamped {
                store
                    .append_event(id, "close.requested", &serde_json::json!({}))
                    .unwrap();
            }
            store.close_ticket(id).unwrap();
        }
        store.conn.execute_batch(&format!("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < {other}) INSERT INTO tickets (repo, title, body, state, kind, internal, created_at) SELECT 'example/other', 'other', '', 'closed', 'task', 0, 1000 FROM n;")).unwrap();
        if stamped {
            store.conn.execute_batch("INSERT INTO events (ticket_id, name, payload, at) SELECT id, 'close.requested', '{}', 100000 FROM tickets WHERE repo = 'example/other';").unwrap();
        }
        let counted = count_work(&mut store);
        let first = store
            .closed_page(None, Some("example/widgets"), 50)
            .unwrap()
            .unwrap();
        let second = store
            .closed_page(Some(first[49].id), Some("example/widgets"), 50)
            .unwrap()
            .unwrap();
        assert_eq!((first.len(), second.len()), (50, 10));
        assert!(
            store
                .closed_page(Some(second[9].id), Some("example/widgets"), 50)
                .unwrap()
                .unwrap()
                .is_empty()
        );
        counted.taken()
    }
    for stamped in [false, true] {
        let small = work(1000, stamped);
        let big = work(10000, stamped);
        eprintln!(
            "repository page stamped={stamped}: 1k={small:?}, 10k={big:?} (selects, thousands of VM steps)"
        );
        assert!(
            big.0 * 5 <= small.0 * 6,
            "stamped={stamped}: {small:?} {big:?}"
        );
        assert!(
            big.1 * 5 <= small.1.max(1) * 6,
            "stamped={stamped}: {small:?} {big:?}"
        );
    }
}
