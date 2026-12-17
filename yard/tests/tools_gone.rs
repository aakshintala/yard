//! A job whose tools version is gone for good (`docs/design/worker.md`,
//! section 9) parks its ticket `job_failed` naming the version, whether the
//! job is a first start or a resume, and not as an anonymous `pass_failed`.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{Conductor, Config, Event, Outcome, ParkReason};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

/// The fake runner, except that every start of a build fails as the worker's
/// does when it cannot install the version again.
struct Gone {
    inner: FakeJobRunner,
}

impl JobRunner for Gone {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if spec.kind == JobKind::Build {
            return Err(PortError::Failed {
                port: "job_runner",
                message: format!(
                    "launch {key}: tools version 0123456789ab-89abcdef is gone and {}: \
                     the delegate changed",
                    yard::worker::TOOLS_GONE_AGAIN
                ),
            });
        }
        self.inner.start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.inner.wait(job)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.inner.wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

#[test]
fn a_first_start_whose_tools_are_gone_parks_job_failed_naming_the_version() {
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let passes = hermetic::temp_path("tools-gone");
    let _ = std::fs::remove_dir_all(&passes);
    let store = Store::in_memory(clock).unwrap();
    let ticket: TicketId = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let (github, git) = (FakeGitHub::new(), FakeGit::new());
    let jobs = Gone {
        inner: FakeJobRunner::new(),
    };
    let conductor = Conductor {
        fresh: None,
        store: &store,
        github: &github,
        jobs: &jobs,
        git: &git,
        config: Config {
            merge_check: None,
            merge_method: Default::default(),
            migrations: None,
            generated: Vec::new(),
            split_lines: yard::config::DEFAULT_SPLIT_LINES,
            quota: Default::default(),
            models: Default::default(),
            holder: "lane-a".to_string(),
            host: "test-host".to_string(),
            lease: Duration::from_secs(600),
            passes: passes.clone(),
            deep_paths: Vec::new(),
            ci_start: Duration::from_secs(15 * 60),
            required_checks: Vec::new(),
            main_checks: Vec::new(),
            waits: Default::default(),
            environment_hints: Vec::new(),
            docs: Default::default(),
            merge: Default::default(),
            fix_cancel: Default::default(),
            receipt_days: 0,
            pipelines: Default::default(),
            merge_lock_lease: std::time::Duration::from_secs(60),
            rerun_failed_checks: true,
            pull_requests: Default::default(),
            check_timeout: std::time::Duration::from_secs(1800),
            pr_template: Default::default(),
            subjects: Default::default(),
            briefs: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("briefs")
                .into(),
            title_max: 80,
            dispatch_stop_after: 5,
            failed_test_pattern: None,
            second_review: None,
            flake: Default::default(),
            file_flake_tickets: true,
            ci_verdict: None,
            close_issue: Default::default(),
            overlap_wait: std::time::Duration::from_secs(240 * 60),
            limits: Default::default(),
        },
    };
    let outcome = conductor.run(ticket).unwrap().outcome;
    let _ = std::fs::remove_dir_all(&passes);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let rows = store.events(ticket).unwrap();
    let events: Vec<Event> = rows.iter().map(|r| Event::from_row(r).unwrap()).collect();
    let Some(Event::Parked(park)) = events.last() else {
        panic!("the last record is not a park: {events:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("0123456789ab-89abcdef"), "{}", park.seen);
}
