use super::*;
use crate::store::testing::store;

/// A post from `sender` answering `reply_to`, or a note from the owner to
/// `flywheel` that lands top-level in its standing topic with none.
fn say(store: &Store, sender: &str, reply_to: Option<i64>) -> Post {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: reply_to.is_none().then(|| "flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: "hello".to_string(),
        })
        .unwrap()
}

fn ids(posts: &[Post]) -> Vec<i64> {
    posts.iter().map(|post| post.id).collect()
}

#[test]
fn a_reply_to_any_post_of_a_thread_joins_its_top_level_message() {
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let first = say(&store, OWNER, None);
    let top = say(&store, "flywheel", Some(standing));
    let reply = say(&store, OWNER, Some(first.id));
    let deeper = say(&store, "flywheel", Some(reply.id));
    let posts = store.topic(standing).unwrap().replies;
    let tops = thread_tops(standing, &posts);
    assert_eq!(first.topic, Some(standing));
    assert_eq!(tops.get(&first.id), None);
    assert_eq!(tops.get(&top.id), None);
    assert_eq!(tops[&reply.id], first.id);
    assert_eq!(tops[&deeper.id], first.id);

    let thread = store.dm_thread(deeper.id).unwrap().unwrap();
    assert_eq!(thread.root.id, first.id);
    assert_eq!(thread.root.reply_to, None);
    assert_eq!(ids(&thread.replies), vec![reply.id, deeper.id]);
    assert_eq!(
        ids(&store.dm_thread(first.id).unwrap().unwrap().replies),
        vec![reply.id, deeper.id]
    );
    assert!(store.dm_thread(standing).unwrap().is_none());
}

#[test]
fn a_post_of_another_topic_has_no_direct_thread() {
    let (store, _) = store();
    let root = store.outside_standing(|| say(&store, OWNER, None)).id;
    let reply = say(&store, "flywheel", Some(root));
    assert!(store.dm_thread(reply.id).unwrap().is_none());
    assert!(store.dm_marks(root, &[]).unwrap().is_none());
}

#[test]
fn reading_the_conversation_does_not_read_a_threads_replies() {
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let first = say(&store, OWNER, None);
    store.mark_read(standing, first.id).unwrap();
    let new = say(&store, "flywheel", Some(first.id));
    let later = say(&store, "flywheel", Some(standing));
    // Reading the conversation's top-level messages up to `later`.
    store.mark_read(standing, later.id).unwrap();
    let posts = store.topic(standing).unwrap().replies;
    let marks = store.dm_marks(standing, &posts).unwrap().unwrap();
    let mark = store.read_of(standing).unwrap().unwrap().0;
    assert_eq!(marks.seen_for(later.id, mark), later.id);
    // The thread kept the mark it had when the conversation's moved, so its reply is unread.
    assert_eq!(marks.seen_for(new.id, mark), first.id);
    store.mark_read(first.id, new.id).unwrap();
    let marks = store.dm_marks(standing, &posts).unwrap().unwrap();
    assert_eq!(marks.seen_for(new.id, mark), new.id);
}

#[test]
fn a_post_is_stale_only_against_where_it_lands() {
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let first = say(&store, OWNER, None);
    let top = say(&store, "flywheel", Some(standing));
    let reply = say(&store, OWNER, Some(first.id));
    let seen_new = |reply_to: i64, seen: i64| {
        store.write_post_seen(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(reply_to),
                body: "answer".to_string(),
            },
            &[],
            (None, None),
            None,
            Some(seen),
            &[],
        )
    };
    // The owner's thread reply is newer than `top`, but not where a
    // top-level message lands.
    seen_new(standing, top.id).unwrap();
    // In the thread, the owner's reply is new.
    assert!(matches!(
        seen_new(first.id, first.id),
        Err(StoreError::Stale { newest, .. }) if newest == reply.id
    ));
    seen_new(first.id, reply.id).unwrap();
}

#[test]
fn placing_a_thread_splits_it_out_of_the_conversation() {
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let first = say(&store, OWNER, None);
    let reply = say(&store, "flywheel", Some(first.id));
    let other = say(&store, OWNER, None);
    store.place_topic(reply.id, None, OWNER).unwrap();

    let moved = store.topic(reply.id).unwrap();
    assert_eq!(moved.root.id, first.id);
    assert_eq!(moved.root.topic, None);
    assert_eq!(moved.subscribers, store.subscribers(standing).unwrap());
    let bodies: Vec<&str> = moved
        .replies
        .iter()
        .map(|post| post.body.as_str())
        .collect();
    assert_eq!(moved.replies[0].id, reply.id);
    assert!(
        bodies.contains(&"Split out of the Direct conversation by The owner"),
        "{bodies:?}"
    );
    assert_eq!(ids(&store.topic(standing).unwrap().replies), vec![other.id]);
}
