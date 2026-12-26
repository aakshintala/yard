use super::*;
use crate::store::legacy_standing_topic;
use crate::store::standing_migration::thread_tops;
use crate::store::testing::store;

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

/// A post of `kind` as an older yard left it in the conversation; no command
/// writes a question there any more.
fn write(store: &Store, sender: &str, kind: &str, reply_to: i64) -> i64 {
    let id = say(store, sender, reply_to);
    store
        .conn
        .execute(
            "UPDATE posts SET kind = ?2 WHERE id = ?1",
            params![id, kind],
        )
        .unwrap();
    id
}

/// The posts unread for the owner in the thread or old conversation of root
/// `root`, and its marked threads. In the old layout a top-level message is
/// read with the conversation, and a reply with its message's row if it has
/// one.
fn unread_in(store: &Store, root: i64) -> BTreeSet<i64> {
    let topic = store.topic(root).unwrap();
    let old = store.migration_standing_role(root).unwrap().is_some();
    let tops = if old {
        thread_tops(root, &topic.replies)
    } else {
        Default::default()
    };
    let top = |id: i64| tops.get(&id).copied().unwrap_or(id);
    let row = store.read_of(root).unwrap().map_or(0, |(post, _)| post);
    let settled = topic.settled_by.as_ref().map_or(0, |post| post.id);
    let seen = |id: i64| match store.read_of(top(id)).unwrap() {
        Some((post, _)) if tops.contains_key(&id) => post,
        _ => row,
    };
    let marked = std::iter::once(root)
        .chain(
            topic
                .replies
                .iter()
                .filter(|_| old)
                .map(|post| top(post.id)),
        )
        .flat_map(|id| store.unread_marks_in(id).unwrap().into_keys());
    std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter(|post| post.sender != YARDD && tells(post))
        .filter(|post| post.id > seen(post.id).max(settled))
        .map(|post| post.id)
        .chain(marked)
        .collect()
}

fn unread(store: &Store) -> BTreeSet<i64> {
    let roots: Vec<i64> = store
        .conn
        .prepare("SELECT id FROM posts WHERE topic IS NULL")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    roots
        .into_iter()
        .filter(|root| store.is_root(&store.post(*root).unwrap()).unwrap())
        .flat_map(|root| unread_in(store, root))
        .collect()
}

/// Message `top`, with no reply, as a split left it: a root of its own.
fn split_before(store: &Store, old: i64, top: i64) {
    store
        .conn
        .execute_batch(&format!(
            "UPDATE posts SET topic = NULL WHERE id = {top};
             INSERT INTO topic_roots (root) VALUES ({top});
             INSERT INTO subscriptions (topic, name, since)
                 SELECT {top}, name, since FROM subscriptions WHERE topic = {old};
             INSERT INTO direct_splits (root, role) VALUES ({top}, '{ROLE}');"
        ))
        .unwrap();
}

fn count(store: &Store, table: &str) -> i64 {
    store
        .conn
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn root_of(store: &Store, id: i64) -> i64 {
    store.topic_root(id).unwrap().id
}

fn running(store: &Store, role: &str, root: i64) -> i64 {
    let id = queued(store, role, root);
    store
        .conn
        .execute(
            "UPDATE activations SET state = 'running', key = 'k', started_at = 1 WHERE id = ?1",
            [id],
        )
        .unwrap();
    id
}

fn queued(store: &Store, role: &str, root: i64) -> i64 {
    let subject = Subject::of(SubjectKind::Topic, Some(root));
    store
        .insert_activation(role, subject, None, true, YARDD, None, None)
        .unwrap()
}

/// What the session of `run` was shown: everything written so far.
fn show(store: &Store, run: i64) {
    store
        .conn
        .execute(
            "UPDATE sessions SET shown_seq = (SELECT MAX(seq) FROM writes)
             WHERE id = (SELECT session_id FROM activations WHERE id = ?1)",
            [run],
        )
        .unwrap();
}

/// Activation `run`'s subject, state and session kind.
fn run_of(store: &Store, run: i64) -> (String, String) {
    let row = store.activation(run).unwrap();
    let session = store.role_session(row.session_id.unwrap()).unwrap();
    (row.subject, session.kind)
}

#[test]
fn every_message_becomes_a_thread_with_its_replies_and_read_state_as_they_were() {
    let (store, _) = store();
    let old = legacy_standing_topic(&store, ROLE);
    // A read message with a read and an unread reply.
    let first = say(&store, OWNER, old);
    let reply = say(&store, ROLE, first);
    store.mark_read(old, reply).unwrap();
    store.mark_read(first, reply).unwrap();
    let deeper = say(&store, ROLE, reply);
    // One with no reply, read with the conversation; and one marked unread.
    let alone = say(&store, ROLE, old);
    let marked = say(&store, ROLE, old);
    store.mark_read(old, marked).unwrap();
    store.mark_unread(marked).unwrap();
    // An open question, not read, and one split out before.
    let question = write(&store, ROLE, "question", old);
    let gone = say(&store, OWNER, old);
    split_before(&store, old, gone);
    let last = say(&store, ROLE, old);
    let settled = write(&store, ROLE, "question", old);
    write(&store, OWNER, "answer", settled);

    let before = unread(&store);
    assert_eq!(
        before,
        BTreeSet::from([deeper, marked, question, last, settled])
    );
    let tables = ["posts", "activations", "sends", "writes", "events", "audit"];
    let counts = tables.map(|table| count(&store, table));
    store.move_direct_threads().unwrap();

    assert_eq!(tables.map(|table| count(&store, table)), counts);
    assert_eq!(unread(&store), before);
    assert!(store.topic(old).unwrap().replies.is_empty());
    for top in [first, alone, marked, question, gone, last, settled] {
        let topic = store.topic(top).unwrap();
        assert_eq!((topic.root.id, topic.root.reply_to), (top, None));
        assert_eq!(store.split_direct_role(top).unwrap().as_deref(), Some(ROLE));
        assert!(topic.subscribers.contains(&ROLE.to_string()));
        assert!(topic.subscribers.contains(&OWNER.to_string()));
    }
    let replies = store.topic(first).unwrap().replies;
    assert_eq!(
        replies.iter().map(|post| post.id).collect::<Vec<_>>(),
        [reply, deeper]
    );
    assert!(store.topic(question).unwrap().open);
    assert!(!store.topic(settled).unwrap().open);
    let marks = store.unread_marks_in(marked).unwrap();
    assert_eq!(marks.into_keys().collect::<Vec<_>>(), [marked]);

    // The old root is in no list, and still names the role.
    assert_eq!(store.migration_standing_role(old).unwrap(), None);
    assert_eq!(store.moved_role(old).unwrap().as_deref(), Some(ROLE));
    assert!(store.had_conversation(ROLE).unwrap());
    let page = store.direct_page(ROLE, None, 50).unwrap();
    assert_eq!(page, [settled, last, gone, question, marked, alone, first]);

    // Again, it changes nothing.
    store.move_direct_threads().unwrap();
    assert_eq!(unread(&store), before);
}

#[test]
fn a_message_the_owner_never_read_stays_unread_when_its_replies_were_read() {
    let (store, _) = store();
    let old = legacy_standing_topic(&store, ROLE);
    let top = say(&store, ROLE, old);
    let reply = say(&store, ROLE, top);
    store.mark_read(top, reply).unwrap();
    // And the reverse: a message read, its reply not.
    let read = say(&store, ROLE, old);
    let later = say(&store, ROLE, read);
    store
        .conn
        .execute(
            "INSERT INTO reads (topic, post, at) VALUES (?1, 0, 0)",
            [read],
        )
        .unwrap();
    store.mark_read(old, top - 1).unwrap();
    let before = unread(&store);
    assert_eq!(before, BTreeSet::from([top, read, later]));
    store.move_direct_threads().unwrap();
    assert_eq!(unread(&store), before);

    let (store, _) = self::store();
    let old = legacy_standing_topic(&store, ROLE);
    let read = say(&store, ROLE, old);
    let later = say(&store, ROLE, read);
    // Reading the conversation first left each thread a row at its old mark.
    store
        .conn
        .execute(
            "INSERT INTO reads (topic, post, at) VALUES (?1, 0, 0)",
            [read],
        )
        .unwrap();
    store.mark_read(old, later).unwrap();
    assert_eq!(unread(&store), BTreeSet::from([later]));
    store.move_direct_threads().unwrap();
    assert_eq!(unread(&store), BTreeSet::from([later]));
}

#[test]
fn a_reaction_seen_with_the_thread_stays_read() {
    let (store, clock) = store();
    let old = legacy_standing_topic(&store, ROLE);
    let top = say(&store, OWNER, old);
    let reply = say(&store, ROLE, top);
    store.mark_read(old, reply).unwrap();
    clock.advance(std::time::Duration::from_secs(60));
    store.react(top, ROLE, "+1").unwrap();
    clock.advance(std::time::Duration::from_secs(60));
    store.mark_read(top, reply).unwrap();
    let looked = store.read_of(top).unwrap().unwrap().1;
    store.move_direct_threads().unwrap();
    assert_eq!(store.read_of(top).unwrap().unwrap().1, looked);
    assert!(store.reacted_to_owner_at(top).unwrap().unwrap() < looked);
}

#[test]
fn a_running_activations_late_reply_lands_in_the_thread_it_answers() {
    let (mut store, _) = store();
    let old = legacy_standing_topic(&store, ROLE);
    let first = say(&store, OWNER, old);
    let asked = say(&store, OWNER, old);
    let run = running(&store, ROLE, old);
    show(&store, run);
    store.make_dm_session(store.activation(run).unwrap().session_id.unwrap());
    // Written while it ran: it goes again for this one.
    let waiting = say(&store, OWNER, old);
    store
        .conn
        .execute("UPDATE activations SET again = 1 WHERE id = ?1", [run])
        .unwrap();
    store.move_direct_threads().unwrap();

    assert_eq!(run_of(&store, run), (format!("topic:{asked}"), "dm".into()));
    let owed: Vec<(i64, String)> = store
        .conn
        .prepare("SELECT id, subject_id FROM activations WHERE state = 'queued'")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(owed.len(), 1);
    assert_eq!(owed[0].1, waiting.to_string());
    assert_eq!(run_of(&store, owed[0].0).1, "topic");
    let again: bool = store
        .conn
        .query_row("SELECT again FROM activations WHERE id = ?1", [run], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!again);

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
fn a_queued_run_moves_to_the_thread_that_waits_and_an_idle_conversation_starts_none() {
    let (store, _) = store();
    let old = legacy_standing_topic(&store, ROLE);
    let done = say(&store, OWNER, old);
    say(&store, ROLE, done);
    let one = say(&store, OWNER, old);
    let two = say(&store, OWNER, old);
    let run = queued(&store, ROLE, old);
    let idle = legacy_standing_topic(&store, "surveyor");
    let quiet = say(&store, OWNER, idle);
    store.move_direct_threads().unwrap();

    assert_eq!(
        run_of(&store, run),
        (format!("topic:{one}"), "topic".into())
    );
    let subjects: Vec<String> = store
        .conn
        .prepare("SELECT subject_id FROM activations ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(subjects, [one.to_string(), two.to_string()]);

    // A reply to an old message starts a session of its own; the old one
    // stays readable.
    let next = queued(&store, "surveyor", quiet);
    assert_eq!(run_of(&store, next).1, "topic");
}

#[test]
fn the_owners_post_to_the_old_conversation_opens_a_thread() {
    let (store, _) = store();
    let old = legacy_standing_topic(&store, ROLE);
    let before = say(&store, OWNER, old);
    store.move_direct_threads().unwrap();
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

#[test]
fn a_thread_direct_by_its_members_is_recorded_so_it_stays_direct() {
    let (store, _) = store();
    let new = |to: &str| NewPost {
        sender: OWNER.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Hello".to_string(),
    };
    let root = store
        .outside_standing(|| store.new_post(&new(ROLE)))
        .unwrap()
        .id;
    let triaged = store
        .outside_standing(|| store.new_post_tagged(&new(ROLE), &["surveyor".to_string()]))
        .unwrap()
        .id;
    let ticket = crate::store::testing::ticket(&store, "one", &[]).id;
    let others = [
        NewPost {
            kind: PostKind::Decision,
            ..new(ROLE)
        },
        NewPost {
            ticket: Some(ticket),
            ..new(ROLE)
        },
    ]
    .map(|new| store.outside_standing(|| store.new_post(&new)).unwrap().id);
    store.move_direct_threads().unwrap();
    for root in [root, others[0], others[1]] {
        assert_eq!(
            store.split_direct_role(root).unwrap().as_deref(),
            Some(ROLE),
            "{root}"
        );
    }
    assert_eq!(store.split_direct_role(triaged).unwrap(), None);
}
