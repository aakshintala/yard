use std::sync::Mutex;

mod access_only;
mod activations;
mod backup_files;
mod backup_runs;
mod bad_events;
mod builds;
mod check_sweep;
mod ci_released;
mod count_checks;
mod cpu;
mod cpu_totals;
mod deploy;
mod ended_checks;
mod error_counts;
mod fix_first;
mod gone_close;
mod hand_ci;
mod harness_waits;
mod history_cost;
mod host_fit;
mod host_label;
mod host_waking;
mod kinds;
mod lane_wait_moves;
mod limits;
mod live_size;
mod long_tick;
mod main_fix;
mod main_read;
mod main_red;
mod main_waits;
mod mark_refusals;
mod merge_released;
mod open_prs;
mod output_retention;
mod outside_main;
mod own_samples;
mod panics;
mod quarantine_read;
mod quota;
mod quota_feed;
mod release_waits;
mod remote_role_logs;
mod reserve;
mod role_host_now;
mod role_logs;
mod saved_cleanup;
mod share;
mod slot_wakes;
mod started_limit;
mod stops;
mod test_slots;
mod tick_measure;
mod tick_timing;
mod urgent_slots;
mod wait_rows;
mod wakes;
mod watch;

use super::*;
use crate::ports::PortError;
use crate::store::testing::{TicketEvents, new_ticket, ticket};
use crate::testing::TempDir;
use error_counts::reasons;
use host_fit::{Gap, two_hosts};
use main_red::MainFailing;

#[test]
fn github_low_allowance_tick_routes_to_configured_roles() {
    let dir = TempDir::new("disp", "github-routed");
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.design]\n\n[alerts]\ngithub = [\"ops\", \"design\"]\n",
        crate::config::testing::full("yard.db")
    );
    let config = crate::config::testing::parse(&text, dir.path()).unwrap();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1000)));
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let store = Store::open(&config.database, clock).unwrap();
    store
        .record_github_call_for_account(
            &crate::store::GithubCall {
                app: "agents".into(),
                method: "GET".into(),
                route: "/a".into(),
                status: Some(200),
                remaining: Some(999),
                rate_limit: Some(5000),
                rate_reset: Some(3600),
                rate_resource: Some("core".into()),
                installation_token: Some(true),
                ticket: None,
                actor: None,
                outcome: None,
                caller: None,
            },
            Some("example"),
        )
        .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.tick().unwrap();
    for role in ["ops", "design"] {
        let posts = store
            .read_posts(&crate::store::PostFilter {
                addressee: role,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap();
        let alerts: Vec<_> = posts
            .iter()
            .filter(|p| {
                p.addressee == role
                    && format!("{} {}", p.body, p.detail.as_deref().unwrap_or_default())
                        .contains("999 of 5000")
            })
            .collect();
        assert_eq!(alerts.len(), 1, "{role}: {posts:?}");
    }
}

/// A copy that is not there and uses no files.
fn no_copy() -> backup::Written {
    backup::Written {
        path: PathBuf::from("backups/none.db.zst"),
        used: Default::default(),
        already_missing: Default::default(),
    }
}

/// Every pass ends in an error before reaching the conductor.
struct Failing;

impl Lanes for Failing {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "cannot lock ref".to_string(),
        }))
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

/// A clock that notes, each time it is read, whether the ticket counts
/// as running: the store reads it as it appends the park.
struct Watching {
    shared: Arc<Shared>,
    ticket: TicketId,
    running: Mutex<Vec<bool>>,
}

impl Clock for Watching {
    fn now(&self) -> Timestamp {
        let running = self.shared.lock().running.contains(&self.ticket);
        self.running.lock().unwrap().push(running);
        Timestamp(1_000_000)
    }
}

/// A config whose files live in a dir of the test's own, and the guard
/// that removes that dir when the test ends, pass or fail: hold it for
/// as long as the config is in use.
fn config(name: &str) -> (Config, TempDir) {
    let dir = TempDir::new("disp", name);
    let mut config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    // No repo names its checks: any failed check on main makes it red.
    for repo in config.repos.values_mut() {
        repo.required_checks.clear();
        repo.main_checks.clear();
    }
    (config, dir)
}

/// The hourly copy must not hold the tick: while the copy is blocked, `tick`
/// returns, and a second due backup is not started beside it (t-1092). The
/// copy waits on a channel, not a sleep, so no timing decides the test.
#[test]
fn a_blocked_backup_does_not_hold_the_tick_or_start_a_second() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (config, _dir) = config("backup-off-thread");
    let every = config.service.backup_secs;
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let started = Arc::new(AtomicUsize::new(0));
    let count = started.clone();
    dispatcher.backup_write = Some(Arc::new(move |_: &backup::Copier, _: Timestamp| {
        count.fetch_add(1, Ordering::SeqCst);
        // Bounded, so a test that never releases fails and does not hang.
        wait.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| DispatchError::Backup {
                path: PathBuf::from("backups"),
                source: std::io::Error::other("never released"),
            })?;
        Ok(no_copy())
    }));

    // The copy is blocked until released, so this returning shows the tick
    // did not wait for it.
    dispatcher.tick().unwrap();
    assert!(dispatcher.backup.is_some(), "the tick started no backup");

    // Past when the next is due, the first still runs: no second starts.
    fake.advance(Duration::from_secs(every + 1));
    dispatcher.tick().unwrap();
    assert!(dispatcher.backup.is_some());

    release.send(()).unwrap();
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    while !dispatcher.backup.as_ref().unwrap().handle.is_finished() {
        assert!(std::time::Instant::now() < limit, "the backup never ended");
        std::thread::yield_now();
    }
    // The tick that takes the copy starts no other.
    fake.advance(Duration::from_secs(every + 1));
    dispatcher.tick().unwrap();
    assert!(dispatcher.backup.is_none());
    assert_eq!(started.load(Ordering::SeqCst), 1, "a second backup ran");
    dispatcher.settle();
}

/// A failed backup that took longer than `backup_retry_secs` still waits
/// that long after it ends (D22): the deadline is read after the
/// attempt, not before it. A failure alerts the owner, once a day.
#[test]
fn a_slow_failed_backup_waits_the_retry_delay_after_it_ends() {
    let (config, _dir) = config("backup-slow");
    let retry = config.service.backup_retry_secs;
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tried = || tries.load(std::sync::atomic::Ordering::SeqCst);
    let fail = |took: u64| {
        let fake = fake.clone();
        let tries = tries.clone();
        move |_: &backup::Copier, _: Timestamp| {
            tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            fake.advance(Duration::from_secs(took));
            Err(DispatchError::Backup {
                path: PathBuf::from("backups"),
                source: std::io::Error::other("no space left"),
            })
        }
    };
    let now = Timestamp(1_000);
    // An attempt that ran twice the retry delay before it failed: the tick
    // starts it, and a later one takes its failure.
    assert!(matches!(
        dispatcher.backup_by(now, fail(2 * retry)),
        Ok(None)
    ));
    assert!(dispatcher.end_backup(true).unwrap().is_err());
    assert_eq!(tried(), 1);
    // Half the delay after it ended, the next tick does not try again.
    fake.advance(Duration::from_secs(retry / 2));
    assert!(matches!(dispatcher.backup_by(now, fail(0)), Ok(None)));
    assert!(dispatcher.backup.is_none());
    assert_eq!(tried(), 1);
    // The whole delay after it ended, it does.
    fake.advance(Duration::from_secs(retry / 2));
    assert!(matches!(dispatcher.backup_by(now, fail(0)), Ok(None)));
    assert!(dispatcher.end_backup(true).unwrap().is_err());
    assert_eq!(tried(), 2);

    let alerts = dispatcher
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == crate::store::PostKind::Alert)
        .collect::<Vec<_>>();
    assert_eq!(alerts.len(), 1, "one alert a day, however many attempts");
    assert_eq!(alerts[0].addressee, "owner");
    let whole = format!(
        "{}\n{}",
        alerts[0].body,
        alerts[0].detail.clone().unwrap_or_default()
    );
    assert!(whole.contains("no space left"), "{}", whole);
}

/// A role runner's events remain visible even though its job directory is not
/// in yardd's state directory.
#[test]
fn the_tick_stores_a_role_runners_session_log() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    let (config, _dir) = config("role-log");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let key = "t-0-activation-1000-1";
    let dir = config.jobs.state.join(key);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = config.jobs.state.join("role.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    // SAFETY: geteuid has no preconditions.
    let user = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    std::fs::write(
        dir.join("runner"),
        serde_json::json!({"account":user,"socket":socket}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("exit"), "ended").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let server = std::thread::spawn(move || {
        while !stopping.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // The listener is non-blocking; an accepted stream may inherit that (macOS), so reads would fail with WouldBlock.
                    stream.set_nonblocking(false).unwrap();
                    called.fetch_add(1, Ordering::SeqCst);
                    let mut line = String::new();
                    BufReader::new(stream.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let from = request["from"].as_u64().unwrap();
                    let lines = if from == 0 {
                        vec![serde_json::json!({"kind":"said","at":1000,"text":"role work"})]
                    } else {
                        Vec::new()
                    };
                    writeln!(stream, "{}", serde_json::json!({"type":"reply","id":request["id"],"ok":{"lines":lines,"eof":true,"partial":false}})).unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(error) => panic!("{error}"),
            }
        }
    });
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until && !store.session_log_whole(key).unwrap() {
        dispatcher.keep_session_log();
        std::thread::sleep(Duration::from_millis(10));
    }
    dispatcher.settle();
    dispatcher.keep_session_log();
    dispatcher.settle();
    drop(dispatcher);
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    dispatcher.settle();
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "an ended log without an end event is requested only once, even after restart"
    );
    let run = store
        .session_run(key)
        .unwrap()
        .expect("role session must be stored");
    assert_eq!(store.session_events(run.id).unwrap()[0].text, "role work");
}

/// The tick stores the session log of a job this host ran itself, and
/// past `keep_days` a run of a closed ticket loses its events and keeps
/// its row while one of an open ticket keeps both.
#[test]
fn the_tick_stores_local_session_logs_and_deletes_old_ones() {
    let (config, _dir) = config("session-log");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let open = ticket(&store, "open", &[]).id;
    let closed = ticket(&store, "closed", &[]).id;
    let key = |ticket: TicketId| format!("t-{}-build-1000-1", ticket.0);
    for ticket in [open, closed] {
        let dir = config.jobs.state.join(key(ticket));
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            serde_json::json!({"kind": "said", "at": 1_000, "text": "kept"}),
            serde_json::json!({"kind": "end", "at": 1_001, "status": "DONE", "text": ""}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(dir.join("events.jsonl"), text).unwrap();
    }
    store.close_ticket(closed).unwrap();
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.keep_session_log();
    for ticket in [open, closed] {
        let run = store.session_run(&key(ticket)).unwrap().unwrap();
        assert_eq!(store.session_events(run.id).unwrap().len(), 2);
    }
    let days = config.session_log.keep_days + 1;
    fake.advance(Duration::from_secs(days * 24 * 60 * 60));
    dispatcher.keep_session_log();
    let gone = store.session_run(&key(closed)).unwrap().unwrap();
    assert!(store.session_events(gone.id).unwrap().is_empty());
    assert_eq!(gone.events, 2);
    let kept = store.session_run(&key(open)).unwrap().unwrap();
    assert_eq!(store.session_events(kept.id).unwrap().len(), 2);
}

/// A running job's log is read from where the last tick stopped, not from
/// its start.
#[cfg(target_os = "linux")]
#[test]
fn the_tick_does_not_read_a_stored_session_log_again() {
    fn read_bytes() -> u64 {
        std::fs::read_to_string("/proc/thread-self/io")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("rchar: "))
            .unwrap()
            .parse()
            .unwrap()
    }

    let (config, _dir) = config("session-log-tail");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "open", &[]).id;
    let key = format!("t-{}-build-1000-1", id.0);
    let dir = config.jobs.state.join(&key);
    std::fs::create_dir_all(&dir).unwrap();
    let line = |text: &str| {
        format!(
            "{}\n",
            serde_json::json!({"kind": "said", "at": 1_000, "text": text})
        )
    };
    let long = line(&"x".repeat(64 * 1024)).repeat(128);
    std::fs::write(dir.join("events.jsonl"), &long).unwrap();
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    std::fs::write(dir.join("events.jsonl"), format!("{long}{}", line("later"))).unwrap();
    let before = read_bytes();
    dispatcher.keep_session_log();
    let read = read_bytes() - before;
    assert!(read < 1024 * 1024, "read {read} bytes of {}", long.len());
    let run = store.session_run(&key).unwrap().unwrap();
    let events = store.session_events(run.id).unwrap();
    assert_eq!(events.len(), 129);
    assert_eq!(events.last().unwrap().text, "later");
}

/// A job directory of a closed ticket goes once its job has ended and
/// its log is stored; one still running, one of an open ticket and one
/// whose job has not ended stay (D21).
#[test]
fn the_tick_removes_the_job_directories_of_a_closed_ticket_once_stored() {
    let (config, _dir) = config("job-dirs");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let open = ticket(&store, "open", &[]).id;
    let closed = ticket(&store, "closed", &[]).id;
    store.close_ticket(closed).unwrap();
    let make = |key: String, events: bool, exit: bool| {
        let dir = config.jobs.state.join(&key);
        std::fs::create_dir_all(&dir).unwrap();
        if events {
            let lines = [
                serde_json::json!({"kind": "said", "at": 1_000, "text": "kept"}),
                serde_json::json!({"kind": "end", "at": 1_001, "status": "DONE", "text": ""}),
            ];
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(dir.join("events.jsonl"), text).unwrap();
        }
        if exit {
            std::fs::write(dir.join("exit"), "ended").unwrap();
        }
        dir
    };
    let model = |ticket: TicketId| format!("t-{}-build-1000-1", ticket.0);
    let ended_model = make(model(closed), true, true);
    let ended_check = make(format!("t-{}-check-1000-2", closed.0), false, true);
    let ended_base = make(format!("t-{}-check-1000-2-base", closed.0), false, true);
    let running = make(format!("t-{}-build-1000-3", closed.0), true, false);
    let of_open = make(model(open), true, true);
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.keep_session_log();
    for gone in [&ended_model, &ended_check, &ended_base] {
        assert!(!gone.exists(), "{gone:?} stays");
    }
    for kept in [&running, &of_open] {
        assert!(kept.exists(), "{kept:?} goes");
    }
    // Its log was stored before the directory went.
    let run = store.session_run(&model(closed)).unwrap().unwrap();
    assert_eq!(store.session_events(run.id).unwrap().len(), 2);
}

/// A job that ended with an unterminated last event keeps it: the tick
/// stores it as an `unreadable` event before it removes the directory,
/// so the removal never discards an event not yet stored (D21).
#[test]
fn the_tick_stores_a_torn_last_event_before_it_removes_the_directory() {
    let (config, _dir) = config("job-dirs-torn");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let closed = ticket(&store, "closed", &[]).id;
    store.close_ticket(closed).unwrap();
    let key = format!("t-{}-build-1000-1", closed.0);
    let dir = config.jobs.state.join(&key);
    std::fs::create_dir_all(&dir).unwrap();
    let said = serde_json::json!({"kind": "said", "at": 1_000, "text": "kept"});
    std::fs::write(dir.join("events.jsonl"), format!("{said}\n{{\"kind\":\"sa")).unwrap();
    std::fs::write(dir.join("exit"), "lost").unwrap();
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.keep_session_log();
    assert!(!dir.exists());
    let run = store.session_run(&key).unwrap().unwrap();
    let kinds: Vec<String> = store
        .session_events(run.id)
        .unwrap()
        .into_iter()
        .map(|event| event.kind)
        .collect();
    assert_eq!(kinds, ["said", "unreadable"]);
}

/// Once a day the dispatcher deletes the GitHub calls older than
/// `[store] github_call_days` (D21).
#[test]
fn the_daily_delete_removes_github_calls_past_their_days() {
    let (config, _dir) = config("github-calls");
    let days = u64::from(config.store.github_call_days);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let call = |route: &str| crate::store::GithubCall {
        app: "agents".to_string(),
        method: "GET".to_string(),
        route: route.to_string(),
        status: Some(200),
        remaining: None,
        rate_limit: None,
        rate_reset: None,
        rate_resource: None,
        installation_token: None,
        ticket: None,
        actor: None,
        outcome: None,
        caller: None,
    };
    let routes = |store: &Store| -> Vec<String> {
        let all = store.github_calls(Timestamp(0)).unwrap();
        all.into_iter().map(|(_, call)| call.route).collect()
    };
    dispatcher.store.record_github_call(&call("/old")).unwrap();
    fake.advance(Duration::from_secs((days - 1) * 86_400));
    dispatcher.store.record_github_call(&call("/new")).unwrap();
    dispatcher.delete_old_spans(clock.now());
    assert_eq!(routes(&dispatcher.store), ["/old", "/new"]);
    fake.advance(Duration::from_secs(2 * 86_400));
    dispatcher.delete_old_spans(clock.now());
    assert_eq!(routes(&dispatcher.store), ["/new"]);
}

/// Order O8 (D-531-1, D-741-1, D-1064-1): in a repo with no
/// `import.triage`, the post goes to the repo's role, not to `[console]
/// triage`.
#[test]
fn an_untriaged_bug_is_posted_to_the_repos_role() {
    let dir = TempDir::new("disp", "triage-role");
    let text = format!(
        "{}\n[console]\nlisten = \"127.0.0.1:0\"\ntriage = \"switchyard\"\n",
        crate::config::testing::full("yard.db")
    );
    let config = Config::parse(&text, dir.path()).unwrap();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let planned = ticket(&store, "planned", &[]).id;
    store.set_milestone(planned, Some("v1")).unwrap();
    let from = ticket(&store, "from", &[]).id;
    let mut new = crate::store::testing::new_ticket("Drops an item", &[]);
    new.kind = crate::store::TicketKind::Bug;
    let bug = store.new_ticket(&new).unwrap().id;
    store
        .append_event(from, "flake.filed", &serde_json::json!({"ticket": bug}))
        .unwrap();
    fake.advance(Duration::from_secs(24 * 60 * 60));
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.ask_triage();
    let asked = store
        .events(bug)
        .unwrap()
        .into_iter()
        .find(|event| event.name == crate::store::TRIAGE_ASKED)
        .unwrap();
    assert_eq!(asked.payload["to"], "flywheel");
}

/// A `failure_group_hours` set with `yard set` is the window from the next
/// tick's config, in place of the file's.
#[test]
fn failures_are_grouped_over_the_set_window() {
    let (config, _dir) = config("set-window");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[]).id;
    let seen = |id| {
        store
            .append_event(id, "flake.seen", &serde_json::json!({"test": "t::flaky"}))
            .unwrap();
    };
    seen(a);
    fake.advance(Duration::from_secs(30 * 60 * 60));
    seen(b);
    let grouped = || {
        let events = store.events(b).unwrap();
        events
            .iter()
            .any(|event| event.name == crate::store::FAILURE_GROUPED)
    };
    crate::settings::set(
        &config,
        &store,
        "repos.example/widgets.failure_group_hours",
        Some("48"),
        "flywheel",
        "slow CI",
    )
    .unwrap();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.take_config().unwrap();
    dispatcher.group_failures();
    assert!(grouped());
}

/// The alert asks the repo's clone whether an old failing head holds the
/// flake fix, with no worktree left and one head only on the remote (t-2961).
#[test]
fn old_failures_on_heads_holding_the_flake_fix_are_alerted() {
    let (config, dir) = config("held-fix");
    let git = |at: &std::path::Path, args: &[&str]| {
        let output = crate::testing::command("git")
            .current_dir(at)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    let commit = |at: &std::path::Path, message: &str| {
        git(at, &["commit", "--quiet", "--allow-empty", "-m", message]);
        git(at, &["rev-parse", "HEAD"])
    };
    let remote = dir.path().join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "--quiet", "-b", "main"]);
    let without = commit(&remote, "first");
    let fix = commit(&remote, "fix");
    let clone = config.clones.join("example/widgets");
    std::fs::create_dir_all(&clone).unwrap();
    git(
        &clone,
        &["clone", "--quiet", &remote.to_string_lossy(), "."],
    );
    let held = commit(&clone, "held by the clone");
    let pushed = commit(&remote, "only on the remote");

    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ids = ["a", "b", "c"].map(|title| ticket(&store, title, &[]).id);
    for (id, head) in ids.iter().zip([&held, &pushed, &without]) {
        let seen = serde_json::json!({"test": "t::flaky", "commit": head});
        store.append_event(*id, "flake.seen", &seen).unwrap();
    }
    fake.advance(Duration::from_secs(60));
    let flake = ticket(&store, "Flaky test: t::flaky", &[]).id;
    let merged = serde_json::json!({"pr": 1, "commit": fix});
    store.append_event(flake, "merge.done", &merged).unwrap();
    store.close_ticket(flake).unwrap();

    let lanes = gone_close::live_lanes(&config);
    Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1)))
        .unwrap()
        .group_failures();
    let alerted = ids.map(|id| {
        let events = store.events(id).unwrap();
        events
            .iter()
            .any(|event| event.name == crate::store::FAILURE_GROUPED)
    });
    // The alert is recorded on the newest ticket it counts: b, never c.
    assert_eq!(alerted, [false, true, false]);
}

/// Run passes that error until the error count reaches [`MAX_ERRORS`].
fn fail_out(config: &Config, shared: &Shared, clock: &Arc<dyn Clock>, id: TicketId) {
    for _ in 0..MAX_ERRORS {
        shared.lock().running.insert(id);
        assert!(pass(&Failing, shared, clock, config, id).is_err());
    }
}

#[test]
fn a_ticket_counts_as_running_until_its_pass_failed_park_is_written() {
    let (config, _dir) = config("running");
    let shared = Arc::new(Shared::new(1));
    let watching = Arc::new(Watching {
        shared: shared.clone(),
        ticket: TicketId(1),
        running: Mutex::new(Vec::new()),
    });
    let clock: Arc<dyn Clock> = watching.clone();
    let id = ticket(
        &Store::open(&config.database, clock.clone()).unwrap(),
        "a",
        &[],
    )
    .id;
    watching.running.lock().unwrap().clear();

    fail_out(&config, &shared, &clock, id);
    // The last read is the park's append. Taken before the store is reopened,
    // as opening may read the clock too.
    let last_read = watching.running.lock().unwrap().last().copied();

    let store = Store::open(&config.database, clock.clone()).unwrap();
    assert_eq!(store.events(id).unwrap().last().unwrap().name, "parked");
    assert_eq!(last_read, Some(true));
    assert!(!shared.lock().running.contains(&id));
    assert!(!shared.lock().errors.contains_key(&id));
}

#[test]
fn a_pass_failed_park_gets_the_hints_its_text_matches() {
    let (mut config, _dir) = config("pass-failed-hint");
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .environment_hints = vec![
        crate::config::EnvironmentHint {
            pattern: "cannot lock ref".to_string(),
            hint: "clear the stale lock file".to_string(),
        },
        crate::config::EnvironmentHint {
            pattern: "no such text".to_string(),
            hint: "not added".to_string(),
        },
    ];
    let shared = Shared::new(1);
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;

    fail_out(&config, &shared, &clock, id);

    let park = store.events(id).unwrap().pop().unwrap();
    assert_eq!(park.name, "parked");
    let seen = park.payload["seen"].as_str().unwrap();
    assert!(
        seen.ends_with("cannot lock ref\nclear the stale lock file"),
        "{seen}"
    );
    assert!(!seen.contains("not added"), "{seen}");
}

#[test]
fn a_park_that_fails_keeps_the_count_so_the_next_error_parks_again() {
    let (config, _dir) = config("park-fails");
    let shared = Shared::new(1);
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    // No such ticket in the store: the park cannot be written.
    let missing = TicketId(1);
    Store::open(&config.database, clock.clone()).unwrap();

    fail_out(&config, &shared, &clock, missing);
    assert_eq!(
        shared.lock().errors.get(&missing).map(|(_, count)| *count),
        Some(MAX_ERRORS)
    );
    assert!(!shared.lock().running.contains(&missing));

    // The ticket appears; the next error parks it.
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = store.new_ticket(&new_ticket("a", &[])).unwrap().id;
    assert_eq!(id, missing);
    shared.lock().running.insert(id);
    assert!(pass(&Failing, &shared, &clock, &config, id).is_err());
    assert_eq!(store.events(id).unwrap().last().unwrap().name, "parked");
    assert!(!shared.lock().errors.contains_key(&id));
}

/// Every pass ends in the error `0` makes: a lost claim, as a pass
/// waiting on a job sees once a close request drops it, or another pass
/// over the ticket at work.
struct Losing(fn(TicketId) -> ConductorError);

impl Lanes for Losing {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Err(self.0(id))
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

#[test]
fn a_lost_claim_after_a_close_request_neither_counts_nor_parks() {
    let lost: [fn(TicketId) -> ConductorError; 2] = [
        // The conductor's renewal in a job wait.
        |ticket| {
            ConductorError::Store(StoreError::ClaimLost {
                ticket,
                holder: "run@h".to_string(),
            })
        },
        // The gate's check before a queued start.
        |_| {
            ConductorError::Port(PortError::ClaimLost {
                port: "yardd",
                message: "lost".to_string(),
            })
        },
    ];
    for (n, lost) in lost.into_iter().enumerate() {
        let (config, _dir) = config(&format!("claim-lost-{n}"));
        let shared = Shared::new(1);
        let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
            1_000_000,
        )));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let id = ticket(&store, "a", &[]).id;
        let close = json!({"reason": "duplicate", "by": "flywheel"});
        store.append_event(id, "close.requested", &close).unwrap();

        for _ in 0..MAX_ERRORS {
            shared.lock().running.insert(id);
            assert!(pass(&Losing(lost), &shared, &clock, &config, id).is_err());
        }
        let last = store.events(id).unwrap().pop().unwrap();
        assert_eq!(last.name, "close.requested", "case {n}");
        assert!(!shared.lock().errors.contains_key(&id), "case {n}");
        assert!(!shared.lock().running.contains(&id), "case {n}");
    }
}

#[test]
fn pass_running_errors_neither_count_nor_park() {
    let (config, _dir) = config("pass-running");
    let shared = Shared::new(1);
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;

    for _ in 0..MAX_ERRORS {
        shared.lock().running.insert(id);
        assert!(matches!(
            pass(
                &Losing(ConductorError::PassRunning),
                &shared,
                &clock,
                &config,
                id
            ),
            Err(ConductorError::PassRunning(_))
        ));
    }
    assert!(reasons(&store, id).is_empty());
    assert!(!shared.lock().errors.contains_key(&id));
}

/// A pass that never held the pass lock began no merge call, so its
/// cleanup must keep another pass's in-flight merge fence: a merge
/// hold stays refused while the first pass's GitHub call can land.
struct WaitingOnPass;

impl Lanes for WaitingOnPass {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Ok(Report {
            outcome: Outcome::Wait {
                step: Step::Merge,
                on: Wait::PassRunning,
            },
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

#[test]
fn a_pass_lock_refusal_keeps_another_pass_in_flight_merge_fence() {
    let (config, _dir) = config("pass-running-fence");
    let shared = Shared::new(1);
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let lease = Duration::from_secs(60);
    let holder = "lane-a";
    store.claim(id, holder, lease).unwrap();
    let held = crate::store::Held {
        ticket: id,
        holder,
        lease,
    };
    // Another pass's merge call is under way: a hold is refused.
    assert_eq!(store.begin_merge(held, 0).unwrap(), None);
    let refused = || {
        matches!(
            store.set_merge_hold(id, true, "flywheel", Some("wait")),
            Err(StoreError::Refused { .. })
        )
    };
    assert!(refused());

    // A second pass refused by the pass lock owns no call: the fence
    // stays, as an error and as a wait.
    shared.lock().running.insert(id);
    assert!(matches!(
        pass(
            &Losing(ConductorError::PassRunning),
            &shared,
            &clock,
            &config,
            id
        ),
        Err(ConductorError::PassRunning(_))
    ));
    assert!(refused(), "an error refusal cleared the fence");
    assert!(pass(&WaitingOnPass, &shared, &clock, &config, id).is_ok());
    assert!(refused(), "a wait refusal cleared the fence");

    // A pass that ran still ends the fence when it ends.
    shared.lock().running.insert(id);
    assert!(pass(&Failing, &shared, &clock, &config, id).is_err());
    store
        .set_merge_hold(id, true, "flywheel", Some("wait"))
        .unwrap();
}

#[test]
fn admission_refuses_a_ticket_whose_pass_is_running() {
    let (config, _dir) = config("admit-running");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    let shared = Shared::new(1);
    shared.lock().running.insert(id);

    let admitted = admit(
        &store,
        &config,
        &Failing,
        &shared,
        id,
        None,
        &mut Default::default(),
    );
    assert_eq!(
        admitted.unwrap(),
        Err(format!("a pass over {id} is running"))
    );
    assert!(shared.lock().running.contains(&id));
}

/// Every pass waits on a GitHub rate limit that asked for this long.
struct Limited(Duration);

impl Lanes for Limited {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let outcome = Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::RateLimited(self.0),
        };
        Ok(Report {
            outcome,
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

#[test]
fn a_tick_drops_an_upload_left_an_hour() {
    let (config, _dir) = config("upload-sweep");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let limits = crate::store::FileLimits {
        floor_bytes: 0,
        ..Default::default()
    };
    let file = store.add_file("a.txt", b"a", "surveyor", &limits).unwrap();
    let upload = store.begin_upload("b.txt", 1, "surveyor", &limits).unwrap();
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(Limited(Duration::ZERO)),
        shared,
    )
    .unwrap();
    fake.advance(Duration::from_secs(61 * 60));
    dispatcher.tick().unwrap();
    assert!(store.file(file.id).unwrap().is_none());
    let kept = store.files_dir().unwrap().join(".uploads");
    assert!(!kept.join(upload.to_string()).exists());
}

#[test]
fn a_rate_limited_ticket_waits_as_long_as_github_asked() {
    let (config, _dir) = config("rate-limited");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let id = ticket(
        &Store::open(&config.database, clock.clone()).unwrap(),
        "a",
        &[],
    )
    .id;
    let wait = Duration::from_secs(config.service.wait_secs);
    let asked = wait * 10;
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, Arc::new(Limited(asked)), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    fake.advance(wait);
    assert_eq!(dispatcher.tick().unwrap(), []);
    fake.advance(asked - wait);
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
}

/// `config` with one build entry, on provider `p-build`, at every tier,
/// and `lanes` lanes on its host.
fn one_build_entry(mut config: Config, lanes: u32) -> Config {
    let entry = crate::config::Model {
        model: "builder".to_string(),
        effort: None,
        family: "family-a".to_string(),
        provider: Some("p-build".to_string()),
        quota_key: None,
        display: None,
        harness: None,
        equal: false,
    };
    config.models.build = crate::config::Step(crate::config::Tiers {
        small: vec![entry.clone()],
        normal: vec![entry.clone()],
        deep: vec![entry],
    });
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().lanes = lanes;
    config
}

/// `id`'s record as it stands once its questions are done: its next job
/// is its build.
fn at_build(store: &Store, id: TicketId) {
    let claimed = json!({
        "holder": "earlier",
        "worktree": {"path": "worktrees/earlier", "branch": "yard/earlier"},
    });
    store.append_event(id, "claim.done", &claimed).unwrap();
    let asked = json!({"job": 9, "questions": []});
    store.append_event(id, "questions.done", &asked).unwrap();
}

/// The `quota:` alerts and clearing notes `yardd` has posted.
fn quota_posts(store: &Store) -> Vec<crate::store::Post> {
    let posts = store.posts_since(Timestamp(0)).unwrap();
    posts
        .into_iter()
        .filter(|post| post.body.starts_with("Wait quota:"))
        .collect()
}

#[test]
fn a_requested_close_of_a_placed_ticket_whose_repo_left_the_config_closes_it() {
    let (mut config, _dir) = config("close-gone-repo");
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    store
        .append_event(id, PLACED, &json!({ "host": host }))
        .unwrap();
    let close = json!({"reason": "abandon", "by": "owner"});
    let done = store
        .close_or_request(id, None, "close.requested", &close, || Ok(()))
        .unwrap();
    assert!(matches!(done, crate::store::CloseDone::Requested(_)));
    config.repos.clear();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();

    for _ in 0..3 {
        dispatcher.tick().unwrap();
        dispatcher.settle();
    }
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
}

/// A tick starts the sweep of slot directories over their cap (t-3246): of
/// yardd's own, and by a `sweep` call to each connected worker host.
#[test]
fn a_tick_sweeps_over_cap_build_directories_here_and_on_workers() {
    use std::io::BufRead;
    let (mut config, _dir, host) = host_fit::two_hosts("sweep-tick");
    config.hosts.get_mut("fit-host").unwrap().worker_token = Some("token".into());
    config.hosts.get_mut(&host).unwrap().worker_token = None;
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .cache_max_gb = Some(0);
    let slot = config.worktrees.join(".cache/example/widgets/slot-1");
    std::fs::create_dir_all(&slot).unwrap();
    std::fs::write(slot.join("artifact"), "built").unwrap();
    let shared = Arc::new(Shared::new(1));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = listener.accept().unwrap().0;
    let connection = Arc::new(crate::ports::job_runner::remote::Connection::new(
        "fit-host", stream,
    ));
    assert!(shared.workers.insert(connection));
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();
    dispatcher.tick().unwrap();

    peer.set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let caps = std::io::BufReader::new(peer)
        .lines()
        .map(|line| line.expect("no sweep call reached the worker"))
        .find_map(|line| match serde_json::from_str(&line) {
            Ok(crate::worker::protocol::Message::Cache {
                call: crate::worker::protocol::CacheCall::Sweep { caps, .. },
                ..
            }) => Some(caps),
            _ => None,
        });
    assert_eq!(caps, Some([("example/widgets".to_string(), 0)].into()));
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while slot.exists() {
        assert!(std::time::Instant::now() < deadline, "{slot:?} is kept");
        std::thread::sleep(Duration::from_millis(10));
    }
}
