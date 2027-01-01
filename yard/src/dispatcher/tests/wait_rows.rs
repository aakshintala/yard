//! Why a ticket waited, as the dispatcher records it (worker.md section 6b):
//! the rows a tick and a pass open, change and end.

use super::*;
use crate::ports::HeldBy;
use crate::ports::clock::fake::FakeClock;
use crate::ports::github::PrSnapshot;
use crate::store::{OpenWait, WaitRow};
use crate::types::Priority;

/// Each pass records a run and claims its ticket on the service host, as
/// the conductor's does, and ends with the ticket's next scripted outcome;
/// with none left, or for an unscripted ticket, `Done`. It notes the open
/// row each pass found as it started.
struct Waits {
    database: PathBuf,
    clock: Arc<FakeClock>,
    host: String,
    outcomes: Mutex<BTreeMap<TicketId, Vec<Outcome>>>,
    found: Mutex<Vec<(TicketId, Option<OpenWait>)>>,
    /// A ticket another ticket blocks while its pass runs.
    blocks: Mutex<BTreeMap<TicketId, TicketId>>,
    /// What a ticket's next pass does once it has started, before it ends.
    works: Mutex<BTreeMap<TicketId, Work>>,
    /// Every ticket's PR as GitHub answers a read of it.
    pr: Mutex<Option<PrSnapshot>>,
}

pub(super) type Work = Box<dyn FnOnce(&Store, &Shared) + Send>;

impl Lanes for Waits {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let store = Store::open(&self.database, self.clock.clone()).unwrap();
        self.found
            .lock()
            .unwrap()
            .push((id, store.open_wait(id).unwrap()));
        if !store.is_claimed(id).unwrap() {
            store
                .claim(id, &holder(&self.host), Duration::from_secs(3600))
                .unwrap();
        }
        let run = store.start_run(id, &self.host).unwrap();
        if let Some(by) = self.blocks.lock().unwrap().remove(&id) {
            store.block(id, by).unwrap();
        }
        let work = self.works.lock().unwrap().remove(&id);
        if let Some(work) = work {
            work(&store, shared);
        }
        let outcome = self
            .outcomes
            .lock()
            .unwrap()
            .get_mut(&id)
            .filter(|left| !left.is_empty())
            .map_or(Outcome::Done, |left| left.remove(0));
        let result = Ok(Report {
            outcome,
            alerts: Vec::new(),
        });
        store
            .end_run(run, crate::conductor::run_outcome(&result))
            .unwrap();
        result
    }

    fn ticket_pr_snapshot(
        &self,
        _: &str,
        _: crate::types::PrNumber,
    ) -> Result<Option<PrSnapshot>, ConductorError> {
        Ok(self.pr.lock().unwrap().clone())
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

pub(super) struct Rig {
    pub(super) dispatcher: Dispatcher,
    pub(super) store: Store,
    pub(super) clock: Arc<FakeClock>,
    pub(super) shared: Arc<Shared>,
    pub(super) config: Config,
    lanes: Arc<Waits>,
    _dir: TempDir,
}

mod attribution;

const START: Timestamp = Timestamp(1_000_000);

fn rig(name: &str, lanes: u32) -> Rig {
    rig_with(name, lanes, |_| {})
}

pub(super) fn rig_with(name: &str, lanes: u32, edit: impl FnOnce(&mut Config)) -> Rig {
    let (config, dir) = config(name);
    let mut config = one_build_entry(config, lanes);
    edit(&mut config);
    let clock = Arc::new(FakeClock::new(START));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let fake = Arc::new(Waits {
        database: config.database.clone(),
        clock: clock.clone(),
        host: config.service.host.clone(),
        outcomes: Mutex::new(BTreeMap::new()),
        found: Mutex::new(Vec::new()),
        blocks: Mutex::new(BTreeMap::new()),
        works: Mutex::new(BTreeMap::new()),
        pr: Mutex::new(None),
    });
    let shared = Arc::new(Shared::new(1));
    let dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), fake.clone(), shared.clone()).unwrap();
    Rig {
        dispatcher,
        store,
        clock,
        shared,
        config,
        lanes: fake,
        _dir: dir,
    }
}

impl Rig {
    pub(super) fn script(&self, id: TicketId, outcomes: Vec<Outcome>) {
        self.lanes.outcomes.lock().unwrap().insert(id, outcomes);
    }

    /// What GitHub answers from now on to a read of any ticket's PR.
    pub(super) fn pr(&self, snapshot: PrSnapshot) {
        *self.lanes.pr.lock().unwrap() = Some(snapshot);
    }

    /// What `id`'s next pass does before it ends.
    pub(super) fn work(&self, id: TicketId, work: impl FnOnce(&Store, &Shared) + Send + 'static) {
        self.lanes.works.lock().unwrap().insert(id, Box::new(work));
    }

    pub(super) fn tick(&mut self) {
        self.dispatcher.tick().unwrap();
        self.dispatcher.settle();
    }

    pub(super) fn advance(&self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs));
    }

    /// A ticket claimed on the service host, holding one of its lanes.
    pub(super) fn filler(&self, title: &str) -> TicketId {
        let id = ticket(&self.store, title, &[]).id;
        self.store
            .claim(
                id,
                &holder(&self.config.service.host),
                Duration::from_secs(3600),
            )
            .unwrap();
        id
    }

    /// `id` lets its lane go and closes.
    pub(super) fn free(&self, id: TicketId) {
        self.store
            .release_claim(id, &holder(&self.config.service.host))
            .unwrap();
        self.store.close_ticket(id).unwrap();
    }

    pub(super) fn rows(&self, id: TicketId) -> Vec<WaitRow> {
        self.store.wait_rows(id).unwrap()
    }

    fn at(&self, secs: i64) -> Timestamp {
        Timestamp(START.0 + secs * 1000)
    }
}

#[test]
fn restoring_deadline_waits_when_the_worker_never_registers() {
    let mut rig = rig_with("waits-restoring-deadline", 1, |config| {
        config
            .hosts
            .get_mut(&config.service.host)
            .unwrap()
            .worker_token = Some(PathBuf::from("worker.token"));
    });
    let host = rig.config.service.host.clone();
    rig.shared.lock().awaiting.insert(host.clone());
    let id = rig.filler("restoring");
    rig.store
        .append_event(id, PLACED, &json!({"host": host}))
        .unwrap();
    let run = rig.store.start_run(id, &host).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
    rig.store
        .finish_job(
            job.id,
            crate::ports::job_runner::JobState::Failed,
            "job log",
            None,
        )
        .unwrap();
    rig.store.end_run(run, "wait").unwrap();
    let who = holder(&host);
    rig.store
        .record_slot_wait(id, &job.key, "restoring")
        .unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease: Duration::from_secs(3600),
        })
        .unwrap();
    rig.advance(7199);
    rig.tick();
    assert!(!rig.store.parked(id).unwrap());
    assert!(
        rig.lanes.found.lock().unwrap().is_empty(),
        "the disconnected host admitted a pass"
    );
    rig.advance(1);
    rig.tick();
    assert!(!rig.store.parked(id).unwrap());
    assert!(rig.store.slot_wait(id).unwrap().unwrap().since_ms.is_some());
    assert!(rig.lanes.found.lock().unwrap().is_empty());
}

#[test]
fn restoring_deadline_does_not_park_after_registration() {
    let mut rig = rig_with("waits-restoring-registered", 1, |config| {
        config
            .hosts
            .get_mut(&config.service.host)
            .unwrap()
            .worker_token = Some(PathBuf::from("worker.token"));
    });
    let host = rig.config.service.host.clone();
    rig.shared.lock().awaiting.insert(host.clone());
    let id = rig.filler("restoring");
    rig.store
        .append_event(id, PLACED, &json!({"host": host}))
        .unwrap();
    let run = rig.store.start_run(id, &host).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
    rig.store
        .finish_job(
            job.id,
            crate::ports::job_runner::JobState::Failed,
            "job log",
            None,
        )
        .unwrap();
    rig.store.end_run(run, "wait").unwrap();
    let who = holder(&host);
    rig.store
        .record_slot_wait(id, &job.key, "restoring")
        .unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: id,
            holder: &who,
            lease: Duration::from_secs(3600),
        })
        .unwrap();
    rig.advance(7200);
    rig.store.worker_registered(&host, "test").unwrap();
    rig.tick();
    assert!(!rig.store.parked(id).unwrap());
}

#[test]
fn recovering_slot_wait_rows_record_each_timeout_cause() {
    let mut rig = rig("waits-slot-cause", 1);
    let id = rig.filler("recovering");
    let host = rig.config.service.host.clone();
    let holder = holder(&host);
    let held = crate::store::Held {
        ticket: id,
        holder: &holder,
        lease: Duration::from_secs(3600),
    };
    rig.store.record_slot_wait(id, "job", "spacing").unwrap();
    rig.store.begin_slot_wait(held).unwrap();
    let wait = || Outcome::Wait {
        step: Step::Build,
        on: Wait::BuildSlot(host.clone()),
    };
    rig.script(id, vec![wait(), wait()]);
    rig.tick();
    assert_eq!(
        rig.store.open_wait(id).unwrap().unwrap().cause.as_deref(),
        Some("spacing")
    );
    rig.store.record_slot_wait(id, "job", "restoring").unwrap();
    rig.advance(60);
    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(
        rows.iter()
            .map(|row| row.cause.as_deref())
            .collect::<Vec<_>>(),
        [Some("spacing"), Some("restoring")]
    );
    assert!(rows[0].ended_at.is_some());
}

/// A job refused for a full job cap, its pass retried in a second.
pub(super) fn job_cap() -> Outcome {
    Outcome::Wait {
        step: Step::Build,
        on: Wait::Held(
            Duration::from_secs(1),
            HeldBy::JobCap {
                ahead: None,
                placed: true,
                host: "lane-host".to_string(),
            },
        ),
    }
}

pub(super) fn ci() -> Outcome {
    Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    }
}

pub(super) fn reasons(rows: &[WaitRow]) -> Vec<&str> {
    rows.iter().map(|row| row.reason.as_str()).collect()
}

/// Refused a lane, then a job slot, then started: two closed rows whose
/// times meet. A tick that finds the same reason writes nothing. Only the
/// stretch that held a lane counts in `lane_secs`.
#[test]
fn a_lane_then_a_job_slot_then_a_start_gives_two_rows_that_meet() {
    let mut rig = rig("waits-lane-job", 1);
    let filler = rig.filler("filler");
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![job_cap(), Outcome::Done]);

    rig.tick();
    rig.advance(30);
    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["lane_cap"], "{rows:?}");
    assert_eq!(rows[0].cause.as_deref(), Some("unplaced"));
    assert_eq!(
        rows[0].started_at,
        rig.at(0),
        "the same reason writes nothing"
    );
    assert!(!rows[0].holds_lane);

    rig.advance(30);
    rig.free(filler);
    rig.tick();
    rig.advance(60);
    rig.tick();

    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["lane_cap", "job_cap"], "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rig.at(60)));
    assert_eq!(rows[1].started_at, rig.at(60), "the rows meet");
    assert_eq!(rows[1].ended_at, Some(rig.at(120)));
    assert!(rows[1].holds_lane);
    assert_eq!(
        rows[1].host.as_deref(),
        Some(rig.config.service.host.as_str())
    );

    let report = rig.store.held_report(Timestamp(0)).unwrap();
    let line = |reason: &str| {
        report
            .held
            .iter()
            .find(|line| line.reason == reason)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (line("lane_cap").total_secs, line("lane_cap").lane_secs),
        (60, 0)
    );
    assert_eq!(
        (line("job_cap").total_secs, line("job_cap").lane_secs),
        (60, 60)
    );
}

/// A ticket let in with nothing holding it waits on the tick, holding a
/// lane, until its job starts.
#[test]
fn a_ready_ticket_let_in_waits_on_the_tick_until_its_job_starts() {
    let mut rig = rig("waits-tick", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.tick();
    let found = rig.lanes.found.lock().unwrap().clone();
    let (_, open) = found.iter().find(|(ticket, _)| *ticket == id).unwrap();
    let open = open.clone().expect("a row while the pass starts");
    assert_eq!(open.reason, "tick");
    assert!(open.holds_lane);
    assert_eq!(open.host.as_deref(), Some(rig.config.service.host.as_str()));
    assert!(
        rig.store.open_wait(id).unwrap().is_none(),
        "the start ends it"
    );
}

/// Two tickets meet one free lane: the loser is `outranked`, naming the
/// winner and the key. Passed over again by another ticket, it gets a
/// second row.
#[test]
fn an_outranked_ticket_passed_over_by_two_tickets_gets_two_rows() {
    let mut rig = rig("waits-outranked", 2);
    rig.filler("filler");
    let first = ticket(&rig.store, "first", &[]).id;
    let behind = ticket(&rig.store, "behind", &[]).id;
    rig.store
        .set_priority(first, Priority::Urgent, "owner", Some("needed"))
        .unwrap();
    rig.script(first, vec![job_cap(); 100]);
    rig.script(behind, vec![job_cap(); 100]);

    rig.tick();
    let rows = rig.rows(behind);
    assert_eq!(reasons(&rows), ["outranked"], "{rows:?}");
    assert_eq!(rows[0].cause, Some(format!("{first} priority")));

    rig.advance(60);
    rig.free(first);
    let second = ticket(&rig.store, "second", &[]).id;
    rig.store
        .set_priority(second, Priority::Urgent, "owner", Some("needed"))
        .unwrap();
    rig.script(second, vec![job_cap(); 100]);
    rig.tick();

    let rows = rig.rows(behind);
    assert_eq!(reasons(&rows), ["outranked", "outranked"], "{rows:?}");
    assert_eq!(rows[1].cause, Some(format!("{second} priority")));
    assert_eq!(rows[0].ended_at, Some(rows[1].started_at));
}

/// Refused a lane, a job slot, then a lane again: three rows.
#[test]
fn a_lane_a_job_slot_and_a_lane_again_give_three_rows() {
    let mut rig = rig("waits-three", 1);
    let filler = rig.filler("filler");
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![job_cap()]);
    rig.tick();
    rig.advance(60);
    rig.free(filler);
    rig.tick();
    // It loses its lane and another ticket takes it.
    rig.advance(60);
    rig.store
        .release_claim(id, &holder(&rig.config.service.host))
        .unwrap();
    rig.filler("other");
    rig.tick();

    let rows = rig.rows(id);
    assert_eq!(
        reasons(&rows),
        ["lane_cap", "job_cap", "lane_cap"],
        "{rows:?}"
    );
}

/// An unparked ticket that waits to get its lane back holds none: its time
/// is not in `lane_secs`, and its row splits when it gets the lane.
#[test]
fn an_unparked_ticket_waiting_for_its_lane_holds_none_until_it_gets_one() {
    let mut rig = rig("waits-unparked", 1);
    let host = rig.config.service.host.clone();
    let id = ticket(&rig.store, "a", &[]).id;
    rig.store
        .claim(id, &holder(&host), Duration::from_secs(3600))
        .unwrap();
    let park = json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []});
    rig.store.append_event(id, "parked", &park).unwrap();
    rig.store
        .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();
    let filler = rig.filler("filler");
    rig.script(id, vec![job_cap(); 100]);

    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["lane_cap"], "{rows:?}");
    assert!(!rows[0].holds_lane);

    rig.advance(60);
    rig.free(filler);
    rig.tick();
    rig.advance(60);

    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["lane_cap", "job_cap"], "{rows:?}");
    assert!(rows[1].holds_lane, "it holds the lane it got");
    let report = rig.store.held_report(Timestamp(0)).unwrap();
    let lane: i64 = report.held.iter().map(|line| line.lane_secs).sum();
    assert_eq!(lane, 60, "{report:?}");
}

/// A pass that ends in a wait opens its row; a pause set before the retry
/// time leaves it; a pause still set at the retry time replaces it with
/// `paused`; the next pass ends it.
#[test]
fn a_pause_replaces_a_waits_row_only_once_its_retry_time_comes() {
    let mut rig = rig("waits-paused", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(), Outcome::Done]);
    let retry = rig.config.service.wait_secs as i64;

    rig.tick();
    assert_eq!(reasons(&rig.rows(id)), ["ci"]);
    rig.shared.lock().paused = true;
    rig.advance(retry as u64 / 2);
    rig.tick();
    assert_eq!(reasons(&rig.rows(id)), ["ci"], "before the retry time");

    rig.advance(retry as u64);
    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["ci", "paused"], "{rows:?}");
    assert!(rows[1].holds_lane, "its claim holds a lane");

    rig.advance(10);
    rig.shared.lock().paused = false;
    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["ci", "paused"], "{rows:?}");
    assert!(rows.iter().all(|row| row.ended_at.is_some()), "{rows:?}");
}

/// Two restarts: each ends the open rows at the last time `yardd` was seen,
/// the time it was down is in no row and both gaps count in
/// `unseen_secs`; the first tick opens the rows again.
#[test]
fn a_restart_ends_rows_at_the_last_sight_and_the_time_down_is_unseen() {
    let mut rig = rig("waits-restart", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(); 100]);
    // Ticks inside the wait the pass set start no pass, and record that
    // `yardd` was seen.
    let half = rig.config.service.wait_secs as i64 / 2;
    rig.tick();
    rig.advance(half as u64);
    rig.tick();
    for _ in 0..2 {
        rig.advance(600);
        rig.dispatcher = Dispatcher::new(
            rig.config.clone(),
            rig.clock.clone(),
            rig.lanes.clone(),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        rig.advance(30);
        rig.tick();
        rig.advance(half as u64);
        rig.tick();
    }

    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["ci", "ci", "ci"], "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rig.at(half)));
    assert_eq!(rows[1].started_at, rig.at(half + 630));
    assert_eq!(rows[1].ended_at, Some(rig.at(2 * half + 630)));
    assert_eq!(rows[2].started_at, rig.at(2 * half + 1260));
    let report = rig.store.held_report(Timestamp(0)).unwrap();
    assert_eq!(report.unseen_secs, 2 * 630, "{report:?}");
    let total: i64 = report.held.iter().map(|line| line.total_secs).sum();
    let window = 3 * half + 1260;
    assert_eq!(total + report.unseen_secs, window, "the window adds up");
}

/// A pause leaves rows alone that a pause does not explain: a parked ticket
/// keeps its claim and has no row; a blocked ticket with a pushed head can wait.
/// A running pass's own row stays, as does the lack of one for a running job.
#[test]
fn a_pause_gives_a_row_only_to_a_ticket_that_waits_on_a_limit() {
    let mut rig = rig("waits-pause-eligible", 8);
    let host = rig.config.service.host.clone();
    let parked = rig.filler("parked");
    rig.store
        .append_event(
            parked,
            "parked",
            &json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    let blocked = rig.filler("blocked");
    rig.store
        .append_event(blocked, "push.done", &json!({"commit": "abc"}))
        .unwrap();
    let blocker = ticket(&rig.store, "blocker", &[]).id;
    rig.store.block(blocked, blocker).unwrap();
    let running = rig.filler("running");
    let jobbed = rig.filler("jobbed");
    let waiting = rig.filler("waiting");
    rig.shared.lock().paused = true;
    // A pass at work, and a model job running.
    rig.shared.lock().running.insert(running);
    rig.shared.slots(&host).reserve_job(
        "job",
        None,
        crate::service::gate::JobAsk {
            ticket: Some(jobbed),
            repo: rig.store.ticket(jobbed).unwrap().repo,
            fix: false,
        },
    );
    rig.tick();
    // The pass at work holds a build slot's row.
    rig.store
        .wait_set(
            running,
            &Waiting::new(Reason::BuildSlot)
                .on(&host)
                .cause("full")
                .holding(true),
        )
        .unwrap();
    rig.advance(10);
    rig.tick();

    for id in [parked, jobbed] {
        assert_eq!(rig.rows(id), [], "{id}");
    }
    assert_eq!(reasons(&rig.rows(blocked)), ["paused"]);
    let rows = rig.rows(running);
    assert_eq!(reasons(&rows), ["build_slot"], "{rows:?}");
    assert_eq!(rows[0].ended_at, None, "its pass's row is left open");
    assert_eq!(reasons(&rig.rows(waiting)), ["paused"]);
}

/// After a restart a ticket let in whose model job still runs has no row:
/// the job is no wait.
#[test]
fn a_ticket_let_in_with_its_model_job_running_has_no_row() {
    let mut rig = rig("waits-adopted-job", 2);
    let host = rig.config.service.host.clone();
    let id = rig.filler("a");
    rig.shared.slots(&host).reserve_job(
        "job",
        None,
        crate::service::gate::JobAsk {
            ticket: Some(id),
            repo: rig.store.ticket(id).unwrap().repo,
            fix: false,
        },
    );
    rig.tick();
    assert_eq!(rig.rows(id), [], "no tick row for a job that runs");
}

/// The next pass of a ticket whose pass ended in a wait ends that wait as it
/// is let in: a second identical wait is a row of its own, and the time
/// between is in neither.
#[test]
fn the_next_pass_ends_the_wait_the_last_one_ended_in() {
    let mut rig = rig("waits-next-pass", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(), ci()]);
    let retry = rig.config.service.wait_secs;

    rig.tick();
    rig.advance(retry);
    rig.tick();

    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["ci", "ci"], "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rig.at(retry as i64)));
    assert_eq!(rows[1].started_at, rig.at(retry as i64));
    let found = rig.lanes.found.lock().unwrap().clone();
    assert!(
        found[1].1.is_none(),
        "{found:?}: the row ended before the pass worked"
    );
}

/// A placement failure meets a pass's wait before the retry time: the
/// pass's row stays until then, and the failure replaces it after.
#[test]
fn a_placement_failure_waits_for_the_retry_time_of_the_pass_wait() {
    let mut rig = rig("waits-placement-backoff", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    // Placed on a host the config does not name: no host can take it.
    rig.store
        .append_event(id, PLACED, &json!({ "host": "gone" }))
        .unwrap();
    rig.tick();
    assert_eq!(reasons(&rig.rows(id)), ["host"]);
    rig.advance(1);
    let waiting = Waiting::new(Reason::Github).holding(true);
    rig.store.wait_set(id, &waiting).unwrap();
    let retry = rig.clock.monotonic() + Duration::from_secs(100);
    rig.shared.lock().not_before.insert(id, retry);

    rig.advance(50);
    rig.tick();
    assert_eq!(
        reasons(&rig.rows(id)),
        ["host", "github"],
        "before the retry"
    );
    assert!(
        rig.shared.lock().unplaced.contains_key(&id),
        "still unplaced"
    );

    rig.advance(60);
    rig.tick();
    assert_eq!(
        reasons(&rig.rows(id)),
        ["host", "github", "host"],
        "after it"
    );
}

/// A pushed pass already in flight records its CI wait after a blocker is added.
#[test]
fn a_pass_that_waits_after_its_ticket_was_blocked_records_its_wait() {
    let mut rig = rig("waits-blocked-in-pass", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.store
        .append_event(id, "push.done", &json!({"commit": "abc"}))
        .unwrap();
    let blocker = ticket(&rig.store, "blocker", &[]).id;
    rig.script(id, vec![ci()]);
    rig.lanes.blocks.lock().unwrap().insert(id, blocker);
    rig.tick();
    assert_eq!(reasons(&rig.rows(id)), ["ci"]);
    assert!(rig.store.open_wait(id).unwrap().is_some());
}

/// A parked ticket whose host has no worker connected is refused as
/// `Disconnected` before admission looks at its park: it waits on no limit,
/// so the refusal opens no row.
#[test]
fn a_parked_ticket_on_a_disconnected_host_gets_no_row() {
    let mut rig = rig("waits-parked-disconnected", 2);
    let host = rig.config.service.host.clone();
    rig.config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    rig.dispatcher = Dispatcher::new(
        rig.config.clone(),
        rig.clock.clone(),
        rig.lanes.clone(),
        rig.shared.clone(),
    )
    .unwrap();
    let parked = rig.filler("parked");
    let waiting = rig.filler("waiting");
    rig.store
        .append_event(
            parked,
            "parked",
            &json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();

    rig.tick();
    rig.advance(10);
    rig.tick();

    assert_eq!(rig.rows(parked), [], "no row for a parked ticket");
    assert_eq!(reasons(&rig.rows(waiting)), ["host"], "a waiting one has");
}

/// A row decided from a scan or a callback is written only while the ticket
/// may still wait: one parked, held, blocked or closed since keeps none.
#[test]
fn a_row_written_for_a_ticket_that_stopped_waiting_is_not_opened() {
    let mut rig = rig("waits-stale-write", 8);
    rig.tick();
    let waiting = Waiting::new(Reason::Github).holding(true);

    let parked = ticket(&rig.store, "parked", &[]).id;
    rig.store
        .append_event(
            parked,
            "parked",
            &json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    let held = ticket(&rig.store, "held", &[]).id;
    rig.store.hold(held, &crate::store::Hold::Sighting).unwrap();
    let blocked = ticket(&rig.store, "blocked", &[]).id;
    let blocker = ticket(&rig.store, "blocker", &[]).id;
    rig.store.block(blocked, blocker).unwrap();
    let closed = ticket(&rig.store, "closed", &[]).id;
    rig.store.close_ticket(closed).unwrap();
    let open = ticket(&rig.store, "open", &[]).id;

    for id in [parked, held, blocked, closed, open] {
        write_wait(&rig.store, id, Some(&waiting)).unwrap();
    }
    for id in [parked, held, blocked, closed] {
        assert_eq!(rig.rows(id), [], "{id}");
    }
    assert_eq!(reasons(&rig.rows(open)), ["github"]);

    // A row it had is ended, not kept.
    write_wait(&rig.store, open, Some(&waiting)).unwrap();
    rig.store
        .append_event(
            open,
            "parked",
            &json!({"reason": "nothing_built", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    write_wait(&rig.store, open, Some(&Waiting::new(Reason::Ci))).unwrap();
    assert!(rig.store.open_wait(open).unwrap().is_none());
}

/// A pause set at the retry time of a pass's wait replaces its row with
/// `paused`, also for a ticket whose host is down: pause is the first
/// refusal admission meets.
#[test]
fn a_pause_at_the_retry_time_beats_a_host_refusal() {
    let mut rig = rig("waits-paused-host", 1);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.store
        .append_event(id, PLACED, &json!({ "host": "gone" }))
        .unwrap();
    rig.tick();
    assert_eq!(reasons(&rig.rows(id)), ["host"]);
    rig.advance(1);
    rig.store
        .wait_set(id, &Waiting::new(Reason::Github))
        .unwrap();
    let retry = rig.clock.monotonic() + Duration::from_secs(100);
    rig.shared.lock().not_before.insert(id, retry);
    rig.shared.lock().paused = true;

    rig.advance(50);
    rig.tick();
    assert_eq!(
        reasons(&rig.rows(id)),
        ["host", "github"],
        "before the retry"
    );

    rig.advance(60);
    rig.tick();
    assert_eq!(reasons(&rig.rows(id)), ["host", "github", "paused"]);
}

/// `count` open tickets of the repo with their PR open, kept out of the
/// ready list behind `blocker` so no pass starts them.
fn open_prs_behind(rig: &Rig, blocker: TicketId, count: u64) -> Vec<TicketId> {
    (1..=count)
        .map(|pr| {
            let id = ticket(&rig.store, &format!("pr {pr}"), &[]).id;
            rig.store
                .append_event(id, "open_pr.done", &json!({ "pr": pr }))
                .unwrap();
            rig.store.block(id, blocker).unwrap();
            id
        })
        .collect()
}

/// With 3 lanes and 3 open ticket PRs, a tick holds an unstarted ticket
/// with a stored `open_prs` row whose detail is the count and the limit;
/// once a PR merges, the next tick starts it and ends the row.
#[test]
fn a_tick_holds_an_unstarted_ticket_with_an_open_prs_row() {
    let mut rig = rig("waits-open-prs", 3);
    let blocker = ticket(&rig.store, "blocker", &[]).id;
    let prs = open_prs_behind(&rig, blocker, 3);
    let id = ticket(&rig.store, "new", &[]).id;

    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["open_prs"], "{rows:?}");
    assert!(!rows[0].holds_lane);
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(
        open.detail.as_deref(),
        Some("open ticket PRs of example/widgets: 3 of 3")
    );
    assert!(
        rig.lanes
            .found
            .lock()
            .unwrap()
            .iter()
            .all(|(ran, _)| *ran != id),
        "no pass ran"
    );

    rig.advance(30);
    rig.store
        .append_event(prs[0], "merge.done", &json!({"commit": "c1"}))
        .unwrap();
    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["open_prs", "tick"], "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rig.at(30)), "{rows:?}");
    assert!(rig.store.open_wait(id).unwrap().is_none());
    assert!(
        rig.lanes
            .found
            .lock()
            .unwrap()
            .iter()
            .any(|(ran, _)| *ran == id)
    );
}

/// A PR closed outside yard (the ticket parks with `pr_closed`) stops
/// counting: the tick after it admits the ticket the three PRs were holding.
#[test]
fn a_tick_admits_the_held_ticket_once_a_pr_is_seen_closed() {
    let mut rig = rig("waits-open-prs-closed", 3);
    let blocker = ticket(&rig.store, "blocker", &[]).id;
    let prs = open_prs_behind(&rig, blocker, 3);
    let id = ticket(&rig.store, "new", &[]).id;

    rig.tick();
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(open.reason, "open_prs", "{open:?}");
    assert_eq!(
        open.detail.as_deref(),
        Some("open ticket PRs of example/widgets: 3 of 3")
    );

    rig.advance(30);
    rig.store
        .append_event(
            prs[0],
            "parked",
            &json!({"step": "wait_ci", "reason": "pr_closed", "seen": "x", "logs": []}),
        )
        .unwrap();
    rig.tick();
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["open_prs", "tick"], "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rig.at(30)), "{rows:?}");
    assert!(
        rig.lanes
            .found
            .lock()
            .unwrap()
            .iter()
            .any(|(ran, _)| *ran == id)
    );
}

/// A host that disconnects takes its lanes out of the limit at the next
/// tick: a ticket let in under the larger limit is held by `open_prs` with
/// the smaller one in its stored detail.
#[test]
fn a_disconnect_changes_the_open_prs_hold_at_the_next_tick() {
    use crate::ports::job_runner::remote::Connection;
    use crate::worker::protocol::Message;
    use std::net::{TcpListener, TcpStream};

    let mut rig = rig_with("waits-open-prs-disconnect", 3, |config| {
        let service = config.service.host.clone();
        let mut remote = config.hosts[&service].clone();
        remote.worker_token = Some(PathBuf::from("token"));
        config.hosts.insert("far-host".to_string(), remote);
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("far-host", stream));
    connection.receive(Message::Capacity {
        lanes: Some(2),
        builds: Some(1),
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(rig.shared.workers.insert(connection.clone()));

    let blocker = ticket(&rig.store, "blocker", &[]).id;
    open_prs_behind(&rig, blocker, 4);
    let id = ticket(&rig.store, "new", &[]).id;
    rig.script(id, vec![ci()]);

    rig.tick();
    assert!(
        rig.lanes
            .found
            .lock()
            .unwrap()
            .iter()
            .any(|(ran, _)| *ran == id),
        "4 PRs under a limit of 5 let it in"
    );
    assert!(!reasons(&rig.rows(id)).contains(&"open_prs"));

    let later = rig.config.service.wait_secs + 30;
    rig.advance(later);
    // The pass waits on CI and lets its claim go; the next tick judges it.
    rig.store
        .release_claim(id, &holder(&rig.config.service.host))
        .unwrap();
    assert!(rig.shared.workers.remove(&connection));
    rig.tick();
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(open.reason, "open_prs", "{open:?}");
    assert_eq!(
        open.detail.as_deref(),
        Some("open ticket PRs of example/widgets: 4 of 3")
    );
    assert_eq!(open.since, rig.at(later as i64));
}

/// A pause of one repo (`yard pause --repo`, settings.md "A pause for one
/// repo") holds that repo's ready ticket on a `paused` row while another
/// repo's starts; its resume lets the held one start.
#[test]
fn a_paused_repo_holds_its_ticket_while_another_repo_launches() {
    let mut rig = rig_with("waits-repo-pause", 4, |config| {
        let other = config.repos.values().next().unwrap().clone();
        config.repos.insert("example/other".to_string(), other);
    });
    let own = ticket(&rig.store, "own", &[]).id;
    let own_repo = rig.store.ticket(own).unwrap().repo;
    assert_ne!(own_repo, "example/other");
    let mut new = crate::store::testing::new_ticket("held", &[]);
    new.repo = "example/other".to_string();
    let held = rig.store.new_ticket(&new).unwrap().id;
    rig.store
        .claim(
            held,
            &holder(&rig.config.service.host),
            Duration::from_secs(3600),
        )
        .unwrap();
    let slots = rig.shared.slots(&rig.config.service.host);
    let review = rig.shared.slots(crate::store::REVIEW_WORKER);
    let ask = |id, repo: &str| crate::service::gate::JobAsk {
        ticket: Some(id),
        repo: repo.to_string(),
        fix: false,
    };
    let rank = |id| crate::service::gate::Rank {
        level: if id == held {
            Priority::Urgent
        } else {
            Priority::Normal
        },
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unmarked: true,
        unclaimed: false,
        claimed_at: None,
        ticket: id,
    };
    for pool in [&slots, &review] {
        pool.set_job_caps(Some(1), Some(1));
        pool.reserve_job(
            "full",
            None,
            crate::service::gate::JobAsk {
                ticket: None,
                repo: "example/other".to_string(),
                fix: false,
            },
        );
        assert!(
            pool.take_job(
                "held",
                &ask(held, "example/other"),
                rank(held),
                &Default::default()
            )
            .is_err()
        );
        pool.end_pass(held);
    }
    rig.shared.lock().paused_repos.insert(
        "example/other".to_string(),
        crate::store::Pause {
            by: "owner".to_string(),
            reason: Some("backing out".to_string()),
            since: START,
        },
    );
    let started = |rig: &Rig| -> Vec<TicketId> {
        let found = rig.lanes.found.lock().unwrap();
        found.iter().map(|(id, _)| *id).collect()
    };

    rig.tick();
    for pool in [&slots, &review] {
        pool.free_key("full");
        pool.set_job_caps(Some(1), Some(1));
        assert!(
            pool.take_job("own", &ask(own, &own_repo), rank(own), &Default::default())
                .is_ok(),
            "paused repo must not keep the free slot"
        );
    }
    assert_eq!(
        started(&rig),
        [own],
        "only the unpaused repo's ticket starts"
    );
    assert_eq!(reasons(&rig.rows(held)), ["paused"]);
    // The refusal names the repo, so `yard run` says which pause holds it.
    let why = admit(
        &rig.store,
        &rig.config,
        &*rig.lanes,
        &rig.shared,
        held,
        None,
        &mut Medians::new(),
    )
    .unwrap()
    .unwrap_err();
    assert!(why.contains("paused for example/other"), "{why}");

    rig.advance(10);
    rig.shared.lock().paused_repos.remove("example/other");
    rig.tick();
    assert!(started(&rig).contains(&held), "a resume lets it start");
    let rows = rig.rows(held);
    assert!(rows.iter().all(|row| row.ended_at.is_some()), "{rows:?}");
}

/// DECISION-1102-1: on a host that takes unmarked work, its lanes full of
/// unmarked tickets, a ticket marked for it that became ready after an
/// unmarked one of its level takes the next free lane, the unmarked one
/// `outranked` on `marked`. With no marked ticket waiting, the unmarked
/// one takes the lane that frees next.
#[test]
fn a_ticket_marked_for_the_host_takes_its_next_free_lane_first() {
    let mut rig = rig("waits-marked-first", 2);
    let host = rig.config.service.host.clone();
    let (one, two) = (rig.filler("one"), rig.filler("two"));
    let general = ticket(&rig.store, "general", &[]).id;
    let marked = ticket(&rig.store, "marked", &[]).id;
    rig.store
        .set_host_mark(marked, Some(&host), "surveyor")
        .unwrap();
    rig.script(marked, vec![job_cap(); 100]);
    // The passes of the two waiting tickets, in order; the fillers' own
    // passes are not counted.
    let passes = |rig: &Rig| -> Vec<TicketId> {
        let found = rig.lanes.found.lock().unwrap();
        let waiting = |id: &TicketId| *id == general || *id == marked;
        found.iter().map(|(id, _)| *id).filter(waiting).collect()
    };

    rig.tick();
    assert_eq!(passes(&rig), Vec::<TicketId>::new(), "both lanes are taken");

    rig.advance(60);
    rig.free(one);
    rig.tick();
    assert_eq!(passes(&rig), [marked]);
    let rows = rig.rows(general);
    let last = rows.last().expect("general waits");
    assert_eq!(last.reason, "outranked", "{rows:?}");
    assert_eq!(last.cause, Some(format!("{marked} marked")));

    rig.advance(60);
    rig.free(two);
    rig.tick();
    assert!(passes(&rig).contains(&general), "{:?}", passes(&rig));
}
