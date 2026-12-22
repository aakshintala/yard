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
             DELETE FROM migrations WHERE name IN ('202612210400_alert_batches', '202612210604_immediate_alert_delivery');",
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

/// A failed-twice alert held by switchyard with a routing copy for
/// flywheel, raised on the first of `tickets` and counting them all.
/// Gives its post and the copy.
fn copied_alert(store: &Store, tickets: &[crate::types::TicketId]) -> (i64, i64) {
    let key = "activation-failed surveyor topic:900";
    let taker = store
        .raise_alert(crate::store::alerts::Raise {
            kind: crate::store::alerts::AlertKind::ActivationFailed,
            key: key.into(),
            card: crate::store::cards::Card {
                first: "Surveyor failed twice".into(),
                means: "One ticket waits.".into(),
                act: vec!["Look at it.".into()],
                controls: Vec::new(),
                evidence: Vec::new(),
                detail: None,
                key: None,
            },
            ticket: Some(tickets[0]),
            subject: None,
            away: None,
        })
        .unwrap()
        .unwrap()
        .id;
    let id = store.open_alert(key).unwrap().unwrap().id;
    for ticket in tickets {
        store.count_first_work(id, &ticket.to_string()).unwrap();
    }
    let [copy] = store.alert_copies(key).unwrap().try_into().unwrap();
    assert!(store.track_alert_delivery(copy, "flywheel").unwrap());
    (taker, copy)
}

fn store_with_copies() -> Store {
    let (store, _) = store();
    let mut routing = store.routing.clone();
    routing.alerts.activation_failed = crate::config::RoleList::of(&["switchyard", "flywheel"]);
    let store = store.with_routing(routing);
    store.waiter_opened("switchyard", None).unwrap();
    store.waiter_opened("flywheel", None).unwrap();
    store
}

#[test]
fn a_closed_first_ticket_leaves_a_copied_alert_that_counts_other_work_open() {
    let store = store_with_copies();
    let first = crate::store::testing::ticket(&store, "one", &[]).id;
    let second = crate::store::testing::ticket(&store, "two", &[]).id;
    let (taker, copy) = copied_alert(&store, &[first, second]);
    let batch = store
        .create_alert_batch("flywheel", 600_000, &[copy])
        .unwrap();
    store.close_ticket(first).unwrap();
    store.sweep_alerts().unwrap();
    store.current_alert_batch_members(batch).unwrap();
    assert!(
        store
            .alert_of_post(taker)
            .unwrap()
            .unwrap()
            .ended_at
            .is_none()
    );
    assert!(store.topic(taker).unwrap().open);
    assert!(store.topic(copy).unwrap().open);
    assert_eq!(store.failing_ended("surveyor").unwrap(), None);
}

#[test]
fn a_closed_only_ticket_ends_a_copied_alert() {
    let store = store_with_copies();
    let only = crate::store::testing::ticket(&store, "one", &[]).id;
    let (taker, copy) = copied_alert(&store, &[only]);
    store.close_ticket(only).unwrap();
    store.sweep_alerts().unwrap();
    assert!(
        store
            .alert_of_post(taker)
            .unwrap()
            .unwrap()
            .ended_at
            .is_some()
    );
    assert!(!store.topic(copy).unwrap().open);
}
