use super::*;
use crate::store::testing::store;
use crate::store::{Subject, SubjectKind};

const ROLE: &str = "flywheel";

fn say(store: &Store, sender: &str, reply_to: i64) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(reply_to),
            body: "Which way?".to_string(),
        })
        .unwrap()
        .id
}

fn root_of(store: &Store, id: i64) -> i64 {
    store.topic_root(id).unwrap().id
}

/// A run on the thread of `root` that has been shown everything written so
/// far.
fn running(store: &Store, role: &str, root: i64) -> i64 {
    let subject = Subject::of(SubjectKind::Topic, Some(root));
    let id = store
        .insert_activation(role, subject, None, true, YARDD, None, None)
        .unwrap();
    for set in [
        "UPDATE activations SET state = 'running', key = 'k', started_at = 1 WHERE id = ?1",
        "UPDATE sessions SET shown_seq = (SELECT MAX(seq) FROM writes)
         WHERE id = (SELECT session_id FROM activations WHERE id = ?1)",
    ] {
        store.conn.execute(set, [id]).unwrap();
    }
    id
}

#[test]
fn a_running_activations_late_reply_lands_in_the_thread_it_answers() {
    let (mut store, _) = store();
    let old = moved_conversation(&store, ROLE);
    let first = say(&store, OWNER, old);
    let asked = say(&store, OWNER, old);
    let run = running(&store, ROLE, asked);
    store = store.with_activation(run, ROLE);
    let reply = |to: i64, seen: Option<i64>| {
        let new = NewPost {
            sender: ROLE.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(to),
            body: "Done".to_string(),
        };
        store
            .write_post_seen(&new, &[], (None, None), None, seen, &[])
            .unwrap()
    };
    // To the old root, to a message, and with the `--seen` of its brief.
    for (to, seen, lands) in [
        (old, None, asked),
        (first, None, first),
        (old, Some(asked), asked),
        (first, Some(asked), first),
    ] {
        let post = reply(to, seen);
        assert_eq!(root_of(&store, post.id), lands, "{to} {seen:?}");
        assert_eq!(post.addressee, OWNER);
    }
    assert!(store.topic(old).unwrap().replies.is_empty());
}

#[test]
fn the_owners_post_to_the_old_conversation_opens_a_thread() {
    let (store, _) = store();
    let old = moved_conversation(&store, ROLE);
    let before = say(&store, OWNER, old);
    let post = store.post(say(&store, OWNER, old)).unwrap();
    assert_eq!((post.topic, post.reply_to), (None, None));
    assert_eq!(post.addressee, ROLE);
    assert_eq!(
        store.split_direct_role(post.id).unwrap().as_deref(),
        Some(ROLE)
    );
    // A role with no run writes to the owner's newest thread.
    let from_role = say(&store, ROLE, old);
    assert_eq!(root_of(&store, from_role), post.id);
    assert_eq!(root_of(&store, say(&store, OWNER, before)), before);
}
