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
    assert_eq!(backups(&world), ["yard-1000000.db.zst"]);
    world.clock.advance(Duration::from_secs(60));
    world.tick();
    assert_eq!(backups(&world).len(), 1);
    for _ in 0..2 {
        world.clock.advance(Duration::from_secs(3_600));
        world.tick();
    }
    assert_eq!(
        backups(&world),
        ["yard-4660000.db.zst", "yard-8260000.db.zst"]
    );
    let dir = &world.config().service.backup_dir;
    let restored = dir.join("restored.db");
    yard::store::unpack_copy(&dir.join("yard-8260000.db.zst"), &restored).unwrap();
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
/// the newest 3 are kept apart from the hourly copies. Copies of every
/// ending, from before compression, gzip and zstd, count and prune together
/// by the time in the name, and a `.partial` of either compression goes.
#[test]
fn the_newest_3_copies_from_before_a_migration_are_kept_apart_from_the_hourly_ones() {
    let mut world = World::with("backup-before", |text| {
        text.replacen("backup_keep = 6", "backup_keep = 2", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "yard-400000.db",
        "yard-500000.db.gz",
        "yard-600000.db.gz.partial",
        "yard-700000.db.zst.partial",
        "yard-before-202612010000_a-20261201T000000Z.db",
        "yard-before-202612010000_a-20261202T000000Z.db",
        "yard-before-202612020000_b-20261203T000000Z.db.gz",
        "yard-before-202612030000_c-20261204T000000Z.db.zst",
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
        "yard-before-202612010000_a-20261202T000000Z.db",
        "yard-before-202612020000_b-20261203T000000Z.db.gz",
        "yard-before-202612030000_c-20261204T000000Z.db.zst",
        "yard-before-user_version_13.db",
    ];
    let mut kept = vec!["yard-1000000.db.zst", "yard-500000.db.gz"];
    kept.extend(before);
    assert_eq!(names(), kept);

    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    let mut kept = vec!["yard-1000000.db.zst", "yard-4600000.db.zst"];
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
    assert_eq!(listed(&away.join("daily")), ["yard-1000000.db.zst"]);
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
            "yard-1000000.db.zst".to_string(),
            format!("yard-{day}.db.zst")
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

/// t-3009: a `backup_push_hourly` destination takes every hourly copy in
/// `hourly/`; a failed one is retried the next hour and `daily/` keeps its rule.
#[test]
fn an_hourly_destination_takes_every_copy_and_one_a_day() {
    let away = private_dir("backup-push-hourly-away");
    let to = away.to_string_lossy().into_owned();
    let mut world = World::with("backup-push-hourly", |text| {
        text.replacen(
            "backup_keep = 6",
            &format!("backup_keep = 6\nbackup_push = [\"{to}\"]\nbackup_push_hourly = [\"{to}\"]"),
            1,
        )
    });
    // A file where `hourly/` goes: only the hourly push fails.
    std::fs::write(away.join("hourly"), "").unwrap();
    world.tick();
    assert_eq!(listed(&away.join("daily")), ["yard-1000000.db.zst"]);
    std::fs::remove_file(away.join("hourly")).unwrap();
    for _ in 0..3 {
        world.clock.advance(Duration::from_secs(3_600));
        world.tick();
    }
    assert_eq!(
        listed(&away.join("hourly")),
        [
            "yard-11800000.db.zst",
            "yard-4600000.db.zst",
            "yard-8200000.db.zst"
        ]
    );
    assert_eq!(listed(&away.join("daily")), ["yard-1000000.db.zst"]);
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
    assert_eq!(listed(&away.join("daily")), ["yard-4600000.db.zst"]);
    // Sent whole: the local copy's bytes, and it unpacks.
    let sent = away.join("daily").join("yard-4600000.db.zst");
    let local = world
        .config()
        .service
        .backup_dir
        .join("yard-4600000.db.zst");
    assert_eq!(std::fs::read(&sent).unwrap(), std::fs::read(local).unwrap());
    let back = world.config().service.backup_dir.join("back");
    yard::store::unpack_copy(&sent, &back).unwrap();
    assert!(
        std::fs::read(&back)
            .unwrap()
            .starts_with(b"SQLite format 3\0")
    );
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
    assert_eq!(backups(), ["yard-1000000.db.zst", "yard-4600000.db.zst"]);

    // The wall clock steps back a day; an hour later the next backup is due.
    world.clock.step(Timestamp(4_600_000 - 86_400_000));
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(backups(), ["yard--78200000.db.zst", "yard-4600000.db.zst"]);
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
                name.to_string_lossy().ends_with(".db.zst")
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
            "yard-1000000.db.zst",
            "yard-1000001.db.zst",
            "yard-4600000.db.zst"
        ]
    );
}

/// The alerts `yardd` has written to the owner.
fn owner_alerts(world: &World) -> Vec<String> {
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts
        .into_iter()
        .filter(|post| post.kind == yard::store::PostKind::Alert && post.addressee == "owner")
        .map(|post| post.body)
        .collect()
}

const HOUR: Duration = Duration::from_secs(3_600);

/// `yard backup now` inside a destination's 24 hours pushes all the same,
/// and its push is that destination's push for the day.
#[test]
fn backup_now_pushes_inside_the_24_hours_and_counts_as_the_days_push() {
    let (mut world, away) = pushing("backup-now");
    world.tick();
    world.clock.advance(HOUR);
    let answer = world.ask(&["backup", "now"]);
    assert_eq!(answer.code, 0);
    let to = &world.config().service.backup_push[0];
    assert_eq!(answer.text, format!("yard-4600000.db.zst\n{to}: pushed"));
    assert_eq!(
        listed(&away.join("daily")),
        ["yard-1000000.db.zst", "yard-4600000.db.zst"]
    );
    let read = world.store.backup_pushes(std::slice::from_ref(to)).unwrap();
    assert_eq!(read.iter().map(|p| p.ok).collect::<Vec<_>>(), [true, true]);
    // 24 hours after the schedule's push, but 23 after this one.
    for _ in 0..23 {
        world.clock.advance(HOUR);
        world.tick();
    }
    assert_eq!(listed(&away.join("daily")).len(), 2);
    world.clock.advance(HOUR);
    world.tick();
    assert_eq!(listed(&away.join("daily")).len(), 3);
    let _ = std::fs::remove_dir_all(&away);
}

/// The copy and its attachments go out under the names the hourly path gives
/// them: `yard-<ms>.db.zst`, and each file by its hash in `files/`.
#[test]
fn backup_now_pushes_the_copy_and_its_files_under_the_hourly_names() {
    let away = private_dir("backup-now-names-away");
    let to = away.to_string_lossy().into_owned();
    let world = World::with("backup-now-names", |text| {
        let text = text.replacen(
            "backup_keep = 6",
            &format!("backup_keep = 6\nbackup_push = [\"{to}\"]"),
            1,
        );
        text + "\n[[hosts.lane-host.disks]]\npath = \"/\"\nmin_free_gb = 0\n"
    });
    let limits = world.config().file_limits();
    world
        .store
        .add_file("a.txt", b"kept", "surveyor", &limits)
        .unwrap();
    assert_eq!(world.ask(&["backup", "now"]).code, 0);
    let local = world.config().service.backup_dir.clone();
    let hash = yard::service::owner::sha256_hex(b"kept");
    for dir in [local.join("files"), away.join("files")] {
        assert_eq!(listed(&dir), [hash.as_str()]);
    }
    assert_eq!(listed(&away.join("daily")), ["yard-1000000.db.zst"]);
    assert!(local.join("yard-1000000.db.zst").is_file());
    let _ = std::fs::remove_dir_all(&away);
}

#[test]
fn backup_now_names_the_destination_that_failed_and_exits_non_zero() {
    let good = private_dir("backup-now-good");
    let bad = private_dir("backup-now-bad");
    // A file where `daily/` goes: the push fails.
    std::fs::write(bad.join("daily"), "").unwrap();
    let to = [&bad, &good].map(|dir| dir.to_string_lossy().into_owned());
    let world = World::with("backup-now-two", |text| {
        text.replacen(
            "backup_keep = 6",
            &format!(
                "backup_keep = 6\nbackup_push = [\"{}\", \"{}\"]",
                to[0], to[1]
            ),
            1,
        )
    });
    let answer = world.ask(&["backup", "now"]);
    assert_eq!(answer.code, 1);
    let lines: Vec<_> = answer.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", answer.text);
    assert_eq!(lines[0], "yard-1000000.db.zst");
    assert!(
        lines[1].starts_with(&format!("{}: failed: daily: ", to[0])),
        "{}",
        lines[1]
    );
    assert_eq!(lines[2], format!("{}: pushed", to[1]));
    assert_eq!(listed(&good.join("daily")), ["yard-1000000.db.zst"]);
    let read = world.store.backup_pushes(&to).unwrap();
    assert_eq!(read.iter().map(|p| p.ok).collect::<Vec<_>>(), [false, true]);
    assert!(owner_alerts(&world).is_empty(), "the caller was told");
    for dir in [good, bad] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Attachments that cannot be synced fail each destination's push: a line and
/// a record for each, and nothing sent.
#[test]
fn backup_now_fails_and_records_each_destination_when_the_files_do_not_sync() {
    let away = ["one", "two"].map(|name| private_dir(&format!("backup-now-unsynced-{name}")));
    let to = away
        .each_ref()
        .map(|dir| dir.to_string_lossy().into_owned());
    let world = World::with("backup-now-unsynced", |text| {
        let text = text.replacen(
            "backup_keep = 6",
            &format!(
                "backup_keep = 6\nbackup_push = [\"{}\", \"{}\"]",
                to[0], to[1]
            ),
            1,
        );
        text + "\n[[hosts.lane-host.disks]]\npath = \"/\"\nmin_free_gb = 0\n"
    });
    let limits = world.config().file_limits();
    world
        .store
        .add_file("a.txt", b"kept", "surveyor", &limits)
        .unwrap();
    // A file where the backup's `files/` goes: the sync fails.
    let local = world.config().service.backup_dir.clone();
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("files"), "").unwrap();

    let answer = world.ask(&["backup", "now"]);
    assert_eq!(answer.code, 1);
    let lines: Vec<_> = answer.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", answer.text);
    assert_eq!(lines[0], "yard-1000000.db.zst");
    for (line, to) in lines[1..].iter().zip(&to) {
        let failed = format!("{to}: failed: syncing the backup's files before the push: ");
        assert!(line.starts_with(&failed), "{line}");
    }
    let read = world.store.backup_pushes(&to).unwrap();
    let read: Vec<_> = read.iter().map(|p| (&p.destination, p.ok)).collect();
    assert_eq!(read, [(&to[0], false), (&to[1], false)]);
    assert!(owner_alerts(&world).is_empty(), "the caller was told");
    for dir in away {
        assert!(listed(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A push that worked but could not be recorded does not count for the day,
/// so it is told as failed.
#[test]
fn backup_now_exits_non_zero_when_a_push_cannot_be_recorded() {
    let (world, away) = pushing("backup-now-unrecorded");
    rusqlite::Connection::open(&world.config().database)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON backup_events
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
        )
        .unwrap();
    let answer = world.ask(&["backup", "now"]);
    assert_eq!(answer.code, 1);
    let to = &world.config().service.backup_push[0];
    let failed = format!("{to}: failed: the copy was sent, but the push could not be recorded: ");
    let line = answer.text.lines().nth(1).unwrap();
    assert!(line.starts_with(&failed), "{line}");
    assert!(line.contains("the disk is full"), "{line}");
    assert!(owner_alerts(&world).is_empty(), "the caller was told");
    assert_eq!(listed(&away.join("daily")), ["yard-1000000.db.zst"]);
    let _ = std::fs::remove_dir_all(&away);
}

#[test]
fn backup_now_with_no_destination_makes_the_local_backup() {
    let world = World::new("backup-now-local");
    let answer = world.ask(&["backup", "now"]);
    assert_eq!(answer.code, 0);
    assert_eq!(
        answer.text,
        "yard-1000000.db.zst\nnothing was pushed: no [service] backup_push destination is set"
    );
    assert_eq!(
        listed(&world.config().service.backup_dir),
        ["yard-1000000.db.zst"]
    );
}

/// The caller is told and the owner is not alerted; the same failure of the
/// hourly backup alerts the owner.
#[test]
fn backup_now_exits_non_zero_when_the_backup_fails() {
    let mut world = World::new("backup-now-fails");
    // A file where the backup's directory goes.
    std::fs::write(&world.config().service.backup_dir, "").unwrap();
    let error = tokens::refusal(tokens::ask_as(
        &world,
        &["backup", "now"],
        tokens::own(),
        None,
    ));
    assert!(error.contains("the backup failed"), "{error}");
    assert!(owner_alerts(&world).is_empty(), "the caller was told");

    let _ = world.dispatcher.tick();
    let _ = world.dispatcher.finish_backup();
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("the store's backup on"), "{alerts:?}");
}

/// While a backup or push runs, `yard backup now` starts no second one; while
/// it runs, the schedule's waits.
#[test]
fn backup_now_and_the_scheduled_backup_never_run_at_once() {
    let mut world = World::new("backup-now-busy");
    let ask = |world: &World| {
        tokens::refusal(tokens::ask_as(
            world,
            &["backup", "now"],
            tokens::own(),
            None,
        ))
    };
    let dir = world.config().service.backup_dir.clone();
    let scheduled = world.shared.backups.scheduled().unwrap();
    assert!(ask(&world).contains("a backup or push is running"));
    drop(scheduled);

    let asked = world.shared.backups.asked().unwrap();
    assert!(ask(&world).contains("a backup or push is running"));
    world.tick();
    assert!(listed(&dir).is_empty(), "{:?}", listed(&dir));
    drop(asked);
    world.tick();
    assert_eq!(listed(&dir), ["yard-1000000.db.zst"]);
}

#[test]
fn a_role_that_is_not_the_chief_may_not_run_backup_now() {
    let world = World::new("backup-now-role");
    let uid = (tokens::own() + 1).to_string();
    let token = tokens::issued(tokens::ask_as(
        &world,
        &[
            "token",
            "issue",
            "--identity",
            "role:surveyor",
            "--bind-uid",
            &uid,
        ],
        tokens::own(),
        None,
    ));
    let error = tokens::refusal(tokens::ask_as(
        &world,
        &["backup", "now"],
        tokens::own() + 1,
        Some(&token),
    ));
    assert!(error.contains("only admin and the chief's role"), "{error}");
    assert!(listed(&world.config().service.backup_dir).is_empty());
}
