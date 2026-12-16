use super::*;
use crate::store::testing::store;

/// Writes `posts` rows of the shapes before t-695: the old kinds, a
/// `headline` column apart from the body, and `closed` posts. The new
/// table's checks would refuse them, so they are written with checks off.
fn old_rows(store: &Store) {
    store
        .conn
        .execute_batch(
            "ALTER TABLE posts ADD COLUMN headline TEXT;
             PRAGMA ignore_check_constraints = ON;
             INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body, headline)
             VALUES
               (1, 5, 'surveyor', 'switchyard', 'note', NULL, NULL, 'Which tier?', 'Tier'),
               (2, 6, 'switchyard', 'all', 'reply', 1, 1, 'Gold', NULL),
               (3, 7, 'surveyor', 'all', 'closed', 2, 1, 'Settled', NULL),
               (4, 8, 'owner', 'all', 'action', NULL, NULL, 'Paused launching', NULL),
               (5, 9, 'flywheel', 'all', 'report', NULL, NULL, 'Stopped t-1\nby admin', 'Stopped t-1'),
               (6, 10, 'surveyor', 'design', 'note', NULL, NULL, 'A mock?', NULL),
               (7, 11, 'design', 'all', 'closed', 6, 6, 'Done', NULL),
               (8, 12, 'owner', 'all', 'event', 7, 6, 'The owner reopened this thread', NULL),
               (9, 13, 'yardd', 'owner', 'alert', NULL, NULL, 'Main is red zebrafish', NULL),
               (10, 14, 'yardd', 'all', 'closed', 9, 9, 'Gone vanishedword', NULL);
             INSERT INTO topic_roots (root) VALUES (9);
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();
}

fn migrate(store: &Store) {
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612161300_post_kinds")
        .unwrap();
    store
        .conn
        .execute_batch(&format!("BEGIN; {sql} COMMIT;"))
        .unwrap();
}

fn kind(store: &Store, id: i64) -> String {
    store
        .conn
        .query_row("SELECT kind FROM posts WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn the_migration_makes_old_kinds_posts_and_folds_each_headline_into_its_body() {
    let (store, _) = store();
    old_rows(&store);
    migrate(&store);
    for id in [1, 2, 4, 5, 6] {
        assert_eq!(kind(&store, id), "post", "post {id}");
    }
    // A headline given apart from the body is its first line now, unless it
    // was the first line already.
    assert_eq!(store.post(1).unwrap().body, "Tier\n\nWhich tier?");
    assert_eq!(store.post(1).unwrap().headline(), "Tier");
    assert_eq!(store.post(5).unwrap().body, "Stopped t-1\nby admin");
    let headline: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('posts') WHERE name = 'headline'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(headline, 0);
    // An old note in no thread is still a root a reader replies in; an old
    // press is a `post` that starts no thread.
    assert!(store.is_root(&store.post(1).unwrap()).unwrap());
    assert!(store.is_root(&store.post(6).unwrap()).unwrap());
    assert!(!store.is_root(&store.post(4).unwrap()).unwrap());
}

#[test]
fn old_closed_rows_stay_in_history_left_out_of_reads_and_their_threads_read_settled() {
    let (store, _) = store();
    old_rows(&store);
    migrate(&store);
    // The `closed` rows are kept, as history.
    assert_eq!(kind(&store, 3), "closed");
    assert_eq!(kind(&store, 7), "closed");
    assert_eq!(kind(&store, 10), "closed");
    // No read returns them.
    assert!(store.post(3).is_err());
    let ids: Vec<i64> = store
        .posts_since(Timestamp(0))
        .unwrap()
        .iter()
        .map(|post| post.id)
        .collect();
    assert!(!ids.contains(&3) && !ids.contains(&7), "{ids:?}");
    let replies: Vec<i64> = store
        .topic(1)
        .unwrap()
        .replies
        .iter()
        .map(|post| post.id)
        .collect();
    assert!(!replies.contains(&3), "{replies:?}");
    // A thread whose root is an alert, closed and not reopened, reads
    // settled, by `yardd`'s event at the time of the close; one reopened
    // since reads open, and a plain thread closed by someone reads open: no
    // cause resolved it.
    assert!(store.topic(1).unwrap().open);
    let settled = store.topic(9).unwrap();
    assert!(!settled.open);
    let by = settled.settled_by.unwrap();
    assert_eq!(
        (by.sender.as_str(), by.kind, by.at),
        ("yardd", PostKind::Event, Timestamp(14))
    );
    assert!(store.topic(6).unwrap().open);
}

#[test]
fn an_old_closed_post_is_not_found_by_search() {
    let (store, _) = store();
    old_rows(&store);
    migrate(&store);
    let found: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM search_text WHERE search_text MATCH 'vanishedword'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(found, 0);
    assert_eq!(kind(&store, 10), "closed");
}
