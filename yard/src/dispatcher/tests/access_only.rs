//! Access-only repos must not spend requests or start factory work.

use super::*;
use crate::StoreConfig;
use std::sync::atomic::{AtomicUsize, Ordering};

struct ReloadingPass {
    live: crate::config::Live,
    passes: AtomicUsize,
    starts: Arc<AtomicUsize>,
}

impl Lanes for ReloadingPass {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        use crate::ports::{
            git::fake::FakeGit, github::fake::FakeCodeHost, job_runner::fake::FakeJobRunner,
        };
        let config = self.live.get();
        let store = Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock))?;
        let jobs = FakeJobRunner::new();
        let starts = self.starts.clone();
        let live = self.live.clone();
        let first = self.passes.fetch_add(1, Ordering::SeqCst) == 0;
        jobs.on_start(JobKind::Build, move |_| {
            starts.fetch_add(1, Ordering::SeqCst);
            if first {
                let mut config = (*live.get()).clone();
                config.repos.get_mut("example/widgets").unwrap().access_only = true;
                live.replace(config, toml::Table::new());
            }
        });
        let github = FakeCodeHost::new();
        let git = FakeGit::new();
        crate::service::pass::run_pass_on(
            crate::service::pass::Ports {
                store: &store,
                code_host: &github,
                jobs: &jobs,
                git: &git,
            },
            &config,
            Some(&self.live),
            shared,
            &config.service.host,
            id,
        )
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
        unreachable!()
    }
}

#[test]
fn a_reload_during_a_job_saves_work_frees_the_lane_and_resumes_when_disabled() {
    let (config, _dir) = config("access-only-reload");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::SystemClock);
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let id = ticket(&store, "keep this branch", &[]).id;
    let live = crate::config::Live::from(config.clone());
    let shared = Arc::new(Shared::new(1));
    let lanes = Arc::new(ReloadingPass {
        live: live.clone(),
        passes: AtomicUsize::new(0),
        starts: Arc::new(AtomicUsize::new(0)),
    });
    let mut dispatcher = Dispatcher::new(&live, clock, lanes.clone(), shared.clone()).unwrap();
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert!(live.get().repos["example/widgets"].access_only);
    assert!(!store.is_claimed(id).unwrap());
    assert!(shared.lock().running.is_empty());
    assert!(
        host_lanes(&store, &config, &shared, &config.service.host)
            .unwrap()
            .taking
            .is_empty()
    );
    assert_eq!(shared.slots(&config.service.host).in_use(), 0);
    assert!(
        store
            .events_named(id, &[crate::store::WIP_SAVED])
            .unwrap()
            .iter()
            .any(|event| event.name == crate::store::WIP_SAVED)
    );
    assert_eq!(lanes.starts.load(Ordering::SeqCst), 1);
    assert!(dispatcher.tick().unwrap().is_empty());
    dispatcher.settle();
    assert_eq!(lanes.passes.load(Ordering::SeqCst), 1);
    let wait = store.open_wait(id).unwrap().unwrap();
    assert_eq!(wait.reason, "paused");
    assert_eq!(wait.detail.as_deref(), Some("example/widgets: access_only"));
    live.replace(config, toml::Table::new());
    shared.lock().not_before.remove(&id);
    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(lanes.passes.load(Ordering::SeqCst), 2);
}

struct RecoveringPass {
    live: crate::config::Live,
    jobs: Mutex<crate::ports::job_runner::fake::FakeJobRunner>,
    github: Mutex<crate::ports::github::fake::FakeCodeHost>,
}

impl Lanes for RecoveringPass {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let config = self.live.get();
        let store = Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock))?;
        let git = crate::ports::git::fake::FakeGit::new();
        crate::service::pass::run_pass_on(
            crate::service::pass::Ports {
                store: &store,
                jobs: &*self.jobs.lock().unwrap(),
                git: &git,
                code_host: &*self.github.lock().unwrap(),
            },
            &config,
            Some(&self.live),
            shared,
            &config.service.host,
            id,
        )
    }
    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        unreachable!("no main read while draining")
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
}

#[test]
fn access_only_recollects_a_job_left_running_by_an_interrupted_pass() {
    let (config, _dir) = config("access-only-recover");
    let live = crate::config::Live::from(config.clone());
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    let reload = live.clone();
    jobs.fail_next_wait(move || {
        let mut config = (*reload.get()).clone();
        config.repos.get_mut("example/widgets").unwrap().access_only = true;
        reload.replace(config, toml::Table::new());
    });
    let lanes = Arc::new(RecoveringPass {
        live: live.clone(),
        jobs: Mutex::new(jobs),
        github: Mutex::new(crate::ports::github::fake::FakeCodeHost::new()),
    });
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::SystemClock);
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let id = ticket(&store, "collect my running job", &[]).id;
    let shared = Arc::new(Shared::new(1));
    assert!(lanes.pass(id, &shared).is_err());
    assert_eq!(store.unfinished_jobs(id).unwrap().len(), 1);
    let started = lanes.jobs.lock().unwrap().started().len();
    let mut dispatcher = Dispatcher::new(&live, clock, lanes.clone(), shared.clone()).unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    assert!(!store.is_claimed(id).unwrap());
    assert!(shared.lock().running.is_empty());
    assert_eq!(lanes.jobs.lock().unwrap().started().len(), started);
    assert_eq!(lanes.github.lock().unwrap().pr_reads(), 0);
}

#[derive(Default)]
struct Counting {
    main: AtomicUsize,
    issues: AtomicUsize,
    workflows: AtomicUsize,
    passes: AtomicUsize,
}

impl Lanes for Counting {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        self.passes.fetch_add(1, Ordering::SeqCst);
        unreachable!("access-only must launch nothing")
    }
    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        self.main.fetch_add(1, Ordering::SeqCst);
        Ok(BaseCi::Red)
    }
    fn workflow_runs(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, ConductorError> {
        self.workflows.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }
    fn sync_issues(&self, _: &str, _: bool, _: &Shared) -> Result<(), ConductorError> {
        self.issues.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("access-only must adopt nothing")
    }
}

#[test]
fn access_only_requested_close_finishes_without_github_or_pass() {
    let (mut config, _dir) = config("access-only-close");
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = ticket(&store, "close me", &[]).id;
    store
        .append_event(
            id,
            PLACED,
            &serde_json::json!({"host": config.service.host}),
        )
        .unwrap();
    store
        .request_close(
            id,
            "close.requested",
            &serde_json::json!({"reason":"abandon", "by":"owner"}),
        )
        .unwrap();
    config.repos.get_mut("example/widgets").unwrap().access_only = true;
    let lanes = Arc::new(Counting::default());
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Closed
    );
    assert_eq!(lanes.main.load(Ordering::SeqCst), 0);
    assert_eq!(lanes.issues.load(Ordering::SeqCst), 0);
    assert_eq!(lanes.passes.load(Ordering::SeqCst), 0);
}

#[test]
fn access_only_skips_failed_main_and_issues_and_clears_existing_holds() {
    let (mut config, _dir) = config("access-only");
    let repo = "example/widgets";
    config.repos.get_mut(repo).unwrap().access_only = true;
    config.repos.get_mut(repo).unwrap().release_hold = Some(crate::config::ReleaseHold {
        workflow: "release.yml".into(),
        events: vec!["push".into()],
        jobs: Vec::new(),
    });
    config
        .repos
        .get_mut(repo)
        .unwrap()
        .alert_workflows
        .push(crate::config::AlertWorkflow {
            workflow: "scheduled.yml".into(),
            events: vec!["schedule".into()],
            jobs: Vec::new(),
        });
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let id = ticket(&store, "kept work", &[]).id;
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []}),
        )
        .unwrap();
    clock.advance(std::time::Duration::from_secs(25 * 3_600));
    assert!(store.alert_stale_parks(4, 30).unwrap().is_empty());
    store.record_main(repo, true).unwrap();
    store
        .condition_open(&format!("main:{repo}"), Some("failed check"))
        .unwrap();
    store
        .condition_alert(&format!("main:{repo}"), 0, Some("failed check"))
        .unwrap();
    let lanes = Arc::new(Counting::default());
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();
    assert!(dispatcher.tick().unwrap().is_empty());
    dispatcher.settle();
    assert_eq!(lanes.main.load(Ordering::SeqCst), 0);
    assert_eq!(lanes.issues.load(Ordering::SeqCst), 0);
    assert_eq!(lanes.workflows.load(Ordering::SeqCst), 0);
    assert_eq!(lanes.passes.load(Ordering::SeqCst), 0);
    assert_eq!(store.open_tickets().unwrap().len(), 1);
    assert_eq!(
        store.ticket(id).unwrap().state,
        crate::store::TicketState::Open
    );
    assert!(store.open_conditions().unwrap().is_empty());
    assert!(store.open_alert(&format!("main:{repo}")).unwrap().is_none());
    assert!(shared.lock().red.is_empty());
    assert!(!store.red_main(repo).unwrap());
    assert!(
        store
            .factory_lines(None)
            .unwrap()
            .iter()
            .all(|line| !line.contains("main"))
    );
}
