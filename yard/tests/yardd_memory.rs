//! The real `yardd` binary's own memory after concurrent console reads
//! (t-1495): under 150 MB of its own once they end, with a peak under 300 MB,
//! its first backup's compression included (t-1568). Serial console GET medians
//! on the same fixture and twice its ticket history are diagnostic (t-2136).
//! Run the diagnostic from `yard/` with:
//! `cargo test --test suite yardd_memory::console_read_timing_sweep -- --ignored --nocapture`.
#![cfg(target_os = "linux")]

use crate::hermetic;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yard::cli::{BuildCommand, Command, SlotCommand, WaitArgs};
use yard::ports::clock::SystemClock;
use yard::service::server::Request;
use yard::store::Store;

struct Daemon(Child, std::path::PathBuf);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        if let Ok(log) = std::fs::read_to_string(&self.1) {
            eprintln!("daemon diagnostics:\n{log}");
        }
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
UPDATE jobs SET state = NULL, ended_at = NULL, handle = key, host = 'lane-host', briefed_at = 0
WHERE id > 31678;
UPDATE runs SET ended_at = NULL, outcome = NULL
WHERE id IN (SELECT run_id FROM jobs WHERE state IS NULL);
UPDATE tickets SET state = 'open'
WHERE id IN (SELECT ticket_id FROM runs WHERE outcome IS NULL);
WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 153000)
INSERT INTO events (ticket_id, name, payload, at)
SELECT 1 + i % 1500, 'fix.evidence',
       json_object('job', 1, 'text', replace(hex(zeroblob(50 + i % 550)), '0', 'a')),
       unixepoch() * 1000 FROM n;
-- Written past the store's own appends: yardd's start fills the state.
UPDATE ticket_state_version SET version = 0;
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
INSERT INTO decisions (id, ticket_id, n, kind, text, at, decided_by, ratified_by, ratified_at)
SELECT i, 1 + i % 1500, i, 'team',
       'Keep the existing behaviour. ' || replace(hex(zeroblob(200 + i % 800)), '0', 'a'),
       unixepoch() * 1000, 'flywheel', 'switchyard', unixepoch() * 1000 FROM n;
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
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(120)))
        .unwrap();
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

fn sample(pid: u32, stage: &str) {
    let smaps = std::fs::read_to_string(format!("/proc/{pid}/smaps")).unwrap();
    let mut mapping = "";
    let mut pools = Vec::new();
    for line in smaps.lines() {
        if line
            .split_whitespace()
            .next()
            .is_some_and(|word| word.contains('-'))
        {
            mapping = line;
        }
        if let Some(kb) = line.strip_prefix("Anonymous:") {
            let kb: u64 = kb.split_whitespace().next().unwrap().parse().unwrap();
            if kb >= 1024 {
                pools.push((mapping, kb));
            }
        }
    }
    eprintln!(
        "memory {stage}: RssAnon={} KiB VmHWM={} KiB Threads={} anonymous-pools={pools:?}",
        status_kb(pid, "RssAnon:"),
        status_kb(pid, "VmHWM:"),
        status_kb(pid, "Threads:")
    );
}

fn allocator_sample(listen: &str, phase: &str) {
    let response = get(listen, "/api/status");
    let body = response.split_once("\r\n\r\n").unwrap().1;
    let value: serde_json::Value = serde_json::from_str(body).unwrap();
    eprintln!("allocator {phase}: {}", value["memory"]);
}

struct Worker {
    stream: TcpStream,
    thread: Option<std::thread::JoinHandle<()>>,
    sends: Arc<std::sync::atomic::AtomicUsize>,
}

impl Worker {
    fn connect(listen: &str, token: &str, host: &str) -> Self {
        use yard::worker::protocol::{BUILD, JobDirState, JobEntry, Message, VERSION};
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut stream = loop {
            match TcpStream::connect(listen) {
                Ok(stream) => break stream,
                Err(error) => {
                    assert!(Instant::now() < deadline, "worker connect: {error}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        let register = Message::Register {
            host: host.to_string(),
            token: token.to_string(),
            version: VERSION.to_string(),
            build: BUILD.to_string(),
            clones: "clones".into(),
            worktrees: "worktrees".into(),
            guards: Some(Vec::new()),
            update: None,
            pinned: false,
            tools: None,
            scope: Default::default(),
            jobs: (31679..=if host == "lane-host" { 31700 } else { 31678 })
                .map(|id| JobEntry {
                    key: format!("k{id}"),
                    state: JobDirState::Running,
                    tools: None,
                })
                .collect(),
        };
        stream.write_all(register.line().as_bytes()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let registered = yard::worker::read(&mut reader).unwrap().unwrap();
        assert!(
            matches!(registered, Message::Registered { .. }),
            "{registered:?}"
        );
        stream
            .write_all(
                Message::Capacity {
                    lanes: Some(0),
                    builds: Some(0),
                    jobs: Some(22),
                    repos: vec!["example/widgets".to_string()],
                    only_marked: false,
                    refuse_harness: Vec::new(),
                    check_env: Vec::new(),
                    test_threads: None,
                    os: Some("linux".to_string()),
                    split: false,
                }
                .line()
                .as_bytes(),
            )
            .unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let sends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = sends.clone();
        let mut writer = stream.try_clone().unwrap();
        let thread = std::thread::spawn(move || {
            let mut seq = 0;
            loop {
                seq += 1;
                if writer
                    .write_all(
                        Message::Heartbeat {
                            seq,
                            running: 22,
                            gauges: None,
                            guards: Some(Vec::new()),
                        }
                        .line()
                        .as_bytes(),
                    )
                    .is_err()
                {
                    break;
                }
                match yard::worker::read(&mut reader) {
                    Ok(Some(message)) => {
                        let ok = match &message {
                            Message::Send { .. } => {
                                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                serde_json::json!("sent")
                            }
                            Message::Cache {
                                call: yard::worker::protocol::CacheCall::SlotDirs,
                                ..
                            } => serde_json::json!([]),
                            Message::Tokens { .. } => serde_json::json!(37),
                            _ => serde_json::Value::Null,
                        };
                        // A git call is never answered, so the pass that
                        // made it stays under way.
                        if let Some(id) = message.id()
                            && !matches!(message, Message::Git { .. })
                            && writer
                                .write_all(Message::Reply { id, ok }.line().as_bytes())
                                .is_err()
                        {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
                // HeartbeatAck has no call id and never needs an answer.
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Self {
            stream,
            thread: Some(thread),
            sends,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        eprintln!(
            "worker delivered {} messages",
            self.sends.load(std::sync::atomic::Ordering::Relaxed)
        );
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        self.thread.take().unwrap().join().unwrap();
    }
}

fn fixture() -> (
    hermetic::TempDir,
    yard::config::Config,
    Daemon,
    String,
    Vec<Worker>,
) {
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
    let console_only = hermetic::opt_in("YARD_MEMORY_CONSOLE_ONLY").is_some();
    let no_worker = hermetic::opt_in("YARD_MEMORY_NO_WORKER").is_some();
    let worker_listen = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    let text = if console_only {
        [&example[..repo], "[repos]\n\n", &example[hosts..]].concat()
    } else {
        example.to_string()
    };
    let text = text
        .replace("tick_secs = 30", "tick_secs = 2")
        .replace("wait_secs = 60", "wait_secs = 2")
        .replace(
            "worker_listen = \"100.64.0.1:7879\"",
            &format!("worker_listen = {worker_listen:?}"),
        )
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let scaled = hermetic::opt_in("YARD_MEMORY_LIVE_SCALE").is_some();
    let mut text = format!("{text}\n[console]\nlisten = \"{listen}\"\n");
    if scaled {
        for n in 1..=32 {
            text += &format!(
                "\n[hosts.worker-{n}]\nlanes = 2\nbuilds = 1\nworker_token = \"keys/lane-host.token\"\n"
            );
        }
    }
    std::fs::write(root.join("yard.toml"), &text).unwrap();
    const TOKEN: &str = "memory-fixture-worker-token-0000000000";
    std::fs::write(root.join("keys/lane-host.token"), TOKEN).unwrap();
    let config = yard::config::Config::parse(&text, &root).unwrap();
    drop(Store::open(&config.database, Arc::new(SystemClock)).unwrap());
    let db = rusqlite::Connection::open(&config.database).unwrap();
    db.execute_batch(ROWS).unwrap();
    if scaled {
        db.execute_batch(
            "UPDATE tickets SET state = 'open' WHERE id > 900;
             INSERT INTO events (ticket_id, name, payload, at)
                 SELECT ticket_id, name, payload, at FROM events;
             INSERT INTO events (ticket_id, name, payload, at)
                 SELECT ticket_id, name, payload, at FROM events;",
        )
        .unwrap();
    }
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
    // One lane token per running job, so it can wait for a build slot.
    let jobs: Vec<(i64, i64)> = db
        .prepare(
            "SELECT j.id, r.ticket_id FROM jobs j JOIN runs r ON r.id = j.run_id
             WHERE j.state IS NULL ORDER BY j.id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for (job, ticket) in jobs {
        let hash: String = ring::digest::digest(&ring::digest::SHA256, lane_token(job).as_bytes())
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        db.execute(
            "INSERT INTO tokens (identity, hash, ticket_id, created_at) VALUES (?1, ?2, ?3, 0)",
            rusqlite::params![format!("lane:t-{ticket}"), hash, ticket],
        )
        .unwrap();
    }
    drop(db);

    let log = std::fs::File::create(root.join("yardd.log")).unwrap();
    let mut command = hermetic::command(env!("CARGO_BIN_EXE_yardd"));
    if hermetic::opt_in("YARD_MEMORY_TWO_ARENAS").is_some() {
        command.env("MALLOC_ARENA_MAX", "2");
    }
    let daemon = Daemon(
        command
            .arg("--config")
            .arg(root.join("yard.toml"))
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
        root.join("yardd.log"),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(&listen).is_err() {
        assert!(Instant::now() < deadline, "yardd did not listen");
        std::thread::sleep(Duration::from_millis(100));
    }

    let pid = daemon.0.id();
    sample(pid, "started");
    let mut worker = Vec::new();
    if !console_only && !no_worker {
        worker.push(Worker::connect(&worker_listen, TOKEN, "lane-host"));
        if scaled {
            for n in 1..=32 {
                worker.push(Worker::connect(
                    &worker_listen,
                    TOKEN,
                    &format!("worker-{n}"),
                ));
            }
        }
    }
    // Observe real delivery rather than assuming a fixed number of turns
    // is enough when the host is busy.
    if let Some(worker) = worker.first() {
        let deadline = Instant::now() + Duration::from_secs(60);
        while worker.sends.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            assert!(Instant::now() < deadline, "worker received no delivery");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    (root, config, daemon, listen, worker)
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
    let (_root, config, daemon, listen, worker) = fixture();
    eprintln!(
        "memory phase fixture: {:.3}s",
        started.elapsed().as_secs_f64()
    );
    let pid = daemon.0.id();
    let started = Instant::now();
    sample(pid, "dispatcher-deliverer-workers");
    allocator_sample(&listen, "dispatcher-deliverer-workers");
    let no_console = hermetic::opt_in("YARD_MEMORY_NO_CONSOLE").is_some();
    let paths = ["/api/tickets", "/api/system", "/api/inbox", "/api/topics"];
    if !no_console {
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
    }
    sample(pid, "console-ended");
    allocator_sample(&listen, "console-ended");
    // Continue the non-console loads after requests stop. Freed pools in
    // worker-link and deliverer must not rely on a console request to trim.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_secs(1));
        sample(pid, "workers-only");
        allocator_sample(&listen, "workers-only");
    }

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
    eprintln!(
        "memory console: now={own} MiB peak={peak} MiB threads={}",
        status_kb(pid, "Threads:")
    );
    sample(pid, "settled");
    if let Some(worker) = worker.first() {
        assert!(
            worker.sends.load(std::sync::atomic::Ordering::Relaxed) > 0,
            "the deliverer sent no decision to the fake worker"
        );
    }
    drop(worker);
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
    let (_root, config, _daemon, listen, _worker) = fixture();
    // Serial HTTP measurements include admission, store opens, JSON and socket IO.
    // Keep time diagnostic, not a host-load-sensitive assertion.
    let routes = routes(&config);
    // Events are append-only, even in this test.
    for history in [153_000, 306_000] {
        if history == 306_000 {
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

fn lane_token(job: i64) -> String {
    format!("memory-fixture-lane-token-{job:020}")
}

/// Send `command` to `yardd` and give its answer: on the network API with
/// `token`, as a lane elsewhere does, or else on the socket as the owner.
fn ask(socket: &std::path::Path, listen: &str, command: Command, token: Option<String>) -> String {
    let request = Request {
        command,
        stdin: String::new(),
        token: None,
    };
    let body = serde_json::to_string(&request).unwrap();
    let mut answer = String::new();
    match token {
        None => {
            let mut stream = UnixStream::connect(socket).unwrap();
            stream.write_all(format!("{body}\n").as_bytes()).unwrap();
            BufReader::new(stream).read_line(&mut answer).unwrap();
        }
        Some(token) => {
            let mut stream = TcpStream::connect(listen).unwrap();
            write!(
                stream,
                "POST /v1/command HTTP/1.1\r\nHost: {listen}\r\nAuthorization: Bearer {token}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            stream.read_to_string(&mut answer).unwrap();
            answer = answer
                .split("\r\n\r\n")
                .nth(1)
                .unwrap_or(&answer)
                .to_string();
        }
    }
    answer
}

/// 22 dispatcher passes under way, one for each of the live host's 22 lanes,
/// with 14 jobs waiting for a build slot (its cap of 18 jobs less the builds
/// that hold one) and 8 `wait`s held open beside them (t-3302).
#[test]
fn yardd_stays_within_its_memory_limit_while_waits_and_slot_takes_are_held() {
    let (root, _config, daemon, listen, worker) = fixture();
    let pid = daemon.0.id();
    let socket = root.join("yardd.sock");
    // Claimed by lane-host's dispatcher, so it runs a pass over each.
    let db = rusqlite::Connection::open(root.join("yard.db")).unwrap();
    // On a busy host the 22 passes can keep it waiting longer than the
    // default of 5 seconds.
    db.busy_timeout(Duration::from_secs(30)).unwrap();
    db.execute_batch(
        "INSERT INTO claims (ticket_id, holder, claimed_at, expires_at)
             SELECT id, 'run@lane-host', created_at, 9999999999999
             FROM tickets WHERE id > 1478;",
    )
    .unwrap();
    let passes = || {
        std::fs::read_dir(format!("/proc/{pid}/task"))
            .unwrap()
            .flatten()
            .filter_map(|task| std::fs::read_to_string(task.path().join("comm")).ok())
            .filter(|name| name.starts_with("pass t-"))
            .count()
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while passes() < 22 {
        assert!(Instant::now() < deadline, "only {} passes", passes());
        // A tick that read these tickets before they were claimed then
        // writes that they wait for a lane, which the live host's cap of 0
        // never gives. Yard's own claims cannot race a tick so.
        db.execute(
            "DELETE FROM ticket_waits WHERE ticket > 1478 AND ended_at IS NULL
             AND reason = 'lane_cap'",
            [],
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    allocator_sample(&listen, "before-held");
    std::thread::scope(|scope| {
        let (socket, listen) = (&socket, &listen);
        let waits = (0..8).map(|_| {
            scope.spawn(move || {
                let command = Command::Wait(WaitArgs {
                    for_name: "surveyor".to_string(),
                    after: 1_000_000_000,
                    timeout: Some(30),
                });
                ask(socket, listen, command, None)
            })
        });
        let takes = (0..14).map(|n| {
            scope.spawn(move || {
                let job = 31679 + n % 22;
                let command = Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Take {
                        job: format!("k{job}"),
                        wait_ms: Some(30_000),
                        run: None,
                    },
                });
                ask(socket, listen, command, Some(lane_token(job)))
            })
        });
        let held: Vec<_> = waits.chain(takes).collect();
        std::thread::sleep(Duration::from_secs(5));
        // The middle of twenty readings: a tick's own work comes and goes.
        let mut readings: Vec<u64> = (0..20)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(500));
                status_kb(pid, "RssAnon:") / 1024
            })
            .collect();
        readings.sort_unstable();
        let own = readings[readings.len() / 2];
        let open = held.iter().filter(|request| !request.is_finished()).count();
        allocator_sample(listen, "held");
        eprintln!("readings: {readings:?}");
        let passing = passes();
        eprintln!("memory held: passes={passing} open={open} now={own} MiB");
        for request in held {
            eprintln!("answer: {:.200}", request.join().unwrap());
        }
        assert_eq!(open, 22, "not every request was held open");
        assert_eq!(passing, 22, "not every pass stayed under way");
        assert!(own < 150, "yardd holds {own} MB with {open} requests held");
    });
    drop(worker);
}
