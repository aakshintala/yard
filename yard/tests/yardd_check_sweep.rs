//! The real `yardd` at a start that finds many closed tickets with check
//! jobs and no `after_merge.check_worktree_removed` (t-1121): it answers
//! `yard status` before its sweep of their check worktrees ends, and the
//! sweep reads Fiber's hub once a tick, not twice a worktree.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yard::ports::clock::SystemClock;
use yard::ports::job_runner::JobKind;
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier};

/// How many closed tickets the start finds left: more than a tick's batch.
const LEFT: usize = 30;

/// How long the fake hub takes to list its sessions, as the real one takes
/// about a second with many.
const LIST: Duration = Duration::from_millis(500);

/// The daemon, killed when the test ends.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A fake Fiber hub at `home`: it lists no session, after [`LIST`], and
/// counts each `sessions` command in the returned counter.
fn slow_hub(home: &Path) -> Arc<AtomicUsize> {
    std::fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let lists = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&lists);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { return };
            let counted = Arc::clone(&counted);
            std::thread::spawn(move || {
                let mut out = conn.try_clone().unwrap();
                let hello = json!({"kind": "hub_hello", "payload": {}});
                if writeln!(out, "{hello}").is_err() {
                    return;
                }
                for line in BufReader::new(conn).lines() {
                    let Ok(line) = line else { return };
                    let command: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(command["command"], "sessions", "{command}");
                    counted.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(LIST);
                    let answer = json!({"kind": "command_accepted", "payload": {
                        "command_id": command["id"],
                        "result": {"live": [], "exited": []}}});
                    if writeln!(out, "{answer}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    lists
}

/// Whether `yard status` gets an answer from the daemon of `dir`.
fn status_answers(dir: &Path) -> bool {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .arg("status")
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// How many of `tickets` have their check worktree removal recorded.
fn removed(store: &Store, tickets: &[TicketId]) -> usize {
    tickets
        .iter()
        .filter(|ticket| {
            store
                .events(**ticket)
                .unwrap()
                .iter()
                .any(|row| row.name == "after_merge.check_worktree_removed")
        })
        .count()
}

#[test]
fn yardd_answers_status_while_its_check_worktree_sweep_runs() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    // A single-host config whose repo runs a host check on that host.
    let mut text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    let host = config.service.host.clone();
    assert!(!config.remote(&host));
    text.push_str(&format!(
        "\n[[repos.\"example/widgets\".host_checks]]\nname = \"macos\"\nhost = {host:?}\n\
         paths = [\"app/**\"]\ncommand = \"true\"\n"
    ));
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    // The repo's clone, so each removal reaches the hub.
    let clone = config.clones.join("example/widgets");
    std::fs::create_dir_all(&clone).unwrap();
    let init = hermetic::command(hermetic::git())
        .args(["init", "--quiet"])
        .current_dir(&clone)
        .status()
        .unwrap();
    assert!(init.success());

    // Closed tickets from before the removal event, each with a check job.
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let tickets: Vec<TicketId> = (0..LEFT)
        .map(|n| {
            let ticket = store
                .new_ticket(&NewTicket {
                    github_issue: None,
                    repo: "example/widgets".to_string(),
                    title: format!("Old {n}"),
                    body: "Checked on the host.".to_string(),
                    kind: TicketKind::Task,
                    internal: false,
                    blocked_by: Vec::new(),
                    tier: Tier::Normal,
                })
                .unwrap()
                .id;
            let run = store.start_run(ticket, &host).unwrap();
            store.new_job(run, ticket, JobKind::Check).unwrap();
            store.close_ticket(ticket).unwrap();
            ticket
        })
        .collect();

    let fiber = dir.join("fiber");
    let lists = slow_hub(&fiber);
    let stderr = Arc::new(Mutex::new(String::new()));
    let mut child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .env("FIBER_HOME", &fiber)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pipe = child.stderr.take().unwrap();
    let said = Arc::clone(&stderr);
    std::thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            said.lock().unwrap().push_str(&(line + "\n"));
        }
    });
    let mut daemon = Daemon(child);

    // Two hub lists a worktree, as before, would hold the start for
    // LEFT * 2 * LIST (30 s): it answers well before that.
    let deadline = Instant::now() + LIST * LEFT as u32;
    while !status_answers(&dir) {
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "yardd stopped at start: {}",
            stderr.lock().unwrap()
        );
        assert!(
            Instant::now() < deadline,
            "yardd did not answer while its sweep ran: {}",
            stderr.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // It answered with worktrees still left: a tick takes a batch.
    assert!(removed(&store, &tickets) < LEFT);

    // The first tick removes a batch, listing the hub once for all of it.
    let deadline = Instant::now() + Duration::from_secs(60);
    while removed(&store, &tickets) == 0 {
        assert!(
            Instant::now() < deadline,
            "no check worktree was removed: {}",
            stderr.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(status_answers(&dir));
    assert_eq!(
        lists.load(Ordering::SeqCst),
        2,
        "one listing, unarchived and archived: {}",
        stderr.lock().unwrap()
    );
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}
