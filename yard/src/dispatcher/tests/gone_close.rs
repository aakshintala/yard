//! A requested close of a ticket whose repo the config no longer names
//! (t-1776, D-1776-1): its jobs are stopped and recorded, or ended lost when
//! their host has left the config, and then the ticket closes.

use super::*;
use crate::StoreConfig;
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::store::testing::ticket;
use crate::types::JobId;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Lanes whose stop ends the ticket's unfinished jobs the way a stop does,
/// when `fail` is unset; a stop with `fail` set answers HostDown. Counts
/// each stop and each pass it is asked for.
struct Stopping {
    database: std::path::PathBuf,
    clock: Arc<dyn Clock>,
    fail: AtomicBool,
    stops: Mutex<Vec<Option<Vec<String>>>>,
    passes: AtomicUsize,
}

impl Stopping {
    fn new(config: &Config, clock: &Arc<dyn Clock>, fail: bool) -> Arc<Self> {
        Arc::new(Stopping {
            database: config.database.clone(),
            clock: clock.clone(),
            fail: AtomicBool::new(fail),
            stops: Mutex::new(Vec::new()),
            passes: AtomicUsize::new(0),
        })
    }
}

impl Lanes for Stopping {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        self.passes.fetch_add(1, Ordering::SeqCst);
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "no pass expected".to_string(),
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

    fn stop_jobs(
        &self,
        ticket: TicketId,
        keys: Option<&[String]>,
        _: &Shared,
    ) -> Result<(), crate::service::ServiceError> {
        self.stops
            .lock()
            .unwrap()
            .push(keys.map(<[String]>::to_vec));
        if self.fail.load(Ordering::SeqCst) {
            return Err(crate::service::ServiceError::Port(PortError::HostDown {
                host: "unreachable".to_string(),
            }));
        }
        let store = Store::open(&self.database, self.clock.clone())?;
        for job in store.unfinished_jobs(ticket)? {
            if keys.is_none_or(|keys| keys.contains(&job.key)) {
                store.end_job_unfenced(&job.key, "stopped: test stop", (None, Usage::default()))?;
            }
        }
        Ok(())
    }
}

/// A ticket of the config's repo, placed and with a close requested, its
/// repo then removed from the config; `job_host`, when given, runs one
/// build job of it.
fn gone_repo_close(
    config: &mut Config,
    store: &Store,
    job_host: Option<&str>,
) -> (TicketId, Option<JobId>) {
    let id = ticket(store, "a", &[]).id;
    store
        .append_event(id, PLACED, &json!({ "host": config.service.host }))
        .unwrap();
    let job = job_host.map(|host| {
        let run = store.start_run(id, host).unwrap();
        store.new_job(run, id, JobKind::Build).unwrap().id
    });
    let close = json!({"reason": "abandon", "by": "owner"});
    let done = store
        .close_or_request(id, None, "close.requested", &close, || Ok(()))
        .unwrap();
    assert!(matches!(done, crate::store::CloseDone::Requested(_)));
    config.repos.clear();
    (id, job)
}

/// The names of the events on `id`, in the order they were written.
fn names(store: &Store, id: TicketId) -> Vec<String> {
    store
        .events(id)
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect()
}

/// Tick and settle `times` times.
fn ticks(dispatcher: &mut Dispatcher, times: usize) {
    for _ in 0..times {
        dispatcher.tick().unwrap();
        dispatcher.settle();
    }
}

#[test]
fn a_parked_ticket_whose_repo_left_the_config_closes_with_no_stop_or_pass() {
    let (mut config, _dir) = config("gone-repo-parked");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let (id, _) = gone_repo_close(&mut config, &store, None);
    store.start_yardd_run().unwrap();
    store.yardd_ticked().unwrap();
    let waiting = crate::store::Waiting::new(crate::store::Reason::LaneCap).on("lane-host");
    store.wait_set(id, &waiting).unwrap();
    assert!(store.open_wait(id).unwrap().is_some());
    let lanes = Stopping::new(&config, &clock, false);
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 3);

    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
    assert!(lanes.stops.lock().unwrap().is_empty());
    assert_eq!(lanes.passes.load(Ordering::SeqCst), 0);
    assert!(store.open_wait(id).unwrap().is_none());
}

#[test]
fn a_job_on_a_configured_host_is_stopped_recorded_once_and_ended_before_the_close() {
    let (mut config, _dir) = config("gone-repo-job");
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let (id, job) = gone_repo_close(&mut config, &store, Some(&host));
    let lanes = Stopping::new(&config, &clock, false);
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 3);

    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
    assert_eq!(lanes.stops.lock().unwrap().len(), 1);
    assert_eq!(lanes.passes.load(Ordering::SeqCst), 0);
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    let events = names(&store, id);
    assert_eq!(
        events.iter().filter(|name| *name == "job.stopped").count(),
        1
    );
    let stopped = events
        .iter()
        .position(|name| name == "job.stopped")
        .unwrap();
    let closed = events
        .iter()
        .position(|name| name == "after_merge.done")
        .unwrap();
    assert!(
        stopped < closed,
        "the job is stopped before the close: {events:?}"
    );
    let stopped_row = store
        .events(id)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "job.stopped")
        .unwrap();
    assert_eq!(stopped_row.payload["job"], json!(job.unwrap().0));
    assert_eq!(stopped_row.payload["by"], json!("owner"));
    assert_eq!(stopped_row.payload["why"], json!("ticket closed"));
}

#[test]
fn a_stop_that_fails_leaves_the_ticket_open_until_a_later_tick_closes_it() {
    let (mut config, _dir) = config("gone-repo-stop-fails");
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let (id, _) = gone_repo_close(&mut config, &store, Some(&host));
    let lanes = Stopping::new(&config, &clock, true);
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 1);

    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Open
    );
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    assert_eq!(
        names(&store, id)
            .iter()
            .filter(|name| *name == "job.stopped")
            .count(),
        1
    );

    lanes.fail.store(false, Ordering::SeqCst);
    ticks(&mut dispatcher, 1);

    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    assert_eq!(
        names(&store, id)
            .iter()
            .filter(|name| *name == "job.stopped")
            .count(),
        1,
        "the stop is recorded once, not again by the later tick"
    );
}

#[test]
fn a_job_on_a_host_that_left_the_config_ends_lost_and_the_ticket_closes() {
    let (mut config, _dir) = config("gone-repo-host-gone");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let (id, _) = gone_repo_close(&mut config, &store, Some("gone-host"));
    let lanes = Stopping::new(&config, &clock, false);
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 3);

    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
    assert!(lanes.stops.lock().unwrap().is_empty());
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    let jobs = store.jobs(id).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed));
    assert_eq!(
        jobs[0].log.as_deref(),
        Some("lost: host gone-host is not in [hosts]; the ticket closed")
    );
    assert!(!names(&store, id).contains(&"job.stopped".to_string()));
}

/// yardd's own lanes, so a stop is routed to a host as it is in service.
pub(super) fn live_lanes(config: &Config) -> Arc<crate::service::LiveLanes> {
    Arc::new(crate::service::LiveLanes {
        config: config.clone().into(),
        yard: std::path::PathBuf::from("yard"),
        workers: Default::default(),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    })
}

#[test]
fn a_job_is_stopped_on_its_own_host_when_the_tickets_host_left_the_config() {
    let (mut config, _dir) = config("gone-repo-ticket-host-gone");
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let (id, _) = gone_repo_close(&mut config, &store, Some(&host));
    store
        .append_event(id, PLACED, &json!({ "host": "gone-host" }))
        .unwrap();
    let lanes = live_lanes(&config);
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 2);

    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
}

#[test]
fn a_job_on_a_host_other_than_the_tickets_is_stopped_through_that_host() {
    let dir = TempDir::new("disp", "gone-repo-other-host");
    let text = crate::config::testing::full("yard.db").replacen(
        "[service]\n",
        "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
        1,
    ) + "\n[hosts.other-host]\nlanes = 1\nbuilds = 1\nworker_token = \"keys/other.token\"\n";
    let mut config = Config::parse(&text, dir.path()).unwrap();
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    // The job's run is on the ticket's host, as a host check's is.
    let (id, job) = gone_repo_close(&mut config, &store, Some(&host));
    store.set_job_host(job.unwrap(), "other-host").unwrap();
    let lanes = live_lanes(&config);
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();

    ticks(&mut dispatcher, 1);

    // No worker of that host is connected, so its stop does not get through.
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Open
    );
    let failed: Vec<String> = shared
        .lock()
        .stuck_stops
        .values()
        .map(|stuck| stuck.host.clone())
        .collect();
    assert_eq!(failed, ["other-host"]);
}

#[test]
fn a_review_worker_job_is_stopped_before_closing_a_removed_lane() {
    let (mut config, _dir) = config("gone-repo-review-worker");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    store.trust_reviews("owner").unwrap();
    let (id, _) = gone_repo_close(&mut config, &store, None);
    let run = store.start_run(id, "gone-host").unwrap();
    let job = store.new_job(run, id, JobKind::Review).unwrap();
    store
        .order_review(&job.key, &crate::types::CommitSha("head".to_string()))
        .unwrap();
    let lanes = Stopping::new(&config, &clock, false);
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 1);

    assert_eq!(
        lanes.stops.lock().unwrap().len(),
        1,
        "the review worker must receive a stop before its ticket closes"
    );
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
}

#[test]
fn a_removed_lane_review_is_routed_to_the_review_worker_by_live_lanes() {
    let (mut config, _dir) = config("gone-repo-live-review-worker");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    store.trust_reviews("owner").unwrap();
    let (id, _) = gone_repo_close(&mut config, &store, None);
    let run = store.start_run(id, "gone-host").unwrap();
    let job = store.new_job(run, id, JobKind::Review).unwrap();
    store
        .order_review(&job.key, &crate::types::CommitSha("head".to_string()))
        .unwrap();
    let lanes = live_lanes(&config);
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config, clock, lanes, shared.clone()).unwrap();
    ticks(&mut dispatcher, 1);
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Open
    );
    assert_eq!(
        shared.lock().stuck_stops.get(&job.key).unwrap().host,
        crate::store::REVIEW_WORKER
    );
}

#[test]
fn a_ticket_whose_repo_is_configured_is_not_closed_here() {
    let (config, _dir) = config("gone-repo-configured");
    let host = config.service.host.clone();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "a", &[]).id;
    store
        .append_event(id, PLACED, &json!({ "host": host }))
        .unwrap();
    let run = store.start_run(id, &host).unwrap();
    store.new_job(run, id, JobKind::Build).unwrap();
    let close = json!({"reason": "abandon", "by": "owner"});
    store
        .close_or_request(id, None, "close.requested", &close, || Ok(()))
        .unwrap();
    let lanes = Stopping::new(&config, &clock, false);
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();

    ticks(&mut dispatcher, 1);

    assert!(lanes.stops.lock().unwrap().is_empty());
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Open
    );
}
