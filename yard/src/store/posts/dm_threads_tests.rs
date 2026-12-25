use super::*;
use crate::store::testing::store;

/// A post from `sender` answering `reply_to`, or with none a note from the
/// owner to `flywheel`: top-level in its standing topic, when it has one.
fn say(store: &Store, sender: &str, reply_to: Option<i64>) -> Post {
    let reply_to = reply_to.or(store.standing_topic("flywheel").unwrap());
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
fn a_read_closed_thread_stays_out_of_live_roots_after_an_event() {
    let (store, _) = store();
    let root = store.outside_standing(|| say(&store, OWNER, None));
    store.resolve_topic(root.id, YARDD, None).unwrap();
    let reply = say(&store, "flywheel", Some(root.id));
    let present = || {
        store
            .conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM live_roots WHERE root = ?1)",
                [root.id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    };
    assert!(present());
    store.mark_read(root.id, reply.id).unwrap();
    assert!(!present());
    store
        .topic_event(&root, None, "A later event".into())
        .unwrap();
    assert!(!present());
}

#[test]
fn moving_newest_direct_thread_updates_both_places_last_activity() {
    use crate::store::NewWork;
    use std::time::Duration;
    let (store, clock) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let channel = store
        .open_work(&NewWork {
            slug: "work".into(),
            name: "Work".into(),
            scope: "A channel".into(),
            keeper: None,
            by: OWNER.into(),
        })
        .unwrap();
    clock.advance(Duration::from_secs(1));
    let remaining = say(&store, "flywheel", Some(standing));
    clock.advance(Duration::from_secs(1));
    let moved = say(&store, OWNER, None);
    clock.advance(Duration::from_secs(1));
    let reply = say(&store, "flywheel", Some(moved.id));
    assert_eq!(store.direct_last("flywheel").unwrap(), Some(reply.at.0));
    store.place_topic(reply.id, Some("work"), OWNER).unwrap();
    assert_eq!(store.direct_last("flywheel").unwrap(), Some(remaining.at.0));
    assert_eq!(store.work_last(channel.id).unwrap(), Some(reply.at.0));
}

#[test]
fn placing_a_standing_root_in_general_is_refused() {
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let result = store.place_topic(standing, None, OWNER);
    assert!(
        result.is_err(),
        "placing a standing conversation must be refused: {result:?}"
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("this is flywheel's Direct conversation; place one of its messages instead")
    );
    assert!(store.topic(standing).unwrap().replies.is_empty());
    use crate::store::NewWork;
    store
        .open_work(&NewWork {
            slug: "work".into(),
            name: "Work".into(),
            scope: "A channel".into(),
            keeper: None,
            by: OWNER.into(),
        })
        .unwrap();
    let result = store.place_topic(standing, Some("work"), OWNER);
    assert!(result.is_err());
    assert!(store.work_of(standing).unwrap().is_none());
    assert!(store.topic(standing).unwrap().replies.is_empty());
}

#[test]
fn split_identity_survives_subscriber_changes_and_channel_placement() {
    use crate::store::NewWork;
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let message = say(&store, OWNER, None);
    let reply = say(&store, "flywheel", Some(message.id));
    say(&store, "surveyor", Some(reply.id));
    assert_eq!(store.topic(standing).unwrap().subscribers.len(), 3);
    store.place_topic(message.id, None, OWNER).unwrap();
    assert!(
        !store
            .topic(message.id)
            .unwrap()
            .replies
            .iter()
            .any(|p| p.body.contains("Placed in General"))
    );
    let before = store.topic(message.id).unwrap().replies.len();
    store.place_topic(message.id, None, OWNER).unwrap();
    assert_eq!(store.topic(message.id).unwrap().replies.len(), before);
    let addressed = store
        .new_post(&NewPost {
            sender: OWNER.into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(message.id),
            body: "addressed reply".into(),
        })
        .unwrap();
    assert_eq!(addressed.topic, Some(message.id));
    store
        .conn
        .execute(
            "DELETE FROM subscriptions WHERE topic = ?1 AND name = 'surveyor'",
            [message.id],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO subscriptions (topic, name, since) VALUES (?1, 'surveyor', 0)",
            [message.id],
        )
        .unwrap();
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT direct_role FROM topic_last WHERE root = ?1",
                [message.id],
                |r| r.get::<_, Option<String>>(0)
            )
            .unwrap()
            .as_deref(),
        Some("flywheel")
    );
    assert_eq!(
        store.split_direct_role(message.id).unwrap().as_deref(),
        Some("flywheel")
    );
    let last: Option<String> = store
        .conn
        .query_row(
            "SELECT direct_role FROM topic_last WHERE root = ?1",
            [message.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last.as_deref(), Some("flywheel"));
    store
        .open_work(&NewWork {
            slug: "work".into(),
            name: "Work".into(),
            scope: "A channel".into(),
            keeper: None,
            by: OWNER.into(),
        })
        .unwrap();
    store.place_topic(message.id, Some("work"), OWNER).unwrap();
    assert_eq!(store.split_direct_role(message.id).unwrap(), None);
    let last: Option<String> = store
        .conn
        .query_row(
            "SELECT direct_role FROM topic_last WHERE root = ?1",
            [message.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last, None);
    store.place_topic(message.id, None, OWNER).unwrap();
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT direct_role FROM topic_last WHERE root = ?1",
                [message.id],
                |r| r.get::<_, Option<String>>(0)
            )
            .unwrap()
            .as_deref(),
        Some("flywheel")
    );
    assert_eq!(
        store.split_direct_role(message.id).unwrap().as_deref(),
        Some("flywheel")
    );
}

#[test]
fn migration_backfills_old_direct_splits() {
    let (store, _) = store();
    let standing = store.open_standing_topic("flywheel").unwrap();
    let message = say(&store, "flywheel", Some(standing));
    say(&store, "surveyor", Some(message.id));
    store.place_topic(message.id, None, OWNER).unwrap();
    let old_message = say(&store, OWNER, None);
    store
        .conn
        .execute(
            "UPDATE posts SET reply_to = NULL WHERE id = ?1",
            [old_message.id],
        )
        .unwrap();
    store.place_topic(old_message.id, None, OWNER).unwrap();
    store.conn.execute_batch("DROP TRIGGER direct_split_last; DROP TRIGGER direct_split_made; DROP TABLE direct_splits;").unwrap();
    store
        .conn
        .execute(
            "UPDATE topic_last SET direct_role = NULL WHERE root = ?1",
            [message.id],
        )
        .unwrap();
    store
        .conn
        .execute_batch(include_str!("../migrations/202612221330_direct_splits.sql"))
        .unwrap();
    assert_eq!(
        store.split_direct_role(message.id).unwrap().as_deref(),
        Some("flywheel")
    );
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT direct_role FROM topic_last WHERE root = ?1",
                [message.id],
                |r| r.get::<_, Option<String>>(0)
            )
            .unwrap()
            .as_deref(),
        Some("flywheel")
    );
    assert_eq!(
        store.split_direct_role(old_message.id).unwrap().as_deref(),
        Some("flywheel")
    );
    assert_eq!(store.general_last(&[]).unwrap(), None);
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
