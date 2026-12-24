//! The mark that keeps a thread unread (console-api.md, Unread; t-1577): what
//! a view clears, and what the migration that adds it leaves.

use std::sync::Arc;

use rusqlite::Connection;

use super::testing::store;
use super::{MIGRATIONS, NewPost, PostKind, Store};
use crate::ports::clock::fake::FakeClock;
use crate::types::Timestamp;

const MIGRATION: &str = "202612232301_unread_marks";

fn post(store: &Store) -> i64 {
    let new = NewPost {
        sender: "flywheel".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "An update".to_string(),
    };
    store.new_post(&new).unwrap().id
}

fn mark_of(store: &Store, root: i64) -> Option<i64> {
    store.unread_marks_in(root).unwrap().get(&root).copied()
}

#[test]
fn a_view_clears_a_mark_no_newer_than_what_it_saw() {
    let (store, _) = store();
    let root = post(&store);
    store.mark_read(root, root).unwrap();
    assert_eq!(store.last_unread_mark().unwrap(), 0);
    store.mark_unread(root, None).unwrap();
    let first = mark_of(&store, root).unwrap();
    assert_eq!(store.last_unread_mark().unwrap(), first);
    // A repeat changes nothing.
    store.mark_unread(root, None).unwrap();
    assert_eq!(mark_of(&store, root), Some(first));
    // Reading on screen, and an opening from before the mark.
    store.see(root, root, Some(0)).unwrap();
    store.see(root, root, Some(first - 1)).unwrap();
    assert_eq!(mark_of(&store, root), Some(first));
    store.see(root, root, Some(first)).unwrap();
    assert_eq!(mark_of(&store, root), None);
    // A view that says nothing, as an older app's, clears as an opening does.
    store.mark_unread(root, None).unwrap();
    assert!(mark_of(&store, root).unwrap() > first);
    store.see(root, root, None).unwrap();
    assert_eq!(mark_of(&store, root), None);
}

#[test]
fn a_thread_with_no_row_gets_one_and_the_seen_post_only_moves_forward() {
    let (store, _) = store();
    let root = post(&store);
    store.mark_unread(root, None).unwrap();
    assert_eq!(store.read_of(root).unwrap(), Some((0, 0)));
    store.see(root, root, Some(0)).unwrap();
    assert_eq!(store.read_of(root).unwrap().unwrap().0, root);
    store.see(root, 0, None).unwrap();
    assert_eq!(store.read_of(root).unwrap().unwrap().0, root);
}

#[test]
fn the_migration_leaves_every_row_unmarked_with_its_seen_post() {
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::bare(Connection::open_in_memory().unwrap(), clock).unwrap();
    let before: Vec<_> = MIGRATIONS
        .iter()
        .copied()
        .filter(|(name, _)| *name < MIGRATION)
        .collect();
    store.migrate_with(&before).unwrap();
    store
        .conn
        .execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO reads (topic, post, at) VALUES (1, 4, 10), (2, 0, 20);
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();
    store.migrate_with(MIGRATIONS).unwrap();
    let rows: Vec<(i64, i64, i64, Option<i64>)> = store
        .conn
        .prepare("SELECT topic, post, at, marked FROM reads ORDER BY topic")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows, [(1, 4, 10, None), (2, 0, 20, None)]);
    assert_eq!(store.last_unread_mark().unwrap(), 0);
}
