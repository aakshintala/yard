//! `scripts/check-direct-migration.sh` (t-1974) on a made-up store: the
//! counts before and after the Direct migration, the files it refuses, and
//! the posts it names when a migration loses something.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};
use std::process::Output;

use rusqlite::Connection;

const YARD: &str = env!("CARGO_BIN_EXE_yard");
/// Every made-up post holds this, so any text in the output shows.
const TEXT: &str = "do not print me";

fn dir(name: &str) -> PathBuf {
    let dir = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A post of the made-up store. `topic` and `reply_to` of 0 are none.
fn post(db: &Connection, id: i64, from: &str, to: &str, kind: &str, topic: i64, reply_to: i64) {
    db.execute(
        "INSERT INTO posts (id, at, sender, addressee, kind, reply_to, body, topic)
         VALUES (?1, ?1, ?2, ?3, ?4, NULLIF(?5, 0), ?6, NULLIF(?7, 0))",
        rusqlite::params![id, from, to, kind, reply_to, TEXT, topic],
    )
    .unwrap();
    if topic == 0 {
        db.execute("INSERT OR IGNORE INTO topic_roots (root) VALUES (?1)", [id])
            .unwrap();
    }
}

/// A store as it was before the Direct migration, where the owner has read up
/// to message 7:
///
/// - 1 is the standing topic's root;
/// - 2 a message with replies 3 and 4, its thread read up to 4;
/// - 5 a message with no reply, marked unread;
/// - 6 an open question to the owner, and 7 one answered by 8;
/// - 9 a message from the role, unread, whose reply 10 was read;
/// - 11 a message split out earlier, with the unread reply 12;
/// - 13 the owner's newest message, which never reached the role.
fn store(dir: &Path) -> PathBuf {
    let path = dir.join("copy.db");
    std::fs::write(&path, "").unwrap();
    let made = hermetic::command(YARD)
        .arg("migrate-copy")
        .arg(&path)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    std::fs::remove_file(dir.join("copy.db.lock")).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "DELETE FROM migrations WHERE name LIKE '%\\_direct\\_threads%' ESCAPE '\\';
         DROP TABLE moved_conversations;",
    )
    .unwrap();
    post(&db, 1, "yardd", "chief", "post", 0, 0);
    db.execute_batch(
        "INSERT INTO standing_topics (role, topic, at) VALUES ('chief', 1, 1);
         INSERT INTO subscriptions (topic, name, since) VALUES (1, 'owner', 1), (1, 'chief', 1);",
    )
    .unwrap();
    post(&db, 2, "owner", "chief", "post", 1, 1);
    post(&db, 3, "chief", "owner", "post", 1, 2);
    post(&db, 4, "chief", "owner", "post", 1, 3);
    post(&db, 5, "chief", "owner", "post", 1, 1);
    post(&db, 6, "chief", "owner", "question", 1, 1);
    post(&db, 7, "chief", "owner", "question", 1, 1);
    post(&db, 8, "owner", "chief", "answer", 1, 7);
    post(&db, 9, "chief", "owner", "post", 1, 1);
    post(&db, 10, "chief", "owner", "post", 1, 9);
    post(&db, 11, "owner", "chief", "post", 0, 1);
    post(&db, 12, "chief", "owner", "post", 11, 11);
    post(&db, 13, "owner", "chief", "post", 1, 1);
    db.execute_batch(
        "INSERT INTO direct_splits (root, role) VALUES (11, 'chief');
         INSERT INTO subscriptions (topic, name, since) VALUES (11, 'owner', 11), (11, 'chief', 11);
         INSERT INTO reads (topic, post, at, marked) VALUES
             (1, 7, 7, NULL), (2, 4, 7, NULL), (5, 5, 7, 7), (9, 10, 10, NULL);
         INSERT INTO post_pickups (post, role, at) VALUES (2, 'chief', 3), (8, 'chief', 9), (11, 'chief', 12);",
    )
    .unwrap();
    path
}

/// A `PATH` whose `python3` is the host's, but with `tomllib` made
/// unimportable, as on Python before 3.11. Checked here, so the test means
/// what it says.
fn without_tomllib(dir: &Path) -> std::ffi::OsString {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    let real = hermetic::find_tool("python3").expect("python3 is on PATH");
    let bin = dir.join("no-tomllib");
    std::fs::create_dir_all(&bin).unwrap();
    let shim = bin.join("python3");
    let script = format!(
        "#!/bin/sh\nwhile [ \"$1\" = -I ]; do shift; done\n[ \"$1\" = - ] && shift\n\
         exec '{}' -I -c 'import sys\nsys.modules[\"tomllib\"] = None\n\
         exec(compile(sys.stdin.read(), \"<stdin>\", \"exec\"), {{\"__name__\": \"__main__\"}})' \"$@\"\n",
        real.display()
    );
    std::fs::write(&shim, script).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut probe = hermetic::command(&shim)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    probe
        .stdin
        .take()
        .unwrap()
        .write_all(b"import tomllib\n")
        .unwrap();
    let probed = probe.wait_with_output().unwrap();
    assert!(!probed.status.success(), "tomllib imports under the shim");

    std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(hermetic::SYSTEM_PATH)))
        .unwrap()
}

/// A `PATH` whose `python3` is the newest `python3.N` (N >= 11) the host
/// has, or None when it has none.
fn newer_python(dir: &Path) -> Option<std::ffi::OsString> {
    use std::os::unix::fs::PermissionsExt;

    let real = (11..=20)
        .rev()
        .find_map(|minor| hermetic::find_tool(&format!("python3.{minor}")))?;
    let bin = dir.join("newer-python");
    std::fs::create_dir_all(&bin).unwrap();
    let shim = bin.join("python3");
    std::fs::write(
        &shim,
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", real.display()),
    )
    .unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    Some(
        std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(hermetic::SYSTEM_PATH)),
        )
        .unwrap(),
    )
}

fn check(yard: &str, dir: &Path, given: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/scripts/check-direct-migration.sh"
    );
    let mut command = hermetic::command("bash");
    command
        .args([script, given])
        .env("YARD", yard)
        .env("TMPDIR", dir)
        .env_remove("YARD_CONFIG");
    for (name, value) in env {
        command.env(name, value);
    }
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().unwrap();
    let text = [stdout, stderr].map(|out| String::from_utf8(out).unwrap());
    let text = text.concat();
    assert!(!text.contains(TEXT), "{text}");
    (status.code(), text)
}

/// The two counts the script printed for `name`.
fn row(text: &str, name: &str) -> (u32, u32) {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name} in {text}"));
    let mut counts = line.split_whitespace().map(|n| n.parse().unwrap());
    (counts.next().unwrap(), counts.next().unwrap())
}

/// `yard` that runs `sql` on the copy once it is migrated.
fn yard_that(dir: &Path, sql: &str) -> String {
    let path = dir.join("yard");
    let script = format!(
        "#!/bin/sh\n\"{YARD}\" \"$@\" || exit 1\npython3 -I -c 'import sqlite3, sys\n\
         db = sqlite3.connect(sys.argv[1])\ndb.executescript(\"{sql}\")' \"$2\"\n"
    );
    std::fs::write(&path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_str().unwrap().to_string()
}

#[test]
fn the_counts_match_and_the_given_file_is_not_touched() {
    let dir = dir("check-direct-same");
    let path = store(&dir);
    let was = std::fs::read(&path).unwrap();
    let (code, text) = check(YARD, &dir, path.to_str().unwrap(), &[]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(row(&text, "posts in all"), (13, 13));
    assert_eq!(row(&text, "marked unread by owner"), (1, 1));
    assert_eq!(row(&text, "open questions"), (1, 1));
    // The owner's 13 never reached the role.
    assert_eq!(row(&text, "unread to chief"), (1, 1));
    // 9 is unread and its reply 10 read, which one read mark can't hold; 12
    // is unread in the thread split earlier.
    assert_eq!(row(&text, "unread to owner"), (2, 2));
    assert!(
        text.contains("marked unread to keep 1 posts unread: P-9"),
        "{text}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), was);
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    // No temporary copy, `-wal` or lock is left.
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn a_backup_is_unpacked_and_a_migrated_store_proves_nothing() {
    let dir = dir("check-direct-zst");
    let path = store(&dir);
    let packed = dir.join("yard-1.db.zst");
    let done = hermetic::command("zstd")
        .args(["-q", path.to_str().unwrap(), "-o"])
        .arg(&packed)
        .output();
    // zstd is on the machines that hold backups, not on every one that tests.
    if done.is_ok_and(|done| done.status.success()) {
        let (code, text) = check(YARD, &dir, packed.to_str().unwrap(), &[]);
        assert_eq!(code, Some(0), "{text}");
    }
    let migrated = hermetic::command(YARD)
        .arg("migrate-copy")
        .arg(&path)
        .output()
        .unwrap();
    assert!(migrated.status.success(), "{migrated:?}");
    let (code, text) = check(YARD, &dir, path.to_str().unwrap(), &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("not pending"), "{text}");
}

#[test]
fn a_difference_fails_and_names_the_posts() {
    let dir = dir("check-direct-differs");
    let path = store(&dir);
    for (sql, line) in [
        (
            "UPDATE reads SET post = 12 WHERE topic = 11; INSERT OR IGNORE INTO reads (topic, post, at) VALUES (11, 12, 12)",
            "DIFFERENT unread to owner, only before: P-12",
        ),
        (
            "DELETE FROM reads WHERE topic = 2",
            "DIFFERENT unread to owner, only after: P-3 P-4",
        ),
        (
            "UPDATE reads SET marked = NULL WHERE topic = 5",
            "DIFFERENT marked unread by owner, only before: P-5",
        ),
        (
            "UPDATE reads SET marked = 1 WHERE topic = 2",
            "DIFFERENT marked unread by owner, only after: P-2",
        ),
        (
            "INSERT INTO post_pickups (post, role, at) VALUES (13, 'chief', 14)",
            "DIFFERENT unread to chief, only before: P-13",
        ),
        (
            "UPDATE posts SET reply_to = 6, topic = 6 WHERE id = 8",
            "DIFFERENT open questions, only after: P-7",
        ),
    ] {
        // Inside sh's single quotes and Python's double quotes.
        let yard = yard_that(&dir, &sql.replace('\'', "'\\''"));
        let (code, text) = check(&yard, &dir, path.to_str().unwrap(), &[]);
        assert_eq!(code, Some(1), "{sql}: {text}");
        assert!(text.contains(line), "{sql}: {text}");
    }
}

#[test]
fn the_live_store_is_refused_by_path_by_link_and_by_its_lock() {
    let dir = dir("check-direct-live");
    let path = store(&dir);
    let given = path.to_str().unwrap();
    let (code, text) = check(YARD, &dir, "/var/lib/yard/yard.db", &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("that is the live store"), "{text}");

    let config = dir.join("yard.toml");
    std::fs::write(&config, format!("database = \"{given}\"\n")).unwrap();
    let link = dir.join("link.db");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let link = link.to_str().unwrap();
    // With a newer Python the config's store is refused by path. Without
    // tomllib the run is refused for want of Python 3.11, and that is checked
    // every time.
    if let Some(path_var) = newer_python(&dir) {
        let path_var = path_var.to_str().unwrap();
        let env = [
            ("YARD_CONFIG", config.to_str().unwrap()),
            ("PATH", path_var),
        ];
        for name in [given, link] {
            let (code, text) = check(YARD, &dir, name, &env);
            assert_eq!(code, Some(2), "{text}");
            assert!(text.contains("that is the live store"), "{text}");
        }
    }
    let blocked = without_tomllib(&dir);
    let blocked = blocked.to_str().unwrap();
    let env = [("YARD_CONFIG", config.to_str().unwrap()), ("PATH", blocked)];
    for name in [given, link] {
        let (code, text) = check(YARD, &dir, name, &env);
        assert_eq!(code, Some(2), "{text}");
        assert!(text.contains("needs Python 3.11"), "{text}");
    }

    let lock = std::fs::File::create(dir.join("copy.db.lock")).unwrap();
    lock.lock().unwrap();
    let (code, text) = check(YARD, &dir, given, &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("a running yardd holds"), "{text}");
}

#[test]
fn an_unreadable_config_is_refused_with_or_without_tomllib() {
    let dir = dir("check-direct-config");
    let path = store(&dir);
    let given = path.to_str().unwrap();
    let other = dir.join("elsewhere.db");
    let other = other.to_str().unwrap();
    // The first `database` points elsewhere, so a reader that stops at the
    // first one would go on to check the given copy.
    let configs = [
        format!("database = \"{other}\"\nnot valid TOML\n"),
        format!("database = \"{other}\"\ndatabase = \"{given}\"\n"),
    ];
    let blocked = without_tomllib(&dir);
    let blocked = blocked.to_str().unwrap();
    for (index, text) in configs.iter().enumerate() {
        let config = dir.join(format!("bad-{index}.toml"));
        std::fs::write(&config, text).unwrap();
        let config = config.to_str().unwrap();
        if let Some(path_var) = newer_python(&dir) {
            let path_var = path_var.to_str().unwrap();
            let env = [("YARD_CONFIG", config), ("PATH", path_var)];
            let (code, text) = check(YARD, &dir, given, &env);
            assert_eq!(code, Some(2), "{index}: {text}");
            assert!(
                text.contains("cannot read the store's path"),
                "{index}: {text}"
            );
        }
        let env = [("YARD_CONFIG", config), ("PATH", blocked)];
        let (code, text) = check(YARD, &dir, given, &env);
        assert_eq!(code, Some(2), "{index}: {text}");
        assert!(text.contains("needs Python 3.11"), "{index}: {text}");
    }
}
