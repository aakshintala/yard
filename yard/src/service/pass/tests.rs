use super::*;
use crate::StoreConfig;
use crate::conductor::Conductor;
use crate::conductor::OtherHosts;
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::git::fake::FakeGit;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::types::Timestamp;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, TryLockError};

#[test]
fn a_noted_ticket_yields_once_its_job_has_ended_and_is_saved() {
    let dir = crate::testing::temp_path("yields");
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let shared = Shared::new(1);
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let host = serde_json::json!({"host": config.service.host});
    store.append_event(id, dispatcher::PLACED, &host).unwrap();
    shared.lock().yielding.insert(id);
    let others = Others {
        store: &store,
        config: &config,
        live: None,
        shared: &shared,
        held_by: "pass",
        need: &|_| gate::Need::default(),
        ports_of: &|_| unreachable!("yields reaches no host"),
        paused: &|| None,
    };
    let run = store.start_run(id, &config.service.host).unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    assert!(!others.yields(id).unwrap(), "unfinished job");
    store
        .finish_job(job.id, JobState::Succeeded, "", None)
        .unwrap();
    assert!(!others.yields(id).unwrap(), "not saved");
    let saved = serde_json::json!({"commit": "abc", "after_job": job.id.0});
    store
        .append_event(id, crate::store::WIP_SAVED, &saved)
        .unwrap();
    assert!(others.yields(id).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gives a new time at every ask, and keeps those asked while `noting` was
/// held.
struct NotingClock {
    shared: Arc<Shared>,
    asked: AtomicI64,
    held: Mutex<Vec<i64>>,
}

impl Clock for NotingClock {
    fn now(&self) -> Timestamp {
        let at = self.asked.fetch_add(1, Ordering::SeqCst) + 1_000;
        if let Err(TryLockError::WouldBlock) = self.shared.noting.try_lock() {
            self.held.lock().unwrap().push(at);
        }
        Timestamp(at)
    }
}

/// The job's row is stamped inside its reservation, so its start says
/// whether `noting` was held there.
#[test]
fn a_pass_holds_notes_off_while_it_reserves_a_job() {
    let dir = crate::testing::temp_path("reserves");
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let shared = Arc::new(Shared::new(1));
    let clock = Arc::new(NotingClock {
        shared: shared.clone(),
        asked: AtomicI64::new(0),
        held: Mutex::default(),
    });
    let store = Store::in_memory(clock.clone()).unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let repo = store.ticket(id).unwrap().repo;
    let others = Others {
        store: &store,
        config: &config,
        live: None,
        shared: &shared,
        held_by: "pass",
        need: &|_| gate::Need::default(),
        ports_of: &|_| unreachable!("the ticket has no host check"),
        paused: &|| None,
    };
    let (github, git, jobs) = (FakeCodeHost::new(), FakeGit::new(), FakeJobRunner::new());
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: Some(&others),
        store: &store,
        code_host: &github,
        jobs: &jobs,
        git: &git,
        holder: "lane-a".to_string(),
        host: config.service.host.clone(),
        passes: dir.join("passes"),
        repo: repo.clone(),
        config: Arc::new(crate::conductor::settings::testing::config_leased(
            &repo,
            std::time::Duration::from_secs(600),
        )),
        retake: None,
        told_main_red: Default::default(),
    };
    conductor.run(id).unwrap();
    let started = store.jobs(id).unwrap()[0].started_at;
    assert!(clock.held.lock().unwrap().contains(&started.0));
    let _ = std::fs::remove_dir_all(&dir);
}
