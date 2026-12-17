//! The migration that unsubscribes every name from the park threads of
//! old (t-697): a park opens no thread now.

use crate::store::search::SearchFilter;
use crate::store::testing::{store, ticket};
use crate::store::{NewPost, OWNER, PostKind, Store};

fn migrate(store: &Store) {
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612171300_park_threads")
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
