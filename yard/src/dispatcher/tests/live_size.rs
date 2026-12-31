//! Wall-clock guard against main-loop queries stalling dispatch on a live-size
//! store (pipeline.md, "Tick cadence"). Generated data only; no live database.
//!
//! Edit for: newly added tick query branches, representative planner statistics,
//! or the documented time budget. The history-cost test remains a separate gate.

use super::*;
use crate::ports::clock::fake::FakeClock;
use rusqlite::Connection;
use std::time::Instant;

#[test]
fn live_size_tick_does_not_stall_dispatch() {
    let total = Instant::now();
    let (config, _dir) = config("live-size-tick");
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let conn = Connection::open(&config.database).unwrap();
    // Many closed tickets in one repo, with histories of varying length and a
    // small minority of filing/failure events. In particular, no name-leading
    // index for filings: the planner must choose the right side of that join.
    conn.execute_batch(
        "BEGIN;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<3020)
         INSERT INTO tickets (id, repo, title, body, state, kind, internal, created_at)
         SELECT x, 'example/widgets', 'Generated ticket ' || x, '', 'closed', 'task', 0, 1
         FROM n;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<228088)
         INSERT INTO events (ticket_id, name, payload, at)
         SELECT 1 + (x % 3020),
                CASE WHEN x % 1000 = 0 THEN 'flake.filed'
                     WHEN x % 1000 = 1 THEN 'host.filed'
                     ELSE 'ticket.edited' END,
                CASE WHEN x % 1000 IN (0, 1)
                     THEN json_object('test', 'other::test', 'ticket', 't-' || (1 + (x % 3020)))
                     ELSE json_object('revision', x) END,
                x
         FROM n;
         INSERT INTO events (ticket_id, name, payload, at) VALUES
             (1, 'flake.seen', '{\"test\":\"regression::shared\"}', 999999),
             (2, 'flake.seen', '{\"test\":\"regression::shared\"}', 999999);
         COMMIT;
         ANALYZE;",
    )
    .unwrap();
    let counts: (i64, i64) = conn
        .query_row(
            "SELECT (SELECT count(*) FROM tickets), (SELECT count(*) FROM events)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (3020, 228090));
    let statistics: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_stat1", [], |row| row.get(0))
        .unwrap();
    assert!(
        statistics > 0,
        "measure with planner statistics, not an empty-store plan"
    );
    drop(conn);

    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    // Backup compression is asynchronous and has its own tests. Do not race
    // directory cleanup or charge unrelated compression to the SQL budget.
    dispatcher.backup_write = Some(Arc::new(|_, _| Ok(no_copy())));
    let started = Instant::now();
    dispatcher.tick().unwrap();
    let elapsed = started.elapsed();
    // A tick logs some query errors and carries on: assert the grouping result
    // too, so a refused/failed/removed lookup cannot look fast and pass.
    let grouped = store
        .events(TicketId(2))
        .unwrap()
        .into_iter()
        .find(|event| event.name == crate::store::FAILURE_GROUPED)
        .expect("the measured tick must reach the flake-ticket lookup and group the failure");
    assert_eq!(grouped.payload["test"], "regression::shared");
    eprintln!(
        "live-size tick: queries {elapsed:?}; fixture and check {:?}",
        total.elapsed()
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "live-size tick took {elapsed:?}, exceeding the 5 s main-loop query budget"
    );
}
