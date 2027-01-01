//! The watch through a tick (pipeline.md, "The watch"; D-1148-1): what no
//! event triggers reaches the role `[alerts]` routes it to, once, and a
//! quiet watch writes nothing.

use crate::StoreConfig;
use std::time::Duration;

use serde_json::json;

use super::*;

mod currency;
mod merge_stall;

/// A pass that takes its claim on the host it was placed on, as the
/// conductor's does, then waits on another pass: a launched ticket keeps
/// taking a lane after its pass thread ends (t-1264).
struct Claiming {
    config: Config,
    clock: Arc<dyn Clock>,
}

impl Lanes for Claiming {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let host = shared.lock().on_host.get(&id).cloned();
        let host = host.unwrap_or_else(|| self.config.service.host.clone());
        let store = Store::open_configured(&self.config, self.clock.clone()).unwrap();
        let _ = store.claim(id, &holder(&host), Duration::from_secs(2 * 3600));
        WaitingOnPass.pass(id, shared)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        WaitingOnPass.main_ci(repo)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in the watch tests")
    }
}

struct Watched {
    fake: Arc<crate::ports::clock::fake::FakeClock>,
    dispatcher: Dispatcher,
    store: Store,
}

impl Watched {
    fn new(name: &str) -> (Watched, TempDir) {
        let dir = TempDir::new("disp", name);
        let config = crate::config::testing::parse(
            &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
            dir.path(),
        )
        .unwrap();
        (Watched::with(config, name), dir)
    }

    fn with(config: Config, _name: &str) -> Watched {
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn Clock> = fake.clone();
        let shared = Arc::new(Shared::new(1));
        let lanes = Claiming {
            config: config.clone(),
            clock: clock.clone(),
        };
        let dispatcher =
            Dispatcher::new(config.clone(), clock.clone(), Arc::new(lanes), shared).unwrap();
        let store = Store::open(&config.database, clock).unwrap();
        Watched {
            fake,
            dispatcher,
            store,
        }
    }

    fn tick_after(&mut self, minutes: u64) {
        self.fake.advance(Duration::from_secs(minutes * 60));
        self.dispatcher.tick().unwrap();
        // The tick's passes end before the test reads what they left.
        self.dispatcher.settle();
    }

    /// Model successive post-claim readings while these fixtures deliberately
    /// leave a lane available instead of letting launch refill it.
    fn idle_claim_ticks(&mut self) {
        self.dispatcher.note_idle_tick(self.fake.now()).unwrap();
        self.fake.advance(Duration::from_secs(30));
        self.dispatcher.note_idle_tick(self.fake.now()).unwrap();
    }

    /// The alerts flywheel has: the test repo's role, and `idle`'s default.
    fn alerts(&self) -> Vec<String> {
        self.store
            .read_posts(&crate::store::PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.addressee == "flywheel")
            .map(|post| post.body)
            .collect()
    }

    /// A model job for `id` takes a job slot on the first host, as a
    /// running job does.
    fn run_job(&self, id: TicketId) {
        let host = self.dispatcher.config.hosts.keys().next().unwrap().clone();
        let ask = crate::service::gate::JobAsk {
            ticket: Some(id),
            repo: self.store.ticket(id).unwrap().repo,
            fix: false,
        };
        let rank = crate::service::gate::Rank {
            level: self.store.ticket(id).unwrap().priority,
            not_fix: true,
            fixes_main_at: None,
            urgent_at: None,
            unmarked: true,
            unclaimed: false,
            claimed_at: None,
            ticket: id,
        };
        self.dispatcher
            .shared
            .slots(&host)
            .take_job(&format!("job-{id}"), &ask, rank, &Default::default())
            .unwrap();
    }

    fn open(&self) -> Vec<String> {
        self.store
            .open_conditions()
            .unwrap()
            .into_iter()
            .map(|open| open.name)
            .collect()
    }
}

/// A ticket whose job died with its PR open has no event after: within an
/// hour its stall reaches its repo's role, once, and its next event
/// clears it.
#[test]
fn startup_tick_reads_existing_pr_before_watch_and_throttles_refresh() {
    use crate::ports::github::PrState;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct ClosedPr(Arc<AtomicUsize>);
    impl Lanes for ClosedPr {
        fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
            WaitingOnPass.pass(id, shared)
        }
        fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
            WaitingOnPass.main_ci(repo)
        }
        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!()
        }
        fn ticket_pr_state(
            &self,
            _: &str,
            _: crate::types::PrNumber,
        ) -> Result<Option<PrState>, ConductorError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Some(PrState::Closed))
        }
    }
    let (config, _dir) = config("watch-startup-pr-refresh");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let id = ticket(&store, "existing", &[]).id;
    store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    fake.advance(Duration::from_secs(46 * 60));
    let reads = Arc::new(AtomicUsize::new(0));
    let mut dispatcher = Dispatcher::new(
        config,
        clock,
        Arc::new(ClosedPr(reads.clone())),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(
        store
            .open_ticket_prs(&store.ticket(id).unwrap().repo)
            .unwrap(),
        0
    );
    assert!(
        !store
            .open_conditions()
            .unwrap()
            .iter()
            .any(|c| c.name == format!("stall:{id}"))
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    fake.advance(Duration::from_secs(59));
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    fake.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

/// With no `[github]` a tick asks GitHub nothing and opens no condition,
/// though a ticket of a repo since removed still has its PR open (D-1910-1).
#[test]
fn a_tick_with_no_github_reads_nothing_and_alerts_nothing() {
    use crate::ports::github::{PrSnapshot, PrState, RunAttempt, RunJob, WorkflowRun};
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[derive(Default)]
    struct Counted(AtomicUsize);
    impl Counted {
        fn read<T>(&self) -> Result<T, ConductorError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(ConductorError::Port(PortError::Failed {
                port: "github",
                message: "asked".into(),
            }))
        }
    }
    struct NoGithub(Arc<Counted>);
    impl Lanes for NoGithub {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!("no repo is configured")
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            self.0.read()
        }
        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!()
        }
        fn ticket_pr_state(
            &self,
            _: &str,
            _: crate::types::PrNumber,
        ) -> Result<Option<PrState>, ConductorError> {
            self.0.read()
        }
        fn ticket_pr_snapshot(
            &self,
            _: &str,
            _: crate::types::PrNumber,
        ) -> Result<Option<PrSnapshot>, ConductorError> {
            self.0.read()
        }
        fn workflow_runs(
            &self,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<Vec<WorkflowRun>, ConductorError> {
            self.0.read()
        }
        fn run_jobs(&self, _: &str, _: RunAttempt) -> Result<Vec<RunJob>, ConductorError> {
            self.0.read()
        }
        fn sync_issues(&self, _: &str, _: bool, _: &Shared) -> Result<(), ConductorError> {
            self.0.read()
        }
    }
    let dir = TempDir::new("disp", "watch-no-github");
    let text = crate::config::testing::unconnected(&crate::config::testing::full("yard.db"));
    let config = Config::parse(&text, dir.path()).unwrap();
    assert!(config.github.is_none() && config.repos.is_empty());
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let id = ticket(&store, "left open", &[]).id;
    store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    let asked = Arc::new(Counted::default());
    let mut dispatcher = Dispatcher::new(
        config,
        clock,
        Arc::new(NoGithub(asked.clone())),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    for _ in 0..3 {
        dispatcher.tick().unwrap();
        dispatcher.settle();
        fake.advance(Duration::from_secs(61));
    }
    assert_eq!(asked.0.load(Ordering::SeqCst), 0);
    assert_eq!(store.open_conditions().unwrap().len(), 0);
}

#[test]
fn externally_closed_pr_does_not_stall_but_reopened_quiet_pr_does() {
    use crate::ports::github::PrState;
    let (mut watched, _dir) = Watched::new("watch-external-close");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    super::super::watch::reconcile_ticket_prs(&watched.store, |_, _| Some(PrState::Closed))
        .unwrap();
    watched.tick_after(46);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    super::super::watch::reconcile_ticket_prs(&watched.store, |_, _| Some(PrState::Open)).unwrap();
    watched.tick_after(2);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

#[test]
fn outage_does_not_count_as_stall_silence() {
    let (mut watched, _dir) = Watched::new("watch-outage-stall");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.store.start_yardd_run().unwrap();
    watched.store.yardd_ticked().unwrap();
    watched.fake.advance(Duration::from_secs(120 * 60));
    watched.store.yardd_ticked().unwrap();
    assert!(watched.store.outage().unwrap().is_some());
    watched.fake.advance(Duration::from_secs(60));
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// t-3008: a running job whose activity predates an outage is not stalled by
/// it: its window starts when `yardd` returns, and alerts 45 minutes later.
#[test]
fn a_running_job_whose_activity_predates_an_outage_is_alerted_only_after_return() {
    let (mut watched, dir) = Watched::new("watch-outage-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let jobdir = dir.path().join("jobs").join(&job.key);
    std::fs::create_dir_all(&jobdir).unwrap();
    let events = jobdir.join("events.jsonl");
    std::fs::write(&events, "{\"type\":\"usage\"}\n").unwrap();
    // Written at the fake clock's start, before the outage below.
    std::fs::File::options()
        .write(true)
        .open(&events)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1_000))
        .unwrap();
    watched.store.set_job_handle(job.id, &job.key).unwrap();
    watched.store.start_yardd_run().unwrap();
    watched.store.yardd_ticked().unwrap();
    watched.fake.advance(Duration::from_secs(120 * 60));
    watched.store.yardd_ticked().unwrap();
    assert!(watched.store.outage().unwrap().is_some());
    watched.fake.advance(Duration::from_secs(60));
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched.fake.advance(Duration::from_secs(45 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("stall:{id}")));
}

#[test]
fn a_ticket_still_silent_45_minutes_after_an_outage_is_alerted() {
    let (mut watched, _dir) = Watched::new("watch-outage-alert");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.store.start_yardd_run().unwrap();
    watched.store.yardd_ticked().unwrap();
    watched.fake.advance(Duration::from_secs(120 * 60));
    watched.store.yardd_ticked().unwrap();
    watched.fake.advance(Duration::from_secs(45 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("stall:{id}")));
}

#[test]
fn a_ticket_with_its_pr_open_and_no_event_for_45_minutes_is_alerted_once() {
    let (mut watched, _dir) = Watched::new("watch-stall");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(44);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    watched.tick_after(2);
    let stall = format!("stall:{id}");
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].starts_with(&format!(
            "Wait {stall}: no event for 45 minutes\n\n{id} has had no event"
        )),
        "{alerts:?}"
    );
    assert!(alerts[0].contains("open_pr.done"), "{alerts:?}");
    watched.tick_after(30);
    assert_eq!(watched.alerts().len(), 1, "one alert until it clears");
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&stall), "{:?}", watched.open());
}

/// The same park reason twice in a row reaches the route at once, and a
/// close of the ticket clears it.
#[test]
fn the_same_park_reason_twice_is_alerted_as_churn() {
    let (mut watched, _dir) = Watched::new("watch-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    let park = json!({"step": "build", "reason": "tests_failed", "seen": "", "logs": [], "for": "surveyor"});
    for name in ["parked", "unparked", "parked"] {
        let payload = if name == "parked" {
            park.clone()
        } else {
            json!({})
        };
        watched.store.append_event(id, name, &payload).unwrap();
    }
    watched.tick_after(0);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains(&format!("churn:{id}")) && alerts[0].contains("both tests_failed"),
        "{alerts:?}"
    );
    watched.tick_after(2);
    assert_eq!(watched.alerts().len(), 1);
}

/// A repeated park already held by the alert's role needs no duplicate
/// alert; its notice tells the role why the repetition matters.
#[test]
fn repeated_park_at_alert_role_is_named_on_the_notice_not_alerted() {
    let (mut watched, _dir) = Watched::new("watch-park-repeat");
    let id = ticket(&watched.store, "a", &[]).id;
    let park =
        json!({"step": "build", "reason": "job_failed", "seen": "", "logs": [], "for": "flywheel"});
    watched.store.append_event(id, "parked", &park).unwrap();
    watched
        .store
        .append_event(id, "unparked", &json!({}))
        .unwrap();
    watched.store.append_event(id, "parked", &park).unwrap();
    let notice = watched.store.open_park(id).unwrap().unwrap();
    assert!(
        notice
            .detail
            .unwrap()
            .contains("The previous park had the same reason: job_failed.")
    );
    let key = format!("churn:{id}");
    // A pre-deploy alert is rechecked and closed.
    watched
        .dispatcher
        .store
        .condition_open(&key, Some("old alert"))
        .unwrap();
    watched
        .dispatcher
        .store
        .condition_alert(&key, 0, Some("old alert"))
        .unwrap();
    watched.tick_after(0);
    assert!(!watched.open().contains(&key));
    // An independent merge cause still opens a churn condition.
    for _ in 0..3 {
        watched
            .store
            .append_event(id, "wait_ci.merged_main", &json!({}))
            .unwrap();
    }
    watched.tick_after(5);
    assert!(watched.open().contains(&key));
}

/// A multi-role route still alerts every recipient when one has the park.
#[test]
fn repeated_park_alerts_both_roles_when_one_holds_it() {
    let dir = TempDir::new("disp", "watch-churn-two-roles");
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"))
        .replace(
            "\n[alerts]\n",
            "\n[alerts]\nchurn = [\"flywheel\", \"surveyor\"]\n",
        );
    let config = crate::config::testing::parse(&text, dir.path()).unwrap();
    let mut watched = Watched::with(config, "watch-churn-two-roles");
    let id = ticket(&watched.store, "a", &[]).id;
    let park =
        json!({"step": "build", "reason": "job_failed", "seen": "", "logs": [], "for": "flywheel"});
    for name in ["parked", "unparked", "parked"] {
        let payload = if name == "parked" {
            park.clone()
        } else {
            json!({})
        };
        watched.store.append_event(id, name, &payload).unwrap();
    }
    watched.tick_after(0);
    for role in ["flywheel", "surveyor"] {
        let posts = watched
            .store
            .read_posts(&crate::store::PostFilter {
                addressee: role,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap();
        let alerts: Vec<_> = posts
            .iter()
            .filter(|post| {
                post.addressee == role
                    && post.body.contains(&format!("churn:{id}"))
                    && post.body.contains("both job_failed")
            })
            .collect();
        assert_eq!(alerts.len(), 1, "{role}: {posts:?}");
    }
}

/// A quiet watch, nothing holding, writes no post and opens nothing.
#[test]
fn a_quiet_watch_writes_nothing() {
    let (mut watched, _dir) = Watched::new("watch-quiet");
    for minutes in [0, 46, 60] {
        watched.tick_after(minutes);
    }
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert_eq!(watched.open(), Vec::<String>::new());
}

/// A job that runs with no event for 45 minutes, before any PR: the ticket,
/// found by its running job, is alerted once, and cleared by its next event.
#[test]
fn a_running_job_with_no_pr_and_no_event_for_45_minutes_is_alerted_once() {
    let (mut watched, _dir) = Watched::new("watch-running");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    watched.tick_after(0);
    watched.tick_after(44);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    watched.tick_after(2);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains(&format!("stall:{id}")), "{alerts:?}");
    watched.tick_after(10);
    assert_eq!(watched.alerts().len(), 1, "one alert until it clears");
    watched
        .store
        .append_event(id, "build.done", &json!({}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// t-1167: a running job whose job dir's `events.jsonl` was written inside the
/// window is live, whatever the ticket's own last event says.
#[test]
fn a_running_job_still_writing_events_is_not_a_stall() {
    let (mut watched, dir) = Watched::new("watch-live-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    // The handle is the job's key, as the runner returns it: the dir is
    // under `[jobs] state`.
    let jobdir = dir.path().join("jobs").join(&job.key);
    std::fs::create_dir_all(&jobdir).unwrap();
    let events = jobdir.join("events.jsonl");
    std::fs::write(&events, "{\"type\":\"usage\"}\n").unwrap();
    // Written 10 minutes before the alert, by the fake clock.
    std::fs::File::options()
        .write(true)
        .open(&events)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1_000 + 36 * 60_000))
        .unwrap();
    watched.store.set_job_handle(job.id, &job.key).unwrap();
    watched.tick_after(0);
    watched.tick_after(46);
    assert_eq!(watched.alerts(), Vec::<String>::new());
}

/// t-1167: a running job whose job dir's `events.jsonl` was last written
/// past the window, and no ticket event inside it, is stalled.
#[test]
fn a_running_job_quiet_past_the_window_is_a_stall() {
    let (mut watched, dir) = Watched::new("watch-quiet-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let jobdir = dir.path().join("jobs").join(&job.key);
    std::fs::create_dir_all(&jobdir).unwrap();
    let events = jobdir.join("events.jsonl");
    std::fs::write(&events, "{\"type\":\"usage\"}\n").unwrap();
    // Written at the fake clock's start, so 46 minutes old at the alert.
    std::fs::File::options()
        .write(true)
        .open(&events)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1_000))
        .unwrap();
    watched.store.set_job_handle(job.id, &job.key).unwrap();
    watched.tick_after(0);
    watched.tick_after(46);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains(&format!("stall:{id}")), "{alerts:?}");
    assert!(
        alerts[0].contains("last wrote 46 minutes ago"),
        "{alerts:?}"
    );
}

/// t-1167: a job on a worker is judged by the last event its session log
/// stored in `yardd`, inside the window here, so no stall.
#[test]
fn a_running_job_whose_stored_session_log_is_fresh_is_not_a_stall() {
    let (mut watched, _dir) = Watched::new("watch-remote-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Review)
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(40);
    let at = 1_000 + 40 * 60_000;
    watched
        .store
        .log_append(&job.key, 0, &[json!({"kind": "usage", "at": at})])
        .unwrap();
    watched.tick_after(6);
    assert_eq!(watched.alerts(), Vec::<String>::new());
}

/// A running job for `id` whose job dir holds a supervisor `lock`, and
/// whose session log stored a turn at `logged` ms, as a long model turn
/// leaves it: no ticket event and no `events.jsonl` write since its claim.
fn job_with_lock(watched: &Watched, dir: &TempDir, id: TicketId, lock: &str, logged: i64) {
    let run = watched.store.start_run(id, "mac").unwrap();
    let job = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let jobdir = dir.path().join("jobs").join(&job.key);
    std::fs::create_dir_all(&jobdir).unwrap();
    std::fs::write(jobdir.join("lock"), lock).unwrap();
    watched.store.set_job_handle(job.id, &job.key).unwrap();
    watched
        .store
        .log_append(&job.key, 0, &[json!({"kind": "usage", "at": logged})])
        .unwrap();
}

/// t-1266: a job whose ticket has had no event for 45 minutes, whose
/// supervisor is up and whose session logged a turn 2 minutes ago, is alive
/// in a long model turn: no stall.
#[test]
fn a_live_job_whose_session_logged_a_turn_2_minutes_ago_is_not_a_stall() {
    let (mut watched, dir) = Watched::new("watch-live-turn");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    watched.tick_after(0);
    // This test's own process stands in for the job's supervisor.
    let lock = std::process::id().to_string();
    job_with_lock(&watched, &dir, id, &lock, 1_000 + 44 * 60_000);
    watched.tick_after(46);
    assert_eq!(watched.alerts(), Vec::<String>::new());
}

/// t-1266: a job whose supervisor is gone is dead, however fresh its session
/// log: its ticket's 46 quiet minutes raise the stall.
#[test]
fn a_dead_job_with_a_fresh_session_log_is_a_stall() {
    let (mut watched, dir) = Watched::new("watch-dead-job");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched.run_job(id);
    watched.tick_after(0);
    // A process that ran and was reaped: its pid names no process now.
    let mut child = crate::testing::command("true").spawn().unwrap();
    child.wait().unwrap();
    let lock = child.id().to_string();
    job_with_lock(&watched, &dir, id, &lock, 1_000 + 44 * 60_000);
    watched.tick_after(46);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains(&format!("stall:{id}")), "{alerts:?}");
    assert!(!alerts[0].contains("Its running job"), "{alerts:?}");
}

/// t-1163: a ticket held with a stale claim and its PR open runs no job and
/// waits on its hold; that is no stall.
#[test]
fn a_held_ticket_with_a_stale_claim_is_not_a_stall() {
    let (mut watched, _dir) = Watched::new("watch-held");
    let id = ticket(&watched.store, "a", &[]).id;
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched
        .store
        .claim(id, &holder(&host), Duration::from_secs(60))
        .unwrap();
    watched.fake.advance(Duration::from_secs(120));
    let until = Timestamp(watched.fake.now().0 + 30 * 86_400_000);
    watched
        .store
        .hold(id, &crate::store::Hold::Date { until })
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(60);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// The wait of a pass that ended at merge on `wait`, as the pass records it.
fn at_merge(watched: &Watched, id: TicketId, wait: &Wait) {
    let waiting = crate::dispatcher::wait_waiting(wait, false, None);
    watched.store.wait_set(id, &waiting).unwrap();
}

/// A green ticket with its PR open.
fn green(watched: &mut Watched) -> TicketId {
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    // A wait row is written only once the run has ticked.
    watched.tick_after(0);
    id
}

/// A watch pass `minutes` on, with no tick: the passes of a tick would
/// replace the wait rows these tests set.
fn watch_after(watched: &mut Watched, minutes: u64) {
    watched.fake.advance(Duration::from_secs(minutes * 60));
    watched.dispatcher.watch_now().unwrap();
}

/// t-1227: a green ticket with its PR open that waits at merge on a merge
/// hold, an overlap or a second review's approval runs no job and waits on
/// that: no stall past 12 hours. One whose merge hold was set while it still
/// waits on CI is stalled as before, as that wait is not the hold's.
#[test]
fn a_merge_held_ticket_is_not_a_stall() {
    let waits = [
        Wait::MergeHeld("held by admin: ship order".into()),
        Wait::Blockers("waiting for t-1".into()),
        Wait::Overlap("t-1 is ahead".into()),
        Wait::SecondReview("surveyor has not approved".into()),
        Wait::Held(
            Duration::from_secs(20),
            crate::ports::HeldBy::MergeLock {
                repo: "example/widgets".into(),
                holder: TicketId(99),
            },
        ),
    ];
    for (at, wait) in waits.iter().enumerate() {
        let (mut watched, _dir) = Watched::new(&format!("watch-held-{at}"));
        let id = green(&mut watched);
        at_merge(&watched, id, wait);
        watch_after(&mut watched, 12 * 60 + 1);
        assert!(!watched.open().contains(&format!("stall:{id}")), "{at}");
        assert_eq!(watched.alerts(), Vec::<String>::new(), "{at}");
    }
    // A self-lock wait (lost lease or interrupted check) has nobody ahead
    // being watched. Suppressing it would hide a stopped merge queue.
    let (mut watched, _dir) = Watched::new("watch-self-merge-lock");
    let id = green(&mut watched);
    at_merge(
        &watched,
        id,
        &Wait::Held(
            Duration::from_secs(20),
            crate::ports::HeldBy::MergeLock {
                repo: "example/widgets".into(),
                holder: id,
            },
        ),
    );
    watch_after(&mut watched, 46);
    assert!(watched.open().contains(&format!("stall:{id}")));

    let (mut watched, _dir) = Watched::new("watch-hold-at-ci");
    let id = green(&mut watched);
    watched
        .store
        .set_merge_hold(id, true, "admin", Some("ship order: behind t-1"))
        .unwrap();
    at_merge(&watched, id, &Wait::ChecksPending);
    watch_after(&mut watched, 46);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

/// An open overlap remains quiet when another ticket outranks it.
#[test]
fn an_open_overlap_on_an_outranked_wait_is_not_a_stall() {
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-overlap-outranked");
    let id = green(&mut watched);
    watched
        .store
        .append_event(
            id,
            "merge.overlap_wait",
            &json!({"behind": "t-99", "files": ["src/x"]}),
        )
        .unwrap();
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::Outranked).cause("unplaced"))
        .unwrap();
    watch_after(&mut watched, 46);
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// A connected host with no job capacity must not stall its queued ticket.
#[test]
fn a_full_connected_host_does_not_stall_its_lane_wait() {
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-full-host-lane-wait");
    let id = green(&mut watched);
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    assert!(crate::dispatcher::hosts::connected(
        &watched.dispatcher.config,
        &watched.dispatcher.shared,
        &host,
    ));
    watched.store.set_job_cap(&host, 1).unwrap();
    let ask = crate::service::gate::JobAsk {
        ticket: None,
        repo: "other".to_string(),
        fix: false,
    };
    watched
        .dispatcher
        .shared
        .slots(&host)
        .reserve_job("held", None, ask);
    assert_eq!(watched.dispatcher.shared.slots(&host).jobs_in_use(), 1);
    assert!(
        !crate::dispatcher::hosts::running_jobs(
            &watched.dispatcher.config,
            &watched.dispatcher.shared,
        )
        .contains(&id)
    );
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::LaneCap).on(host.clone()))
        .unwrap();
    let waits = watched.store.open_waits().unwrap();
    assert!(waits.iter().any(|wait| wait.ticket == id
        && wait.reason == "lane_cap"
        && wait.host.as_deref() == Some(&host)));
    watch_after(&mut watched, 46);
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// t-2774: a lane wait on a host that is not connected is no lane wait of a
/// full host, so the ticket stalls as before.
#[test]
fn a_lane_wait_on_a_disconnected_host_still_stalls() {
    use crate::store::{Reason, Waiting};
    let dir = TempDir::new("disp", "watch-disconnected-lane-wait");
    let mut config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(std::path::PathBuf::from("token"));
    let mut watched = Watched::with(config, "watch-disconnected-lane-wait");
    let id = green(&mut watched);
    assert!(!crate::dispatcher::hosts::connected(
        &watched.dispatcher.config,
        &watched.dispatcher.shared,
        &host,
    ));
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::LaneCap).on(host.clone()))
        .unwrap();
    watch_after(&mut watched, 46);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

/// t-2774: a lane wait on a full connected host is not a stall; once a lane
/// frees, the window counts from then, so a ticket not picked up is stalled.
#[test]
fn a_lane_wait_stalls_once_a_freed_lane_has_been_idle_the_window() {
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-freed-lane-wait");
    let id = green(&mut watched);
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    watched.store.set_job_cap(&host, 1).unwrap();
    let ask = crate::service::gate::JobAsk {
        ticket: None,
        repo: "other".to_string(),
        fix: false,
    };
    watched
        .dispatcher
        .shared
        .slots(&host)
        .reserve_job("held", None, ask);
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::LaneCap).on(host.clone()))
        .unwrap();
    watch_after(&mut watched, 46);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched.dispatcher.shared.slots(&host).free_key("held");
    // The pass that sees the lane free starts its window.
    watch_after(&mut watched, 0);
    watch_after(&mut watched, 44);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watch_after(&mut watched, 2);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

/// t-1383: an overlap wait stays open while the ticket's stored wait is
/// `lane_cap`, its host full: still no stall.
#[test]
fn an_open_overlap_on_a_lane_cap_wait_is_not_a_stall() {
    use crate::store::{Reason, Waiting};
    for stored_wait in [true, false] {
        let (mut watched, _dir) = Watched::new(&format!("watch-overlap-lane-cap-{stored_wait}"));
        let id = green(&mut watched);
        watched
            .store
            .append_event(
                id,
                "merge.overlap_wait",
                &json!({"behind": "t-99", "files": ["src/x"]}),
            )
            .unwrap();
        if stored_wait {
            watched
                .store
                .wait_set(id, &Waiting::new(Reason::LaneCap).cause("unplaced"))
                .unwrap();
        }
        watch_after(&mut watched, 46);
        assert!(!watched.open().contains(&format!("stall:{id}")));
        // The overlap ends: the ticket waits on a lane alone, and stalls after
        // 45 quiet minutes as before.
        watched
            .store
            .append_event(id, "merge.overlap_done", &json!({"reason": "merged"}))
            .unwrap();
        watch_after(&mut watched, 44);
        assert!(!watched.open().contains(&format!("stall:{id}")));
        watch_after(&mut watched, 2);
        assert!(watched.open().contains(&format!("stall:{id}")));
    }
}

/// t-1383: a running job that is quiet past the limit stalls, whether its
/// ticket's overlap wait is open or ended.
#[test]
fn a_quiet_running_job_stalls_during_an_overlap_wait_and_after_it() {
    use crate::store::{Reason, Waiting};
    for ended in [false, true] {
        let (mut watched, _dir) = Watched::new(&format!("watch-overlap-running-{ended}"));
        let id = green(&mut watched);
        watched
            .store
            .append_event(
                id,
                "merge.overlap_wait",
                &json!({"behind": "t-99", "files": ["src/x"]}),
            )
            .unwrap();
        if ended {
            watched
                .store
                .append_event(id, "merge.overlap_done", &json!({"reason": "merged"}))
                .unwrap();
        }
        watched
            .store
            .wait_set(id, &Waiting::new(Reason::LaneCap).cause("unplaced"))
            .unwrap();
        watched.run_job(id);
        watch_after(&mut watched, 46);
        assert!(watched.open().contains(&format!("stall:{id}")), "{ended}");
    }
}

/// t-1383 (D-1383-1): on a `lane_cap` wait a merge-only hold silences the
/// stall only when the merge is the ticket's next step; with CI next the hold
/// does not explain the quiet.
#[test]
fn a_merge_hold_on_a_lane_cap_wait_is_quiet_only_with_the_merge_next() {
    use crate::store::{Reason, Waiting};
    for (at_merge, reason) in [
        (true, Reason::LaneCap),
        (true, Reason::Outranked),
        (false, Reason::LaneCap),
    ] {
        let (mut watched, _dir) = Watched::new(&format!("watch-hold-{at_merge}-{reason:?}"));
        let id = ticket(&watched.store, "a", &[]).id;
        let mut record = vec![
            (
                "claim.done",
                json!({"holder": "run@m1", "worktree": {"path": "worktrees/t-1", "branch": "yard/t-1"}}),
            ),
            ("questions.done", json!({"job": 1, "questions": []})),
            ("build.done", json!({"job": 2, "commit": "c1"})),
            ("check.done", json!({"job": 3, "commit": "c1"})),
            ("push.done", json!({"commit": "c1"})),
            ("open_pr.done", json!({"pr": 1})),
        ];
        if at_merge {
            record.push(("wait_ci.done", json!({"commit": "c1"})));
            for (job, kind) in [(4, "code"), (5, "behaviour")] {
                record.push((
                    "review.done",
                    json!({"job": job, "review": job, "commit": "c1", "findings": [], "kind": kind}),
                ));
            }
        }
        for (name, payload) in record {
            watched.store.append_event(id, name, &payload).unwrap();
        }
        watched.tick_after(0);
        watched
            .store
            .set_merge_hold(id, true, "admin", Some("ship order: behind t-99"))
            .unwrap();
        watched
            .store
            .wait_set(id, &Waiting::new(reason).cause("unplaced"))
            .unwrap();
        watch_after(&mut watched, 46);
        assert_eq!(
            watched.open().contains(&format!("stall:{id}")),
            !at_merge,
            "{at_merge}"
        );
    }
}

/// An open blocker holds a merge despite a lane-cap wait, but not forever.
#[test]
fn a_blocked_merge_on_a_lane_cap_wait_is_quiet_until_the_blocker_ends() {
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-blocker-lane-cap");
    let id = ticket(&watched.store, "a", &[]).id;
    let blocker = ticket(&watched.store, "blocker", &[]).id;
    for (name, payload) in [
        (
            "claim.done",
            json!({"holder": "run@m1", "worktree": {"path": "worktrees/t-1", "branch": "yard/t-1"}}),
        ),
        ("questions.done", json!({"job": 1, "questions": []})),
        ("build.done", json!({"job": 2, "commit": "c1"})),
        ("check.done", json!({"job": 3, "commit": "c1"})),
        ("push.done", json!({"commit": "c1"})),
        ("open_pr.done", json!({"pr": 1})),
        ("wait_ci.done", json!({"commit": "c1"})),
        (
            "review.done",
            json!({"job": 4, "review": 4, "commit": "c1", "findings": [], "kind": "code"}),
        ),
        (
            "review.done",
            json!({"job": 5, "review": 5, "commit": "c1", "findings": [], "kind": "behaviour"}),
        ),
    ] {
        watched.store.append_event(id, name, &payload).unwrap();
    }
    watched.tick_after(0);
    watched.store.block(id, blocker).unwrap();
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::LaneCap).cause("unplaced"))
        .unwrap();
    watch_after(&mut watched, 46);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched.store.unblock(id, blocker).unwrap();
    watch_after(&mut watched, 46);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

/// t-1227 (P-9609): a green ticket waiting only on a second review's
/// approval is no stall; after 12 hours the second-review role is reminded
/// once, the lane and the coordinator never, and an approval resolves it.
#[test]
fn a_second_review_wait_reminds_its_role_after_12_hours_only() {
    let (mut watched, _dir) = Watched::new("watch-second-review");
    let id = green(&mut watched);
    watched
        .store
        .append_event(
            id,
            "second_review.due",
            &json!({"head": "abc123", "paths": ["src/x"], "role": "surveyor"}),
        )
        .unwrap();
    at_merge(
        &watched,
        id,
        &Wait::SecondReview("surveyor's approval".into()),
    );
    let reminders = |watched: &Watched| {
        watched
            .store
            .open_cards_to(Some("surveyor"), "second-review-late ")
            .unwrap()
            .len()
    };
    watch_after(&mut watched, 11 * 60);
    assert_eq!(reminders(&watched), 0, "not yet 12 hours");
    // A pass that rechecks the wait writes a fresh row: the 12 hours count
    // from the head's due event, not from the row.
    at_merge(
        &watched,
        id,
        &Wait::SecondReview("surveyor's approval".into()),
    );
    watch_after(&mut watched, 61);
    assert_eq!(reminders(&watched), 1);
    watch_after(&mut watched, 60);
    assert_eq!(reminders(&watched), 1, "once per head");
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched
        .store
        .resolve_second_review_of(id, "abc123", "surveyor approved")
        .unwrap();
    assert_eq!(reminders(&watched), 0, "an approval resolves it");
}

/// t-1227 (P-9492, P-9604): a green ticket held at merge, by a hold or an
/// overlap, behind a blocker raises no alert past 12 hours, while the
/// blocker, quiet as long, is stalled.
#[test]
fn a_merge_held_waiter_stays_quiet_and_its_blocker_stalls() {
    let waits = [
        Wait::MergeHeld("held by admin: ship order".into()),
        Wait::Overlap("the blocker is ahead".into()),
    ];
    for (at, wait) in waits.iter().enumerate() {
        let (mut watched, _dir) = Watched::new(&format!("watch-blocker-{at}"));
        let blocker = green(&mut watched);
        let waiter = green(&mut watched);
        at_merge(&watched, blocker, &Wait::ChecksPending);
        at_merge(&watched, waiter, wait);
        watch_after(&mut watched, 12 * 60 + 1);
        let open = watched.open();
        assert!(open.contains(&format!("stall:{blocker}")), "{at}: {open:?}");
        assert!(!open.contains(&format!("stall:{waiter}")), "{at}: {open:?}");
        let alerts = watched.alerts();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(
            alerts[0].contains(&format!("stall:{blocker}")),
            "{alerts:?}"
        );
    }
}

/// t-1227: a wait at merge on an overlapping ticket ahead, a merge hold or
/// a second review is a deliberate merge wait; one on CI, or at merge on
/// nothing deliberate, is not.
#[test]
fn a_merge_wait_on_an_overlap_or_a_hold_is_merge_held() {
    use crate::dispatcher::watch::merge_held;
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-overlap");
    let id = ticket(&watched.store, "a", &[]).id;
    // A wait row is written only once the run has ticked.
    watched.tick_after(0);
    let wait = |reason, cause: Option<&str>| {
        let mut waiting = Waiting::new(reason);
        if let Some(cause) = cause {
            waiting = waiting.cause(cause);
        }
        watched.store.wait_set(id, &waiting).unwrap();
        merge_held(watched.store.open_wait(id).unwrap().as_ref())
    };
    assert!(wait(Reason::Merge, Some(crate::dispatcher::OVERLAP)));
    assert!(wait(Reason::Merge, Some("merge_hold")));
    assert!(wait(Reason::Merge, Some("second_review")));
    assert!(!wait(Reason::Merge, None));
    assert!(!wait(Reason::Ci, None));
    assert!(!merge_held(None));
}

/// t-1227 (P-9492): a stall already open closes when the ticket's pass
/// waits on a merge hold, and the clock starts again from the hold's clear.
#[test]
fn a_merge_hold_closes_a_stall_and_its_clear_restarts_the_clock() {
    let (mut watched, _dir) = Watched::new("watch-merge-hold-clear");
    let id = green(&mut watched);
    at_merge(&watched, id, &Wait::ChecksPending);
    watch_after(&mut watched, 50);
    assert!(watched.open().contains(&format!("stall:{id}")));
    at_merge(
        &watched,
        id,
        &Wait::MergeHeld("held by admin: ship order".into()),
    );
    watched
        .store
        .set_merge_hold(id, true, "admin", Some("ship order: behind t-1"))
        .unwrap();
    watch_after(&mut watched, 2);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watch_after(&mut watched, 120);
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched
        .store
        .set_merge_hold(id, false, "admin", None)
        .unwrap();
    at_merge(&watched, id, &Wait::ChecksPending);
    watch_after(&mut watched, 30);
    assert!(
        !watched.open().contains(&format!("stall:{id}")),
        "the clock counts from the clear"
    );
    watch_after(&mut watched, 20);
    assert!(watched.open().contains(&format!("stall:{id}")));
}

/// t-1160: a hand-run ticket holds a claim but has no running job and no
/// open PR; that is no dead job, so it is no stall.
#[test]
fn a_stale_claim_with_no_running_job_and_no_pr_is_not_a_stall() {
    let (mut watched, _dir) = Watched::new("watch-hand-run");
    let id = ticket(&watched.store, "a", &[]).id;
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    watched
        .store
        .append_event(id, "claim.done", &json!({}))
        .unwrap();
    watched
        .store
        .claim(id, &holder(&host), Duration::from_secs(60))
        .unwrap();
    watched.tick_after(0);
    watched.tick_after(60);
    assert_eq!(watched.alerts(), Vec::<String>::new());
    assert!(!watched.open().contains(&format!("stall:{id}")));
}

/// A ticket held on another wait condition for over 45 minutes with no
/// event is stalled all the same: the other alert's age does not hide it.
#[test]
fn a_ticket_held_on_a_condition_for_45_minutes_is_still_stalled() {
    let (mut watched, _dir) = Watched::new("watch-held");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.tick_after(0);
    watched.store.condition_open("ci:repo", None).unwrap();
    watched.store.condition_hold("ci:repo", id).unwrap();
    watched.tick_after(10);
    assert_eq!(watched.alerts(), Vec::<String>::new(), "young: no stall");
    watched.tick_after(40);
    let alerts = watched.alerts();
    assert!(
        alerts
            .iter()
            .any(|alert| alert.contains(&format!("stall:{id}"))),
        "{alerts:?}"
    );
}

/// Park churn ends with its episode: an unpark clears it, and the same two
/// parks again raise it afresh.
#[test]
fn park_churn_clears_on_unpark_and_alerts_again_on_recurrence() {
    let (mut watched, _dir) = Watched::new("watch-churn-again");
    let id = ticket(&watched.store, "a", &[]).id;
    let park = json!({"step": "build", "reason": "tests_failed", "seen": "", "logs": [], "for": "surveyor"});
    let churn = format!("churn:{id}");
    for name in ["parked", "parked"] {
        watched.store.append_event(id, name, &park).unwrap();
    }
    watched.tick_after(0);
    assert_eq!(watched.alerts().len(), 1);
    watched
        .store
        .append_event(id, "unparked", &json!({}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&churn), "{:?}", watched.open());
    watched.store.append_event(id, "parked", &park).unwrap();
    watched.tick_after(2);
    assert_eq!(watched.alerts().len(), 2, "{:?}", watched.alerts());
}

/// Free lanes on host B do not count a ticket pinned to busy host A, nor
/// one B's repo list does not serve; a ticket B may take does.
#[test]
fn idle_counts_only_a_ticket_the_host_could_take() {
    let dir = TempDir::new("disp", "watch-idle");
    let mut config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let a = config.hosts.keys().next().unwrap().clone();
    let second = config.hosts[&a].clone();
    config.hosts.insert("fit-host".to_string(), second);
    let mut watched = Watched::with(config, "watch-idle");
    let pinned_a = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(pinned_a, "placed", &json!({"host": a}))
        .unwrap();
    watched.tick_after(0);
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(a.clone());
    watched.store.wait_set(pinned_a, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    // Both hosts have lanes free; A's ticket is pinned to A, so only A is idle.
    watched.idle_claim_ticks();
    watched.dispatcher.watch_now().unwrap();
    let names = watched.open();
    assert!(names.contains(&format!("idle:{a}")), "{names:?}");
    assert!(!names.contains(&"idle:fit-host".to_string()), "{names:?}");
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
}

/// The ticket's host: 6 lanes, 5 taken, job cap 4, `jobs` jobs in use, and a
/// ticket waiting 11 minutes on lane_cap. Returns the open `idle:` detail.
fn idle_detail(name: &str, jobs: usize) -> Option<String> {
    idle_detail_at(name, jobs, false, false)
}

/// [`idle_detail`] with the build slot (cap 1) taken or not, for a ticket
/// whose next step is the check (`check`) or a build job.
fn idle_detail_at(name: &str, jobs: usize, check: bool, build_taken: bool) -> Option<String> {
    let dir = TempDir::new("disp", name);
    let mut config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let a = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&a).unwrap().lanes = 6;
    let mut watched = Watched::with(config, name);
    let waiting = ticket(&watched.store, "a", &[]).id;
    watched.tick_after(0);
    if check {
        let built = crate::conductor::Event::Built {
            job: crate::types::JobId(1),
            commit: crate::types::CommitSha("c1".to_string()),
            node: None,
        };
        let claimed = crate::conductor::Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: crate::ports::git::Worktree {
                path: "worktrees/t-1".into(),
                branch: "yard/t-1".to_string(),
            },
        };
        let (name, payload) = claimed.to_row().unwrap();
        watched
            .store
            .append_event(waiting, &name, &payload)
            .unwrap();
        let asked = crate::conductor::Event::QuestionsAsked {
            job: crate::types::JobId(9),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        };
        let (name, payload) = asked.to_row().unwrap();
        watched
            .store
            .append_event(waiting, &name, &payload)
            .unwrap();
        let (name, payload) = built.to_row().unwrap();
        watched
            .store
            .append_event(waiting, &name, &payload)
            .unwrap();
    }
    // The tick already claimed the waiting ticket: four more make five taken.
    for _ in 0..4 {
        let id = ticket(&watched.store, "held", &[]).id;
        watched
            .store
            .claim(id, &holder(&a), Duration::from_secs(3600))
            .unwrap();
    }
    watched.store.set_job_cap(&a, 4).unwrap();
    for n in 0..jobs {
        let ask = crate::service::gate::JobAsk {
            ticket: None,
            repo: "other".to_string(),
            fix: false,
        };
        watched
            .dispatcher
            .shared
            .slots(&a)
            .reserve_job(&format!("held-{n}"), None, ask);
    }
    let slots = watched.dispatcher.shared.slots(&a);
    slots.set_cap(1);
    if build_taken {
        slots.reserve("build-held", None);
    }
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(a.clone());
    watched.store.wait_set(waiting, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched.idle_claim_ticks();
    watched.dispatcher.watch_now().unwrap();
    watched
        .store
        .open_conditions()
        .unwrap()
        .into_iter()
        .find(|open| open.name == format!("idle:{a}"))
        .map(|open| open.detail.unwrap_or_default())
}

/// t-1251: a host with a lane free but every job slot taken (or over the
/// cap) cannot take the waiting ticket, so it is not idle.
#[test]
fn idle_does_not_count_a_lane_when_the_job_cap_is_full() {
    assert_eq!(idle_detail("watch-idle-jobs-full", 4), None);
    assert_eq!(idle_detail("watch-idle-jobs-over", 5), None);
}

/// t-1251: with one job slot free the host is idle, and the alert counts
/// the free job slots, not the free lanes.
#[test]
fn idle_counts_a_lane_while_a_job_slot_is_free() {
    let detail = idle_detail("watch-idle-jobs-free", 3).expect("idle");
    assert!(detail.starts_with("1 lanes free"), "{detail}");
}

/// D-1251-1: 3 of 4 job slots free and a lane free, but the one build slot is
/// taken: a ticket whose next step is the check cannot start, so no idle alert;
/// the same state with the build slot free, or with a build job next, is idle.
#[test]
fn idle_needs_a_build_slot_only_for_a_step_that_runs_in_one() {
    assert_eq!(idle_detail_at("watch-idle-check-full", 1, true, true), None);
    assert!(idle_detail_at("watch-idle-check-free", 1, true, false).is_some());
    assert!(idle_detail_at("watch-idle-build-full", 1, false, true).is_some());
}

/// t-1251: lanes free beyond the free job slots are not counted.
#[test]
fn idle_counts_free_job_slots_when_fewer_than_free_lanes() {
    let dir = TempDir::new("disp", "watch-idle-min");
    let mut config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let a = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&a).unwrap().lanes = 6;
    let mut watched = Watched::with(config, "watch-idle-min");
    let waiting = ticket(&watched.store, "a", &[]).id;
    watched.tick_after(0);
    watched.store.set_job_cap(&a, 4).unwrap();
    let ask = crate::service::gate::JobAsk {
        ticket: None,
        repo: "other".to_string(),
        fix: false,
    };
    watched
        .dispatcher
        .shared
        .slots(&a)
        .reserve_job("held", None, ask);
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(a.clone());
    watched.store.wait_set(waiting, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched.idle_claim_ticks();
    watched.dispatcher.watch_now().unwrap();
    let open = watched.store.open_conditions().unwrap();
    let detail = open
        .iter()
        .find(|open| open.name == format!("idle:{a}"))
        .and_then(|open| open.detail.clone())
        .expect("idle");
    // 6 lanes free, 3 job slots free.
    assert!(detail.starts_with("3 lanes free"), "{detail}");
}

/// t-1235: a lane freed by a merge seconds ago, with a queue 30 minutes old,
/// raises no idle alert; the same lane still free 10 minutes on does.
#[test]
fn idle_waits_for_the_lane_to_stay_free_not_just_the_queue_to_be_old() {
    let dir = TempDir::new("disp", "watch-idle-fresh");
    let config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    let mut watched = Watched::with(config, "watch-idle-fresh");
    // Two lanes, both taken by claimed tickets; the waiter holds none.
    let filler = ticket(&watched.store, "filler", &[]).id;
    let other = ticket(&watched.store, "other", &[]).id;
    let waiter = ticket(&watched.store, "waiter", &[]).id;
    watched.tick_after(0);
    watched.store.release_claim(waiter, &holder(&host)).unwrap();
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(host.clone());
    watched.store.wait_set(waiter, &wait).unwrap();
    assert_eq!(
        host_lanes(
            &watched.store,
            &watched.dispatcher.config,
            &watched.dispatcher.shared,
            &host
        )
        .unwrap()
        .taking,
        vec![filler, other]
    );
    // The host is full for 30 minutes: nothing is free, so nothing is idle.
    watched.fake.advance(Duration::from_secs(30 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new());
    // The filler merges and its lane frees; the scheduler has not placed yet.
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    watched.dispatcher.watch_now().unwrap();
    watched.fake.advance(Duration::from_secs(20));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new(), "freed 20 s ago");
    assert_eq!(watched.alerts(), Vec::<String>::new());
    // Still free 10 minutes on, then a full tick after the claim attempt.
    watched.fake.advance(Duration::from_secs(10 * 60));
    watched.idle_claim_ticks();
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("idle:{host}")));
}

/// A two-lane host with `filler` and `other` taking both lanes and `waiter`
/// waiting on a lane for as long as the test lets time pass.
fn idle_rig(name: &str) -> (Watched, TempDir, String, TicketId) {
    let dir = TempDir::new("disp", name);
    let config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("yard.db")),
        dir.path(),
    )
    .unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    let mut watched = Watched::with(config, name);
    let filler = ticket(&watched.store, "filler", &[]).id;
    ticket(&watched.store, "other", &[]);
    let waiter = ticket(&watched.store, "waiter", &[]).id;
    watched.tick_after(0);
    watched.store.release_claim(waiter, &holder(&host)).unwrap();
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(host.clone());
    watched.store.wait_set(waiter, &wait).unwrap();
    (watched, dir, host, filler)
}

/// D-1251-2: a job cap that fills between watch passes resets the clock,
/// even when a lane stays free throughout.
#[test]
fn idle_clock_restarts_when_the_job_cap_fills_and_frees() {
    let (mut watched, _dir, host, filler) = idle_rig("watch-idle-job-cycle");
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    watched.store.set_job_cap(&host, 1).unwrap();
    let now = watched.fake.now();
    watched.dispatcher.note_lanes(now).unwrap();
    watched.fake.advance(Duration::from_secs(30 * 60));

    let slots = watched.dispatcher.shared.slots(&host);
    slots.reserve_job(
        "held",
        None,
        crate::service::gate::JobAsk {
            ticket: None,
            repo: "other".to_string(),
            fix: false,
        },
    );
    let now = watched.fake.now();
    watched.dispatcher.note_lanes(now).unwrap();
    assert!(!watched.dispatcher.lanes_free_since.contains_key(&host));
    slots.retain_job("held");
    slots.reconcile_jobs(&[]);
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("idle:{host}")));
    watched.fake.advance(Duration::from_secs(9 * 60 + 59));
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("idle:{host}")));
    watched.fake.advance(Duration::from_secs(1));
    watched.idle_claim_ticks();
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("idle:{host}")));
}

/// t-1235: a lane free for 30 minutes that a tick's launch fills and a merge
/// frees again before any watch pass starts its clock again: the tick reads
/// the host full after it launches.
#[test]
fn a_lane_that_fills_and_frees_between_two_watch_passes_starts_its_clock_again() {
    let (mut watched, _dir, host, filler) = idle_rig("watch-idle-cycle");
    let taking = |watched: &Watched| {
        let (store, dispatcher) = (&watched.store, &watched.dispatcher);
        host_lanes(store, &dispatcher.config, &dispatcher.shared, &host)
            .unwrap()
            .taking
    };
    let free_one = |watched: &mut Watched| {
        let one = taking(watched)[0];
        watched.store.release_claim(one, &holder(&host)).unwrap();
        watched.dispatcher.shared.lock().running.remove(&one);
    };
    // A claim's lease runs out over 30 minutes; the test's tickets keep theirs.
    let keep = |watched: &Watched, ids: &[TicketId]| {
        for id in ids {
            let lease = Duration::from_secs(2 * 3600);
            let _ = watched.store.claim(*id, &holder(&host), lease);
        }
    };
    // One lane frees at T0 and is read so; no watch pass runs in this test
    // until the end.
    free_one(&mut watched);
    let kept = taking(&watched);
    assert_eq!(kept.len(), 1);
    let now = watched.fake.now();
    watched.dispatcher.note_lanes(now).unwrap();
    assert!(watched.dispatcher.lanes_free_since.contains_key(&host));
    watched.fake.advance(Duration::from_secs(30 * 60));
    keep(&watched, &kept);
    // The next tick places a ticket in it: the host is full when it ends.
    watched.tick_after(0);
    assert_eq!(taking(&watched).len(), 2, "the tick filled the lane");
    assert!(
        !watched.dispatcher.lanes_free_since.contains_key(&host),
        "a full host has no free-since entry"
    );
    // A ticket waits on a lane for 30 minutes of the host being full, then a
    // merge frees a lane and the next watch pass sees it.
    let wait = Waiting::new(crate::store::Reason::LaneCap).on(host.clone());
    watched.store.wait_set(filler, &wait).unwrap();
    watched.fake.advance(Duration::from_secs(30 * 60));
    let full = taking(&watched);
    keep(&watched, &full);
    free_one(&mut watched);
    watched.fake.advance(Duration::from_secs(20));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new(), "freed 20 s ago");
    watched.fake.advance(Duration::from_secs(10 * 60));
    watched.idle_claim_ticks();
    watched.dispatcher.watch_now().unwrap();
    assert!(watched.open().contains(&format!("idle:{host}")));
}

/// t-1264: the tick's launched ticket counts as taking a lane only while its
/// pass thread runs, since the fake pass never claims it. Joining the passes
/// makes the order the slow runner sometimes gets.
#[test]
fn t1264_a_launched_ticket_counts_only_while_its_pass_runs() {
    let (mut watched, _dir, host, _filler) = idle_rig("watch-idle-t1264");
    let one = host_lanes(
        &watched.store,
        &watched.dispatcher.config,
        &watched.dispatcher.shared,
        &host,
    )
    .unwrap()
    .taking[0];
    watched.store.release_claim(one, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&one);
    watched.tick_after(0);
    watched.dispatcher.settle();
    let taking = host_lanes(
        &watched.store,
        &watched.dispatcher.config,
        &watched.dispatcher.shared,
        &host,
    )
    .unwrap()
    .taking;
    assert_eq!(taking.len(), 2, "the tick filled the lane");
}

/// t-1235: a host a config reload drops from `[hosts]` and a later reload
/// adds back under the same name starts its free-lane clock again, though no
/// reading of it ran while it was gone.
#[test]
fn a_host_dropped_by_a_reload_and_added_back_starts_its_clock_again() {
    let (mut watched, dir, host, filler) = idle_rig("watch-idle-readd");
    watched.store.release_claim(filler, &holder(&host)).unwrap();
    watched.dispatcher.shared.lock().running.remove(&filler);
    let now = watched.fake.now();
    watched.dispatcher.note_lanes(now).unwrap();
    assert!(watched.dispatcher.lanes_free_since.contains_key(&host));
    watched.fake.advance(Duration::from_secs(30 * 60));
    let full = watched.dispatcher.config.clone();
    let mut without = full.clone();
    without.hosts.remove(&host);
    watched.dispatcher.live.replace(without, toml::Table::new());
    watched.dispatcher.take_config().unwrap();
    assert!(!watched.dispatcher.lanes_free_since.contains_key(&host));
    watched.dispatcher.live.replace(full, toml::Table::new());
    watched.dispatcher.take_config().unwrap();
    let _ = &dir;
    watched.fake.advance(Duration::from_secs(20));
    watched.dispatcher.watch_now().unwrap();
    assert_eq!(watched.open(), Vec::<String>::new(), "back 20 s ago");
}

/// Three merges of main or repairs with no green head, in the store, reach
/// the route through a tick; a green head clears them.
#[test]
fn three_main_merges_with_no_green_head_are_alerted_as_churn() {
    let (mut watched, _dir) = Watched::new("watch-merge-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    let churn = format!("churn:{id}");
    for name in ["wait_ci.merged_main", "merge.repair_started"] {
        watched.store.append_event(id, name, &json!({})).unwrap();
    }
    watched.tick_after(0);
    assert_eq!(watched.alerts(), Vec::<String>::new(), "two is not churn");
    watched
        .store
        .append_event(id, "wait_ci.merged_main_before_rerun", &json!({}))
        .unwrap();
    watched.tick_after(5);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains(&churn) && alerts[0].contains("3 times"),
        "{alerts:?}"
    );
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    watched.tick_after(2);
    assert!(!watched.open().contains(&churn), "{:?}", watched.open());
}

/// Recent steps suppress merge churn, including the recheck before a role wakes.
#[test]
fn merge_churn_waits_for_quiet_and_rechecks_new_activity() {
    for name in ["review.done", "check.done", "push.done", "fix.done"] {
        let (mut watched, _dir) = Watched::new("watch-merge-quiet");
        let id = ticket(&watched.store, "a", &[]).id;
        let key = format!("churn:{id}");
        for _ in 0..3 {
            watched
                .store
                .append_event(id, "wait_ci.merged_main", &json!({}))
                .unwrap();
        }
        watched.store.append_event(id, name, &json!({})).unwrap();
        watched.fake.advance(Duration::from_secs(1));
        watched.dispatcher.watch_now().unwrap();
        assert!(!watched.open().contains(&key), "{name} after 1 second");
        watched.fake.advance(Duration::from_secs(29));
        watched.dispatcher.watch_now().unwrap();
        assert!(!watched.open().contains(&key), "{name} after 30 seconds");
        watched.fake.advance(Duration::from_secs(269));
        watched.dispatcher.watch_now().unwrap();
        assert!(!watched.open().contains(&key), "{name} before five minutes");
        watched.fake.advance(Duration::from_secs(1));
        watched.dispatcher.watch_now().unwrap();
        assert!(watched.open().contains(&key), "{name} after five minutes");
        assert_eq!(watched.alerts().len(), 1);
        watched
            .store
            .append_event(id, "fix.done", &json!({}))
            .unwrap();
        watched.dispatcher.recheck_watch().unwrap();
        assert!(
            !watched.open().contains(&key),
            "new activity closes before activation"
        );
    }
}

#[test]
fn merge_churn_does_not_alert_while_a_job_is_running() {
    let (mut watched, _dir) = Watched::new("watch-running-merge-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    for (name, payload) in [
        ("wait_ci.merged_main", json!({"commit": "c1"})),
        (
            "merge.repair_started",
            json!({"main": "c2", "files": ["a"]}),
        ),
        ("wait_ci.merged_main_before_rerun", json!({"commit": "c3"})),
    ] {
        watched.store.append_event(id, name, &payload).unwrap();
    }
    watched.run_job(id);
    assert!(
        crate::dispatcher::hosts::running_jobs(
            &watched.dispatcher.config,
            &watched.dispatcher.shared
        )
        .contains(&id)
    );
    watched.tick_after(5);
    assert!(
        !watched.open().contains(&format!("churn:{id}")),
        "{:?}",
        watched.open()
    );
}

/// CI in progress suppresses merge churn, but a recurring test does not.
#[test]
fn ci_running_suppresses_merges_but_not_repeated_test_failures() {
    let (mut watched, _dir) = Watched::new("watch-ci-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
        .unwrap();
    for commit in ["c1", "c2", "c3"] {
        watched
            .store
            .append_event(id, "wait_ci.merged_main", &json!({"commit":commit}))
            .unwrap();
    }
    watched.store.see_checks(id, true).unwrap();
    watched.tick_after(5);
    assert!(!watched.open().contains(&format!("churn:{id}")));
    for commit in ["c4", "c5"] {
        watched
            .store
            .append_event(id, "push.done", &json!({"commit":commit}))
            .unwrap();
        watched
            .store
            .append_event(
                id,
                "ci_failed.seen",
                &json!({"commit":commit,"tests":["same_test"]}),
            )
            .unwrap();
    }
    watched.store.see_checks(id, true).unwrap();
    watched.tick_after(2);
    assert!(
        !watched.open().contains(&format!("churn:{id}")),
        "two heads must not alert"
    );
    watched
        .store
        .append_event(id, "push.done", &json!({"commit":"c6"}))
        .unwrap();
    watched
        .store
        .append_event(
            id,
            "ci_failed.seen",
            &json!({"commit":"c6", "tests":["same_test"]}),
        )
        .unwrap();
    watched
        .store
        .append_event(id, "push.done", &json!({"commit":"c7"}))
        .unwrap();
    watched.store.see_checks(id, true).unwrap();
    watched.tick_after(2);
    assert!(watched.open().contains(&format!("churn:{id}")));
}

/// A running local check is work, not evidence that the ticket is stuck.
#[test]
fn merge_churn_waits_for_a_running_local_check() {
    let (mut watched, _dir) = Watched::new("watch-local-check-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
        .unwrap();
    for commit in ["c1", "c2", "c3"] {
        watched
            .store
            .append_event(id, "wait_ci.merged_main", &json!({"commit":commit}))
            .unwrap();
    }
    watched
        .store
        .append_event(id, "build.done", &json!({"job": 1, "commit": "c4"}))
        .unwrap();
    let host = watched.dispatcher.config.hosts.keys().next().unwrap();
    let run = watched.store.start_run(id, host).unwrap();
    let check = watched
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Check)
        .unwrap();
    watched
        .store
        .set_job_commit(check.id, &crate::types::CommitSha("c4".into()))
        .unwrap();
    watched
        .store
        .set_job_handle(check.id, "check-running")
        .unwrap();
    watched.tick_after(5);
    assert!(!watched.open().contains(&format!("churn:{id}")));
}

/// Merge history must not add a SQL query for each merge in the watch.
#[test]
fn merge_history_does_not_add_watch_selects() {
    fn selects(count: usize) -> usize {
        let (mut watched, _dir) = Watched::new("watch-merge-query-cost");
        let id = ticket(&watched.store, "a", &[]).id;
        watched
            .store
            .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
            .unwrap();
        for n in 0..count {
            watched
                .store
                .append_event(
                    id,
                    "wait_ci.merged_main",
                    &json!({"commit":format!("c{n}")}),
                )
                .unwrap();
        }
        let work = crate::store::testing::count_operation(&mut watched.store);
        watched.dispatcher.watch_now().unwrap();
        work.taken().selects
    }
    assert_eq!(selects(3), selects(30));
}

/// Pushes and PR observations since the ticket's last green head pile up
/// without changing where it stands, so a watch pass reads none of them
/// (ticket-state.md section 1).
#[test]
fn pushes_and_pr_observations_cost_a_watch_pass_nothing() {
    let [small, large] = [50, 500].map(|turns| {
        let (mut watched, _dir) = Watched::new("watch-observation-cost");
        let id = ticket(&watched.store, "a", &[]).id;
        let store = &watched.store;
        let append = |name: &str, payload| store.append_event(id, name, &payload).unwrap();
        append("open_pr.done", json!({"pr": 7}));
        append("wait_ci.done", json!({"commit": "green"}));
        for turn in 0..turns {
            append("push.done", json!({"commit": format!("c{turn}")}));
            append("pr.observed_closed", json!({"pr": 7}));
            append("pr.observed_open", json!({"pr": 7}));
        }
        // And a run of observations with nothing after it.
        for _ in 0..turns {
            append("pr.observed_closed", json!({"pr": 7}));
            append("pr.observed_open", json!({"pr": 7}));
        }
        let work = crate::store::testing::count_operation(&mut watched.store);
        watched.dispatcher.watch_now().unwrap();
        work.taken()
    });
    assert!(
        large.event_rows <= small.event_rows
            && large.selects <= small.selects
            && large.steps * 5 <= small.steps * 6,
        "rows {} -> {}, selects {} -> {}, steps {} -> {}",
        small.event_rows,
        large.event_rows,
        small.selects,
        large.selects,
        small.steps,
        large.steps
    );
}

/// A new adopted or repaired head is not covered by an earlier head's CI.
#[test]
fn adopted_head_invalidates_old_ci_sighting() {
    for (name, payload) in [
        (
            "head.adopted",
            json!({"from":"c3", "commit":"c4", "by":"owner", "note":"new head"}),
        ),
        ("check.repaired", json!({"job":1, "commit":"c4"})),
    ] {
        let (mut watched, _dir) = Watched::new("watch-adopted-ci-churn");
        let id = ticket(&watched.store, "a", &[]).id;
        watched
            .store
            .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
            .unwrap();
        for commit in ["c1", "c2", "c3"] {
            watched
                .store
                .append_event(id, "wait_ci.merged_main", &json!({"commit":commit}))
                .unwrap();
        }
        watched.store.see_checks(id, true).unwrap();
        watched.fake.advance(Duration::from_secs(1));
        watched.store.append_event(id, name, &payload).unwrap();
        watched.tick_after(5);
        assert!(watched.open().contains(&format!("churn:{id}")), "{name}");
    }
}

/// Only merges made during red main are excluded, even after main recovers.
#[test]
fn merges_during_red_main_do_not_count_as_churn() {
    let (mut watched, _dir) = Watched::new("watch-red-main-churn");
    let id = ticket(&watched.store, "a", &[]).id;
    let repo = watched.store.ticket(id).unwrap().repo;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit":"base"}))
        .unwrap();
    watched.fake.advance(Duration::from_secs(1));
    watched.store.record_main(&repo, true).unwrap();
    watched.fake.advance(Duration::from_secs(1));
    for commit in ["c1", "c2", "c3"] {
        watched
            .store
            .append_event(id, "wait_ci.merged_main", &json!({"commit":commit}))
            .unwrap();
    }
    watched.fake.advance(Duration::from_secs(1));
    watched.store.record_main(&repo, false).unwrap();
    watched.tick_after(0);
    assert!(!watched.open().contains(&format!("churn:{id}")));
}

/// t-1267: a churn alert on a ticket a role has ruled on since its last
/// green head wakes nobody until the ticket churns again after the ruling.
#[test]
fn churn_after_a_roles_ruling_newer_than_the_green_head_does_not_alert() {
    let (mut watched, _dir) = Watched::new("watch-churn-ruled");
    let id = ticket(&watched.store, "a", &[]).id;
    watched
        .store
        .append_event(id, "wait_ci.done", &json!({"commit": "abc"}))
        .unwrap();
    watched
        .store
        .record_decision(
            id,
            crate::store::DecisionKind::Team,
            "the merges are expected",
            None,
            Some("coordinator"),
            None,
        )
        .unwrap();
    for name in [
        "wait_ci.merged_main",
        "merge.repair_started",
        "wait_ci.merged_main_before_rerun",
    ] {
        watched.store.append_event(id, name, &json!({})).unwrap();
    }
    // The three merges came before the ruling would be newer only if the
    // events are older; give the ruling the later time by recording it last.
    watched
        .store
        .record_decision(
            id,
            crate::store::DecisionKind::Team,
            "ruled again",
            None,
            Some("coordinator"),
            None,
        )
        .unwrap();
    watched.tick_after(5);
    assert_eq!(
        watched.alerts(),
        Vec::<String>::new(),
        "{:?}",
        watched.alerts()
    );
}

/// t-1767: a check seen running holds no stall of a running job.
#[test]
fn a_running_job_quiet_for_45_minutes_stalls_whatever_the_checks_show() {
    let (mut watched, _dir) = Watched::new("watch-running-checks");
    let id = ticket(&watched.store, "a ticket", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 1}))
        .unwrap();
    watched.run_job(id);
    watched.fake.advance(Duration::from_secs(44 * 60));
    watched.store.see_checks(id, true).unwrap();
    watched.tick_after(1);
    assert_eq!(watched.open(), [format!("stall:{id}")]);
}

/// t-2219: unchanged commands filling a host for two hours alert once.
#[test]
fn sustained_full_build_slots_alert_the_chief() {
    let (mut watched, _dir) = Watched::new("watch-build-blockage");
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    let slots = watched.dispatcher.shared.slots(&host);
    slots.set_clock(watched.fake.clone());
    slots.set_cap(1);
    slots.reserve("blocked-command", None);
    watched.tick_after(0);
    watched.tick_after(119);
    assert!(watched.alerts().is_empty());
    watched.tick_after(1);
    assert_eq!(
        slots.in_use(),
        1,
        "the same command must still fill the host"
    );
    assert_eq!(slots.numbers().values().next().unwrap(), "blocked-command");
    let alerts = watched.alerts();
    assert_eq!(
        alerts.len(),
        1,
        "a host full for two hours must alert; got {alerts:?}"
    );
    assert!(alerts[0].contains(&host));
    assert!(alerts[0].contains("blocked-command"));
    assert!(alerts[0].contains("120 minutes"));
    watched.tick_after(60);
    assert_eq!(watched.alerts().len(), 1, "only one alert per blockage");
    slots.free_key("blocked-command");
    watched.tick_after(1);
    assert!(!watched.open().contains(&format!("build-blockage:{host}")));
    slots.reserve("next-command", None);
    watched.tick_after(1);
    watched.tick_after(120);
    assert_eq!(watched.alerts().len(), 2, "a new blockage alerts again");
}

#[test]
fn blockage_alert_goes_to_the_chief_without_starting_a_role() {
    let dir = TempDir::new("disp", "watch-blockage-chief");
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"))
        .replace(
            "[roles.surveyor]\nactivations = false",
            "[roles.surveyor]\nactivations = false\nchief = true",
        );
    let config = crate::config::testing::parse(&text, dir.path()).unwrap();
    let mut watched = Watched::with(config, "watch-blockage-chief");
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    let slots = watched.dispatcher.shared.slots(&host);
    slots.set_clock(watched.fake.clone());
    slots.set_cap(1);
    slots.reserve("command", None);
    watched.tick_after(0);
    watched.tick_after(120);
    let posts = watched
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "surveyor",
            after: 0,
            kind: Some(crate::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(
        posts
            .iter()
            .filter(|post| post.addressee == "surveyor" && post.body.contains("build-blockage:"))
            .count(),
        1
    );
    assert!(
        watched
            .store
            .activations(Some("surveyor"), None)
            .unwrap()
            .is_empty()
    );
    slots.free_key("command");
    watched.tick_after(1);
    assert!(
        watched
            .store
            .activations(Some("surveyor"), None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn blockage_fallback_does_not_activate_the_receiving_role() {
    let dir = TempDir::new("disp", "watch-blockage-fallback");
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"))
        .replace(
            "[roles.flywheel]\nactivations = false",
            "[roles.flywheel]\nactivations = true",
        );
    let config = crate::config::testing::parse(&text, dir.path()).unwrap();
    let mut watched = Watched::with(config, "watch-blockage-fallback");
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    let slots = watched.dispatcher.shared.slots(&host);
    slots.set_clock(watched.fake.clone());
    slots.set_cap(1);
    slots.reserve("command", None);
    watched.tick_after(0);
    watched.tick_after(120);
    assert_eq!(watched.alerts().len(), 1);
    let posts = watched
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(crate::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    let alert = posts
        .iter()
        .find(|post| post.body.contains("build-blockage:"))
        .unwrap();
    let db = rusqlite::Connection::open(&watched.dispatcher.config.database).unwrap();
    let deliveries = || {
        db.query_row(
            "SELECT COUNT(*) FROM alert_delivery WHERE post = ?1",
            [alert.id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(
        deliveries(),
        0,
        "the informational alert must not enter delivery"
    );
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched.store.sweep_alerts().unwrap();
    assert!(
        watched
            .store
            .activations(Some("flywheel"), None)
            .unwrap()
            .is_empty()
    );
    slots.free_key("command");
    watched.tick_after(1);
    watched.fake.advance(Duration::from_secs(11 * 60));
    watched.store.sweep_alerts().unwrap();
    assert_eq!(deliveries(), 0, "resolution must not queue delivery");
    assert!(
        watched
            .store
            .activations(Some("flywheel"), None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_open_pr_waiting_for_a_build_slot_is_not_stalled() {
    use crate::store::{Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-slot-wait");
    watched.tick_after(0);
    let id = ticket(&watched.store, "waiting", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 7}))
        .unwrap();
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::BuildSlot).cause("full"))
        .unwrap();
    watched.fake.advance(Duration::from_secs(180 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("stall:{id}")));
    assert!(watched.alerts().is_empty());
}

#[test]
fn persisted_build_wait_suppresses_stall_after_row_changes_or_disappears() {
    use crate::store::{Held, Reason, Waiting};
    let (mut watched, _dir) = Watched::new("watch-persisted-slot-wait");
    watched.tick_after(0);
    let id = ticket(&watched.store, "waiting", &[]).id;
    watched
        .store
        .append_event(id, "open_pr.done", &json!({"pr": 7}))
        .unwrap();
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    let who = holder(&host);
    watched
        .store
        .claim(id, &who, Duration::from_secs(24 * 3600))
        .unwrap();
    watched.store.record_slot_wait(id, "job", "full").unwrap();
    let held = Held {
        ticket: id,
        holder: &who,
        lease: Duration::from_secs(24 * 3600),
    };
    watched.store.begin_slot_wait(held).unwrap();
    watched
        .store
        .wait_set(id, &Waiting::new(Reason::LaneCap))
        .unwrap();
    watched.fake.advance(Duration::from_secs(60 * 60));
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched.store.wait_end(id).unwrap();
    watched.dispatcher.watch_now().unwrap();
    assert!(!watched.open().contains(&format!("stall:{id}")));
    watched.store.resume_slot_wait(held).unwrap();
    watched.dispatcher.watch_now().unwrap();
    assert!(
        watched.open().contains(&format!("stall:{id}")),
        "a finished slot wait must not mask a stall"
    );
}

#[test]
fn review_worker_blockage_alerts_once_and_clears() {
    let (mut watched, _dir) = Watched::new("watch-review-blockage");
    let host = crate::store::REVIEW_WORKER;
    let slots = watched.dispatcher.shared.slots(host);
    slots.set_clock(watched.fake.clone());
    slots.set_cap(1);
    slots.reserve("review-command", None);
    watched.tick_after(0);
    watched.tick_after(119);
    assert!(watched.alerts().is_empty());
    watched.tick_after(1);
    assert_eq!(watched.alerts().len(), 1);
    assert!(watched.alerts()[0].contains(host));
    assert!(watched.alerts()[0].contains("review-command"));
    watched.tick_after(10);
    assert_eq!(watched.alerts().len(), 1);
    slots.free_key("review-command");
    watched.tick_after(1);
    assert!(!watched.open().contains(&format!("build-blockage:{host}")));
}

#[test]
fn a_zero_build_cap_is_not_a_blockage() {
    let (mut watched, _dir) = Watched::new("watch-build-zero");
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    watched.dispatcher.shared.slots(&host).set_cap(0);
    watched.tick_after(0);
    watched.tick_after(180);
    assert!(watched.alerts().is_empty());
}

#[test]
fn a_changed_holder_restarts_the_blockage_clock() {
    let (mut watched, _dir) = Watched::new("watch-build-change");
    let host = watched
        .dispatcher
        .config
        .hosts
        .keys()
        .next()
        .unwrap()
        .clone();
    let slots = watched.dispatcher.shared.slots(&host);
    slots.set_clock(watched.fake.clone());
    slots.set_cap(1);
    slots.reserve("first", None);
    watched.tick_after(0);
    watched.tick_after(119);
    slots.free_key("first");
    slots.reserve("second", None);
    watched.tick_after(1);
    assert!(watched.alerts().is_empty());
    watched.tick_after(120);
    let alerts = watched.alerts();
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].contains("second"));
}
