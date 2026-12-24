//! A copy or a push of the schedule's and `yard backup now` keep apart.

use super::*;

fn dispatcher(name: &str) -> (Dispatcher, impl Sized) {
    let (mut config, dir) = config(name);
    let away = dir.path().join("away");
    config.service.backup_push = vec![away.to_string_lossy().into_owned()];
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    (dispatcher, dir)
}

#[test]
fn backup_now_is_refused_while_the_hourly_copy_runs() {
    let (mut dispatcher, _dir) = dispatcher("backup-runs-copy");
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    dispatcher.backup_write = Some(Arc::new(move |copier, at| {
        let _ = wait.lock().unwrap().recv();
        copier.write(at)
    }));
    dispatcher.backup(Timestamp(1_000)).unwrap();
    assert!(dispatcher.shared.backups.asked().is_none());

    release.send(()).unwrap();
    dispatcher.settle();
    assert!(dispatcher.shared.backups.asked().is_some());
}

/// The push is held in its file sync by a named pipe no one writes yet.
#[test]
fn backup_now_is_refused_while_the_hourly_push_runs() {
    let (mut dispatcher, _dir) = dispatcher("backup-runs-push");
    let live = dispatcher.store.files_dir().unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let pipe = live.join("e".repeat(64));
    let made = crate::testing::command("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    dispatcher.start_push(Timestamp(1_000), PathBuf::from("backups/none.db.zst"));
    assert!(dispatcher.shared.backups.asked().is_none());

    drop(std::fs::OpenOptions::new().write(true).open(&pipe));
    dispatcher.settle();
    assert!(dispatcher.shared.backups.asked().is_some());
}
