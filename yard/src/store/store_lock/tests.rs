use super::*;

fn dir(name: &str) -> PathBuf {
    let dir = crate::testing::temp_path(&format!("store-lock-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// No lock file: no `yardd` has run here, so an open goes ahead, and it
/// leaves the lock file with a shared lock on it for as long as it is held.
#[test]
fn a_store_no_yardd_has_locked_opens_and_makes_the_lock_file() {
    let db = dir("none").join("yard.db");
    let share = share(&db).unwrap();
    assert!(share.is_some());
    assert!(lock_path(&db).exists());
    drop(share);
}

/// Another process holds the lock: the open is refused, naming `yardd` and
/// its pid; once the holder goes, it passes.
#[test]
fn an_open_is_refused_while_another_process_owns_the_store() {
    let db = dir("refused").join("yard.db");
    let owner = held_elsewhere(&db, 4242);
    let error = share(&db).unwrap_err();
    assert!(matches!(
        error,
        StoreError::Owned {
            pid: Some(4242),
            ..
        }
    ));
    let message = error.to_string();
    assert!(
        message.contains("yardd (pid 4242) owns the store"),
        "{message}"
    );
    drop(owner);
    share(&db).unwrap();
}

/// A second `yardd` on the same store cannot take the lock either.
#[test]
fn a_second_owner_is_refused_and_names_the_first() {
    let db = dir("second").join("yard.db");
    let owner = held_elsewhere(&db, 4242);
    let error = Store::own(&db).unwrap_err();
    assert!(matches!(
        error,
        StoreError::Owned {
            pid: Some(4242),
            ..
        }
    ));
    drop(owner);
    Store::own(&db).unwrap();
}

/// The process that owns the store opens it as often as it likes, and
/// taking the lock again is a no-op; a handle from outside stays refused.
#[test]
fn the_owner_opens_its_own_store_while_others_are_refused() {
    let db = dir("own").join("yard.db");
    Store::own(&db).unwrap();
    Store::own(&db).unwrap();
    assert!(share(&db).unwrap().is_none());
    let text = std::fs::read_to_string(lock_path(&db)).unwrap();
    assert_eq!(text, std::process::id().to_string());
    // Another descriptor on the lock file is another opener: refused.
    let probe = File::open(lock_path(&db)).unwrap();
    assert_eq!(
        flock(&probe, libc::LOCK_SH | libc::LOCK_NB)
            .unwrap_err()
            .kind(),
        ErrorKind::WouldBlock
    );
}

/// A writer that is not `yardd` holds a shared lock while its store is
/// open, so `yardd` cannot take the owner lock beside it, and it is told
/// why without being told a `yardd` owns the store; when the writer's store
/// closes, `yardd` takes it (t-745, D-745-9).
#[test]
fn a_direct_store_open_first_keeps_yardd_out_until_it_closes() {
    let db = dir("direct-first").join("yard.db");
    let share = share(&db).unwrap().unwrap();
    let error = Store::own(&db).unwrap_err();
    assert!(matches!(error, StoreError::OpenElsewhere { .. }), "{error}");
    assert!(error.to_string().contains("open for writing"), "{error}");
    // A second writer shares it.
    assert!(super::share(&db).unwrap().is_some());
    drop(share);
    Store::own(&db).unwrap();
}
