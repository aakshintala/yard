//! The line a tick over 1 s logs when it ends (pipeline.md, "Tick cadence"),
//! on a fake clock that the slow step moves on. The processor time in the
//! line is the real thread's, so these tests check only the wall figures.

use super::*;
use crate::ports::clock::fake::FakeClock;

type Lines = Arc<Mutex<Vec<String>>>;

/// Reading main's CI takes 2 seconds, once a tick, and panics when `panics`.
struct SlowMain {
    fake: Arc<FakeClock>,
    panics: bool,
}

impl Lanes for SlowMain {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        if self.panics {
            return Ok(BaseCi::Red);
        }
        self.fake.advance(Duration::from_secs(2));
        Ok(BaseCi::Green)
    }

    fn main_run(
        &self,
        _: &str,
        _: &[String],
        _: &crate::dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        self.fake.advance(Duration::from_secs(2));
        panic!("a step that panics");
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

struct Rig {
    dispatcher: Dispatcher,
    lines: Lines,
    _dir: TempDir,
}

/// A rig whose first backup fails, so the second tick ends in its error.
fn rig(name: &str, panics: bool) -> Rig {
    let (config, dir) = config(name);
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let lines: Lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    shared
        .tick
        .log_to(move |line| sink.lock().unwrap().push(line.to_string()));
    let lanes = SlowMain {
        fake: fake.clone(),
        panics,
    };
    let clock: Arc<dyn Clock> = fake;
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(lanes), shared).unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| {
        Err(DispatchError::Backup {
            path: PathBuf::from("backups"),
            source: std::io::Error::other("no space left"),
        })
    }));
    Rig {
        dispatcher,
        lines,
        _dir: dir,
    }
}

impl Rig {
    /// The lines logged so far, taken.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.lines.lock().unwrap())
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_tick_reads_a_large_ticket_history_at_most_once() {
    fn read_bytes() -> u64 {
        std::fs::read_to_string("/proc/thread-self/io")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("rchar: "))
            .unwrap()
            .parse()
            .unwrap()
    }

    let (mut config, _dir) = config("tick-history-read-cost");
    config.roles = None;
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    shared.lock().paused = true;
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| Ok(no_copy())));
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let before = read_bytes();
    dispatcher.tick().unwrap();
    let empty_bytes = read_bytes() - before;

    let ticket = ticket(&dispatcher.store, "history read cost", &[]);
    let payload = serde_json::json!({"padding": "x".repeat(64 * 1024)});
    for _ in 0..128 {
        dispatcher
            .store
            .append_event(ticket.id, "diagnostic_padding", &payload)
            .unwrap();
    }
    let before = read_bytes();
    let history = dispatcher.store.events(ticket.id).unwrap();
    let once_bytes = read_bytes() - before;
    drop(history);
    let work = crate::store::testing::count_work(&mut dispatcher.store);
    macro_rules! measure {
        ($name:literal, $step:expr) => {{
            let before = read_bytes();
            let started = std::time::Instant::now();
            let _ = $step;
            eprintln!(
                "{}: {} bytes, {:?}",
                $name,
                read_bytes() - before,
                started.elapsed()
            );
        }};
    }
    measure!("ticket list", dispatcher.store.list_tickets());
    measure!("conditions", dispatcher.store.open_conditions());
    measure!("harness waits", dispatcher.end_harness_waits());
    measure!("host fit parks", dispatcher.end_fit_parks());
    measure!("hosts", dispatcher.read_hosts());
    measure!("ticket PRs", dispatcher.refresh_ticket_prs());
    measure!("watch now", dispatcher.watch_now());
    measure!("watch idle", dispatcher.watch_idle());
    measure!("end evictions", dispatcher.end_evictions());
    measure!("evict for fixes", dispatcher.evict_for_fixes());
    measure!("session logs", dispatcher.keep_session_log());
    let before = read_bytes();
    dispatcher.tick().unwrap();
    let tick_bytes = read_bytes() - before;
    eprintln!(
        "empty tick={empty_bytes} bytes; one history={once_bytes} bytes; seeded tick={tick_bytes} bytes; SQL work={:?}",
        work.taken()
    );
    assert!(
        once_bytes > 4 * 1024 * 1024,
        "fixture must exceed SQLite's page cache"
    );
    assert!(
        tick_bytes <= empty_bytes + once_bytes + 1024 * 1024,
        "tick rereads history: {tick_bytes} bytes, versus {once_bytes} for one load and {empty_bytes} empty-tick bytes"
    );
}

#[test]
fn a_tick_logs_one_line_only_when_a_history_does_not_fit() {
    let (mut config, _dir) = config("tick-history-limit");
    config.roles = None;
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    shared.lock().paused = true;
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| Ok(no_copy())));
    let lines: Lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    dispatcher.log_unplaced_to(move |line| sink.lock().unwrap().push(line.to_string()));

    let ticket = ticket(&dispatcher.store, "history limit", &[]);
    dispatcher.tick().unwrap();
    assert_eq!(*lines.lock().unwrap(), Vec::<String>::new());

    // Only a ticket whose record does not parse has its history read whole.
    let text = "x".repeat(crate::memory::PASS_HISTORY_LIMIT_BYTES);
    for (name, payload) in [
        ("diagnostic_padding", serde_json::json!({ "text": text })),
        ("claim.done", serde_json::json!({ "bogus": 1 })),
    ] {
        dispatcher
            .store
            .append_event(ticket.id, name, &payload)
            .unwrap();
    }
    dispatcher.tick().unwrap();
    assert_eq!(
        *lines.lock().unwrap(),
        [
            "yardd: dispatcher: histories that did not fit the pass limit of 16 MiB and were read again: 1"
        ]
    );
}

#[test]
fn a_tick_over_a_second_logs_the_step_that_took_the_time() {
    let mut rig = rig("tick-timing-slow", false);
    rig.dispatcher.tick().unwrap();
    let lines = rig.take();
    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert!(
        line.starts_with("tick took 2.00 s (cpu ")
            && line.contains("): reading main's CI 2.00 s (cpu "),
        "{line}"
    );
}

#[test]
fn a_tick_that_ends_in_an_error_logs_its_line() {
    let mut rig = rig("tick-timing-error", false);
    rig.dispatcher.tick().unwrap();
    rig.take();
    // The first tick started the backup, which fails on its own thread.
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    while !rig.dispatcher.backup.as_ref().unwrap().handle.is_finished() {
        assert!(std::time::Instant::now() < limit, "the backup never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Main is read again, and the tick waits only for a repo's first read; the
    // failed backup still ends the tick.
    rig.dispatcher.force_first_main_reads();
    assert!(rig.dispatcher.tick().is_err());
    let lines = rig.take();
    assert!(
        lines.len() == 1 && lines[0].starts_with("tick took 2.00 s (cpu "),
        "{lines:?}"
    );
}

#[test]
fn a_tick_that_panics_logs_its_line() {
    let mut rig = rig("tick-timing-panic", true);
    let ended = std::panic::catch_unwind(AssertUnwindSafe(|| rig.dispatcher.tick()));
    assert!(ended.is_err());
    let lines = rig.take();
    assert!(
        lines.len() == 1 && lines[0].starts_with("tick took 2.00 s (cpu "),
        "{lines:?}"
    );
}

/// Removing an ended slot helper's worktree takes 2 seconds; no ticket
/// activates, so only the sweep is slow.
struct SlowSweep(Arc<FakeClock>);

impl Lanes for SlowSweep {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no pass in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn remove_scratch_checkout(&self, _: &str, _: &str, _: TicketId) -> Result<(), PortError> {
        self.0.advance(Duration::from_secs(2));
        Ok(())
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
fn a_slow_sweep_of_slot_helpers_logs_its_own_step() {
    let (mut config, _dir) = config("tick-timing-sweep");
    config.roles = None;
    let fake = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let (store, _) = crate::store::testing::as_running_activation(
        Store::open(&config.database, clock.clone()).unwrap(),
        "coordinator",
    );
    let helper = store.new_helper("model-a").unwrap();
    store
        .place_helper(helper.id, "example/widgets", "build-host")
        .unwrap();
    store
        .finish_helper(
            helper.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            (None, &Default::default()),
            None,
        )
        .unwrap();
    let shared = Arc::new(Shared::new(1));
    let lines: Lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    shared
        .tick
        .log_to(move |line| sink.lock().unwrap().push(line.to_string()));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(SlowSweep(fake)), shared).unwrap();
    dispatcher.tick().unwrap();
    let lines = std::mem::take(&mut *lines.lock().unwrap());
    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert!(
        line.contains("): sweeping slot helpers 2.00 s (cpu "),
        "{line}"
    );
}

/// Seed finished local and role jobs so quiet ticks cannot hide repeated
/// completion queries behind already-stored logs.
#[test]
fn finished_session_log_sweep_cost() {
    let (config, _dir) = config("finished-session-log-cost");
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "finished logs", &[]).id;
    let mut keys = Vec::new();
    for n in 0..400 {
        let key = format!("t-{}-build-1000-{n}", id.0);
        let dir = config.jobs.state.join(&key);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"kind\":\"said\",\"at\":1000,\"text\":\"work\"}\n",
        )
        .unwrap();
        std::fs::write(dir.join("exit"), "ended").unwrap();
        keys.push(key);
    }
    // These runner marks already have durable receipts; no socket is needed.
    // Without the role-log cache, every quiet sweep queries each receipt.
    for n in 0..200 {
        let key = format!("t-0-activation-1000-{n}");
        let dir = config.jobs.state.join(&key);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("runner"), "completed").unwrap();
        store.complete_session_log(&key).unwrap();
    }
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock,
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.keep_session_log();
    assert!(keys.iter().all(|key| store.session_log_whole(key).unwrap()));
    let work = crate::store::testing::count_work(&mut dispatcher.store);
    let cpu = crate::cpu_time::thread().unwrap();
    for _ in 0..5 {
        dispatcher.keep_session_log();
    }
    eprintln!(
        "400 finished local and 200 role logs, five quiet sweeps: {:?} thread CPU; SQL work {:?}",
        crate::cpu_time::thread().unwrap() - cpu,
        work.taken()
    );
    assert!(
        work.taken().0 < 500,
        "quiet sweeps must not re-read every finished log: {:?}",
        work.taken()
    );
    let cpu = crate::cpu_time::thread().unwrap();
    for _ in 0..5 {
        for key in &keys {
            store.session_run(key).unwrap();
            store.complete_session_log(key).unwrap();
            store.ticket(id).unwrap();
        }
    }
    eprintln!(
        "run, receipt and ticket lookups alone: {:?} thread CPU",
        crate::cpu_time::thread().unwrap() - cpu
    );
    let cpu = crate::cpu_time::thread().unwrap();
    for _ in 0..5 {
        store.alert_missing_session_logs().unwrap();
        store.prune_session_log(90).unwrap();
    }
    eprintln!(
        "missing alerts and pruning alone: {:?} thread CPU",
        crate::cpu_time::thread().unwrap() - cpu
    );
    // Isolate the old role sweep's receipt probes on the same completed
    // keys, independently of runner sockets or the local sweep.
    let cpu = crate::cpu_time::thread().unwrap();
    for _ in 0..5 {
        for key in &keys {
            assert!(store.session_log_whole(key).unwrap());
        }
    }
    eprintln!(
        "role-style receipt probes alone: {:?} thread CPU",
        crate::cpu_time::thread().unwrap() - cpu
    );

    let running = format!("t-{}-build-1000-401", id.0);
    let dir = config.jobs.state.join(&running);
    std::fs::create_dir_all(&dir).unwrap();
    let first = "{\"kind\":\"said\",\"at\":1000,\"text\":\"first\"}\n";
    let second = "{\"kind\":\"said\",\"at\":1001,\"text\":\"second\"}\n";
    std::fs::write(dir.join("events.jsonl"), first).unwrap();
    dispatcher.keep_session_log();
    assert!(!store.session_log_whole(&running).unwrap());
    std::fs::write(dir.join("events.jsonl"), format!("{first}{second}")).unwrap();
    std::fs::write(dir.join("exit"), "ended").unwrap();
    dispatcher.keep_session_log();
    assert!(store.session_log_whole(&running).unwrap());
    let run = store.session_run(&running).unwrap().unwrap();
    assert_eq!(store.session_events(run.id).unwrap().len(), 2);
    let held = config.jobs.state.join(&keys[0]);
    std::fs::create_dir(held.join("outputs")).unwrap();
    store.close_ticket(id).unwrap();
    dispatcher.keep_session_log();
    assert!(
        !dir.exists(),
        "newly closed ticket's completed job is removed"
    );
    assert!(held.exists(), "saved outputs protect a completed job");
    std::fs::remove_dir(held.join("outputs")).unwrap();
    dispatcher.keep_session_log();
    assert!(!held.exists(), "the directory goes once saved outputs go");
}
