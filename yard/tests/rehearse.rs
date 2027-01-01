//! `yardd rehearse`: a build's start on a private copy of the newest hourly
//! backup, and that the install it reads its config from is left as it was.

use std::collections::BTreeMap;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use yard::ports::clock::SystemClock;
use yard::service::rehearse::{Reason, Rehearsal, Report, Step};
use yard::store::{NewTicket, Store, StoreError, TicketKind};
use yard::types::Tier;

use crate::{hermetic, restarts::harness::Yard};

/// The ticket state was kept by an older build.
const BEHIND: &str = "UPDATE ticket_state_version SET version = 0;";

/// An hourly backup of a store with one ticket, changed by `sql`. Returns
/// the backup's path.
fn back_up(yard: &Yard, name: &str, sql: &str) -> PathBuf {
    back_up_with_fold(yard, name, sql, false)
}

/// When requested, keep the newest pre-squash fixture's migration records so
/// the backup must fold them, even when no SQL migrations follow the baseline.
fn back_up_with_fold(yard: &Yard, name: &str, sql: &str, fold: bool) -> PathBuf {
    let made = yard.root.join("tmp/made.db");
    let store = Store::open(&made, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Kept in the backup".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap();
    store
        .append_event(
            ticket.id,
            "placed",
            &serde_json::json!({ "host": "lane-host" }),
        )
        .unwrap();
    drop(store);
    let conn = rusqlite::Connection::open(&made).unwrap();
    if fold {
        let before = rusqlite::Connection::open(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("store/src/store/testdata/pre_squash.db"),
        )
        .unwrap();
        let generation: i64 = before
            .query_row("PRAGMA application_id", [], |row| row.get(0))
            .unwrap();
        conn.execute("DELETE FROM migrations WHERE name = '0000_baseline'", [])
            .unwrap();
        let mut records = before
            .prepare("SELECT name, applied_at FROM migrations")
            .unwrap();
        let rows = records
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .unwrap();
        for row in rows {
            let (name, applied_at) = row.unwrap();
            conn.execute(
                "INSERT OR IGNORE INTO migrations (name, applied_at) VALUES (?1, ?2)",
                rusqlite::params![name, applied_at],
            )
            .unwrap();
        }
        conn.pragma_update(None, "application_id", generation)
            .unwrap();
    }
    conn.execute_batch(sql).unwrap();
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    drop(conn);
    let copy = yard.config.service.backup_dir.join(name);
    let bytes = std::fs::read(&made).unwrap();
    // `bulk::compress` names the size in the frame, as a real backup does.
    std::fs::write(&copy, zstd::bulk::compress(&bytes, 3).unwrap()).unwrap();
    std::fs::remove_file(&made).unwrap();
    copy
}

fn rehearse(yard: &Yard) -> Report {
    rehearsal(yard).run(&AtomicBool::new(false))
}

fn rehearsal(yard: &Yard) -> Rehearsal {
    Rehearsal {
        limit: Duration::from_secs(60),
        free: |_| Some(u64::MAX),
        ..Rehearsal::new(
            yard.root.join("yard.toml"),
            env!("CARGO_BIN_EXE_yardd").into(),
        )
    }
}

/// Write `text` as a program at `path`.
fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The reason and detail of a rehearsal that failed and left nothing.
fn failed(yard: &Yard, report: Report) -> (Reason, String) {
    assert!(!report.passed);
    assert!(!yard.root.join("yard-rehearsal").exists());
    let failure = report.failure.unwrap();
    (failure.reason, failure.detail)
}

/// Every path under `dir`, with its mode, change time and content.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (u32, i64, Vec<u8>)> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = path.symlink_metadata().unwrap();
        let content = match meta.is_file() {
            true => std::fs::read(&path).unwrap(),
            false => Vec::new(),
        };
        if meta.is_dir() {
            found.extend(tree(&path));
        }
        found.insert(path, (meta.mode(), meta.mtime_nsec(), content));
    }
    found
}

#[test]
fn a_good_build_passes_and_reaches_nothing_of_the_install() {
    let workers = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let worker_listen = workers.local_addr().unwrap();
    let mut yard = Yard::new("rehearse-good", 1, |text| {
        text.replace(
            "socket = \"yardd.sock\"\n",
            &format!("socket = \"yardd.sock\"\nworker_listen = \"{worker_listen}\"\n"),
        )
    });
    // Every program a lane, a push or GitHub would run says that it ran.
    let (bin, ran) = (yard.root.join("bin"), yard.root.join("ran"));
    std::fs::create_dir(&bin).unwrap();
    for program in ["git", "gh", "claude", "fiber", "ssh", "curl", "systemctl"] {
        let path = bin.join(program);
        let text = format!("#!/bin/sh\necho {program} >> '{}'\nexit 1\n", ran.display());
        script(&path, &text);
    }
    yard.edit_config(|text| {
        let line = text.lines().find(|line| line.starts_with("path = \"/"));
        let line = line.unwrap().to_string();
        text.replacen(&line, &format!("path = \"{}\"", bin.display()), 1)
    });
    // The live install: its store, its socket and its console's address.
    drop(yard.store());
    let console = std::net::TcpListener::bind(yard.listen()).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(&yard.config.service.socket).unwrap();

    let backup = back_up_with_fold(
        &yard,
        "yard-1766000000000.db.zst",
        &format!(
            "{BEHIND}
             INSERT INTO activations (role, subject_kind, subject_id, state, queued_at)
                VALUES ('chief', 'due', '1', 'queued', 1);
             INSERT INTO runs (ticket_id, host, started_at, after_seq) VALUES (1, 'lane-host', 1, 0);
             INSERT INTO jobs (run_id, kind, key, started_at) VALUES (1, 'build', 'queued-job', 1);
             INSERT INTO host_workers (host, version) VALUES ('lane-host', '1');
             INSERT INTO push_subscriptions (endpoint, p256dh, auth, label, bound_to, added_at)
                VALUES ('https://127.0.0.1:1/push', 'key', 'auth', 'phone', 'here', 1);"
        ),
        true,
    );
    // Store::open refuses both pending SQL migrations and pending folds.
    let check = yard.root.join("tmp/pending-check.db");
    let compressed = std::fs::read(&backup).unwrap();
    std::fs::write(&check, zstd::stream::decode_all(&compressed[..]).unwrap()).unwrap();
    assert!(
        matches!(
            Store::open(&check, Arc::new(SystemClock)),
            Err(StoreError::MigrationPending(_))
        ),
        "the rehearsal backup must have a pending SQL migration or fold"
    );
    std::fs::remove_file(check).unwrap();
    // Newer, and none of them a whole hourly copy.
    let backups = &yard.config.service.backup_dir;
    for name in [
        "yard-before-1767000000000.db.zst",
        "yard-1767000000000.db.zst.partial",
    ] {
        std::fs::write(backups.join(name), "not a store").unwrap();
    }
    let before = tree(&yard.root);

    let output = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .args(["rehearse", "--config"])
        .arg(yard.root.join("yard.toml"))
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    let report: Report = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report.passed);
    assert_eq!(report.failure, None);
    assert_eq!(report.backup.unwrap().name, "yard-1766000000000.db.zst");
    assert!(report.migration_ms.is_some());
    let steps: Vec<Step> = report.steps.iter().map(|timing| timing.step).collect();
    assert_eq!(
        steps,
        [
            Step::Unpack,
            Step::QuickCheck,
            Step::Migrate,
            Step::Start,
            Step::DatabaseCheck,
            Step::KeptState,
            Step::Reads,
        ]
    );
    assert!(
        !ran.exists(),
        "ran {}",
        std::fs::read_to_string(&ran).unwrap()
    );
    let after = tree(&yard.root);
    for (path, was) in &before {
        assert!(after.get(path) == Some(was), "changed: {}", path.display());
    }
    assert_eq!(after.len(), before.len());
    workers.set_nonblocking(true).unwrap();
    console.set_nonblocking(true).unwrap();
    socket.set_nonblocking(true).unwrap();
    assert!(workers.accept().is_err());
    assert!(console.accept().is_err());
    assert!(socket.accept().is_err());
}

#[test]
fn a_migration_that_fails_only_on_the_copys_data_is_named() {
    let yard = Yard::new("rehearse-migration", 1, |text| text);
    // The baseline's tables are already there, so applying it again fails.
    back_up(
        &yard,
        "yard-1766000000000.db.zst",
        "DELETE FROM migrations WHERE name = '0000_baseline';",
    );

    let (reason, detail) = failed(&yard, rehearse(&yard));

    assert_eq!(reason, Reason::Migration);
    assert!(detail.starts_with("migration 0000_baseline: "), "{detail}");
}

#[test]
fn a_data_step_that_fails_is_told_from_a_migration() {
    let yard = Yard::new("rehearse-data-step", 1, |text| text);
    back_up(
        &yard,
        "yard-1766000000000.db.zst",
        "UPDATE ticket_state_version SET version = 0;
         CREATE TRIGGER refuse BEFORE INSERT ON ticket_state
            BEGIN SELECT RAISE(ABORT, 'no state today'); END;",
    );

    let (reason, detail) = failed(&yard, rehearse(&yard));

    assert_eq!(reason, Reason::DataStep);
    assert!(detail.contains("no state today"), "{detail}");
}

#[test]
fn a_row_with_no_parent_fails_the_database_check() {
    let yard = Yard::new("rehearse-foreign-key", 1, |text| text);
    back_up(
        &yard,
        "yard-1766000000000.db.zst",
        "PRAGMA foreign_keys = OFF;
         INSERT INTO runs (ticket_id, host, started_at, after_seq) VALUES (99, 'lane-host', 1, 0);",
    );

    let (reason, detail) = failed(&yard, rehearse(&yard));

    assert_eq!(reason, Reason::DatabaseCheck);
    assert!(detail.contains("runs"), "{detail}");
}

#[test]
fn a_missing_or_damaged_backup_and_a_full_disk_each_say_so() {
    let yard = Yard::new("rehearse-backup", 1, |text| text);

    let (reason, detail) = failed(&yard, rehearse(&yard));
    assert_eq!(reason, Reason::NoBackup);
    assert!(detail.contains("`yard backup now`"), "{detail}");

    let copy = back_up(&yard, "yard-1766000000000.db.zst", "");
    let mut full = rehearsal(&yard);
    full.free = |_| Some(1_999_999);
    let (reason, detail) = failed(&yard, full.run(&AtomicBool::new(false)));
    assert_eq!(reason, Reason::NoSpace);
    assert!(detail.ends_with("which has 1 MB"), "{detail}");

    let whole = std::fs::read(&copy).unwrap();
    std::fs::write(&copy, &whole[..whole.len() / 2]).unwrap();
    let (reason, _) = failed(&yard, rehearse(&yard));
    assert_eq!(reason, Reason::BadBackup);

    // It unpacks, and what it holds is no store.
    std::fs::write(&copy, zstd::bulk::compress(&[7; 8192], 3).unwrap()).unwrap();
    let (reason, _) = failed(&yard, rehearse(&yard));
    assert_eq!(reason, Reason::BadBackup);
}

#[test]
fn past_the_limit_or_told_to_stop_it_kills_all_it_started() {
    let yard = Yard::new("rehearse-limit", 1, |text| text);
    back_up(&yard, "yard-1766000000000.db.zst", "");
    let (slow, pid) = (yard.root.join("slow"), yard.root.join("pid"));
    let text = format!(
        "#!/bin/sh\nsleep 600 &\necho $! > '{pid}.new'\nmv '{pid}.new' '{pid}'\nwait\n",
        pid = pid.display()
    );
    script(&slow, &text);
    // Left by a rehearsal that was itself killed.
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(yard.root.join("yard-rehearsal"))
        .unwrap();
    std::fs::write(yard.root.join("yard-rehearsal/yard.db"), "left").unwrap();

    for (stop, limit, reason) in [(false, 3, Reason::TimedOut), (true, 600, Reason::Stopped)] {
        let mut slowly = rehearsal(&yard);
        slowly.yardd = slow.clone();
        slowly.limit = Duration::from_secs(limit);
        let told = AtomicBool::new(false);
        let report = std::thread::scope(|scope| {
            let run = scope.spawn(|| slowly.run(&told));
            let until = Instant::now() + Duration::from_secs(60);
            while !pid.exists() && Instant::now() < until && !run.is_finished() {
                std::thread::sleep(Duration::from_millis(10));
            }
            told.store(stop, std::sync::atomic::Ordering::SeqCst);
            run.join().unwrap()
        });

        let (why, detail) = failed(&yard, report);
        assert_eq!(why, reason);
        let grandchild: i32 = std::fs::read_to_string(&pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // The start's last reading is named, where there is one to take.
        if cfg!(target_os = "linux") && why == Reason::TimedOut {
            assert!(detail.contains(&format!("({grandchild}, ")), "{detail}");
        }
        // A killed process with no parent left may wait a moment to be reaped.
        let until = Instant::now() + Duration::from_secs(30);
        // SAFETY: signal 0 only asks whether the process exists.
        while unsafe { libc::kill(grandchild, 0) } == 0 {
            assert!(Instant::now() < until, "the grandchild still runs");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_file(&pid).unwrap();
    }
}

#[test]
fn a_gzip_backups_size_is_read_from_all_of_it() {
    let yard = Yard::new("rehearse-gzip", 1, |text| text);
    let made = back_up(&yard, "yard-1766000000000.db.zst", "");
    let bytes = zstd::stream::decode_all(std::fs::File::open(&made).unwrap()).unwrap();
    std::fs::remove_file(&made).unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gzip, &bytes).unwrap();
    let mut gzip = gzip.finish().unwrap();
    // The last four bytes do not say the size, as in a copy past 4 GiB,
    // which is too slow to make here.
    gzip.extend([0; 4]);
    let backups = &yard.config.service.backup_dir;
    std::fs::write(backups.join("yard-1766000000000.db.gz"), gzip).unwrap();

    let mut full = rehearsal(&yard);
    full.free = |_| Some(1);
    assert_eq!(
        failed(&yard, full.run(&AtomicBool::new(false))).0,
        Reason::NoSpace
    );
    let report = rehearse(&yard);
    assert!(report.passed, "{:?}", report.failure);
}

#[test]
fn a_disk_that_stalls_holds_back_neither_the_limit_nor_a_stop() {
    let yard = Yard::new("rehearse-stalled", 1, |text| text);
    // A backup whose bytes never come: a pipe that nothing is written to.
    let pipe = yard
        .config
        .service
        .backup_dir
        .join("yard-1766000000000.db.zst");
    let made = hermetic::command("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());

    let mut command = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .args(["rehearse", "--config"])
        .arg(yard.root.join("yard.toml"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // It opens for writing only once the command reads it.
    let until = Instant::now() + Duration::from_secs(60);
    let open = || {
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
    };
    let held = loop {
        match open() {
            Ok(held) => break held,
            Err(error) => assert!(Instant::now() < until, "never read: {error}"),
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // SAFETY: signals the child just started, which is not yet reaped.
    unsafe { libc::kill(command.id() as i32, libc::SIGTERM) };
    let until = Instant::now() + Duration::from_secs(30);
    while command.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            command.kill().unwrap();
            panic!("a stop did not end it");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = command.wait_with_output().unwrap();
    let report: Report = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(failed(&yard, report).0, Reason::Stopped);

    let mut late = rehearsal(&yard);
    late.limit = Duration::from_secs(1);
    let report = late.run(&AtomicBool::new(false));
    assert_eq!(failed(&yard, report).0, Reason::TimedOut);
    drop(held);
}

#[test]
fn a_clean_up_that_stalls_ends_with_the_limit_and_says_what_is_left() {
    let yard = Yard::new("rehearse-clean-up", 1, |text| text);
    back_up(&yard, "yard-1766000000000.db.zst", "");
    let passes = yard.root.join("passes");
    script(&passes, "#!/bin/sh\necho '\"passed\"'\n");
    let mut stuck = rehearsal(&yard);
    stuck.yardd = passes;
    stuck.limit = Duration::from_secs(2);
    // A busy disk: the free-space check waits 9 s, past four times the limit,
    // with no processor ticks. Preparation's progress is a new reading each
    // time, and its ceiling is lifted, so only the stall rule judges it. The
    // clean-up's progress is constant: `remove` runs twice, first in preparation
    // (to clear an earlier directory) and then in the clean-up, so the second
    // call is the clean-up and is the one that stalls. No thread id is needed.
    static REMOVES: AtomicU64 = AtomicU64::new(0);
    static READS: AtomicU64 = AtomicU64::new(0);
    static CLEANING: AtomicBool = AtomicBool::new(false);
    stuck.preparing_ceiling = Some(Duration::from_secs(60));
    stuck.free = |_| {
        std::thread::sleep(Duration::from_secs(9));
        Some(u64::MAX)
    };
    stuck.watch_thread = |_, _| {
        let reading = match CLEANING.load(Ordering::SeqCst) {
            true => 0,
            false => READS.fetch_add(1, Ordering::SeqCst),
        };
        vec![(1, reading)]
    };
    stuck.grace = Duration::from_millis(100);
    stuck.remove = |dir| {
        if REMOVES.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(());
        }
        CLEANING.store(true, Ordering::SeqCst);
        while dir.exists() {
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    };

    let report = stuck.run(&AtomicBool::new(false));

    let failure = report.failure.unwrap();
    assert_eq!(failure.reason, Reason::Setup, "{}", failure.detail);
    assert!(
        failure.detail.contains(
            "no progress for 2 s during the clean-up; last reading (id, count): [(1, 0)]"
        ) && failure.detail.contains("was not removed"),
        "{}",
        failure.detail
    );
}

#[cfg(target_os = "linux")] // Progress is read from /proc (rehearse/progress.rs).
#[test]
fn a_start_that_ends_after_the_limit_while_moving_still_passes_its_clean_up() {
    use std::sync::{LazyLock, OnceLock};

    let yard = Yard::new("rehearse-late-start", 1, |text| text);
    back_up(&yard, "yard-1766000000000.db.zst", "");
    // The watch's time is one second for each child the start says has ended,
    // and the start runs its next child only once the watch has read that time.
    // So the watch sees each of seconds 0 to 7, past the 5 s limit and short of
    // the 20 s ceiling, however fast or slow the host is.
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    static STEPS: OnceLock<PathBuf> = OnceLock::new();
    let steps = STEPS.get_or_init(|| yard.root.join("steps"));
    std::fs::create_dir(steps).unwrap();
    let churn = yard.root.join("churn");
    let text = format!(
        "#!/bin/sh\nfor i in 0 1 2 3 4 5 6 7; do\n\
         until [ -e '{steps}'/read-$i ]; do sleep 0.01; done\n\
         sleep 0\n: > '{steps}'/ended-$i\ndone\necho '\"passed\"'\n",
        steps = steps.display()
    );
    script(&churn, &text);
    let mut late = rehearsal(&yard);
    late.yardd = churn;
    late.limit = Duration::from_secs(5);
    late.now = || {
        let steps = STEPS.get().unwrap();
        let ended = (0..8).take_while(|i| steps.join(format!("ended-{i}")).exists());
        let second = ended.count() as u64;
        std::fs::write(steps.join(format!("read-{second}")), "").unwrap();
        *BEGAN + Duration::from_secs(second)
    };

    let report = late.run(&AtomicBool::new(false));

    assert!(report.passed, "{:?}", report.failure.map(|f| f.detail));
    assert!(!yard.root.join("yard-rehearsal").exists());
}

#[test]
fn a_slow_preparation_that_keeps_moving_is_not_cut_at_the_limit() {
    let yard = Yard::new("rehearse-slow-prep", 1, |text| text);
    back_up(&yard, "yard-1766000000000.db.zst", "");
    let passes = yard.root.join("passes");
    script(&passes, "#!/bin/sh\necho '\"passed\"'\n");
    // The disk check takes 1.2 s, past the 500 ms limit. Its thread's progress
    // is a new reading each time, as a busy host's would be.
    static READS: AtomicU64 = AtomicU64::new(0);
    let mut slow = rehearsal(&yard);
    slow.yardd = passes;
    slow.limit = Duration::from_millis(500);
    slow.free = |_| {
        std::thread::sleep(Duration::from_millis(1200));
        Some(u64::MAX)
    };
    slow.watch_thread = |_, _| vec![(1, READS.fetch_add(1, Ordering::SeqCst))];

    let report = slow.run(&AtomicBool::new(false));

    assert!(report.passed, "{:?}", report.failure.map(|f| f.detail));
}

#[test]
fn a_starting_yardd_removes_what_a_killed_rehearsal_left_but_not_a_live_one() {
    let mut yard = Yard::new("rehearse-left", 1, |text| text);
    let left = yard.root.join("yard-rehearsal");
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("yard.db"), "left").unwrap();
    // As a rehearsal that runs holds it.
    let lock = std::fs::File::open(&*yard.root).unwrap();
    lock.lock().unwrap();

    yard.start();
    assert!(left.join("yard.db").exists());
    yard.kill();
    drop(lock);

    yard.start();
    assert!(!left.exists());
}
