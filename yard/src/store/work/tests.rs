//! Coverage for operation-scoped work, independent of cost-fixture thresholds.

use std::path::Path;
use std::sync::{Arc, Barrier};

use rusqlite::Connection;

use super::Taken;
use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::store::testing::count_operation;
use crate::testing::TempDir;
use crate::types::Timestamp;

fn open(path: &Path) -> Store {
    Store::bare(
        Connection::open(path).unwrap(),
        Arc::new(FakeClock::new(Timestamp(0))),
    )
    .unwrap()
}

fn select(store: &Store) {
    assert_eq!(
        store
            .conn
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn connections_opened_before_and_during_the_scope_and_on_another_thread_count() {
    let dir = TempDir::new("work", "connections");
    let path = dir.path().join("store.db");
    // Use the real public opener as well as the minimal connections below.
    let mut store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(0)))).unwrap();
    let before = open(&path);
    let work = count_operation(&mut store);
    select(&before);
    assert_eq!(work.taken().selects, 1);
    let during = open(&path);
    let baseline = work.taken();
    select(&during);
    assert_eq!(work.taken().selects, baseline.selects + 1);
    assert!(work.taken().steps > baseline.steps);
    let baseline = work.taken();
    std::thread::spawn(move || {
        let other = open(&path);
        select(&other);
    })
    .join()
    .unwrap();
    assert!(work.taken().selects > baseline.selects);
    assert!(work.taken().steps > baseline.steps);
}

#[test]
fn a_thread_with_a_previously_opened_connection_counts_each_statement() {
    let dir = TempDir::new("work", "preopened-thread");
    let path = dir.join("store.db");
    let mut store = open(&path);
    let (ready, opened) = std::sync::mpsc::channel();
    let (start, begin) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let other = open(&path);
        ready.send(()).unwrap();
        begin.recv().unwrap();
        for _ in 0..100 {
            select(&other);
        }
    });
    opened.recv().unwrap();
    let work = count_operation(&mut store);
    start.send(()).unwrap();
    thread.join().unwrap();
    assert_eq!(work.taken().selects, 100);
    assert!(work.taken().steps > 100);
}

#[test]
fn simultaneous_operations_on_different_databases_are_isolated() {
    let dir = TempDir::new("work", "isolation");
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = [3, 7]
        .into_iter()
        .map(|queries| {
            let path = dir.path().join(format!("{queries}.db"));
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut store = open(&path);
                histories(&store);
                let work = count_operation(&mut store);
                barrier.wait();
                for _ in 0..queries {
                    select(&store);
                    store
                        .conn
                        .execute("DELETE FROM events WHERE 0", [])
                        .unwrap();
                }
                let mut statement = store.conn.prepare("SELECT payload FROM events").unwrap();
                let _: Vec<String> = statement
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                barrier.wait();
                assert_eq!(work.taken().selects, queries + 1);
                assert_eq!(work.taken().writes, queries);
                assert_eq!(work.taken().event_rows, 3);
                work.taken()
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert!(results[1].steps > results[0].steps);
}

#[test]
fn registration_cleanup_preserves_placement_history_semantics() {
    use crate::service::hosts::{forgotten_on, moved_from};
    use crate::store::{NewTicket, TicketKind};
    use crate::types::Tier;
    let dir = TempDir::new("work", "placement-cases");
    let store = Store::open(
        &dir.join("store.db"),
        Arc::new(FakeClock::new(Timestamp(0))),
    )
    .unwrap();
    let ticket = || {
        store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "example/yard".into(),
                title: "case".into(),
                body: String::new(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id
    };
    let event = |id, name, payload| {
        store.append_event(id, name, &payload).unwrap();
    };
    let forgotten = ticket();
    event(forgotten, "placed", serde_json::json!({"host":"target"}));
    event(
        forgotten,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    let moved = ticket();
    event(moved, "placed", serde_json::json!({"host":"target"}));
    event(
        moved,
        "placement.moved",
        serde_json::json!({"from":"target","to":"other"}),
    );
    let back = ticket();
    event(back, "placed", serde_json::json!({"host":"target"}));
    event(
        back,
        "placement.moved",
        serde_json::json!({"from":"target","to":"other"}),
    );
    event(
        back,
        "placement.moved",
        serde_json::json!({"from":"other","to":"target"}),
    );
    let replaced = ticket();
    event(replaced, "placed", serde_json::json!({"host":"target"}));
    event(
        replaced,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    event(replaced, "placed", serde_json::json!({"host":"other"}));
    let placed_again = ticket();
    event(placed_again, "placed", serde_json::json!({"host":"target"}));
    event(
        placed_again,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    event(placed_again, "placed", serde_json::json!({"host":"target"}));
    let moved_then_forgotten = ticket();
    event(
        moved_then_forgotten,
        "placed",
        serde_json::json!({"host":"other"}),
    );
    event(
        moved_then_forgotten,
        "placement.moved",
        serde_json::json!({"from":"other", "to":"target"}),
    );
    event(
        moved_then_forgotten,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    let closed = ticket();
    event(closed, "placed", serde_json::json!({"host":"target"}));
    event(closed, "parked", serde_json::json!({"reason":"host_lost"}));
    store
        .conn
        .execute(
            "UPDATE tickets SET state = 'closed' WHERE id = ?1",
            [closed.0],
        )
        .unwrap();
    assert_eq!(
        forgotten_on(&store, "target").unwrap(),
        [forgotten, moved_then_forgotten, closed]
    );
    assert_eq!(moved_from(&store, "target").unwrap(), [moved]);
}

#[test]
fn registration_placement_scans_do_not_grow_with_closed_tickets() {
    use crate::service::hosts::{forgotten_on, moved_from};
    use crate::store::{NewTicket, TicketKind};
    use crate::types::Tier;
    let dir = TempDir::new("work", "registration-placement");
    let mut store = Store::open(
        &dir.join("store.db"),
        Arc::new(FakeClock::new(Timestamp(0))),
    )
    .unwrap();
    let add = |store: &Store, count| {
        for _ in 0..count {
            let ticket = store
                .new_ticket(&NewTicket {
                    github_issue: None,
                    repo: "example/yard".into(),
                    title: "closed".into(),
                    body: String::new(),
                    kind: TicketKind::Task,
                    internal: false,
                    blocked_by: Vec::new(),
                    tier: Tier::Normal,
                })
                .unwrap();
            store
                .append_event(ticket.id, "placed", &serde_json::json!({"host": "target"}))
                .unwrap();
            store
                .conn
                .execute(
                    "UPDATE tickets SET state = 'closed' WHERE id = ?1",
                    [ticket.id.0],
                )
                .unwrap();
        }
    };
    let measure = |store: &mut Store| {
        let work = count_operation(store);
        assert!(forgotten_on(store, "target").unwrap().is_empty());
        assert!(moved_from(store, "target").unwrap().is_empty());
        work.taken()
    };
    add(&store, 10);
    let baseline = measure(&mut store);
    add(&store, 90);
    let larger = measure(&mut store);
    eprintln!("closed tickets: baseline={baseline:?}, larger={larger:?}");
    assert_eq!(
        larger.selects, baseline.selects,
        "baseline={baseline:?}, larger={larger:?}"
    );
    assert!(
        larger.steps * 5 <= baseline.steps * 6,
        "baseline={baseline:?}, larger={larger:?}"
    );
    let id = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/yard".into(),
            title: "history".into(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    store
        .append_event(id, "placed", &serde_json::json!({"host":"target"}))
        .unwrap();
    for _ in 0..10 {
        store
            .append_event(id, "unrelated", &serde_json::json!({}))
            .unwrap();
    }
    let baseline = measure(&mut store);
    for _ in 0..90 {
        store
            .append_event(id, "unrelated", &serde_json::json!({}))
            .unwrap();
    }
    let larger = measure(&mut store);
    eprintln!("unrelated events: baseline={baseline:?}, larger={larger:?}");
    assert_eq!(
        larger.selects, baseline.selects,
        "baseline={baseline:?}, larger={larger:?}"
    );
    assert!(
        larger.steps * 5 <= baseline.steps * 6,
        "baseline={baseline:?}, larger={larger:?}"
    );
}

#[test]
fn short_statements_accumulate_exact_steps_and_scopes_reset() {
    let mut store = open(Path::new(":memory:"));
    // A connection's first prepare initializes SQLite's schema machinery too.
    // Compare repeated statements after that one-time work has finished.
    select(&store);
    let work = count_operation(&mut store);
    select(&store);
    let one = work.taken();
    assert!(one.steps > 0 && one.steps < 1000);
    for _ in 1..1000 {
        select(&store);
    }
    assert_eq!(work.taken().steps, one.steps * 1000);
    assert_eq!(work.taken().selects, 1000);
    drop(work);
    select(&store);
    let next = count_operation(&mut store);
    assert_eq!(next.taken(), Taken::default());
    select(&store);
    assert_eq!(next.taken(), one);
}

#[test]
fn prepared_writes_include_triggers_and_empty_deletes_but_not_temp_tables() {
    let mut store = open(Path::new(":memory:"));
    store
        .conn
        .execute_batch(
            "CREATE TABLE source (id INTEGER); CREATE TABLE target (id INTEGER);
         CREATE TRIGGER copy AFTER INSERT ON source BEGIN
           INSERT INTO target VALUES (new.id);
           UPDATE target SET id = id WHERE id = new.id;
         END;
         CREATE TEMP TABLE scratch (id INTEGER);",
        )
        .unwrap();
    let work = count_operation(&mut store);
    assert_eq!(
        store
            .conn
            .execute("DELETE FROM source WHERE id = 123", [])
            .unwrap(),
        0
    );
    assert_eq!(work.taken().writes, 1);
    store
        .conn
        .execute("INSERT INTO source VALUES (1)", [])
        .unwrap();
    assert_eq!(work.taken().writes, 4);
    store.conn.execute("UPDATE source SET id = 2", []).unwrap();
    assert_eq!(work.taken().writes, 5);
    store.conn.execute_batch("INSERT INTO temp.scratch VALUES (1); UPDATE temp.scratch SET id = 2; DELETE FROM temp.scratch;").unwrap();
    assert_eq!(work.taken().writes, 5);
    assert_eq!(
        work.taken().write_tables,
        [("source".to_string(), 3), ("target".to_string(), 2)].into()
    );
}

#[test]
fn a_two_column_update_signals_a_write() {
    let mut store = open(Path::new(":memory:"));
    store
        .conn
        .execute_batch(
            "CREATE TABLE target (id INTEGER PRIMARY KEY, first TEXT, second TEXT);
         INSERT INTO target VALUES (1, 'old', 'old');",
        )
        .unwrap();
    let work = count_operation(&mut store);
    store
        .conn
        .execute(
            "UPDATE target SET first = 'new', second = 'new' WHERE id = 1",
            [],
        )
        .unwrap();
    assert!(work.taken().writes >= 1);
}

#[test]
fn an_upsert_signals_a_write() {
    let mut store = open(Path::new(":memory:"));
    store
        .conn
        .execute_batch(
            "CREATE TABLE target (id INTEGER PRIMARY KEY, first TEXT, second TEXT);
         INSERT INTO target VALUES (1, 'old', 'old');",
        )
        .unwrap();
    let work = count_operation(&mut store);
    store
        .conn
        .execute(
            "INSERT INTO target VALUES (1, 'new', 'new')
         ON CONFLICT(id) DO UPDATE SET first = excluded.first, second = excluded.second",
            [],
        )
        .unwrap();
    assert!(work.taken().writes >= 1);
}

#[test]
fn creating_tables_does_not_signal_schema_writes() {
    let mut store = open(Path::new(":memory:"));
    let work = count_operation(&mut store);
    store
        .conn
        .execute_batch("CREATE TABLE target (id INTEGER PRIMARY KEY, value TEXT)")
        .unwrap();
    assert_eq!(work.taken().writes, 0);
    store
        .conn
        .execute_batch("CREATE TEMP TABLE scratch (id INTEGER)")
        .unwrap();
    assert_eq!(work.taken().writes, 0);
    // Creating an index also updates SQLite's schema, not the store's rows.
    store
        .conn
        .execute_batch("CREATE INDEX target_value ON target (value)")
        .unwrap();
    assert_eq!(work.taken().writes, 0);
}

fn histories(store: &Store) {
    store
        .conn
        .execute_batch(
            "CREATE TABLE events (payload TEXT);
         INSERT INTO events VALUES ('{\"keep\":true}'), ('{}'), ('{}');
         CREATE TABLE session_events (text TEXT, meta TEXT);
         INSERT INTO session_events VALUES ('one', '{}'), ('two', '{}');",
        )
        .unwrap();
}

#[test]
fn event_content_rows_count_before_rust_filters_and_once_for_multiple_columns() {
    let mut store = open(Path::new(":memory:"));
    histories(&store);
    let work = count_operation(&mut store);
    let mut statement = store.conn.prepare("SELECT payload FROM events").unwrap();
    let kept: Vec<_> = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .filter(|payload| payload.contains("keep"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(work.taken().event_rows, 3);
    let mut statement = store
        .conn
        .prepare("SELECT text, meta FROM session_events")
        .unwrap();
    let rows: Vec<_> = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(work.taken().event_rows, 5);
}

#[test]
fn a_self_join_counts_once_per_result_row_and_each_event_table_counts_once() {
    let mut store = open(Path::new(":memory:"));
    histories(&store);
    let work = count_operation(&mut store);
    let mut statement = store
        .conn
        .prepare("SELECT e1.payload, e2.payload FROM events e1 CROSS JOIN events e2")
        .unwrap();
    let rows: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 9);
    assert_eq!(work.taken().event_rows, rows.len());

    let before = work.taken().event_rows;
    let mut statement = store
        .conn
        .prepare("SELECT e.payload, s.text, s.meta FROM events e CROSS JOIN session_events s")
        .unwrap();
    let rows: Vec<(String, String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(work.taken().event_rows - before, rows.len() * 2);
}

#[test]
fn counts_exists_and_json_values_are_sql_work_not_loaded_events() {
    let mut store = open(Path::new(":memory:"));
    histories(&store);
    let work = count_operation(&mut store);
    for sql in [
        "SELECT count(*) FROM events",
        "SELECT EXISTS(SELECT 1 FROM session_events)",
        "SELECT json_extract(payload, '$.keep') FROM events",
    ] {
        let mut statement = store.conn.prepare(sql).unwrap();
        let mut rows = statement.query([]).unwrap();
        while rows.next().unwrap().is_some() {}
    }
    assert_eq!(work.taken().event_rows, 0);
    assert!(work.taken().steps > 0);
    store
        .conn
        .query_row("SELECT payload FROM events LIMIT 1", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(work.taken().event_rows, 1);
}

#[test]
fn event_rows_and_writes_on_a_second_thread_are_in_the_same_measurement() {
    let dir = TempDir::new("work", "thread-history");
    let path = dir.path().join("store.db");
    let mut store = open(&path);
    histories(&store);
    let work = count_operation(&mut store);
    std::thread::spawn(move || {
        let other = open(&path);
        let mut statement = other.conn.prepare("SELECT payload FROM events").unwrap();
        let _: Vec<String> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        other
            .conn
            .execute("DELETE FROM session_events WHERE text = 'absent'", [])
            .unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(work.taken().event_rows, 3);
    assert_eq!(work.taken().writes, 1);
}

#[test]
fn legacy_counter_retains_its_selects_and_thousand_step_units() {
    let mut store = open(Path::new(":memory:"));
    let work = crate::store::testing::count_work(&mut store);
    for _ in 0..1000 {
        select(&store);
    }
    assert_eq!(work.taken().0, 1000);
    // The old helper deliberately keeps its per-statement 1,000-step interval:
    // the new operation counter, not this helper, accumulates short statements.
    assert_eq!(work.taken().1, 0);
    let total: i64 = store.conn.query_row(
        "WITH RECURSIVE numbers(n) AS (VALUES (1) UNION ALL SELECT n + 1 FROM numbers WHERE n < 1000)
         SELECT sum(n) FROM numbers",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(total, 500500);
    assert!(work.taken().1 > 0);
    // Switching to the scoped counter restores its hooks and exact steps.
    let operation = count_operation(&mut store);
    select(&store);
    assert_eq!(operation.taken().selects, 1);
    assert!(operation.taken().steps > 0);
}
