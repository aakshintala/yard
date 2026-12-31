//! The push against local destination directories (the `rsync` form with a
//! local path), as contracts.md's "Off-host push" lists.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;
use crate::store::{compress_copy, unpack_copy};
use crate::testing::TempDir;

/// A test's hook on the pushes to targets under one of its own scratch paths,
/// on whichever thread they run.
pub(super) struct Hook(Mutex<Vec<String>>);

impl Hook {
    fn set(&self, under: String) {
        self.0.lock().unwrap().push(under);
    }

    pub(super) fn holds(&self, target: &str) -> bool {
        let set = self.0.lock().unwrap();
        set.iter().any(|under| target.contains(under.as_str()))
    }
}

/// The attachment copy succeeds without copying anything.
pub(super) static OMIT_FILE_COPY: Hook = Hook(Mutex::new(Vec::new()));
/// A copy hangs.
pub(super) static STALL: Hook = Hook(Mutex::new(Vec::new()));

const DAY: i64 = 24 * HOUR_MS;
/// Thursday 1970-01-01, 00:16:40 UTC.
const THURSDAY: i64 = 1_000_000;
/// Sunday 1970-01-04.
const SUNDAY: i64 = 3 * DAY + 1_000_000;

const LIMITS: Limits = Limits {
    days: 2,
    weeks: 1,
    each: Duration::from_secs(60),
};

/// A compressed copy named for `at` in `dir`, holding `bytes`.
fn copy(dir: &Path, at: i64, bytes: &[u8]) -> PathBuf {
    let partial = dir.join(format!("yard-{at}.db.partial"));
    std::fs::write(&partial, bytes).unwrap();
    compress_copy(&partial).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|read| {
            read.map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn ok(destination: &str, at: i64) -> BackupPushed {
    BackupPushed {
        destination: destination.into(),
        file: format!("yard-{at}.db.zst"),
        ok: true,
        error: None,
        at: Timestamp(at),
        hourly: false,
    }
}

fn failed(destination: &str, at: i64) -> BackupPushed {
    BackupPushed {
        ok: false,
        error: Some("refused".into()),
        ..ok(destination, at)
    }
}

fn path(dir: &Path) -> String {
    dir.to_string_lossy().into_owned()
}

#[test]
fn a_pushed_copy_unpacks_to_the_store_and_leaves_no_partial() {
    let dir = TempDir::new("backup-push", "round-trip");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(&local).unwrap();
    let bytes: Vec<u8> = (0..50_000u32).map(|n| (n % 13) as u8).collect();
    let written = copy(&local, THURSDAY, &bytes);
    let (store, _) = crate::store::testing::store();
    let destinations = [path(&to)];
    push(
        &store,
        &destinations,
        &[],
        &written,
        &local.join("files"),
        Timestamp(THURSDAY),
        LIMITS,
        &WorkLog::default(),
    );

    assert_eq!(
        names(&to.join("daily")),
        [format!("yard-{THURSDAY}.db.zst")]
    );
    // Not a Sunday: no weekly copy.
    assert!(names(&to.join("weekly")).is_empty());
    let back = dir.join("back.db");
    unpack_copy(
        &to.join("daily").join(format!("yard-{THURSDAY}.db.zst")),
        &back,
    )
    .unwrap();
    assert_eq!(std::fs::read(&back).unwrap(), bytes);
    assert_eq!(
        store.backup_pushes(&destinations).unwrap(),
        [ok(&destinations[0], THURSDAY)]
    );
}

#[test]
fn a_partial_left_by_a_stopped_push_is_renamed_over_and_cleared() {
    let dir = TempDir::new("backup-push", "partial");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(to.join("daily")).unwrap();
    // What a push stopped part way leaves: the name it was writing.
    let stale = format!("yard-{}.db.zst.partial", THURSDAY - DAY);
    std::fs::write(to.join("daily").join(&stale), b"half").unwrap();
    std::fs::write(
        to.join("daily")
            .join(format!("yard-{THURSDAY}.db.zst.partial")),
        b"half",
    )
    .unwrap();
    let written = copy(&local, THURSDAY, b"whole");
    let (store, _) = crate::store::testing::store();
    push(
        &store,
        &[path(&to)],
        &[],
        &written,
        &local.join("files"),
        Timestamp(THURSDAY),
        LIMITS,
        &WorkLog::default(),
    );
    assert_eq!(
        names(&to.join("daily")),
        [format!("yard-{THURSDAY}.db.zst")]
    );
}

#[test]
fn a_sunday_push_also_writes_the_weekly_copy() {
    let dir = TempDir::new("backup-push", "sunday");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(&local).unwrap();
    assert!(sunday(Timestamp(SUNDAY)) && !sunday(Timestamp(SUNDAY + DAY)));
    assert!(!sunday(Timestamp(THURSDAY)));
    let written = copy(&local, SUNDAY, b"sunday");
    let (store, _) = crate::store::testing::store();
    push(
        &store,
        &[path(&to)],
        &[],
        &written,
        &local.join("files"),
        Timestamp(SUNDAY),
        LIMITS,
        &WorkLog::default(),
    );
    let name = format!("yard-{SUNDAY}.db.zst");
    assert_eq!(names(&to.join("daily")), std::slice::from_ref(&name));
    assert_eq!(names(&to.join("weekly")), [name]);
}

#[test]
fn daily_and_weekly_are_pruned_across_endings_but_files_never() {
    let dir = TempDir::new("backup-push", "prune");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(local.join("files")).unwrap();
    for sub in ["daily", "weekly", "files"] {
        std::fs::create_dir_all(to.join(sub)).unwrap();
    }
    // The newest old one of each is gzip, older than it are the other two:
    // the time in the name orders them, not the ending.
    for (at, ending) in [(3, "db.zst"), (2, "db"), (1, "db.gz")] {
        let name = format!("yard-{}.{ending}", SUNDAY - at * DAY);
        std::fs::write(to.join("daily").join(name), b"old").unwrap();
    }
    for (at, ending) in [(21, "db.zst"), (14, "db"), (7, "db.gz")] {
        let name = format!("yard-{}.{ending}", SUNDAY - at * DAY);
        std::fs::write(to.join("weekly").join(name), b"old").unwrap();
    }
    for (sub, ending) in [("daily", "db.gz.partial"), ("weekly", "db.zst.partial")] {
        std::fs::write(to.join(sub).join(format!("yard-1.{ending}")), b"half").unwrap();
    }
    // A post file only the destination holds stays.
    std::fs::write(to.join("files").join("gone-here"), b"post").unwrap();
    let written = copy(&local, SUNDAY, b"new");
    let (store, _) = crate::store::testing::store();
    let limits = Limits { weeks: 2, ..LIMITS };
    push(
        &store,
        &[path(&to)],
        &[],
        &written,
        &local.join("files"),
        Timestamp(SUNDAY),
        limits,
        &WorkLog::default(),
    );
    // Two days kept: the newest old one and the one just pushed.
    assert_eq!(
        names(&to.join("daily")),
        [
            format!("yard-{}.db.gz", SUNDAY - DAY),
            format!("yard-{SUNDAY}.db.zst")
        ]
    );
    // Two weeks kept: the same.
    assert_eq!(
        names(&to.join("weekly")),
        [
            format!("yard-{}.db.gz", SUNDAY - 7 * DAY),
            format!("yard-{SUNDAY}.db.zst")
        ]
    );
    assert_eq!(names(&to.join("files")), ["gone-here"]);
}

#[test]
fn failed_file_copy_does_not_publish_the_new_database() {
    let dir = TempDir::new("backup-push", "files-fail-before-db");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(local.join("files")).unwrap();
    let (store, _) = crate::store::testing::store();
    let destinations = [path(&to)];
    let first = copy(&local, SUNDAY, b"previous");
    push(
        &store,
        &destinations,
        &[],
        &first,
        &local.join("files"),
        Timestamp(SUNDAY),
        LIMITS,
        &WorkLog::default(),
    );
    let next = SUNDAY + 7 * DAY;
    std::fs::create_dir_all(local.join("files/new-attachment")).unwrap();
    std::fs::write(local.join("files/new-attachment/content"), b"attachment").unwrap();
    std::fs::write(to.join("files/new-attachment"), b"blocker").unwrap();
    let second = copy(&local, next, b"new");
    push(
        &store,
        &destinations,
        &[],
        &second,
        &local.join("files"),
        Timestamp(next),
        LIMITS,
        &WorkLog::default(),
    );
    let pushes = store.backup_pushes(&destinations).unwrap();
    assert!(!pushes.last().unwrap().ok, "file copy should fail");
    assert_eq!(
        std::fs::read(to.join("files/new-attachment")).unwrap(),
        b"blocker"
    );
    for sub in ["daily", "weekly"] {
        assert_eq!(names(&to.join(sub)), [format!("yard-{SUNDAY}.db.zst")]);
    }
}

#[test]
fn successful_copy_missing_attachment_does_not_publish_database() {
    let dir = TempDir::new("backup-push", "missing-after-copy");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(local.join("files")).unwrap();
    std::fs::create_dir_all(to.join("daily")).unwrap();
    let previous = format!("yard-{}.db.zst", THURSDAY - DAY);
    std::fs::write(to.join("daily").join(&previous), b"previous").unwrap();
    std::fs::write(local.join("files/attachment"), b"attachment").unwrap();
    let written = copy(&local, THURSDAY, b"database");
    let (store, _) = crate::store::testing::store();
    let destinations = [path(&to)];
    OMIT_FILE_COPY.set(path(&to));
    push(
        &store,
        &destinations,
        &[],
        &written,
        &local.join("files"),
        Timestamp(THURSDAY),
        LIMITS,
        &WorkLog::default(),
    );
    assert!(
        !store
            .backup_pushes(&destinations)
            .unwrap()
            .last()
            .unwrap()
            .ok
    );
    assert!(!to.join("files/attachment").exists());
    assert_eq!(names(&to.join("daily")), [previous]);
    assert!(names(&to.join("weekly")).is_empty());
}

#[test]
fn directory_at_attachment_name_fails_without_publishing_database() {
    let dir = TempDir::new("backup-push", "directory-blocks-file");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(local.join("files")).unwrap();
    std::fs::create_dir_all(to.join("files/attachment")).unwrap();
    std::fs::write(local.join("files/attachment"), b"attachment").unwrap();
    let written = copy(&local, THURSDAY, b"database");
    let (store, _) = crate::store::testing::store();
    let destinations = [path(&to)];
    push(
        &store,
        &destinations,
        &[],
        &written,
        &local.join("files"),
        Timestamp(THURSDAY),
        LIMITS,
        &WorkLog::default(),
    );
    assert!(
        !store
            .backup_pushes(&destinations)
            .unwrap()
            .last()
            .unwrap()
            .ok
    );
    assert!(to.join("files/attachment").is_dir());
    assert!(names(&to.join("daily")).is_empty());
}

#[test]
fn only_post_files_the_destination_lacks_are_copied() {
    let dir = TempDir::new("backup-push", "files");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(local.join("files")).unwrap();
    std::fs::create_dir_all(to.join("files")).unwrap();
    std::fs::write(local.join("files").join("aaa"), b"new here").unwrap();
    std::fs::write(local.join("files").join("bbb"), b"local bbb").unwrap();
    // Already there: never written again, even where it differs.
    std::fs::write(to.join("files").join("bbb"), b"away bbb").unwrap();
    let written = copy(&local, THURSDAY, b"copy");
    let (store, _) = crate::store::testing::store();
    push(
        &store,
        &[path(&to)],
        &[],
        &written,
        &local.join("files"),
        Timestamp(THURSDAY),
        LIMITS,
        &WorkLog::default(),
    );
    assert_eq!(names(&to.join("files")), ["aaa", "bbb"]);
    assert_eq!(
        std::fs::read(to.join("files").join("aaa")).unwrap(),
        b"new here"
    );
    assert_eq!(
        std::fs::read(to.join("files").join("bbb")).unwrap(),
        b"away bbb"
    );
}

#[test]
fn a_failed_destination_is_retried_and_one_that_worked_is_not() {
    let dir = TempDir::new("backup-push", "retry");
    let local = dir.join("local");
    std::fs::create_dir_all(&local).unwrap();
    // A destination under a file cannot be made.
    std::fs::write(dir.join("blocked"), b"a file").unwrap();
    let good = path(&dir.join("good"));
    let bad = path(&dir.join("blocked").join("away"));
    let destinations = [good.clone(), bad.clone()];
    let (store, _) = crate::store::testing::store();

    let first = Timestamp(THURSDAY);
    assert_eq!(due(&[], &destinations, first), destinations);
    let written = copy(&local, first.0, b"one");
    push(
        &store,
        &destinations,
        &[],
        &written,
        &local.join("files"),
        first,
        LIMITS,
        &WorkLog::default(),
    );
    let mut pushes = store.backup_pushes(&destinations).unwrap();
    // Recorded as each ends, in either order.
    pushes.sort_by_key(|push| !push.ok);
    assert_eq!(pushes.len(), 2);
    assert!(pushes[0].ok && !pushes[1].ok);
    assert!(pushes[1].error.is_some());

    // The next hourly backup pushes to the failed one only.
    let next = Timestamp(THURSDAY + HOUR_MS);
    assert_eq!(
        due(&pushes, &destinations, next),
        std::slice::from_ref(&bad)
    );

    // Once it works, neither is due until 24 hours after.
    std::fs::remove_file(dir.join("blocked")).unwrap();
    let written = copy(&local, next.0, b"two");
    push(
        &store,
        std::slice::from_ref(&bad),
        &[],
        &written,
        &local.join("files"),
        next,
        LIMITS,
        &WorkLog::default(),
    );
    let pushes = store.backup_pushes(&destinations).unwrap();
    assert!(pushes[2].ok);
    assert!(due(&pushes, &destinations, Timestamp(next.0 + HOUR_MS)).is_empty());
    // Each is due 24 hours after its own last push.
    assert_eq!(
        due(&pushes, &destinations, Timestamp(first.0 + DAY)),
        std::slice::from_ref(&good)
    );
    assert_eq!(
        due(&pushes, &destinations, Timestamp(next.0 + DAY)),
        destinations
    );
    // The one that worked the first time has its copy once.
    assert_eq!(names(&dir.join("good").join("daily")).len(), 1);
}

#[test]
fn a_failed_push_is_trouble_from_the_failure_until_a_push_there_works() {
    let destinations = ["a".to_string(), "b".to_string()];
    let at = |hours: i64| THURSDAY + hours * HOUR_MS;
    let mut pushes = vec![ok("a", at(0)), ok("b", at(0))];
    assert_eq!(
        trouble(&pushes, &destinations, &[], Timestamp(at(1))),
        Trouble::default()
    );

    pushes.extend([ok("a", at(24)), failed("b", at(24))]);
    let failing = Trouble {
        failing: Some((1, Timestamp(at(24)))),
        stale: None,
    };
    // At once, not after a wait.
    assert_eq!(
        trouble(&pushes, &destinations, &[], Timestamp(at(24))),
        failing
    );
    pushes.push(failed("b", at(25)));
    // Since the first failure, not the last.
    assert_eq!(
        trouble(&pushes, &destinations, &[], Timestamp(at(25))),
        failing
    );

    pushes.push(ok("b", at(26)));
    assert_eq!(
        trouble(&pushes, &destinations, &[], Timestamp(at(26))),
        Trouble::default()
    );
    assert_eq!(
        nightly(&pushes, &destinations),
        Nightly {
            at: Some(Timestamp(at(24))),
            ok: Some(true)
        }
    );
}

#[test]
fn no_push_that_worked_anywhere_in_25_hours_is_trouble() {
    let destinations = ["a".to_string()];
    let pushes = [ok("a", THURSDAY)];
    let before = Timestamp(THURSDAY + STALE_MS - 1);
    assert_eq!(trouble(&pushes, &destinations, &[], before).stale, None);
    let after = Timestamp(THURSDAY + STALE_MS);
    assert_eq!(
        trouble(&pushes, &destinations, &[], after).stale,
        Some(Timestamp(THURSDAY))
    );

    // None ever worked: since the first push.
    let pushes = [failed("a", THURSDAY), failed("a", THURSDAY + HOUR_MS)];
    let found = trouble(&pushes, &destinations, &[], after);
    assert_eq!(found.stale, Some(Timestamp(THURSDAY)));
    assert_eq!(found.failing, Some((1, Timestamp(THURSDAY))));
    assert_eq!(
        nightly(&pushes, &destinations),
        Nightly {
            at: None,
            ok: Some(false)
        }
    );
}

#[test]
fn no_destination_shows_no_nightly_and_no_trouble() {
    assert_eq!(nightly(&[ok("a", 1)], &[]), Nightly::default());
    assert_eq!(nightly(&[], &["a".to_string()]), Nightly::default());
    assert_eq!(
        trouble(&[], &["a".to_string()], &[], Timestamp(10 * DAY)),
        Trouble::default()
    );
}

#[test]
fn a_command_past_its_deadline_is_stopped_and_fails() {
    let started = Instant::now();
    let said = run_until(
        crate::testing::command("sleep").arg("5"),
        Instant::now() + Duration::from_millis(100),
        0,
    )
    .unwrap_err();
    assert!(said.contains("stopped"), "{said}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_destination_down_for_days_does_not_hold_back_a_healthy_one() {
    let (good, bad) = ("good".to_string(), "bad".to_string());
    let destinations = [good.clone(), bad.clone()];
    let pushes = [ok("good", THURSDAY), failed("bad", THURSDAY)];
    let now = Timestamp(THURSDAY + 2 * DAY);
    assert_eq!(due(&pushes, &destinations, now), destinations);
}

#[test]
fn a_deadline_stops_what_the_command_started_and_does_not_wait_on_its_pipes() {
    let started = Instant::now();
    // The shell exits at once; its background sleep holds the pipes open.
    let said = run_until(
        crate::testing::command("sh")
            .arg("-c")
            .arg("sleep 30 & echo $! ; sleep 30"),
        Instant::now() + Duration::from_millis(200),
        0,
    )
    .unwrap_err();
    assert!(said.contains("stopped"), "{said}");
    assert!(started.elapsed() < Duration::from_secs(3));
    // And one that exits while a descendant holds the pipes is not waited on.
    let started = Instant::now();
    let out = run_until(
        crate::testing::command("sh")
            .arg("-c")
            .arg("sleep 30 & echo $! > /dev/null; echo done"),
        Instant::now() + Duration::from_millis(300),
        1,
    );
    assert!(started.elapsed() < Duration::from_secs(5), "{out:?}");
    assert_eq!(out.unwrap(), "done\n");
}

#[test]
fn destinations_read_by_their_form() {
    assert_eq!(
        Destination::parse("rclone:b2:yard/backups/"),
        Destination::Rclone("b2:yard/backups".into())
    );
    assert_eq!(
        Destination::parse("vault:backups/yard"),
        Destination::Ssh {
            host: "vault".into(),
            dir: "backups/yard".into()
        }
    );
    assert_eq!(
        Destination::parse("/srv/backups"),
        Destination::Local("/srv/backups".into())
    );
    assert_eq!(quote("it's"), r"'it'\''s'");
}

#[test]
fn pruning_hourly_leaves_daily_and_weekly_alone() {
    let dir = TempDir::new("backup-push", "hourly-prune");
    let (local, to) = (dir.join("local"), dir.join("away"));
    std::fs::create_dir_all(&local).unwrap();
    let (store, _) = crate::store::testing::store();
    let destinations = [path(&to)];
    let mut sent = Vec::new();
    for hour in 0..8 {
        let at = SUNDAY + hour * HOUR_MS;
        let written = copy(&local, at, b"copy");
        // The first copy is the day's and the Sunday's.
        let daily: &[String] = if hour == 0 { &destinations } else { &[] };
        push(
            &store,
            daily,
            &destinations,
            &written,
            &local.join("files"),
            Timestamp(at),
            LIMITS,
            &WorkLog::default(),
        );
        sent.push(format!("yard-{at}.db.zst"));
    }
    assert_eq!(names(&to.join("hourly")), sent[2..]);
    assert_eq!(names(&to.join("daily")), sent[..1]);
    assert_eq!(names(&to.join("weekly")), sent[..1]);
}

#[test]
fn an_hourly_push_that_fails_is_trouble_the_daily_one_cannot_clear() {
    let destinations = ["a".to_string()];
    let lost = BackupPushed {
        hourly: true,
        ..failed("a", 1)
    };
    let pushes = [lost, ok("a", 2)];
    let found = |hourly: &[String]| trouble(&pushes, &destinations, hourly, Timestamp(3)).failing;
    assert_eq!(found(&destinations), Some((1, Timestamp(1))));
    // Taken off the hourly list, its old failure is no longer trouble.
    assert_eq!(found(&[]), None);
}

#[test]
fn a_stalled_hourly_push_holds_back_no_other_copy() {
    let dir = TempDir::new("backup-push", "stall");
    let local = dir.join("local");
    std::fs::create_dir_all(&local).unwrap();
    let (slow, other) = (dir.join("slow"), dir.join("other"));
    let written = copy(&local, THURSDAY, b"copy");
    let (store, _) = crate::store::testing::store();
    let daily = [path(&slow), path(&other)];
    STALL.set(path(&slow.join("hourly")));
    let limits = Limits {
        each: Duration::from_secs(3),
        ..LIMITS
    };
    push(
        &store,
        &daily,
        &daily[..1],
        &written,
        &local.join("files"),
        Timestamp(THURSDAY),
        limits,
        &WorkLog::default(),
    );
    let name = format!("yard-{THURSDAY}.db.zst");
    assert_eq!(names(&slow.join("daily")), std::slice::from_ref(&name));
    assert_eq!(names(&other.join("daily")), [name]);
    // The others are recorded without waiting for the stalled one.
    let pushes = store.backup_pushes(&daily).unwrap();
    let ended: Vec<_> = pushes.iter().map(|p| (p.hourly, p.ok)).collect();
    assert_eq!(ended, [(false, true), (false, true), (true, false)]);
}
