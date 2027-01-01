//! Feature-enabled production storage must retain durability and shared status.
#![cfg(feature = "test-support")]

use std::sync::Arc;
use yard_store::store::testing::TicketEvents;
use yard_store::store::{Store, event_read, testing};
use yard_store::values::{clock::fake::FakeClock, ids::Timestamp};

#[test]
fn fixture_feature_alone_preserves_production_runtime() {
    let before = templates();
    // Raw scratch allocation deliberately does not opt into fixture behavior.
    let dir = testing::hermetic_core::TempDir::new("store-runtime", "production");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let path = dir.join("production.db");
    let store = Store::open_backed_up(&path, clock.clone(), &dir.join("backups")).unwrap();
    let conn = testing::connection(&store);
    let synchronous: i64 = conn
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .unwrap();
    assert_eq!(
        synchronous, 2,
        "production writes must retain FULL durability"
    );
    // No per-VM-step test instrumentation should be installed on this connection.
    assert!(unsafe {
        rusqlite::ffi::sqlite3_get_clientdata(conn.handle(), c"yard_work".as_ptr()).is_null()
    });
    let ticket = testing::ticket(&store, "bad row", &[]);
    store
        .append_event(ticket.id, "claim.done", &serde_json::json!({"bogus": 1}))
        .unwrap();
    let row = store.events(ticket.id).unwrap().pop().unwrap();
    std::thread::spawn(move || assert!(event_read::lenient(&[row]).is_empty()))
        .join()
        .unwrap();
    assert_eq!(event_read::dropped_count(), 1);
    assert!(event_read::status_line().unwrap().contains("claim.done"));
    drop(store);
    Store::open(&path, clock.clone()).unwrap();
    let missing = dir.join("missing.db");
    Store::open(&missing, clock).unwrap();
    assert_eq!(
        templates(),
        before,
        "opening production stores must not write templates beside the binary"
    );
}

fn templates() -> Vec<std::ffi::OsString> {
    let exe = std::env::current_exe().unwrap();
    let prefix = format!("{}.template-", exe.file_name().unwrap().to_str().unwrap());
    let mut names: Vec<_> = std::fs::read_dir(exe.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(&prefix))
        .collect();
    names.sort();
    names
}
