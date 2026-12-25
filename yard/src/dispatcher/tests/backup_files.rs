//! The backup's `files/` is left alone while a push reads it.

use super::*;

#[test]
fn backup_survives_a_purge_after_its_database_snapshot() {
    let (config, dir) = config("backup-purge-race");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let limits = crate::store::FileLimits {
        floor_bytes: 0,
        ..Default::default()
    };
    let file = dispatcher.store.add_file("a.txt", b"kept", "owner", &limits).unwrap();
    let id = file.id;
    let database = config.database.clone();
    let pause = Box::new(move || {
        let store = Store::open(&database, clock.clone()).unwrap();
        store.remove_file(id, "owner").unwrap();
        store.purge_files(true).unwrap();
    });
    let copy = dispatcher.write_backup_pausing(Timestamp(1_000), Some(pause)).unwrap();
    let restored_db = dir.path().join("restored.db");
    crate::store::unpack_copy(&copy, &restored_db).unwrap();
    let restored_clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let restored = Store::open(&restored_db, restored_clock).unwrap();
    if let Some(row) = restored.file(id).unwrap().filter(|row| !row.removed) {
        let bytes = std::fs::read(config.service.backup_dir.join("files").join(&row.hash));
        assert_eq!(bytes.unwrap(), b"kept", "backup lost a referenced attachment");
    }
}

#[test]
fn files_are_not_synced_while_a_push_runs() {
    let (config, _dir) = config("backup-files-push");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let live = dispatcher.store.files_dir().unwrap();
    std::fs::create_dir_all(&live).unwrap();
    std::fs::write(live.join("a".repeat(64)), b"kept").unwrap();
    let kept = dispatcher
        .config
        .service
        .backup_dir
        .join("files")
        .join("a".repeat(64));

    let (release, wait) = std::sync::mpsc::channel::<()>();
    let busy = dispatcher.push_busy.clone();
    busy.store(true, std::sync::atomic::Ordering::SeqCst);
    dispatcher.push = Some(std::thread::spawn(move || {
        let _ = wait.recv();
        busy.store(false, std::sync::atomic::Ordering::SeqCst);
    }));
    dispatcher.write_backup(Timestamp(1_000)).unwrap();
    assert!(!kept.exists(), "files/ changed under a running push");

    release.send(()).unwrap();
    dispatcher.push.take().unwrap().join().unwrap();
    dispatcher.write_backup(Timestamp(2_000)).unwrap();
    assert_eq!(std::fs::read(&kept).unwrap(), b"kept");
}

/// A push that ends between the backup and the next push's start leaves the
/// copy's files unsynced; the new push syncs them first.
#[test]
fn a_push_started_after_a_skipped_sync_takes_the_files_too() {
    let (mut config, dir) = config("backup-files-restart");
    let away = dir.path().join("away");
    config.service.backup_push = vec![away.to_string_lossy().into_owned()];
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let live = dispatcher.store.files_dir().unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let name = "b".repeat(64);
    std::fs::write(live.join(&name), b"kept").unwrap();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    dispatcher.push = Some(std::thread::spawn(move || {
        let _ = wait.recv();
    }));
    let copy = dispatcher.write_backup(Timestamp(1_000)).unwrap();
    release.send(()).unwrap();
    while !dispatcher.push.as_ref().unwrap().is_finished() {
        std::thread::yield_now();
    }
    dispatcher.start_push(Timestamp(1_000), copy);
    dispatcher.push.take().unwrap().join().unwrap();
    assert_eq!(
        std::fs::read(away.join("files").join(&name)).unwrap(),
        b"kept"
    );
}

/// A push that ends after the copy started but before it syncs does not
/// leave `files/` unsynced: the flag is read at the sync, not at the start.
#[test]
fn a_push_that_ends_before_the_sync_does_not_skip_it() {
    let (config, _dir) = config("backup-files-ended");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let live = dispatcher.store.files_dir().unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let name = "c".repeat(64);
    std::fs::write(live.join(&name), b"kept").unwrap();
    let kept = dispatcher
        .config
        .service
        .backup_dir
        .join("files")
        .join(&name);
    dispatcher
        .push_busy
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let busy = dispatcher.push_busy.clone();
    let end_push: Box<dyn Fn() + Send> =
        Box::new(move || busy.store(false, std::sync::atomic::Ordering::SeqCst));
    dispatcher
        .write_backup_pausing(Timestamp(1_000), Some(end_push))
        .unwrap();
    assert_eq!(std::fs::read(&kept).unwrap(), b"kept");
}

/// Starting a push syncs `files/` on the push's thread: a file that cannot
/// be read until a writer opens it (a named pipe) holds the sync, and
/// `start_push` still returns. The writer opens only after a long wait, so
/// a `start_push` that syncs itself returns after it, with `released` set.
#[test]
fn starting_a_push_does_not_wait_for_the_file_sync() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (mut config, dir) = config("backup-files-offthread");
    let away = dir.path().join("away");
    config.service.backup_push = vec![away.to_string_lossy().into_owned()];
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let live = dispatcher.store.files_dir().unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let pipe = live.join("d".repeat(64));
    let made = crate::testing::command("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    let released = Arc::new(AtomicBool::new(false));
    let flag = released.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        flag.store(true, Ordering::SeqCst);
        drop(std::fs::OpenOptions::new().write(true).open(&pipe));
    });
    dispatcher.start_push(Timestamp(1_000), PathBuf::from("backups/none.db.zst"));
    assert!(
        !released.load(Ordering::SeqCst),
        "start_push waited for the file sync"
    );
    writer.join().unwrap();
    dispatcher.settle();
}
