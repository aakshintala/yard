//! Yard-facing store scenarios. Edit for integration coverage, not SQL invariants.

use crate::ports::clock::fake::FakeClock;
use crate::store::{SearchFilter, Store, testing::ticket};
use crate::types::Timestamp;
use std::{path::PathBuf, sync::Arc};

struct Files(PathBuf);
impl Drop for Files {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}

/// A store in a file of its own, which a query's read-only connection
/// can open; its files are removed when the guard drops.
fn on_disk(name: &str) -> (Store, Files) {
    let path = crate::testing::temp_path(&format!("search-{name}.db"));
    let files = Files(path.clone());
    drop(Files(path.clone()));
    let store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
    (store, files)
}

#[test]
fn a_taken_back_record_is_read_by_its_recorder() {
    let (store, _files) = on_disk("taken-back-record");
    let t = ticket(&store, "a", &[]);
    let said = crate::store::OwnerSaid {
        ticket: Some(t.id),
        topic: None,
        text: "Yes, rotate the zebra key.",
        recorded_by: "surveyor",
        said_at: store.now(),
    };
    let terms = crate::store::Terms {
        keep_list: Some(crate::store::KeepItem::Credentials),
        ..Default::default()
    };
    let decision = store.record_owner_said_with(&said, &terms).unwrap();
    store.retract_decision(&decision.name(), "owner").unwrap();
    let store = store.with_caller("flywheel");
    let found = store.search("zebra", &SearchFilter::default()).unwrap();
    assert!(found.is_empty(), "another role's search: {found:?}");
    let alerts = store.posts_since(crate::types::Timestamp(0)).unwrap();
    let alert = alerts
        .iter()
        .find(|post| post.kind == crate::store::PostKind::Alert)
        .unwrap();
    assert!(alert.body.contains(&decision.name()));
    assert!(!format!("{alert:?}").contains("zebra"));
    assert!(!alert.headline().contains("zebra"));
    assert!(crate::push::notice_for(&store, alert).unwrap().is_none());
    let rows = store.query("SELECT * FROM posts").unwrap();
    assert!(!format!("{rows:?}").contains("zebra"));
}
