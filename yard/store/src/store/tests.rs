use std::sync::Arc;

use super::*;
use crate::values::clock::SystemClock;

#[test]
fn open_uses_wal_and_reopening_keeps_the_data() {
    let path = crate::store::testing::temp_path("store-test.db");
    let _ = std::fs::remove_file(&path);
    {
        let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let mode: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        store.new_ticket(&testing::new_ticket("kept", &[])).unwrap();
    }
    let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    assert_eq!(store.list_tickets().unwrap().len(), 1);
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

/// `yardd` holds a connection for each pass, wait and slot take under way,
/// so what one keeps of the pages it has read is bounded (t-3302).
#[test]
fn a_connection_that_has_read_a_lot_keeps_under_1_mib_of_pages() {
    let path = crate::store::testing::temp_path("store-page-cache.db");
    let _ = std::fs::remove_file(&path);
    let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TABLE filler (body BLOB);
             WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 1000)
             INSERT INTO filler SELECT zeroblob(4000) FROM n;",
        )
        .unwrap();
    let read: i64 = store
        .conn
        .query_row("SELECT sum(length(body)) FROM filler", [], |row| row.get(0))
        .unwrap();
    assert_eq!(read, 4_000_000);
    let (mut held, mut high) = (0, 0);
    // SAFETY: the handle is this open connection's, used on its own thread,
    // and both out-pointers are to live integers.
    let code = unsafe {
        rusqlite::ffi::sqlite3_db_status(
            store.conn.handle(),
            rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED,
            &raw mut held,
            &raw mut high,
            0,
        )
    };
    assert_eq!(code, rusqlite::ffi::SQLITE_OK);
    assert!(held < 1024 * 1024, "{held} bytes of pages kept");
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[test]
fn opening_a_migrated_store_takes_no_write_lock() {
    let path = crate::store::testing::temp_path("store-busy.db");
    let _ = std::fs::remove_file(&path);
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    // Another connection holds the write lock for the whole open.
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();

    let begun = std::time::Instant::now();
    let opened = Store::open(&path, Arc::new(SystemClock));
    assert!(opened.is_ok(), "{:?}", opened.err());
    assert!(begun.elapsed() < Duration::from_secs(1));

    writer.execute_batch("ROLLBACK").unwrap();
    drop((opened, writer));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

pub(super) fn names(store: &Store) -> Vec<String> {
    recorded(&store.conn)
}

/// The names `conn`'s `migrations` table records, in name order.
pub(super) fn recorded(conn: &Connection) -> Vec<String> {
    let mut statement = conn
        .prepare("SELECT name FROM migrations ORDER BY name")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

pub(super) fn known() -> Vec<String> {
    MIGRATIONS
        .iter()
        .map(|(name, _)| name.to_string())
        .collect()
}

#[test]
fn push_credential_migration_preserves_existing_registrations_with_foreign_keys_on() {
    let (store, _) = testing::store();
    let conn = &store.conn;
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; ALTER TABLE push_subscriptions DROP COLUMN credential;",
    )
    .unwrap();
    conn.execute_batch("INSERT INTO push_subscriptions (endpoint, p256dh, auth, label, bound_to, added_at) VALUES ('a', 'k', 'a', 'phone', 'origin', 1), ('b', 'k', 'a', 'laptop', 'origin', 2);").unwrap();
    conn.execute_batch(include_str!(
        "testdata/squashed/202612281400_push_credential.sql"
    ))
    .unwrap();
    let rows: Vec<(String, Option<i64>)> = conn
        .prepare("SELECT endpoint, credential FROM push_subscriptions ORDER BY endpoint")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows, vec![("a".into(), None), ("b".into(), None)]);
    let enabled: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(enabled, 1);
}

#[test]
fn ticket_label_choices_are_backfilled_from_existing_repos_and_closed_tickets() {
    let (store, _) = testing::store();
    let conn = &store.conn;
    conn.execute_batch("DROP TRIGGER repo_ticket_labels_insert; DROP TRIGGER repo_ticket_labels_delete; DROP TRIGGER repo_ticket_labels_update; DROP TABLE repo_ticket_labels; DROP INDEX owner_ticket_edits_at;").unwrap();
    conn.execute_batch(
        r#"INSERT INTO tickets (repo, title, body, state, kind, internal, created_at, labels)
           VALUES ('o/r', 'one', '', 'open', 'task', 1, 1, '["blue","amber"]'),
                  ('o/r', 'two', '', 'closed', 'task', 1, 2, '["blue","closed-only"]'),
                  ('o/other', 'three', '', 'open', 'task', 1, 3, '["foreign","blue"]');"#,
    )
    .unwrap();
    conn.execute_batch(include_str!(
        "testdata/squashed/202612292013_ticket_edit_reads.sql"
    ))
    .unwrap();
    let rows: Vec<(String, String, i64)> = conn
        .prepare("SELECT repo, label, uses FROM repo_ticket_labels ORDER BY repo, label")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("o/other".into(), "blue".into(), 1),
            ("o/other".into(), "foreign".into(), 1),
            ("o/r".into(), "amber".into(), 1),
            ("o/r".into(), "blue".into(), 2),
            ("o/r".into(), "closed-only".into(), 1),
        ]
    );
}

#[test]
fn a_fresh_store_records_every_migration_once() {
    let (store, _) = testing::store();
    assert_eq!(names(&store), known());
    store.migrate().unwrap();
    assert_eq!(names(&store), known());
}

#[test]
fn removing_channel_fields_preserves_channels_threads_shelves_tickets_and_events() {
    let (store, _) = testing::store();
    let work = store
        .open_work(&NewWork {
            slug: "kiln".into(),
            name: "Kiln".into(),
            scope: "Firing".into(),
            keeper: None,
            by: "owner".into(),
        })
        .unwrap();
    let ticket = testing::ticket(&store, "Keep this ticket", &[]).id;
    let post = store
        .new_post_placed(
            &NewPost {
                sender: "owner".into(),
                addressee: Some("all".into()),
                kind: PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body: "Keep this thread".into(),
            },
            &[],
            Some("kiln"),
            Some("key"),
        )
        .unwrap();
    store.conn.execute_batch(
        "ALTER TABLE works ADD COLUMN keeper TEXT;
         ALTER TABLE tickets ADD COLUMN work INTEGER REFERENCES works(id);
         UPDATE tickets SET work = (SELECT id FROM works WHERE slug = 'kiln');
         UPDATE works SET keeper = 'flywheel' WHERE slug = 'kiln';
         INSERT INTO shelf_items(work, kind, ref, title, by, at) VALUES ('kiln', 'link', 'https://example.com', 'Reference', 'owner', 1);
         INSERT INTO work_events(work, name, payload, at) SELECT id, 'work.edited', '{\"keeper\":{\"old\":null,\"new\":\"flywheel\"}}', 1 FROM works WHERE slug = 'kiln';
         ALTER TABLE works DROP COLUMN answers;"
    ).unwrap();
    for sql in [
        include_str!("testdata/squashed/202612301001_remove_channel_keeper.sql"),
        include_str!("testdata/squashed/202612301102_remove_ticket_work.sql"),
        include_str!("testdata/squashed/202612312204_work_answers.sql"),
    ] {
        store.conn.execute_batch(sql).unwrap();
    }
    assert_eq!(store.work("kiln").unwrap().id, work.id);
    let answers: Option<String> = store
        .conn
        .query_row("SELECT answers FROM works WHERE slug = 'kiln'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(answers, None);
    assert_eq!(store.ticket(ticket).unwrap().title, "Keep this ticket");
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('tickets') WHERE name = 'work'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT work FROM posts WHERE id = ?1", [post.id], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        work.id
    );
    assert_eq!(store.key_of(post.id).unwrap().as_deref(), Some("key"));
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT count(*) FROM shelf_items WHERE work = 'kiln' AND title = 'Reference'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        store.work_events().unwrap()[0].payload["keeper"]["new"],
        "flywheel"
    );
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('works') WHERE name = 'keeper'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        0
    );
}

#[test]
fn the_list_is_every_file_in_the_directory_in_name_order() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store/migrations");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter_map(|name| name.strip_suffix(".sql").map(str::to_string))
        .collect();
    files.sort();
    assert_eq!(known(), files);
}

pub(super) fn backups(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.ends_with(".db.zst"))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// The compressed copy at `path`, unpacked beside it: the file to open.
pub(super) fn unpacked_copy(path: &Path) -> std::path::PathBuf {
    let to = path.with_extension("restored");
    let _ = std::fs::remove_file(&to);
    crate::store::unpack_copy(path, &to).unwrap();
    to
}

/// 2026-12-03T12:00:00Z.
const NOON: Timestamp = Timestamp(1_796_299_200_000);

#[test]
fn a_pending_migration_is_preceded_by_a_copy_that_the_old_list_opens() {
    let dir = crate::store::testing::temp_path("pre-migration");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("yard.db");
    let backup_dir = dir.join("backups");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        store.new_ticket(&testing::new_ticket("kept", &[])).unwrap();
    }
    let last = known().pop().unwrap();
    let mut list = MIGRATIONS.to_vec();
    list.push(("299912312359_next", "CREATE TABLE next (x INTEGER) STRICT;"));
    let conn = Store::connect(&path).unwrap();
    back_up_before_migrating(&conn, &list, &backup_dir, NOON).unwrap();
    let store = Store::prepare(conn, Arc::new(SystemClock)).unwrap();
    store.migrate_with(&list).unwrap();
    drop(store);
    let copy = format!("yard-before-{last}-20261203T120000Z.db.zst");
    assert_eq!(backups(&backup_dir), std::slice::from_ref(&copy));
    let old = Store::open(
        &unpacked_copy(&backup_dir.join(copy)),
        Arc::new(SystemClock),
    )
    .unwrap();
    assert_eq!(names(&old), known());
    assert_eq!(old.list_tickets().unwrap().len(), 1);
    drop(old);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_crash_between_two_pending_migrations_keeps_the_copy_from_before_both() {
    let dir = crate::store::testing::temp_path("crash-between");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("yard.db");
    let backup_dir = dir.join("backups");
    std::fs::create_dir_all(&dir).unwrap();
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    let last = known().pop().unwrap();
    // Both sort before the last recorded migration, so the name of the
    // last applied one does not change when the first is applied.
    let first = (
        "000000000001_first",
        "CREATE TABLE first (x INTEGER) STRICT;",
    );
    let second = (
        "000000000002_second",
        "CREATE TABLE second (x INTEGER) STRICT;",
    );
    let mut upgrade = MIGRATIONS.to_vec();
    upgrade.extend([first, second]);
    // The first start copies, applies `first` and crashes before `second`.
    let conn = Store::connect(&path).unwrap();
    back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
    let store = Store::prepare(conn, Arc::new(SystemClock)).unwrap();
    let mut crashed = MIGRATIONS.to_vec();
    crashed.push(first);
    store.migrate_with(&crashed).unwrap();
    drop(store);
    // The next start, in the same second, copies the half-migrated store.
    let conn = Store::connect(&path).unwrap();
    back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
    drop(conn);
    let before = format!("yard-before-{last}-20261203T120000Z.db.zst");
    assert_eq!(
        backups(&backup_dir),
        [
            before.clone(),
            format!("yard-before-{last}-20261203T120001Z.db.zst")
        ]
    );
    let old = Store::open(
        &unpacked_copy(&backup_dir.join(before)),
        Arc::new(SystemClock),
    )
    .unwrap();
    assert_eq!(names(&old), known());
    drop(old);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wall_clock_stepped_back_still_sorts_the_later_copy_last() {
    let dir = crate::store::testing::temp_path("step-back");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("yard.db");
    let backup_dir = dir.join("backups");
    std::fs::create_dir_all(&dir).unwrap();
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    let mut upgrade = MIGRATIONS.to_vec();
    upgrade.push(("299912312359_next", "CREATE TABLE next (x INTEGER) STRICT;"));
    let conn = Store::connect(&path).unwrap();
    let later = Timestamp(NOON.0 + 3_600_000);
    back_up_before_migrating(&conn, &upgrade, &backup_dir, later).unwrap();
    // The clock is an hour back: the copy must still be the newest.
    back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
    drop(conn);
    let mut times: Vec<_> = backups(&backup_dir)
        .iter()
        .map(|name| pre_migration_copy_time(name).unwrap())
        .collect();
    times.sort();
    assert_eq!(times, [later, Timestamp(later.0 + 1_000)]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_copy_cut_short_is_removed_and_never_counted_as_a_backup() {
    let dir = crate::store::testing::temp_path("cut-short");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("yard.db");
    let backup_dir = dir.join("backups");
    std::fs::create_dir_all(&backup_dir).unwrap();
    drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
    let last = known().pop().unwrap();
    let cut = backup_dir.join(format!("yard-before-{last}-20261203T115959Z.db.partial"));
    std::fs::write(&cut, "half").unwrap();
    let packed = ["gz", "zst"].map(|ending| {
        backup_dir.join(format!(
            "yard-before-{last}-20261203T115959Z.db.{ending}.partial"
        ))
    });
    for partial in &packed {
        std::fs::write(partial, "half").unwrap();
    }
    let mut upgrade = MIGRATIONS.to_vec();
    upgrade.push(("299912312359_next", "CREATE TABLE next (x INTEGER) STRICT;"));
    let conn = Store::connect(&path).unwrap();
    back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
    drop(conn);
    assert!(!cut.exists() && !packed.iter().any(|partial| partial.exists()));
    let mut left: Vec<String> = std::fs::read_dir(&backup_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [format!("yard-before-{last}-20261203T120000Z.db.zst")]
    );
    assert_eq!(
        pre_migration_copy_time("yard-before-x-20261203T120000Z.db.partial"),
        None
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_up_to_date_or_fresh_store_makes_no_copy() {
    let dir = crate::store::testing::temp_path("no-copy");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let backup_dir = dir.join("backups");
    drop(Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap());
    drop(Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap());
    assert!(backups(&backup_dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn upgrade_race_rounds(part: usize) {
    for round in (part..20).step_by(4) {
        let dir = crate::store::testing::temp_path(&format!("race-{round}"));
        let path = testing::store_from_before(&dir);
        let before = recorded(&Connection::open(&path).unwrap());
        assert_eq!(before.len(), 62);
        assert_eq!(before.last().unwrap(), "202701010900_role_hand_placements");
        // A real store is in WAL mode already; switching modes is a
        // separate race that the fixture would otherwise hit.
        drop(Store::connect(&path).unwrap());
        let backup_dir = dir.join("backups");
        let start = Arc::new(std::sync::Barrier::new(6));
        let openers: Vec<_> = (0..6)
            .map(|_| {
                let (path, backup_dir, start) = (path.clone(), backup_dir.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    drop(Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap());
                })
            })
            .collect();
        for opener in openers {
            opener.join().unwrap();
        }
        let found = backups(&backup_dir);
        assert_eq!(found.len(), 1, "round {round}: {found:?}");
        let copy = Connection::open(unpacked_copy(&backup_dir.join(&found[0]))).unwrap();
        assert_eq!(
            recorded(&copy),
            before,
            "round {round}: the copy was taken after the upgrade"
        );
        drop(copy);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// Require all four parts; each round in 0..20 belongs to exactly one.
macro_rules! upgrade_race_parts {
    ($a:ident, $b:ident, $c:ident, $d:ident) => {
        upgrade_race_parts!(@part $a, 0);
        upgrade_race_parts!(@part $b, 1);
        upgrade_race_parts!(@part $c, 2);
        upgrade_race_parts!(@part $d, 3);
    };
    (@part $name:ident, $part:literal) => {
        #[test]
        fn $name() {
            upgrade_race_rounds($part);
        }
    };
}
upgrade_race_parts!(
    openers_that_race_to_upgrade_part_0,
    openers_that_race_to_upgrade_part_1,
    openers_that_race_to_upgrade_part_2,
    openers_that_race_to_upgrade_part_3
);

#[test]
fn a_copy_that_cannot_be_written_leaves_the_store_unmigrated() {
    let dir = crate::store::testing::temp_path("copy-fails");
    let path = testing::store_from_before(&dir);
    let before = recorded(&Connection::open(&path).unwrap());
    assert_eq!(before.len(), 62);
    assert_eq!(before.last().unwrap(), "202701010900_role_hand_placements");
    // A file where the backup directory should be.
    let backup_dir = dir.join("backups");
    std::fs::write(&backup_dir, "").unwrap();
    let error = Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).err();
    assert!(matches!(error, Some(StoreError::PreMigrationBackup { .. })));
    let conn = Connection::open(&path).unwrap();
    assert_eq!(recorded(&conn), before);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_migration_that_sorts_before_an_applied_one_is_still_applied() {
    let (store, _) = testing::store();
    let mut list = MIGRATIONS.to_vec();
    list.push((
        "202612021200_later",
        "CREATE TABLE later (x INTEGER) STRICT;",
    ));
    store.migrate_with(&list).unwrap();
    list.insert(
        MIGRATIONS.len(),
        (
            "202612011200_earlier",
            "CREATE TABLE earlier (x INTEGER) STRICT;",
        ),
    );
    store.migrate_with(&list).unwrap();
    let recorded = names(&store);
    assert!(recorded.contains(&"202612011200_earlier".to_string()));
    store
        .conn
        .execute("INSERT INTO earlier (x) VALUES (1)", [])
        .unwrap();
    store.migrate_with(&list).unwrap();
    assert_eq!(names(&store).len(), MIGRATIONS.len() + 2);
}

#[test]
fn a_recorded_name_this_build_does_not_know_is_refused() {
    let (store, _) = testing::store();
    store
        .conn
        .execute(
            "INSERT INTO migrations (name, applied_at) VALUES ('209901010000_future', 0)",
            [],
        )
        .unwrap();
    let error = store.migrate().unwrap_err();
    assert!(matches!(&error, StoreError::UnknownMigration(name) if name == "209901010000_future"));
    assert!(error.to_string().contains("209901010000_future"));
}

#[test]
fn a_name_recorded_between_two_migrations_stops_the_rest() {
    let (store, _) = testing::store();
    // The first migration stands in for a newer build committing its own
    // record just before our next transaction begins.
    let list = [
        (
            "202612021200_first",
            "INSERT INTO migrations (name, applied_at) VALUES ('209901010000_future', 0);",
        ),
        ("202612021300_second", "CREATE TABLE second (x INTEGER);"),
    ];
    let mut all = MIGRATIONS.to_vec();
    all.extend(list);
    // `future` is unknown to `all`, so the check in the second transaction fails.
    let error = store.migrate_with(&all).unwrap_err();
    assert!(matches!(&error, StoreError::UnknownMigration(name) if name == "209901010000_future"));
    assert!(!names(&store).contains(&"202612021300_second".to_string()));
}
