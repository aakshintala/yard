//! A whole dispatcher tick costs the same with ten times the history
//! (docs/design/console-api.md, "A read costs what it returns").
//!
//! Edit for: the live work the measured tick meets, or how a kind of history
//! is seeded. The bound and the known failures are in
//! `testing/history_cost.rs`.

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::CheckState;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::testing::{Taken, count_operation};
use crate::testing::history_cost::{Axis, TICK, hold};
use serde_json::{Value, json};

#[test]
fn tick_prunes_stale_live_roots_without_removing_open_threads() {
    use crate::store::{NewPost, OWNER, PostKind, YARDD};
    let (config, _dir) = config("prune-live-roots");
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let post = |body: &str| NewPost {
        sender: OWNER.into(),
        addressee: Some("flywheel".into()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: body.into(),
    };
    let stale = store.new_post(&post("Settled")).unwrap().id;
    store.resolve_topic(stale, YARDD, None).unwrap();
    let live = store.new_post(&post("Still open")).unwrap().id;
    crate::store::testing::execute(
        &store,
        "INSERT OR IGNORE INTO live_roots (root) VALUES (?1)",
        [stale],
    );
    let conn = rusqlite::Connection::open(&config.database).unwrap();
    let contains = |root| -> bool {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM live_roots WHERE root = ?1)",
            [root],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert!(contains(stale) && contains(live));
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.tick().unwrap();
    assert!(!contains(stale), "upkeep must remove the stale candidate");
    assert!(contains(live), "upkeep must keep the open thread");
}

/// How much of each kind of history a store holds.
#[derive(Clone, Copy)]
struct History {
    closed: usize,
    events: usize,
    session: usize,
    jobs: usize,
}

const SMALL: History = History {
    closed: 30,
    events: 40,
    session: 100,
    jobs: 200,
};

type Answer = Sender<Result<Report, ConductorError>>;

/// The real conductor on fakes. The fakes stay on one thread, as they are not
/// shared between threads, and outlive each pass, as a code host does.
struct Conductor {
    passes: Mutex<Sender<(TicketId, Answer)>>,
    /// One word lets one pass start. The test gives it once the tick's own
    /// chores are over, so what they read never depends on how far the pass
    /// has come.
    start: Mutex<Receiver<()>>,
}

impl Conductor {
    fn new(
        config: &Config,
        clock: &Arc<dyn Clock>,
        shared: &Arc<Shared>,
        start: Receiver<()>,
    ) -> Conductor {
        let (passes, asked) = channel::<(TicketId, Answer)>();
        let (config, clock, shared) = (config.clone(), clock.clone(), shared.clone());
        std::thread::spawn(move || {
            let (code_host, jobs, git) =
                (FakeCodeHost::new(), FakeJobRunner::new(), FakeGit::new());
            code_host.open_with(CheckState::Pending);
            for (id, answer) in asked {
                let store = Store::open(&config.database, clock.clone()).unwrap();
                let ports = crate::service::Ports {
                    store: &store,
                    code_host: &code_host,
                    jobs: &jobs,
                    git: &git,
                };
                let host = &config.service.host;
                let report = crate::service::run_pass(ports, &config, &shared, host, id);
                drop(store);
                let _ = answer.send(report);
            }
        });
        Conductor {
            passes: Mutex::new(passes),
            start: Mutex::new(start),
        }
    }
}

impl Lanes for Conductor {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let _ = self.start.lock().unwrap().recv();
        let (answer, report) = channel();
        self.passes.lock().unwrap().send((id, answer)).unwrap();
        report.recv().unwrap()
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

fn session_events(from: usize, to: usize) -> Vec<Value> {
    (from..to)
        .map(|n| json!({"n": n, "kind": "text", "at": 1_000_000, "text": format!("line {n}")}))
        .collect()
}

#[derive(Clone, Copy)]
enum MainRead {
    Normal,
    PendingThenFresh,
    Pending,
}

/// The work of one whole tick, with the pass it starts, on a store that holds
/// `history`. The live work is the same whatever the history: one ticket that
/// waits on its checks, and one whose build is running and has written one
/// line since the last tick.
fn tick_work(name: &str, history: History, main_read: MainRead) -> Taken {
    let (config, _dir) = config(&format!("history-{name}"));
    let fake = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let mut store = Store::open(&config.database, clock.clone()).unwrap();
    let host = config.service.host.clone();

    let old = ticket(&store, "old", &[]).id;
    let passed = ticket(&store, "waits on its checks", &[]).id;
    let building = ticket(&store, "builds", &[]).id;
    let run = store.start_run(building, &host).unwrap();
    let job = store.new_job(run, building, JobKind::Build).unwrap();
    store.set_job_host(job.id, &host).unwrap();
    store.set_job_handle(job.id, "1").unwrap();
    let dir = config.jobs.state.join(&job.key);
    std::fs::create_dir_all(&dir).unwrap();
    let log = |to: usize| {
        let lines: String = session_events(0, to)
            .iter()
            .map(|e| format!("{e}\n"))
            .collect();
        std::fs::write(dir.join("events.jsonl"), lines).unwrap();
    };
    log(history.session);
    store
        .log_append(&job.key, 0, &session_events(0, history.session))
        .unwrap();

    for n in 0..history.closed {
        let id = ticket(&store, &format!("closed {n}"), &[]).id;
        store
            .append_event(id, "ticket.edited", &json!({"revision": 2}))
            .unwrap();
        store.close_ticket(id).unwrap();
        store
            .append_event(
                id,
                "after_merge.done",
                &json!({"unblocked": [], "note_owed": false}),
            )
            .unwrap();
    }
    for n in 0..history.events {
        store
            .append_event(passed, "ticket.edited", &json!({"revision": n}))
            .unwrap();
    }
    let ended = store.start_run(old, &host).unwrap();
    for _ in 0..history.jobs {
        let job = store.new_job(ended, old, JobKind::Check).unwrap();
        store.set_job_host(job.id, &host).unwrap();
        store
            .finish_job(job.id, JobState::Succeeded, "", None)
            .unwrap();
    }
    store.end_run(ended, "merged").unwrap();
    store.close_ticket(old).unwrap();

    let shared = Arc::new(Shared::new(2));
    shared.lock().running.insert(building);
    let (chores_over, start) = channel();
    let lanes = Arc::new(Conductor::new(&config, &clock, &shared, start));
    let mut dispatcher = Dispatcher::new(config.clone(), clock, lanes, shared).unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| Ok(no_copy())));
    // The first ticks take the ticket to its wait. Each later one is a day on,
    // so every chore is due.
    let mut work = Taken::default();
    for tick in 1..=4 {
        fake.advance(Duration::from_secs(90_000));
        log(history.session + tick);
        // Force a pending read before the last tick to reproduce the old
        // race without relying on when the fake reader thread is scheduled.
        let pending = tick == 4 && !matches!(main_read, MainRead::Normal);
        let _pending = if pending {
            dispatcher.force_pending_main_reads()
        } else {
            Vec::new()
        };
        // Each daily main read must finish inside this tick's measurement;
        // otherwise whether it is fresh depends on the reader thread's timing.
        if !pending || !matches!(main_read, MainRead::Pending) {
            dispatcher.force_first_main_reads();
        }
        let operation = count_operation(&mut store);
        let started = dispatcher.tick().unwrap();
        chores_over.send(()).unwrap();
        dispatcher.settle();
        work = operation.taken();
        drop(operation);
        assert_eq!(started, [passed], "tick {tick}");
    }
    let names: Vec<_> = store
        .events(passed)
        .unwrap()
        .iter()
        .map(|e| e.name.clone())
        .collect();
    assert_eq!(names.last().map(String::as_str), Some("ci.queued_seen"));
    work
}

/// Every case starts from the same small store, measured once.
fn hold_tick(axis: Axis, name: &str, large: History) {
    static BASE: OnceLock<Taken> = OnceLock::new();
    let small = BASE.get_or_init(|| tick_work("base", SMALL, MainRead::Normal));
    if axis == Axis::SessionEvents {
        let repeated = tick_work("repeat-base", SMALL, MainRead::PendingThenFresh);
        assert_eq!(
            *small, repeated,
            "a pending fake main read must not change the measured tick"
        );
        let stale = tick_work("stale-base", SMALL, MainRead::Pending);
        // A fresh answer checks the open conditions and their holders; both
        // SELECTs must be measured, regardless of reader thread timing.
        assert_eq!(repeated.selects, stale.selects + 2);
    }
    let large = tick_work(name, large, MainRead::Normal);
    eprintln!("{axis:?}: 1x: {small:?}; 10x: {large:?}");
    hold(TICK, axis, small, &large);
}

#[test]
fn a_tick_costs_the_same_with_ten_times_the_closed_tickets() {
    let closed = SMALL.closed * 10;
    hold_tick(Axis::ClosedTickets, "closed", History { closed, ..SMALL });
}

#[test]
fn a_tick_costs_the_same_with_ten_times_one_open_tickets_events() {
    let events = SMALL.events * 10;
    hold_tick(Axis::TicketEvents, "events", History { events, ..SMALL });
}

#[test]
fn a_tick_costs_the_same_with_ten_times_one_sessions_events() {
    let session = SMALL.session * 10;
    hold_tick(Axis::SessionEvents, "session", History { session, ..SMALL });
}

#[test]
fn a_tick_costs_the_same_with_ten_times_the_ended_jobs() {
    let jobs = SMALL.jobs * 10;
    hold_tick(Axis::EndedJobs, "jobs", History { jobs, ..SMALL });
}
