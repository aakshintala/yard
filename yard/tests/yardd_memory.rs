//! The real `yardd` binary's own memory after concurrent console reads
//! (t-1495): under 150 MB of its own once they end, with a peak under 300 MB,
//! its first backup's compression included (t-1568).
#![cfg(target_os = "linux")]

use crate::hermetic;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yard::ports::clock::SystemClock;
use yard::store::Store;

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A live-sized store (D-1989-1): 13,300 posts, 2,800 decisions,
/// 31,700 jobs (22 running), 153,000 ticket events, 592,000 session events,
/// and 16,400 session runs. One console session has cookie `sess`.
/// Bodies vary in size; no private live-store material is used.
const ROWS: &str = "
BEGIN;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
INSERT INTO tickets (id, repo, title, body, state, kind, internal, created_at, visible)
SELECT i, 'example/widgets', 'ticket ' || i, replace(hex(zeroblob(1500)), '0', 'a'),
       CASE WHEN i > 1410 THEN 'open' ELSE 'closed' END, 'task', 0,
       unixepoch() * 1000, 1 FROM n;
INSERT INTO runs (id, ticket_id, host, started_at, ended_at, outcome)
SELECT id, id, 'lane-host', created_at, created_at, 'succeeded' FROM tickets;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 31700)
INSERT INTO jobs (id, run_id, kind, key, state, started_at, ended_at, model, family)
SELECT i, 1 + i % 1500, 'build', 'k' || i, 'succeeded',
       unixepoch() * 1000, unixepoch() * 1000, 'm', 'f' FROM n;
UPDATE jobs SET state = 'running', ended_at = NULL, handle = key, host = 'lane-host'
WHERE id > 31678;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 153000)
INSERT INTO events (ticket_id, name, payload, at)
SELECT 1 + i % 1500, 'fix.evidence',
       json_object('job', 1, 'text', replace(hex(zeroblob(50 + i % 550)), '0', 'a')),
       unixepoch() * 1000 FROM n;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 4000)
INSERT INTO posts (id, at, sender, addressee, kind, body, title)
SELECT i, unixepoch() * 1000, 'design', 'owner', 'post',
       replace(hex(zeroblob(500)), '0', 'a'), 'thread ' || i FROM n;
WITH RECURSIVE n(i) AS (VALUES (4001) UNION ALL SELECT i + 1 FROM n WHERE i < 13300)
INSERT INTO posts (id, at, sender, addressee, kind, body, topic, reply_to)
SELECT i, unixepoch() * 1000, 'design', 'owner', 'post',
       replace(hex(zeroblob(400)), '0', 'a'), 1 + i % 4000, 1 + i % 4000 FROM n;
-- Populate the roots after the replies: their triggers then compute each
-- thread's final page once, rather than recomputing it on every reply.
INSERT INTO topic_roots (root) SELECT id FROM posts WHERE topic IS NULL;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 2800)
INSERT INTO decisions (id, ticket_id, n, kind, text, at)
SELECT i, 1 + i % 1500, i, 'team',
       'Keep the existing behaviour. ' || replace(hex(zeroblob(200 + i % 800)), '0', 'a'),
       unixepoch() * 1000 FROM n;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 16400)
INSERT INTO session_runs (id, job, ticket, kind, harness, model, started_at, ended_at, events)
SELECT i, 'k' || i, 1 + i % 1500, 'build', 'fiber', 'm',
       unixepoch() * 1000, unixepoch() * 1000, 36 FROM n;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 592000)
INSERT INTO session_events (run, n, at, kind, text, meta)
SELECT 1 + (i - 1) % 16400, 1 + (i - 1) / 16400, unixepoch() * 1000,
       CASE WHEN i % 3 = 0 THEN 'tool' ELSE 'assistant' END,
       'Working on the ticket. ' || replace(hex(zeroblob(100 + i % 900)), '0', 'a'), '{}'
FROM n;
INSERT INTO owner_credentials (id, credential_id, passkey, label, created_at)
VALUES (1, 'x', '{}', 'm', unixepoch() * 1000);
COMMIT;
";

fn get(listen: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(listen).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {listen}\r\nCookie: yard_session=sess\r\n\
         Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    String::from_utf8_lossy(&answer).into_owned()
}

/// A field of `/proc/<pid>/status`, in kB.
fn status_kb(pid: u32, field: &str) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|line| line.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn yardd_stays_within_its_memory_limits_under_concurrent_console_reads() {
    let root = hermetic::TempDir::new("yardd", "memory");
    for sub in [
        "clones",
        "worktrees",
        "jobs",
        "tmp",
        "backups",
        "run",
        "keys",
    ] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    hermetic::no_rustc_wrapper(&root);
    let listen = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    let example = include_str!("../yard.example.toml");
    let repo = example.find("[repos.\"example/widgets\"]").unwrap();
    let hosts = example.find("[hosts.lane-host]").unwrap();
    let briefs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = [&example[..repo], "[repos]\n\n", &example[hosts..]]
        .concat()
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let text = format!("{text}\n[console]\nlisten = \"{listen}\"\n");
    std::fs::write(root.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &root).unwrap();
    drop(Store::open(&config.database, Arc::new(SystemClock)).unwrap());
    let db = rusqlite::Connection::open(&config.database).unwrap();
    db.execute_batch(ROWS).unwrap();
    // The bulk order must still leave the same page cursors as incremental
    // inserts. The endpoint reads these cached facts under load below.
    let stale: i64 = db
        .query_row(
            "SELECT count(*) FROM topic_last t JOIN topic_page_facts f ON f.root = t.root \
             WHERE t.last_id != f.last_id OR t.closed_id IS NOT f.closed_id \
                OR t.read_id != f.read_id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stale, 0, "fixture page cursors are stale");
    let session: String = ring::digest::digest(&ring::digest::SHA256, b"sess")
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    db.execute(
        "INSERT INTO console_sessions (hash, credential, created_at, expires_at)
         VALUES (?1, 1, 0, 9999999999999)",
        [session],
    )
    .unwrap();
    drop(db);

    let log = std::fs::File::create(root.join("yardd.log")).unwrap();
    let mut command = hermetic::command(env!("CARGO_BIN_EXE_yardd"));
    let daemon = Daemon(
        command
            .arg("--config")
            .arg(root.join("yard.toml"))
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let pid = daemon.0.id();
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(&listen).is_err() {
        assert!(Instant::now() < deadline, "yardd did not listen");
        std::thread::sleep(Duration::from_millis(100));
    }

    let paths = ["/api/tickets", "/api/system", "/api/inbox", "/api/topics"];
    for path in paths {
        let answer = get(&listen, path);
        assert!(answer.starts_with("HTTP/1.1 200"), "{path}: {answer:.300}");
    }
    std::thread::scope(|scope| {
        for client in 0..16 {
            let listen = &listen;
            scope.spawn(move || {
                for turn in 0..24 {
                    let path = paths[(client + turn) % paths.len()];
                    let answer = get(listen, path);
                    assert!(answer.starts_with("HTTP/1.1 200"), "{path}: {answer:.300}");
                }
            });
        }
    });

    // The backup yardd starts with is part of the peak, so it is waited for.
    let deadline = Instant::now() + Duration::from_secs(120);
    let backed_up = || {
        std::fs::read_dir(&config.service.backup_dir)
            .unwrap()
            .any(|entry| {
                let name = entry.unwrap().file_name();
                name.to_string_lossy().ends_with(".db.zst")
            })
    };
    while !backed_up() {
        assert!(Instant::now() < deadline, "yardd wrote no backup");
        std::thread::sleep(Duration::from_millis(100));
    }

    // The last answers are freed just after their clients have read them.
    let deadline = Instant::now() + Duration::from_secs(30);
    let own = loop {
        let own = status_kb(pid, "RssAnon:") / 1024;
        if own < 150 || Instant::now() >= deadline {
            break own;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let peak = status_kb(pid, "VmHWM:") / 1024;
    eprintln!(
        "memory console: now={own} MiB peak={peak} MiB threads={}",
        status_kb(pid, "Threads:")
    );
    assert!(
        own < 150 && peak < 300,
        "yardd holds {own} MB of its own with no request open (limit 150), \
         and peaked at {peak} MB (limit 300)"
    );
}
