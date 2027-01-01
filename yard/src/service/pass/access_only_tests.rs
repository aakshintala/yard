//! A reload must stop at a saved job boundary, not strand a claimed lane.

use super::*;
use crate::StoreConfig;
use crate::ports::{
    clock::SystemClock, git::fake::FakeGit, github::fake::FakeCodeHost,
    job_runner::fake::FakeJobRunner,
};

#[test]
fn access_only_finishes_a_running_job_releases_its_claim_and_resumes() {
    saved_job_boundary(false);
}

#[test]
fn access_only_saves_a_blocked_job_without_opening_a_park_or_alert() {
    saved_job_boundary(true);
}

fn saved_job_boundary(blocked: bool) {
    let dir = crate::testing::TempDir::new("pass", "access-only");
    let config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let id = crate::store::testing::ticket(&store, "keep my work", &[]).id;
    let live = crate::config::Live::from(config.clone());
    let mut access = config.clone();
    access.repos.get_mut("example/widgets").unwrap().access_only = true;
    let reload = live.clone();
    let jobs = FakeJobRunner::new();
    if blocked {
        use crate::ports::job_runner::{Blocked, BlockedKind, JobOutput, JobState};
        jobs.script(
            JobKind::Build,
            JobState::Failed,
            JobOutput::Blocked(Blocked {
                kind: BlockedKind::Environment,
                text: "The compiler is unavailable.".to_string(),
                command: None,
                cwd: None,
                refused: None,
                reading: None,
            }),
        );
    }
    jobs.on_start(JobKind::Build, move |_| {
        reload.replace(access, toml::Table::new())
    });
    let github = FakeCodeHost::new();
    let git = FakeGit::new();
    let shared = Shared::new(1);
    let run = || {
        run_pass_on(
            Ports {
                store: &store,
                code_host: &github,
                jobs: &jobs,
                git: &git,
            },
            &config,
            Some(&live),
            &shared,
            &config.service.host,
            id,
        )
        .unwrap()
    };
    let report = run();
    assert!(
        matches!(report.outcome, crate::conductor::Outcome::Wait { on: crate::conductor::Wait::Held(_, crate::ports::HeldBy::RepoPaused(ref detail)), .. } if detail == "example/widgets: access_only")
    );
    assert_eq!(
        jobs.started()
            .iter()
            .filter(|job| job.kind == JobKind::Build)
            .count(),
        1
    );
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    assert!(!store.is_claimed(id).unwrap());
    if blocked {
        assert!(store.open_park(id).unwrap().is_none());
        assert!(
            store
                .events_named(id, &["access_only.saved"])
                .unwrap()
                .iter()
                .any(|event| {
                    event.name == "access_only.saved" && event.payload["reason"] == "environment"
                })
        );
    } else {
        assert!(
            store
                .events_named(id, &[crate::store::WIP_SAVED])
                .unwrap()
                .iter()
                .any(|event| event.name == crate::store::WIP_SAVED)
        );
    }
    let started = jobs.started().len();
    live.replace(config.clone(), toml::Table::new());
    run();
    assert!(
        jobs.started().len() > started,
        "normal work resumes after disabling access_only"
    );
}
