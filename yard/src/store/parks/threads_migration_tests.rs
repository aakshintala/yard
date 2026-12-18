//! The migration that unsubscribes every name from the park threads of
//! old (t-697): a park opens no thread now.

use crate::store::search::SearchFilter;
use crate::store::testing::{store, ticket};
use crate::store::{NewPost, OWNER, PostKind, Store, StoreError};

fn migrate(store: &Store) {
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612181202_park_threads")
        .unwrap();
    store
        .conn
        .execute_batch(&format!("BEGIN; {sql} COMMIT;"))
        .unwrap();
}

#[test]
fn an_old_park_thread_loses_its_subscribers_and_stays_readable_and_searchable() {
    let (store, _) = store();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    let root = store
        .old_park_thread(
            id,
            OWNER,
            &["flywheel"],
            "stopped in build: quokkaword\n\nThe check failed",
        )
        .unwrap();
    assert_eq!(store.subscribers(root).unwrap().len(), 2);
    migrate(&store);
    assert!(store.subscribers(root).unwrap().is_empty());
    // It adds to no count and no Needs you: nobody holds it open.
    for name in [OWNER, "flywheel"] {
        assert!(
            !store
                .open_topics(name)
                .unwrap()
                .iter()
                .any(|t| t.root.id == root),
            "{name}"
        );
    }
    // Still stored, a thread, and found by search.
    let topic = store.topic(root).unwrap();
    assert_eq!(topic.root.kind, PostKind::Park);
    let hits = store
        .search("quokkaword", &SearchFilter::default())
        .unwrap();
    assert!(!hits.is_empty());
    // A name that posts in it is subscribed again, as in any thread.
    store
        .new_post(&NewPost {
            sender: OWNER.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(id),
            reply_to: Some(root),
            body: "Why did this stop?".to_string(),
        })
        .unwrap();
    let subscribers = store.subscribers(root).unwrap();
    assert!(subscribers.contains(&OWNER.to_string()), "{subscribers:?}");
    assert!(
        !subscribers.contains(&"flywheel".to_string()),
        "{subscribers:?}"
    );
}

/// The old park threads stay stored and actionable after the migration:
/// no one but `yardd` resolves one, and a taker's reply subscribes the taker
/// (the coverage `only_yardd_resolves_a_park_topic` gave park threads).
#[test]
fn an_old_park_thread_is_resolved_by_no_one_but_yardd_and_a_reply_subscribes() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let root = store
        .old_park_thread(id, OWNER, &["flywheel"], "stopped in ci: ci red")
        .unwrap();
    migrate(&store);
    for by in ["flywheel", OWNER] {
        let error = store.resolve_topic(root, by, None).unwrap_err();
        assert!(matches!(error, StoreError::Board(_)), "{error}");
        assert!(
            error.to_string().contains("a thread never closes"),
            "{error}"
        );
    }
    assert!(store.topic(root).unwrap().open);
    store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(id),
            reply_to: Some(root),
            body: "looking".to_string(),
        })
        .unwrap();
    assert!(store.topic(root).unwrap().is_subscribed("flywheel"));
    store.resolve_topic(root, "yardd", Some("done")).unwrap();
    assert!(!store.topic(root).unwrap().open);
}

/// A park written before notices (a root, in `topic_roots`) is resolved by
/// the park's end, as `only_yardd_resolves_a_park_topic` checked: an
/// `unparked` event closes the old thread.
#[test]
fn an_unpark_resolves_an_old_park_thread() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let payload = serde_json::json!({
        "step": "build", "reason": "ci_failed", "seen": "ci red", "logs": []
    });
    store.append_event(id, "parked", &payload).unwrap();
    let root = store.old_park_root(id).unwrap();
    migrate(&store);
    assert!(store.topic(root).unwrap().open);
    assert!(store.open_park(id).unwrap().is_some());
    store
        .append_event(id, "unparked", &serde_json::json!({"by": "flywheel"}))
        .unwrap();
    assert!(!store.topic(root).unwrap().open);
    assert!(store.open_park(id).unwrap().is_none());
}
