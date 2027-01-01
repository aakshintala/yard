//! Tests of a store opened as the config says, and of what stays true of its
//! lock, its migration marker and its old records.

use crate::StoreConfig;
use std::sync::Arc;

#[test]
fn configured_access_only_repos_are_passed_to_the_store() {
    let dir = crate::testing::TempDir::new("store-access", "configured");
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let mut restricted = config.repos["example/widgets"].clone();
    restricted.access_only = true;
    config.repos.insert("example/restricted".into(), restricted);
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    assert!(store.repo_access_only("example/restricted"));
    assert!(!store.repo_access_only("example/widgets"));
    assert!(!store.repo_access_only("example/unknown"));
}

#[test]
fn a_binary_run_records_its_version_and_deploy_time() {
    let (store, clock) = crate::store::testing::store();
    store.start_yardd_run_of("0.9.0").unwrap();
    let old = store.now();
    clock.advance(std::time::Duration::from_secs(60));
    store.start_yardd_run().unwrap();
    let run = store.yardd_run_now().unwrap().unwrap();
    assert_eq!(
        run.version.as_deref(),
        Some(crate::values::constants::VERSION)
    );
    assert_eq!(run.started_at, store.now());
    assert!(run.deployed_at <= run.started_at && run.deployed_at >= old);
}

use serde_json::json;

use crate::config::Config;
use crate::ports::clock::SystemClock;
use crate::store::testing::TicketEvents;
use crate::store::testing::{open_park_roots, stale_root, store_from_before, ticket};
use crate::store::{JobEnd, SplitLimit, Store, StoreError, held_elsewhere};
use crate::types::TicketId;

/// What `sql` reads from the store file, whatever stores are open on it.
fn read<T>(
    file: &Config,
    sql: &str,
    row: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> T {
    let conn = rusqlite::Connection::open(&file.database).unwrap();
    conn.query_row(sql, [], row).unwrap()
}

fn park(store: &Store, id: TicketId, reason: &str, seen: &str) {
    let payload = json!({"step": "build", "reason": reason, "seen": seen, "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
}

/// The entry points themselves: the `yardd` start (`Store::own` on the
/// configured database) and `Store::open_configured`, which every
/// `yard --direct` command opens through, with the config naming the store
/// by its symlink alias while another process owns the real name.
#[test]
fn configured_stores_through_two_names_take_one_lock() {
    let dir = crate::testing::TempDir::new("store-lock", "configured");
    let real =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let alias =
        crate::config::Config::parse(&crate::config::testing::full("alias.db"), &dir).unwrap();
    std::os::unix::fs::symlink(&real.database, &alias.database).unwrap();
    let clock = || -> std::sync::Arc<dyn crate::ports::clock::Clock> {
        std::sync::Arc::new(crate::ports::clock::SystemClock)
    };
    // Another process owns the real name: both entry points, by the alias, refuse.
    let owner = held_elsewhere(&real.database, 4242);
    assert!(matches!(
        Store::own(&alias.database).unwrap_err(),
        StoreError::Owned {
            pid: Some(4242),
            ..
        }
    ));
    assert!(matches!(
        Store::open_configured(&alias, clock()).err().unwrap(),
        StoreError::Owned {
            pid: Some(4242),
            ..
        }
    ));
    drop(owner);
    // A `--direct` open through the alias holds the shared lock: `yardd` on
    // the real name is refused while it lives.
    let direct = Store::open_configured(&alias, clock()).unwrap();
    assert!(matches!(
        Store::own(&real.database).unwrap_err(),
        StoreError::OpenElsewhere { .. }
    ));
    drop(direct);
    Store::own(&real.database).unwrap();
}

/// t-1357: while `yardd`'s start runs a pending migration, `migrating` stands
/// beside the store, and it is gone when the open returns, failed or not. With
/// nothing pending none is written.
#[test]
fn the_migration_marker_stands_only_while_a_migration_runs() {
    let dir = crate::testing::TempDir::new("store", "migration-marker");
    let path = store_from_before(&dir);
    let marker = dir.join("migrating");

    let failed: Result<(), _> = crate::store::marking(&path, || {
        assert!(marker.exists());
        Err(StoreError::NotWal("test".to_string()))
    });
    assert!(matches!(failed, Err(StoreError::NotWal(_))), "{failed:?}");
    assert!(!marker.exists());

    let text = crate::config::testing::full(&path.display().to_string());
    let config = crate::config::Config::parse(&text, &dir).unwrap();
    drop(Store::open_marking_migration(&config, Arc::new(SystemClock)).unwrap());
    assert!(!marker.exists());

    // Ticket state kept by another version is filled under it too (t-2973).
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE ticket_state_version SET version = version + 1", [])
        .unwrap();
    crate::store::marking(&path, || {
        assert!(marker.exists());
        Ok(())
    })
    .unwrap();
    drop(Store::open_marking_migration(&config, Arc::new(SystemClock)).unwrap());

    // Migrated: nothing is pending, and an earlier start's leftover goes.
    crate::store::marking(&path, || {
        assert!(!marker.exists());
        std::fs::write(&marker, "").unwrap();
        Ok(())
    })
    .unwrap();
    assert!(!marker.exists());
}

/// Opening the store, with no call of the pass, repairs a dirty store, and
/// opening it again writes nothing.
#[test]
fn t941_opening_the_store_resolves_stale_parks_once() {
    let dir = crate::testing::TempDir::new("parks", "t941-open");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let file =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let (closed, twice, released, live) = {
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        let closed = ticket(&store, "closed", &[]).id;
        store.close_ticket(closed).unwrap();
        stale_root(&store, closed);
        let twice = ticket(&store, "twice", &[]).id;
        park(&store, twice, "ci_failed", "red");
        stale_root(&store, twice);
        stale_root(&store, twice);
        let released = ticket(&store, "released", &[]).id;
        park(&store, released, "ci_failed", "red");
        store
            .append_event(released, crate::dispatcher::UNPARKED, &json!({}))
            .unwrap();
        stale_root(&store, released);
        let live = ticket(&store, "live", &[]).id;
        park(&store, live, "job_failed", "again");
        assert_eq!(open_park_roots(&store, closed), 1);
        assert_eq!(open_park_roots(&store, twice), 2);
        assert_eq!(open_park_roots(&store, released), 1);
        (closed, twice, released, live)
    };

    let store = Store::open_configured(&file, clock.clone()).unwrap();
    assert_eq!(open_park_roots(&store, closed), 0);
    assert_eq!(open_park_roots(&store, twice), 1);
    assert_eq!(open_park_roots(&store, released), 0);
    assert_eq!(open_park_roots(&store, live), 0);
    let tickets: Vec<_> = store.parks().unwrap().iter().map(|p| p.ticket).collect();
    assert_eq!(tickets, vec![twice, live]);
    let posts = || -> i64 { read(&file, "SELECT COUNT(*) FROM posts", |row| row.get(0)) };
    let before = posts();
    drop(store);

    let _again = Store::open_configured(&file, clock).unwrap();
    assert_eq!(posts(), before);
}

/// A park from before parks had takers gets its taker at the next open, and
/// the open after that writes nothing.
#[test]
fn opening_the_store_routes_a_backfilled_park_once() {
    let dir = crate::testing::TempDir::new("parks", "t1989-routed");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let file =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let thread = |root: i64| -> (String, String) {
        let sql = format!("SELECT addressee, body FROM posts WHERE id = {root}");
        read(&file, &sql, |row| Ok((row.get(0)?, row.get(1)?)))
    };
    let (id, root, taker) = {
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        let id = ticket(&store, "old", &[]).id;
        park(&store, id, "ci_failed", "red");
        let taker = store.park_taker("ci_failed", id).unwrap();
        let body = "stopped in build: red\n\nparked before parks had takers";
        let root = store.old_park_thread(id, "nobody", &[], body).unwrap();
        (id, root, taker)
    };
    let routed = (
        taker,
        "stopped in build: red\n\nparked before parks had takers; taker set from the config"
            .to_string(),
    );
    assert_ne!(routed.0, "nobody");
    for _ in 0..2 {
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        assert_eq!(thread(root), routed);
        assert_eq!(open_park_roots(&store, id), 1);
    }
}

/// A questions form is held to the `split_lines` set after the store opened,
/// and while the settings can't be read to the last limit read.
#[test]
fn a_job_end_is_held_to_the_split_lines_in_force() {
    let dir = crate::testing::TempDir::new("settings", "job-end-split").to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"));
    let file = Config::parse(&text, &dir).unwrap();
    let store = Store::open_configured(&file, Arc::new(SystemClock)).unwrap();
    let id = ticket(&store, "sized", &[]).id;
    let repo = store.ticket(id).unwrap().repo;
    let run = store.start_run(id, "test-host").unwrap();
    let end = || {
        let job = store
            .new_job(run, id, crate::ports::job_runner::JobKind::Questions)
            .unwrap();
        let form = r#"{"questions": [], "description": "ok", "estimate": 1200}"#;
        store.end_job_with_form(id, Some(&job.key), &job.key, "done", form)
    };
    let refused = end().unwrap_err().to_string();
    assert!(
        refused.contains("the estimate of 1200 lines is over split_lines (800)"),
        "{refused}"
    );
    crate::settings::set(
        &file,
        &store,
        &format!("repos.{repo}.split_lines"),
        Some("1600"),
        "flywheel",
        "larger changes",
    )
    .unwrap();
    assert_eq!(end().unwrap().form["estimate"], 1200);
    crate::store::testing::break_settings(&store);
    assert_eq!(end().unwrap().form["estimate"], 1200);
}

/// A limit worked out before the settings changed is not taken: nothing is
/// written, and the end is handed the settings stored now.
#[test]
fn a_split_limit_from_settings_since_changed_is_not_taken() {
    let dir = crate::testing::TempDir::new("settings", "stale-split").to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"));
    let file = Config::parse(&text, &dir).unwrap();
    let store = Store::open_configured(&file, Arc::new(SystemClock)).unwrap();
    let id = ticket(&store, "sized", &[]).id;
    let repo = store.ticket(id).unwrap().repo;
    let set = |lines: &str| {
        let key = format!("repos.{repo}.split_lines");
        crate::settings::set(&file, &store, &key, Some(lines), "flywheel", "size").unwrap();
    };
    set("1600");
    let run = store.start_run(id, "test-host").unwrap();
    let job = store
        .new_job(run, id, crate::ports::job_runner::JobKind::Questions)
        .unwrap();
    let form = r#"{"questions": [], "description": "ok", "estimate": 1200}"#;
    let end = |limit: &SplitLimit| {
        store.end_job_within(id, Some(&job.key), &job.key, "done", form, limit)
    };
    let Ok(JobEnd::NeedsSplitLimit {
        settings: Ok(before),
        ..
    }) = end(&SplitLimit::Unread)
    else {
        panic!("the first try must ask for the limit");
    };
    let stale = SplitLimit::Read {
        repo: repo.clone(),
        settings: Some(before.clone()),
        lines: 1600,
    };

    set("800");
    let Ok(JobEnd::NeedsSplitLimit {
        settings: Ok(now), ..
    }) = end(&stale)
    else {
        panic!("a stale limit must be asked for again");
    };
    assert!(now != before);
    assert!(store.newest_handoff_of(id, "questions").unwrap().is_none());
    let events = store.events(id).unwrap();
    assert!(events.iter().all(|row| row.name != "job.ended"));

    let fresh = SplitLimit::Read {
        repo: repo.clone(),
        settings: Some(now),
        lines: 800,
    };
    let refused = end(&fresh).err().unwrap().to_string();
    assert!(refused.contains("over split_lines (800)"), "{refused}");
}
