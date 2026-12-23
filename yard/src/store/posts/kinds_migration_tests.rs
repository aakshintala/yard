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

/// Applies `post_kinds` and the migration that mends it for parks (t-942),
/// as a store at the build before both meets them.
fn migrate(store: &Store) {
    let run = |sql: &str| {
        store
            .conn
            .execute_batch(&format!("BEGIN; {sql} COMMIT;"))
            .unwrap();
    };
    let shipped = |migration: &str| {
        let (_, sql) = crate::store::MIGRATIONS
            .iter()
            .find(|(name, _)| *name == migration)
            .unwrap();
        run(sql);
    };
    // These name `turn`, which the historical table rebuild does not have.
    run("DROP VIEW topic_page_facts; DROP TRIGGER topic_last_made;
         DROP VIEW console_live_candidates; DROP TRIGGER live_root_reacted;
         DROP TRIGGER live_root_subscribed; DROP TRIGGER live_root_read_insert;
         DROP TRIGGER live_root_read_update;");
    for migration in ["202612161300_post_kinds", "202612171200_closed_parks"] {
        shipped(migration);
    }
    // The historical table rebuild predates revisions and `--fyi`. Restore the
    // columns current Store readers need, without rerunning unrelated migrations.
    store.conn.execute_batch("ALTER TABLE posts ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1);").unwrap();
    shipped("202612231801_turn_messages");
    run("ALTER TABLE posts ADD COLUMN fyi TEXT NOT NULL DEFAULT '[]';");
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

#[test]
fn a_park_closed_before_the_migration_is_not_open_after_it() {
    let (store, _) = store();
    store
        .conn
        .execute_batch(
            "ALTER TABLE posts ADD COLUMN headline TEXT;
             PRAGMA ignore_check_constraints = ON;
             INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body)
             VALUES (1, 5, 'yardd', 'all', 'park', NULL, NULL, 'Parked'),
                    (2, 6, 'yardd', 'all', 'closed', 1, 1, 'Unparked');
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();
    migrate(&store);
    assert!(
        !store.topic(1).unwrap().open,
        "a closed park reads open again"
    );
}

/// The open park topics as reads before `post_kinds` decided them: a
/// `closed` row not reopened since closed the thread.
fn open_parks_before(store: &Store) -> Vec<i64> {
    store
        .conn
        .prepare(
            "SELECT r.id FROM posts r
             WHERE r.kind = 'park'
               AND NOT EXISTS (
                   SELECT 1 FROM posts c
                   WHERE c.topic = r.id
                     AND (c.kind = 'closed' OR (c.kind = 'answer' AND NOT EXISTS
                          (SELECT 1 FROM posts q WHERE q.id = c.reply_to
                             AND q.kind = 'question' AND q.topic IS NOT NULL)))
                     AND NOT EXISTS (
                         SELECT 1 FROM posts o
                         WHERE o.topic = c.topic AND o.kind = 'event'
                           AND o.reply_to = c.id AND o.id > c.id
                           AND (o.body IN ('The owner reopened this thread',
                                           'The owner unarchived this thread')
                                OR o.body LIKE '% reopened this thread: %')))
             ORDER BY r.id",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The migration check of t-942: the parks open after the migration are
/// the parks open before it, whatever closes and reopens their threads had.
#[test]
fn the_open_parks_are_the_same_across_the_migration() {
    let (store, _) = store();
    let mut topics = Vec::new();
    for title in ["Closed", "Reopened", "Open", "Closed again"] {
        let id = crate::store::testing::ticket(&store, title, &[]).id;
        let payload =
            serde_json::json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        topics.push(store.open_park(id).unwrap().unwrap().id);
    }
    let [closed, reopened, open, again] = topics[..] else {
        unreachable!()
    };
    let close = |id: i64, topic: i64| {
        format!(
            "INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body)
             VALUES ({id}, {id}, 'yardd', 'all', 'closed', {topic}, {topic}, 'Unparked');"
        )
    };
    let reopen = |id: i64, topic: i64, closed: i64| {
        format!(
            "INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body)
             VALUES ({id}, {id}, 'owner', 'all', 'event', {closed}, {topic},
                     'The owner reopened this thread');"
        )
    };
    store
        .conn
        .execute_batch(&format!(
            "ALTER TABLE posts ADD COLUMN headline TEXT;
             PRAGMA ignore_check_constraints = ON;
             {} {} {} {} {} {}
             PRAGMA ignore_check_constraints = OFF;",
            close(1001, closed),
            close(1002, reopened),
            reopen(1003, reopened, 1002),
            close(1004, again),
            reopen(1005, again, 1004),
            close(1006, again),
        ))
        .unwrap();
    let before = open_parks_before(&store);
    assert_eq!(before, vec![reopened, open]);
    migrate(&store);
    let after: Vec<i64> = store
        .parks()
        .unwrap()
        .iter()
        .map(|park| park.topic)
        .collect();
    assert_eq!(after, before, "the open parks changed across the migration");
    let settled = store.topic(again).unwrap().settled_by.unwrap();
    assert_eq!(settled.at, Timestamp(1006), "settled at its last close");
}

/// The statements of `no_permissions` that convert old permission posts: the
/// rest drops tables and columns a store at head no longer has.
fn permission_conversion() -> String {
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612201301_no_permissions")
        .unwrap();
    let start = sql.find("INSERT OR IGNORE INTO topic_roots").unwrap();
    format!("BEGIN; {} COMMIT;", &sql[start..])
}

#[test]
fn an_old_permission_post_becomes_a_readable_root_that_keeps_its_replies_and_stays_resolved() {
    let (store, _) = store();
    store
        .conn
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body, detail)
             VALUES
               (1, 5, 'yardd', 'owner', 'permission', NULL, NULL, 'Allow Bash?', NULL),
               (2, 6, 'owner', 'yardd', 'post', 1, 1, 'Later', NULL),
               (3, 7, 'yardd', 'all', 'event', 1, 1, 'Not answered', 'card resolved');
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();
    store.conn.execute_batch(&permission_conversion()).unwrap();
    assert_eq!(kind(&store, 1), "post");
    assert!(store.is_root(&store.post(1).unwrap()).unwrap());
    let topic = store.topic(1).unwrap();
    assert_eq!(topic.root.body, "Allow Bash?");
    let replies: Vec<i64> = topic.replies.iter().map(|post| post.id).collect();
    assert_eq!(replies, vec![2, 3]);
    assert!(topic.resolved && !topic.open);
    assert!(topic.needs("owner").is_none(), "not in Needs you");
}
