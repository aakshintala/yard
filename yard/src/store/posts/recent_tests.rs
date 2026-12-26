use super::super::*;
use super::PAGE;
use crate::store::testing::store;
use crate::store::{MIGRATIONS, YARDD};

const MIGRATION: &str = "202612261200_recent_keys";

fn post(store: &Store, sender: &str, to: &str, reply_to: Option<i64>) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.into(),
            addressee: reply_to.is_none().then(|| to.into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: "A post".into(),
        })
        .unwrap()
        .id
}

/// A turn message, written as `yardd`'s writers do.
fn turn(store: &Store, reply_to: Option<i64>) -> i64 {
    let id = post(store, OWNER, "flywheel", reply_to);
    let mut written = store.post(id).unwrap();
    written.id = 0;
    written.turn = true;
    written.sender = YARDD.into();
    run(
        store,
        &format!(
            "DELETE FROM post_recipients WHERE post = {id};
                         DELETE FROM posts WHERE id = {id};"
        ),
    );
    store.insert_post(written).unwrap().id
}

fn run(store: &Store, sql: &str) {
    store.conn.execute_batch(sql).unwrap();
}

/// The threads in order, after holding the kept rows to a recompute.
fn recent(store: &Store) -> Vec<(i64, i64)> {
    let difference: i64 = store
        .conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM (SELECT root, last_id FROM recent_keys
                       EXCEPT SELECT * FROM recent_keys_now))
                  + (SELECT COUNT(*) FROM (SELECT * FROM recent_keys_now
                       EXCEPT SELECT root, last_id FROM recent_keys))",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(difference, 0, "recent keys differ from a recompute");
    store.recent_threads(None, 100).unwrap()
}

#[test]
fn each_direct_message_is_a_row_and_a_reply_moves_its_own_up() {
    let (store, _) = store();
    let a = post(&store, OWNER, "flywheel", None);
    let b = post(&store, OWNER, "flywheel", None);
    assert_eq!(recent(&store), [(b, b), (a, a)]);
    let reply = post(&store, OWNER, "", Some(a));
    assert_eq!(recent(&store), [(a, reply), (b, b)]);
    assert_eq!(store.recent_threads(None, 1).unwrap(), [(a, reply)]);
    assert_eq!(store.recent_threads(Some(reply), 1).unwrap(), [(b, b)]);
    assert_eq!(store.recent_threads(Some(b), 1).unwrap(), []);
    // Reading it changes nothing.
    store.mark_read(a, reply).unwrap();
    assert_eq!(recent(&store), [(a, reply), (b, b)]);
}

#[test]
fn turn_messages_neither_list_nor_move_a_thread() {
    let (store, _) = store();
    let a = post(&store, OWNER, "flywheel", None);
    let b = post(&store, OWNER, "flywheel", None);
    turn(&store, Some(a));
    assert_eq!(recent(&store), [(b, b), (a, a)]);
    // A thread of turn messages alone is in no list, until a post that is
    // none joins it.
    run(&store, &format!("UPDATE posts SET turn = 1 WHERE id = {b}"));
    assert_eq!(recent(&store), [(a, a)]);
    turn(&store, Some(b));
    assert_eq!(recent(&store), [(a, a)]);
    let answer = post(&store, OWNER, "", Some(b));
    assert_eq!(recent(&store), [(b, answer), (a, a)]);
}

#[test]
fn a_reply_whose_turn_flag_changes_moves_its_thread() {
    let (store, _) = store();
    let a = post(&store, OWNER, "flywheel", None);
    let b = post(&store, OWNER, "flywheel", None);
    let reply = post(&store, OWNER, "", Some(a));
    run(
        &store,
        &format!("UPDATE posts SET turn = 1 WHERE id = {reply}"),
    );
    assert_eq!(recent(&store), [(b, b), (a, a)]);
    run(
        &store,
        &format!("UPDATE posts SET turn = 0 WHERE id = {reply}"),
    );
    assert_eq!(recent(&store), [(a, reply), (b, b)]);
}

#[test]
fn moves_deletions_subscriptions_and_notices_keep_the_rows() {
    let (store, _) = store();
    let a = post(&store, OWNER, "flywheel", None);
    let b = post(&store, OWNER, "flywheel", None);
    let reply = post(&store, OWNER, "", Some(a));
    run(
        &store,
        &format!("UPDATE posts SET topic = {b} WHERE id = {reply}"),
    );
    assert_eq!(recent(&store), [(b, reply), (a, a)]);
    run(
        &store,
        &format!(
            "DELETE FROM post_recipients WHERE post = {reply};
             DELETE FROM posts WHERE id = {reply};"
        ),
    );
    assert_eq!(recent(&store), [(b, b), (a, a)]);
    run(
        &store,
        &format!("DELETE FROM subscriptions WHERE topic = {b} AND name = 'owner'"),
    );
    assert_eq!(recent(&store), [(a, a)]);
    run(
        &store,
        &format!("INSERT INTO subscriptions (topic, name, since) VALUES ({b}, 'owner', 1)"),
    );
    assert_eq!(recent(&store), [(b, b), (a, a)]);
    // A `yardd` notice is listed only while it needs something.
    run(
        &store,
        &format!("UPDATE posts SET sender = '{YARDD}' WHERE id = {b}"),
    );
    assert_eq!(recent(&store), [(a, a)]);
    run(
        &store,
        &format!("UPDATE posts SET kind = 'alert' WHERE id = {b}"),
    );
    assert_eq!(recent(&store), [(b, b), (a, a)]);
    store.resolve_topic(b, YARDD, None).unwrap();
    assert_eq!(recent(&store), [(a, a)]);
}

#[test]
fn the_migration_backfills_the_rows_the_triggers_keep() {
    let (store, _) = store();
    let a = post(&store, OWNER, "flywheel", None);
    let b = post(&store, OWNER, "flywheel", None);
    let reply = post(&store, OWNER, "", Some(a));
    let kept = recent(&store);
    assert_eq!(kept, [(a, reply), (b, b)]);
    run(
        &store,
        &format!(
            "DROP TRIGGER recent_keys_insert; DROP TRIGGER recent_keys_update;
             DROP TRIGGER recent_keys_delete; DROP TRIGGER recent_keys_post;
             DROP TABLE recent_keys; DROP VIEW recent_keys_now;
             DELETE FROM migrations WHERE name = '{MIGRATION}';"
        ),
    );
    store.migrate_with(MIGRATIONS).unwrap();
    assert_eq!(recent(&store), kept);
}

#[test]
fn a_page_seeks_the_index_and_sorts_nothing() {
    let (store, _) = store();
    let plan: Vec<String> = store
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {PAGE}"))
        .unwrap()
        .query_map([100, 30], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(plan.len(), 1, "{plan:?}");
    assert!(plan[0].starts_with("SEARCH recent_keys USING"), "{plan:?}");
    assert!(plan[0].contains("recent_keys_last"), "{plan:?}");
}
