//! The backup's `files/` is left alone while a push reads it.

use super::*;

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
    dispatcher.push = Some(std::thread::spawn(move || {
        let _ = wait.recv();
    }));
    dispatcher.write_backup(Timestamp(1_000)).unwrap();
    assert!(!kept.exists(), "files/ changed under a running push");

    release.send(()).unwrap();
    dispatcher.push.take().unwrap().join().unwrap();
    dispatcher.write_backup(Timestamp(2_000)).unwrap();
    assert_eq!(std::fs::read(&kept).unwrap(), b"kept");
}
