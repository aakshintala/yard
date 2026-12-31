use crate::StoreConfig;
use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::types::Timestamp;
use rusqlite::params;
use std::sync::Arc;

/// Without this alert a role's work can silently disappear from view.
#[test]
fn missing_empty_sessions_alert_once_per_role_and_resolve_when_complete() {
    let dir = crate::testing::TempDir::new("store", "missing-session-log");
    let config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(100_000_000)));
    let store = Store::open_configured(&config, clock).unwrap();
    for (key, ended) in [
        ("old", 1),
        ("one", 99_000_000),
        ("two", 99_000_000),
        ("recent", 99_100_000),
    ] {
        let id = crate::store::testing::ended_activation(
            &store,
            "yard",
            (ended - 1, ended),
            [None; 5],
            "h",
        );
        crate::store::testing::connection(&store)
            .execute(
                "UPDATE activations SET key = ?1 WHERE id = ?2",
                params![key, id],
            )
            .unwrap();
    }
    store.alert_missing_session_logs().unwrap();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].name, "session-log:yard");
    assert!(
        open[0]
            .detail
            .as_ref()
            .unwrap()
            .contains("2 ended sessions")
    );
    assert!(open[0].tickets.is_empty());
    store.alert_missing_session_logs().unwrap();
    let alerts: i64 = crate::store::testing::connection(&store)
        .query_row(
            "SELECT COUNT(*) FROM posts WHERE kind = 'alert'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(alerts, 1);
    store.log_append("one", 0, &[]).unwrap();
    assert_eq!(
        store.session_run("one").unwrap().unwrap().started_at,
        Timestamp(98_999_999)
    );
    store.complete_session_log("one").unwrap();
    assert_eq!(
        store.session_run("one").unwrap().unwrap().ended_at,
        Some(Timestamp(99_000_000))
    );
    store.alert_missing_session_logs().unwrap();
    assert_eq!(store.open_conditions().unwrap().len(), 1);
    store.complete_session_log("two").unwrap();
    store.alert_missing_session_logs().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    let closed: i64 = crate::store::testing::connection(&store).query_row("SELECT COUNT(*) FROM condition_spans WHERE condition = 'session-log:yard' AND closed_at IS NOT NULL", [], |row| row.get(0)).unwrap();
    assert_eq!(closed, 1);
}
