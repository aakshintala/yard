use super::*;

#[test]
fn backups_are_made_on_schedule_and_the_oldest_are_deleted() {
    let mut world = World::with("backup", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 2", 1)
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
    assert_eq!(backups(&world), ["yard-1000000.db"]);
    world.clock.advance(Duration::from_secs(60));
    world.tick();
    assert_eq!(backups(&world).len(), 1);
    for _ in 0..2 {
        world.clock.advance(Duration::from_secs(3_600));
        world.tick();
    }
    assert_eq!(backups(&world), ["yard-4660000.db", "yard-8260000.db"]);
    let dir = &world.config().service.backup_dir;
    let copy = Store::open(&dir.join("yard-8260000.db"), world.clock.clone()).unwrap();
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

#[test]
fn backup_keep_keeps_the_newest_copies_from_before_a_migration() {
    let mut world = World::with("backup-before", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 2", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "yard-before-202612010000_a-20261201T000000Z.db",
        "yard-before-202612010000_a-20261202T000000Z.db",
        "yard-before-202612020000_b-20261203T000000Z.db",
        "yard-before-user_version_13.db",
    ] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    world.tick();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "yard-1000000.db",
            "yard-before-202612010000_a-20261202T000000Z.db",
            "yard-before-202612020000_b-20261203T000000Z.db",
            "yard-before-user_version_13.db",
        ]
    );
}

#[test]
fn a_backup_written_after_the_wall_clock_steps_back_is_kept() {
    let mut world = World::with("backup-step", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 2", 1)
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
    assert_eq!(backups(), ["yard-1000000.db", "yard-4600000.db"]);

    // The wall clock steps back a day; an hour later the next backup is due.
    world.clock.step(Timestamp(4_600_000 - 86_400_000));
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(backups(), ["yard--78200000.db", "yard-4600000.db"]);
}

#[test]
fn a_backup_whose_name_is_taken_after_a_step_back_is_still_written() {
    let mut world = World::with("backup-collide", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 3", 1)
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
        ["yard-1000000.db", "yard-1000001.db", "yard-4600000.db"]
    );
}
