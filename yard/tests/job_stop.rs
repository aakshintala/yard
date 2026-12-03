//! `yard job stop` (#181): a job stopped while its pass waits on it parks the
//! ticket with `job_failed`, with no retry and no check repair.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use yard::cli::stop_jobs;
use yard::conductor::{Conductor, Config, Event, Outcome, ParkReason};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState,
};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

const LEASE: Duration = Duration::from_secs(600);

/// The fake runner, except that the first wait on a job of `kind` finds it
/// still running and calls `during`, as `yard job stop` would arrive then.
struct Stopped<'a> {
    inner: FakeJobRunner,
    kind: JobKind,
    job: RefCell<Option<JobHandle>>,
    waited: Cell<bool>,
    during: &'a dyn Fn(&FakeJobRunner),
}

impl JobRunner for Stopped<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.inner.start(key, spec)?;
        if spec.kind == self.kind {
            *self.job.borrow_mut() = Some(handle.clone());
        }
        Ok(handle)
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
        if self.job.borrow().as_ref() == Some(job) && !self.waited.replace(true) {
            (self.during)(&self.inner);
            return Ok(None);
        }
        self.inner.wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

struct World {
    passes: std::path::PathBuf,
    store: Store,
    github: FakeGitHub,
    git: FakeGit,
}

impl World {
    fn new(name: &str) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let passes = std::env::temp_dir().join(format!("yard-stop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&passes);
        World {
            passes,
            store: Store::in_memory(clock).unwrap(),
            github: FakeGitHub::new(),
            git: FakeGit::new(),
        }
    }

    fn ticket(&self) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    /// One pass in which the first job of `kind`, scripted to fail once
    /// stopped, is stopped by `yard job stop` while the pass waits on it.
    fn run_stopping(&self, ticket: TicketId, kind: JobKind, output: JobOutput) -> Outcome {
        let during = |inner: &FakeJobRunner| {
            let by = Some("admin".to_string());
            stop_jobs(&self.store, ticket, &by, &|key| Ok(inner.stop(key)?)).unwrap();
        };
        let jobs = Stopped {
            inner: FakeJobRunner::new(),
            kind,
            job: RefCell::new(None),
            waited: Cell::new(false),
            during: &during,
        };
        jobs.inner.script(kind, JobState::Failed, output);
        let conductor = Conductor {
            store: &self.store,
            github: &self.github,
            jobs: &jobs,
            git: &self.git,
            config: Config {
                holder: "lane-a".to_string(),
                host: "test-host".to_string(),
                lease: LEASE,
                passes: self.passes.clone(),
                deep_paths: Vec::new(),
                ci_start: Duration::from_secs(15 * 60),
            },
        };
        let outcome = conductor.run(ticket).unwrap().outcome;
        assert_eq!(jobs.inner.stopped().len(), 1);
        outcome
    }

    fn events(&self, ticket: TicketId) -> Vec<Event> {
        let rows = self.store.events(ticket).unwrap();
        rows.iter()
            .map(|row| Event::from_row(row).unwrap())
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.passes);
    }
}

fn the_park(world: &World, ticket: TicketId) -> yard::conductor::ParkReport {
    match world.events(ticket).last() {
        Some(Event::Parked(report)) => report.clone(),
        other => panic!("the last record is not a park: {other:?}"),
    }
}

#[test]
fn a_stopped_build_parks_with_job_failed_naming_who_stopped_it() {
    let world = World::new("build");
    let ticket = world.ticket();

    let outcome = world.run_stopping(ticket, JobKind::Build, JobOutput::None);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let park = the_park(&world, ticket);
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(park.seen, "the build job was stopped by admin");
    let stopped = world
        .events(ticket)
        .into_iter()
        .any(|event| matches!(event, Event::JobStopped { by, .. } if by == "admin"));
    assert!(stopped);
    // The job ended with the park, so no unfinished job is left behind.
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
}

/// Without the stop, a check that fails naming a test sends the build back
/// to repair it. A stopped check parks instead.
#[test]
fn a_stopped_check_parks_and_starts_no_repair() {
    let world = World::new("check");
    let ticket = world.ticket();
    let output = JobOutput::Check {
        failed: vec!["widget::holds_three".to_string()],
        failed_on_base: Vec::new(),
    };

    let outcome = world.run_stopping(ticket, JobKind::Check, output);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let park = the_park(&world, ticket);
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(park.seen, "the check job was stopped by admin");
    let repaired = world
        .events(ticket)
        .into_iter()
        .any(|event| matches!(event, Event::CheckFailed { .. }));
    assert!(!repaired);
}

#[test]
fn a_ticket_with_no_job_running_has_nothing_to_stop() {
    let world = World::new("none");
    let ticket = world.ticket();
    let by = Some("admin".to_string());

    let refused = stop_jobs(&world.store, ticket, &by, &|_| Ok(()));

    let Err(error) = refused else {
        panic!("a stop with no job running succeeded");
    };
    let error = error.to_string();
    assert!(error.contains("has no job running"), "{error}");
    assert!(world.events(ticket).is_empty());
}
