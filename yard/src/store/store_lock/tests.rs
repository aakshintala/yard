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
    assert!(lock_path(&db).unwrap().exists());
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
    let text = std::fs::read_to_string(lock_path(&db).unwrap()).unwrap();
    assert_eq!(text, std::process::id().to_string());
    // Another descriptor on the lock file is another opener: refused.
    let probe = File::open(lock_path(&db).unwrap()).unwrap();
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

/// One database file reached through two names takes one lock: a symlinked
/// `alias.db` is refused while another process owns `yard.db` (t-784).
#[test]
fn a_symlink_to_the_database_takes_the_same_lock() {
    let dir = dir("symlink");
    let db = dir.join("yard.db");
    std::fs::write(&db, b"").unwrap();
    let alias = dir.join("alias.db");
    std::os::unix::fs::symlink(&db, &alias).unwrap();
    let owner = held_elsewhere(&db, 4242);
    let result = share(&alias);
    assert!(
        matches!(
            result,
            Err(StoreError::Owned {
                pid: Some(4242),
                ..
            })
        ),
        "the alias took a lock of its own: {result:?}"
    );
    drop(owner);
}

/// The lock is named after the resolved file: a plain path takes
/// `<file>.lock` in its canonical directory; a store not yet created, whose
/// directory does not exist either, keeps the path as given (t-784).
#[test]
fn the_lock_is_named_after_the_resolved_file() {
    let dir = dir("plain").canonicalize().unwrap();
    let db = dir.join("yard.db");
    assert_eq!(lock_path(&db).unwrap(), dir.join("yard.db.lock"));
    // No file yet: the name does not change once it is created.
    std::fs::write(&db, b"").unwrap();
    assert_eq!(lock_path(&db).unwrap(), dir.join("yard.db.lock"));
    let roundabout = dir.join("sub").join("..").join("yard.db");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    assert_eq!(lock_path(&roundabout).unwrap(), dir.join("yard.db.lock"));
    let unborn = dir.join("not-yet").join("yard.db");
    assert_eq!(
        lock_path(&unborn).unwrap(),
        dir.join("not-yet").join("yard.db.lock")
    );
    // `yardd` makes the directory and takes the lock in it.
    Store::own(&unborn).unwrap();
    assert!(dir.join("not-yet").join("yard.db.lock").exists());
}

/// A symlink at the file, relative or absolute, and a symlinked parent
/// directory all resolve to the target's lock, before and after the
/// database file exists.
#[test]
fn symlinks_resolve_to_the_target_lock() {
    let dir = dir("links").canonicalize().unwrap();
    let real = dir.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let db = real.join("yard.db");
    let want = real.join("yard.db.lock");
    let absolute = dir.join("absolute.db");
    std::os::unix::fs::symlink(&db, &absolute).unwrap();
    let relative = dir.join("relative.db");
    std::os::unix::fs::symlink("real/yard.db", &relative).unwrap();
    let chained = dir.join("chained.db");
    std::os::unix::fs::symlink("relative.db", &chained).unwrap();
    let linked_dir = dir.join("linked");
    std::os::unix::fs::symlink(&real, &linked_dir).unwrap();
    let through_dir = linked_dir.join("yard.db");
    for created in [false, true] {
        if created {
            std::fs::write(&db, b"").unwrap();
        }
        for path in [&absolute, &relative, &chained, &through_dir] {
            assert_eq!(lock_path(path).unwrap(), want, "{}", path.display());
        }
    }
}

/// A symlink whose target's directory does not exist is refused, and the
/// refusal names both the configured path and the target.
#[test]
fn a_dangling_symlink_is_refused_naming_both_paths() {
    let dir = dir("dangling");
    let alias = dir.join("alias.db");
    let target = dir.join("gone").join("yard.db");
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    for error in [Store::own(&alias).unwrap_err(), share(&alias).unwrap_err()] {
        assert!(matches!(error, StoreError::OwnerLock { .. }), "{error}");
        let message = error.to_string();
        assert!(message.contains(&alias.display().to_string()), "{message}");
        assert!(message.contains(&target.display().to_string()), "{message}");
    }
}

/// `yardd` through one name and a `--direct` writer or a second `yardd`
/// through the other take the same lock, whichever name comes first.
#[test]
fn yardd_and_direct_through_two_names_take_one_lock() {
    let dir = dir("two-names");
    let db = dir.join("yard.db");
    let alias = dir.join("alias.db");
    std::os::unix::fs::symlink(&db, &alias).unwrap();
    // A `--direct` writer through the alias keeps `yardd` on the real name out.
    let direct = share(&alias).unwrap().unwrap();
    assert!(matches!(
        Store::own(&db).unwrap_err(),
        StoreError::OpenElsewhere { .. }
    ));
    drop(direct);
    // Another `yardd` owning the real name keeps out both through the alias.
    let owner = held_elsewhere(&db, 4242);
    for error in [Store::own(&alias).unwrap_err(), share(&alias).unwrap_err()] {
        assert!(
            matches!(
                error,
                StoreError::Owned {
                    pid: Some(4242),
                    ..
                }
            ),
            "{error}"
        );
    }
    drop(owner);
    // This process owning the alias holds the lock for the real name too.
    Store::own(&alias).unwrap();
    assert!(share(&db).unwrap().is_none());
    Store::own(&db).unwrap();
}

/// A database behind exactly 40 symlinks, the most Linux follows, resolves;
/// one more is refused.
#[test]
fn forty_symlinks_resolve_and_forty_one_are_refused() {
    let dir = dir("forty").canonicalize().unwrap();
    let real = dir.join("yard.db");
    let mut previous = real.clone();
    for n in 0..41 {
        let link = dir.join(format!("link{n}.db"));
        std::os::unix::fs::symlink(&previous, &link).unwrap();
        if n == 39 {
            assert_eq!(lock_path(&link).unwrap(), dir.join("yard.db.lock"));
        }
        previous = link;
    }
    let error = lock_path(&previous).unwrap_err().to_string();
    assert!(error.contains("too many symlinks"), "{error}");
}

/// The entry points themselves: the `yardd` start (`Store::own` on the
/// configured database) and `Store::open_configured`, which every
/// `yard --direct` command opens through, with the config naming the store
/// by its symlink alias while another process owns the real name.
#[test]
fn configured_stores_through_two_names_take_one_lock() {
    let dir = dir("configured");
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
