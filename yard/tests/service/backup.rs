use super::*;

#[test]
fn backups_are_made_on_schedule_and_the_oldest_are_deleted() {
    let mut world = World::with("backup", |text| {
        text.replacen("backup_keep = 6", "backup_keep = 2", 1)
    });
    let backups = |world: &World| {
        let mut names: Vec<String> = std::fs::read_dir(&world.config().service.backup_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    world.ticket("kept", TicketKind::Task);
    world.tick();
    assert_eq!(backups(&world), ["yard-1000000.db.gz"]);
    world.clock.advance(Duration::from_secs(60));
    world.tick();
    assert_eq!(backups(&world).len(), 1);
    for _ in 0..2 {
        world.clock.advance(Duration::from_secs(3_600));
        world.tick();
    }
    assert_eq!(
        backups(&world),
        ["yard-4660000.db.gz", "yard-8260000.db.gz"]
    );
    let dir = &world.config().service.backup_dir;
    let restored = dir.join("restored.db");
    yard::store::gunzip_copy(&dir.join("yard-8260000.db.gz"), &restored).unwrap();
    let copy = Store::open(&restored, world.clock.clone()).unwrap();
    assert_eq!(copy.list_tickets().unwrap().len(), 1);
}

/// Backup keeps one `files/` beside the copies: a stored file is copied,
/// and one gone from the live `files/` is removed (D-318-1 part 2).
#[test]
fn backup_copies_files_with_the_database() {
    let mut world = World::with("backup-files", |text| {
        text + "\n[[hosts.lane-host.disks]]\npath = \"/\"\nmin_free_gb = 0\n"
    });
    let limits = world.config().file_limits();
    let row = world
        .store
        .add_file("a.txt", b"kept", "surveyor", &limits)
        .unwrap();
    world.tick();
    let backup = world.config().service.backup_dir.join("files");
    let hash = yard::service::owner::sha256_hex(b"kept");
    assert_eq!(std::fs::read(backup.join(&hash)).unwrap(), b"kept");
    assert_eq!(row.size, 4);

    std::fs::remove_file(world.store.files_dir().unwrap().join(&hash)).unwrap();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert!(!backup.join(&hash).exists());
}

/// The copies from before a migration do not count toward `backup_keep`:
/// the newest 3 are kept apart from the hourly copies, and an hourly copy
/// from before gzip prunes by the same rule as a gzipped one.
#[test]
fn the_newest_3_copies_from_before_a_migration_are_kept_apart_from_the_hourly_ones() {
    let mut world = World::with("backup-before", |text| {
        text.replacen("backup_keep = 6", "backup_keep = 2", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "yard-500000.db",
        "yard-before-202612010000_a-20261201T000000Z.db",
        "yard-before-202612010000_a-20261202T000000Z.db.gz",
        "yard-before-202612020000_b-20261203T000000Z.db.gz",
        "yard-before-202612030000_c-20261204T000000Z.db.gz",
        "yard-before-user_version_13.db",
    ] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    let names = || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    world.tick();
    let before = [
        "yard-before-202612010000_a-20261202T000000Z.db.gz",
        "yard-before-202612020000_b-20261203T000000Z.db.gz",
        "yard-before-202612030000_c-20261204T000000Z.db.gz",
        "yard-before-user_version_13.db",
    ];
    let mut kept = vec!["yard-1000000.db.gz", "yard-500000.db"];
    kept.extend(before);
    assert_eq!(names(), kept);

    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    let mut kept = vec!["yard-1000000.db.gz", "yard-4600000.db.gz"];
    kept.extend(before);
    assert_eq!(names(), kept);
}

/// A config with `backup_push` to a local directory, and the directory.
fn pushing(name: &str) -> (World, PathBuf) {
    let away = private_dir(&format!("{name}-away"));
    let to = away.to_string_lossy().into_owned();
    let world = World::with(name, |text| {
        text.replacen(
            "backup_keep = 6",
            &format!("backup_keep = 6\nbackup_push = [\"{to}\"]"),
            1,
        )
    });
    (world, away)
}

fn listed(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|read| {
            read.map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The hourly backup pushes its copy off the host once a day: the first
/// backup's copy, none the next hour, the one 24 hours after.
#[test]
fn the_hourly_backup_pushes_one_copy_a_day() {
    let (mut world, away) = pushing("backup-push");
    world.tick();
    assert_eq!(listed(&away.join("daily")), ["yard-1000000.db.gz"]);
    for _ in 0..23 {
        world.clock.advance(Duration::from_secs(3_600));
        world.tick();
    }
    assert_eq!(listed(&away.join("daily")).len(), 1);
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    let day = 1_000_000 + 24 * 3_600_000;
    assert_eq!(
        listed(&away.join("daily")),
        [
            "yard-1000000.db.gz".to_string(),
            format!("yard-{day}.db.gz")
        ]
    );
    let pushes = world
        .store
        .backup_pushes(&world.config().service.backup_push)
        .unwrap();
    assert_eq!(pushes.len(), 2);
    assert!(pushes.iter().all(|push| push.ok));
    let _ = std::fs::remove_dir_all(&away);
}

/// A destination that fails is pushed to again at the next hourly backup.
#[test]
fn a_failed_push_is_tried_again_at_the_next_hourly_backup() {
    let (mut world, away) = pushing("backup-push-retry");
    // A file where `daily/` goes: the push fails.
    std::fs::write(away.join("daily"), "").unwrap();
    world.tick();
    let read = |world: &World| {
        world
            .store
            .backup_pushes(&world.config().service.backup_push)
            .unwrap()
    };
    assert_eq!(
        read(&world).iter().map(|p| p.ok).collect::<Vec<_>>(),
        [false]
    );
    std::fs::remove_file(away.join("daily")).unwrap();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(
        read(&world).iter().map(|p| p.ok).collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(listed(&away.join("daily")), ["yard-4600000.db.gz"]);
    let _ = std::fs::remove_dir_all(&away);
}

#[test]
fn a_backup_written_after_the_wall_clock_steps_back_is_kept() {
    let mut world = World::with("backup-step", |text| {
        text.replacen("backup_keep = 6", "backup_keep = 2", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    let backups = || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    world.tick();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(backups(), ["yard-1000000.db.gz", "yard-4600000.db.gz"]);

    // The wall clock steps back a day; an hour later the next backup is due.
    world.clock.step(Timestamp(4_600_000 - 86_400_000));
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(backups(), ["yard--78200000.db.gz", "yard-4600000.db.gz"]);
}

/// A failed backup is tried again `backup_retry_secs` later, not every
/// tick, and once one is written the next waits `backup_secs` (D22).
#[test]
fn a_failed_backup_is_tried_again_after_the_retry_delay() {
    let mut world = World::new("backup-retry");
    let dir = world.config().service.backup_dir.clone();
    // A file where the directory goes: every attempt fails.
    std::fs::write(&dir, "").unwrap();
    let attempt = |world: &mut World, secs: u64| {
        world.clock.advance(Duration::from_secs(secs));
        // The tick starts the copy; its failure is reported once it ends.
        let tried = world.dispatcher.tick();
        let ended = world.dispatcher.finish_backup();
        world.dispatcher.settle();
        tried.is_err() || ended.is_err()
    };
    let failed: Vec<bool> = [0, 30, 30, 240]
        .iter()
        .map(|s| attempt(&mut world, *s))
        .collect();
    assert_eq!(failed, [true, false, false, true]);

    let copies = |dir: &std::path::Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".db.gz")
            })
            .count()
    };
    std::fs::remove_file(&dir).unwrap();
    assert!(!attempt(&mut world, 300));
    assert_eq!(copies(&dir), 1);
    // Written, the next backup waits the hour.
    assert!(!attempt(&mut world, 300));
    assert_eq!(copies(&dir), 1);
    assert!(!attempt(&mut world, 3_300));
    assert_eq!(copies(&dir), 2);
}

#[test]
fn a_backup_whose_name_is_taken_after_a_step_back_is_still_written() {
    let mut world = World::with("backup-collide", |text| {
        text.replacen("backup_keep = 6", "backup_keep = 3", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    world.tick();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();

    // Stepped back an hour, the next backup's time is the first one's.
    world.clock.step(Timestamp(4_600_000 - 2 * 3_600_000));
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "yard-1000000.db.gz",
            "yard-1000001.db.gz",
            "yard-4600000.db.gz"
        ]
    );
}
