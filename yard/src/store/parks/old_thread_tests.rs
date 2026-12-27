//! The park threads of old stay readable: only `yardd` resolves one, and a
//! park's end still does (t-697).

use crate::store::testing::{store, ticket};
use crate::store::{NewPost, OWNER, PostKind, StoreError};

/// The old park threads stay stored and actionable:
/// no one but `yardd` resolves one, and a taker's reply subscribes the taker
/// (the coverage `only_yardd_resolves_a_park_topic` gave park threads).
#[test]
fn an_old_park_thread_is_resolved_by_no_one_but_yardd_and_a_reply_subscribes() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let root = store
        .old_park_thread(id, OWNER, &["flywheel"], "stopped in ci: ci red")
        .unwrap();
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
    assert!(store.topic(root).unwrap().open);
    assert!(store.open_park(id).unwrap().is_some());
    store
        .append_event(id, "unparked", &serde_json::json!({"by": "flywheel"}))
        .unwrap();
    assert!(!store.topic(root).unwrap().open);
    assert!(store.open_park(id).unwrap().is_none());
}
