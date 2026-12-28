//! The real `yardd` binary's own memory after concurrent console reads
//! (t-1495): under 150 MB of its own once they end, with a peak under 300 MB,
//! its first backup's compression included (t-1568). Serial console GET medians
//! on the same fixture and twice its ticket history are diagnostic (t-2136).
//! Run the diagnostic from `yard/` with:
//! `cargo test --test suite yardd_memory::console_read_timing_sweep -- --ignored --nocapture`.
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

/// 1,500 tickets, 200,000 events, 29,000 jobs, 20,000 posts and one console
/// session whose cookie is `sess`.
const ROWS: &str = "
BEGIN;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
INSERT INTO tickets (id, repo, title, body, state, kind, internal, created_at, visible)
SELECT i, 'example/widgets', 'ticket ' || i, replace(hex(zeroblob(1500)), '0', 'a'),
       CASE WHEN i > 1410 THEN 'open' ELSE 'closed' END, 'task', 0,
       unixepoch() * 1000, 1 FROM n;
INSERT INTO runs (id, ticket_id, host, started_at, ended_at, outcome)
SELECT id, id, 'lane-host', created_at, created_at, 'succeeded' FROM tickets;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 29000)
INSERT INTO jobs (id, run_id, kind, key, state, started_at, ended_at, model, family)
SELECT i, 1 + i % 1500, 'build', 'k' || i, 'succeeded',
       unixepoch() * 1000, unixepoch() * 1000, 'm', 'f' FROM n;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 200000)
INSERT INTO events (ticket_id, name, payload, at)
SELECT 1 + i % 1500, 'fix.evidence',
       json_object('job', 1, 'text', replace(hex(zeroblob(50 + i % 550)), '0', 'a')),
       unixepoch() * 1000 FROM n;
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 4000)
INSERT INTO posts (id, at, sender, addressee, kind, body, title)
SELECT i, unixepoch() * 1000, 'design', 'owner', 'post',
       replace(hex(zeroblob(500)), '0', 'a'), 'thread ' || i FROM n;
WITH RECURSIVE n(i) AS (VALUES (4001) UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
INSERT INTO posts (id, at, sender, addressee, kind, body, topic, reply_to)
SELECT i, unixepoch() * 1000, 'design', 'owner', 'post',
       replace(hex(zeroblob(400)), '0', 'a'), 1 + i % 4000, 1 + i % 4000 FROM n;
-- Populate the roots after the replies: their triggers then compute each
-- thread's final page once, rather than recomputing it on every reply.
INSERT INTO topic_roots (root) SELECT id FROM posts WHERE topic IS NULL;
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

fn fixture() -> (hermetic::TempDir, yard::config::Config, Daemon, String) {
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
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(&listen).is_err() {
        assert!(Instant::now() < deadline, "yardd did not listen");
        std::thread::sleep(Duration::from_millis(100));
    }

    (root, config, daemon, listen)
}

fn routes(config: &yard::config::Config) -> Vec<String> {
    let role = config.role_names().into_iter().next().unwrap();
    vec![
        "/api/system".to_owned(),
        "/api/settings".to_owned(),
        "/api/status".to_owned(),
        "/api/activity".to_owned(),
        "/api/tickets".to_owned(),
        "/api/roles".to_owned(),
        "/api/rounds".to_owned(),
        "/api/reports".to_owned(),
        "/api/reports/standing".to_owned(),
        "/api/needs-you".to_owned(),
        "/api/inbox".to_owned(),
        "/api/recent".to_owned(),
        "/api/topics".to_owned(),
        "/api/nav".to_owned(),
        "/api/search?q=thread".to_owned(),
        "/api/general/shelf".to_owned(),
        "/api/tickets/t-1".to_owned(),
        "/api/tickets/t-1/sessions".to_owned(),
        "/api/sessions/1/events?after=0".to_owned(),
        "/api/sessions/search?q=thread".to_owned(),
        format!("/api/roles/{role}"),
        format!("/api/roles/{role}/activations"),
        "/api/works/missing/shelf".to_owned(),
        format!("/api/direct/{role}"),
        format!("/api/direct/{role}/shelf"),
        "/api/topics/1".to_owned(),
        "/api/posts/1/history".to_owned(),
        "/api/picture".to_owned(),
        "/api/pictures/owner".to_owned(),
        "/api/files".to_owned(),
        "/api/files/missing".to_owned(),
        "/api/files/missing/text".to_owned(),
        "/files/missing".to_owned(),
        "/api/push".to_owned(),
    ]
}

fn checked_status(listen: &str, path: &str) -> String {
    let answer = get(listen, path);
    let status = answer.lines().next().unwrap();
    assert!(
        status.contains(" 200 ")
            || status.contains(" 400 ")
            || status.contains(" 404 ")
            || status.contains(" 405 "),
        "{path}: {answer:.300}"
    );
    status.to_owned()
}

#[test]
fn yardd_stays_within_its_memory_limits_under_concurrent_console_reads() {
    let started = Instant::now();
    let (_root, config, daemon, listen) = fixture();
    eprintln!(
        "memory phase fixture: {:.3}s",
        started.elapsed().as_secs_f64()
    );
    let pid = daemon.0.id();
    let started = Instant::now();
    let paths = ["/api/tickets", "/api/system", "/api/inbox", "/api/topics"];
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

    eprintln!(
        "memory phase concurrent reads: {:.3}s",
        started.elapsed().as_secs_f64()
    );
    let started = Instant::now();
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
    assert!(
        own < 150 && peak < 300,
        "yardd holds {own} MB of its own with no request open (limit 150), \
         and peaked at {peak} MB (limit 300)"
    );

    eprintln!(
        "memory phase backup and settling: {:.3}s",
        started.elapsed().as_secs_f64()
    );
    let started = Instant::now();
    for path in routes(&config) {
        checked_status(&listen, &path);
    }
    eprintln!(
        "memory phase route checks: {:.3}s",
        started.elapsed().as_secs_f64()
    );
}

#[test]
#[ignore = "diagnostic timing sweep; run by hand"]
fn console_read_timing_sweep() {
    let (_root, config, _daemon, listen) = fixture();
    // Serial HTTP measurements include admission, store opens, JSON and socket IO.
    // Keep time diagnostic, not a host-load-sensitive assertion.
    let routes = routes(&config);
    // Events are append-only, even in this test.
    for history in [200_000, 400_000] {
        if history == 400_000 {
            let db = rusqlite::Connection::open(&config.database).unwrap();
            db.execute_batch(
                "INSERT INTO events (ticket_id, name, payload, at)
                 SELECT ticket_id, name, payload, at FROM events;",
            )
            .unwrap();
        }
        for path in &routes {
            let status = checked_status(&listen, path);
            let mut samples = Vec::new();
            for _ in 0..5 {
                let started = Instant::now();
                let answer = get(&listen, path);
                samples.push(started.elapsed());
                assert_eq!(answer.lines().next().unwrap(), status, "{path}");
            }
            samples.sort_unstable();
            eprintln!(
                "console cost | {history} | {path} | {:.3} ms | {status}",
                samples[2].as_secs_f64() * 1000.0
            );
        }
    }
}
