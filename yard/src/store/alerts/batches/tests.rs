//! Batch storage is independent of the existing activation router.
use super::*;
use crate::store::testing::store;
use crate::store::{NewPost, PostKind};

fn post(store: &Store, sender: &str, kind: PostKind, reply_to: Option<i64>) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.into(),
            addressee: reply_to.is_none().then(|| "surveyor".into()),
            kind,
            ticket: None,
            reply_to,
            body: "An alert needs attention".into(),
        })
        .unwrap()
        .id
}

#[test]
fn membership_is_frozen_and_only_unanswered_members_retry_after_end() {
    let (store, _) = store();
    let a = post(&store, "yardd", PostKind::Alert, None);
    assert!(store.track_alert_delivery(a, "surveyor").unwrap());
    let first = store.create_alert_batch("surveyor", 600_000, &[a]).unwrap();
    let b = post(&store, "yardd", PostKind::Alert, None);
    assert!(store.track_alert_delivery(b, "surveyor").unwrap());
    assert_eq!(
        first,
        store.create_alert_batch("surveyor", 600_000, &[b]).unwrap()
    );
    assert_eq!(store.alert_batch_members(first).unwrap(), vec![a]);
    let next = store
        .create_alert_batch("surveyor", 1_200_000, &[a, b])
        .unwrap();
    assert_eq!(store.alert_batch_members(next).unwrap(), vec![b]);
    post(&store, "surveyor", PostKind::Post, Some(a));
    store.end_alert_batch(first).unwrap();
    store.end_alert_batch(first).unwrap();
    store.end_alert_batch(next).unwrap();
    let retry = store
        .create_alert_batch("surveyor", 1_800_000, &[a, b])
        .unwrap();
    assert_eq!(store.alert_batch_members(retry).unwrap(), vec![b]);
    assert_eq!(store.alert_batch_members(first).unwrap(), vec![a]);
}

#[test]
fn only_an_explicit_reply_from_the_role_counts_and_registration_is_idempotent() {
    let (store, _) = store();
    let a = post(&store, "yardd", PostKind::Alert, None);
    assert!(!store.track_alert_delivery(a, "other").unwrap());
    assert!(store.track_alert_delivery(a, "surveyor").unwrap());
    post(&store, "surveyor", PostKind::Post, None);
    post(&store, "owner", PostKind::Post, Some(a));
    assert!(!store.alert_delivery_answered(a).unwrap());
    post(&store, "surveyor", PostKind::Post, Some(a));
    assert!(store.alert_delivery_answered(a).unwrap());
    assert!(!store.topic(a).unwrap().resolved);
    assert!(store.track_alert_delivery(a, "surveyor").unwrap());
    assert!(store.alert_delivery_answered(a).unwrap());
    let b = post(&store, "yardd", PostKind::Alert, None);
    post(&store, "surveyor", PostKind::Post, Some(b));
    assert!(store.track_alert_delivery(b, "surveyor").unwrap());
    assert!(store.alert_delivery_answered(b).unwrap());
    let ordinary = post(&store, "owner", PostKind::Post, None);
    assert!(!store.track_alert_delivery(ordinary, "surveyor").unwrap());
}

#[test]
fn upgrading_existing_alerts_leaves_them_unmodified_and_untracked() {
    let path = crate::testing::temp_path("alert-batches-upgrade.db");
    let _ = std::fs::remove_file(&path);
    let clock = std::sync::Arc::new(crate::ports::clock::SystemClock);
    let (id, original) = {
        let store = Store::open(&path, clock.clone()).unwrap();
        let id = post(&store, "yardd", PostKind::Alert, None);
        let original = store.topic(id).unwrap().resolved;
        // Reconstruct the pre-migration schema, retaining the existing board.
        store
            .conn
            .execute_batch(
                "DROP TRIGGER alert_delivery_reply;
             DROP TABLE alert_batch_members;
             DROP TABLE alert_batches;
             DROP TABLE alert_delivery;
             DELETE FROM migrations WHERE name IN ('202612210400_alert_batches', '202612210602_immediate_alert_delivery');",
            )
            .unwrap();
        (id, original)
    };
    let backup_dir = crate::testing::temp_path("alert-batches-upgrade-backups");
    let store = Store::open_backed_up(&path, clock, &backup_dir).unwrap();
    assert_eq!(store.topic(id).unwrap().resolved, original);
    let count: i64 = store
        .conn
        .query_row("SELECT count(*) FROM alert_delivery", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert!(store.track_alert_delivery(id, "surveyor").unwrap());
    assert!(!store.alert_delivery_answered(id).unwrap());
}

#[test]
fn migration_and_reopen_preserve_membership_and_delivery() {
    let path = crate::testing::temp_path("alert-batches.db");
    let _ = std::fs::remove_file(&path);
    let (a, batch) = {
        let store =
            Store::open(&path, std::sync::Arc::new(crate::ports::clock::SystemClock)).unwrap();
        let a = post(&store, "yardd", PostKind::Alert, None);
        store.track_alert_delivery(a, "surveyor").unwrap();
        let batch = store.create_alert_batch("surveyor", 600_000, &[a]).unwrap();
        post(&store, "surveyor", PostKind::Post, Some(a));
        (a, batch)
    };
    let store = Store::open(&path, std::sync::Arc::new(crate::ports::clock::SystemClock)).unwrap();
    assert_eq!(store.alert_batch_members(batch).unwrap(), vec![a]);
    assert!(store.alert_delivery_answered(a).unwrap());
    assert!(store.create_alert_batch("surveyor", 600_001, &[a]).is_err());
    store.end_alert_batch(batch).unwrap();
    let next = store
        .create_alert_batch("surveyor", 1_200_000, &[a])
        .unwrap();
    assert!(store.alert_batch_members(next).unwrap().is_empty());
}
