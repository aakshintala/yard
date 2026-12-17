//! A job that runs longer than the claim's lease: the conductor waits in
//! slices of half the lease and renews its claim between them.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{Conductor, ConductorError, Config, Outcome};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::Git;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState};
use yard::store::{NewTicket, Store, StoreError, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

const LEASE: Duration = Duration::from_secs(600);

/// The fake runner, except that a build job is still running for the first
/// `slices` waits, and each of those waits calls `during`.
struct Slow<'a> {
    inner: FakeJobRunner,
    building: Cell<Option<JobHandle>>,
    slow: JobKind,
    slices: Cell<u32>,
    during: &'a dyn Fn(Duration),
}

impl JobRunner for Slow<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.inner.start(key, spec)?;
        if spec.kind == self.slow {
            self.building.set(Some(handle.clone()));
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
        let building = self.building.take();
        let slow = building.as_ref() == Some(job) && self.slices.get() > 0;
        self.building.set(building);
        if slow {
            self.slices.set(self.slices.get() - 1);
            (self.during)(timeout);
            return Ok(None);
        }
        self.inner.wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

/// A fresh dir for one world's pass locks.
fn passes_dir(name: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = hermetic::temp_path(&format!("{name}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.passes);
    }
}

struct World {
    passes: std::path::PathBuf,
    holder: &'static str,
    clock: Arc<FakeClock>,
    store: Store,
    github: FakeGitHub,
    git: FakeGit,
}

impl World {
    fn new() -> World {
        World::taking_only_marked(&[])
    }

    /// A world whose store knows these hosts take only marked tickets.
    fn taking_only_marked(hosts: &[&str]) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let only_marked = hosts.iter().map(|host| host.to_string()).collect();
        World {
            passes: passes_dir("lease"),
            holder: if hosts.is_empty() {
                "lane-a"
            } else {
                "run@lane-a"
            },
            store: Store::in_memory(clock.clone())
                .unwrap()
                .with_only_marked(only_marked),
            clock,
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

    fn run(&self, ticket: TicketId, jobs: &dyn JobRunner) -> Result<Outcome, ConductorError> {
        let conductor = Conductor {
            fresh: None,
            store: &self.store,
            github: &self.github,
            jobs,
            git: &self.git,
            config: Config {
                merge_check: None,
                merge_method: Default::default(),
                migrations: None,
                generated: Vec::new(),
                split_lines: yard::config::DEFAULT_SPLIT_LINES,
                quota: Default::default(),
                models: Default::default(),
                holder: self.holder.to_string(),
                host: "test-host".to_string(),
                lease: LEASE,
                passes: self.passes.clone(),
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
        conductor.run(ticket).map(|report| report.outcome)
    }

    fn names(&self, ticket: TicketId) -> Vec<String> {
        let events = self.store.events(ticket).unwrap();
        events.into_iter().map(|event| event.name).collect()
    }
}

#[test]
fn a_build_longer_than_the_lease_keeps_the_claim_and_finishes() {
    let world = World::new();
    let ticket = world.ticket();
    let during = |timeout: Duration| {
        assert_eq!(timeout, LEASE / 2);
        world.clock.advance(timeout);
    };
    let jobs = Slow {
        inner: FakeJobRunner::new(),
        building: Cell::new(None),
        slow: JobKind::Build,
        slices: Cell::new(5),
        during: &during,
    };

    // Five half-lease slices: the build outlasts the lease two and a half times.
    assert_eq!(world.run(ticket, &jobs).unwrap(), Outcome::Done);
    assert_eq!(jobs.slices.get(), 0);
    assert!(world.names(ticket).contains(&"build.done".to_string()));
}

#[test]
fn a_wait_whose_claim_lapsed_and_was_taken_ends_the_pass_with_claim_lost() {
    let world = World::new();
    let ticket = world.ticket();
    let during = |_| {
        world.clock.advance(LEASE);
        world.store.claim(ticket, "lane-b", LEASE).unwrap();
    };
    let jobs = Slow {
        inner: FakeJobRunner::new(),
        building: Cell::new(None),
        slow: JobKind::Build,
        slices: Cell::new(1),
        during: &during,
    };

    let lost = world.run(ticket, &jobs);
    assert!(matches!(
        lost,
        Err(ConductorError::Store(StoreError::ClaimLost { holder, .. })) if holder == "lane-a"
    ));
    assert_eq!(
        world.names(ticket),
        [
            "placed",
            "claim.done",
            "job.started",
            "wip.saved",
            "questions.done",
            "job.started"
        ]
    );
    // The pass stopped at the slice whose renewal failed, not after the job
    // ended: the build job is still unfinished, and lane A committed nothing
    // in the worktree lane B now holds.
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    let worktree = world.git.worktree("example/widgets", ticket).unwrap();
    assert!(world.git.current_head(&worktree).is_err());
    // Not an error: the run counts toward no pass_failed park.
    let run = world.store.runs(ticket).unwrap().pop().unwrap();
    assert_eq!(run.outcome.as_deref(), Some("claim_lost"));
}

/// identities.md section 3: the host marks are read at each renewal while a
/// job runs, so a ticket marked for another host stops at the next slice.
#[test]
fn a_mark_set_while_a_build_runs_ends_the_pass_at_the_next_renewal() {
    let world = World::new();
    let ticket = world.ticket();
    let during = |_| {
        world
            .store
            .set_host_mark(ticket, Some("elsewhere"), "surveyor")
            .unwrap();
    };
    let jobs = Slow {
        inner: FakeJobRunner::new(),
        building: Cell::new(None),
        slow: JobKind::Build,
        slices: Cell::new(2),
        during: &during,
    };

    match world.run(ticket, &jobs) {
        Err(ConductorError::Store(StoreError::Refused { reason, .. })) => {
            assert!(reason.contains("marked for host elsewhere"), "{reason}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    // It stopped at the first slice, and the build stopped with it: no job
    // is left running for a later pass to adopt.
    assert_eq!(jobs.slices.get(), 1);
    assert_eq!(jobs.inner.stopped().len(), 1);
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
}

/// D-162-2: a ticket marked for a host and then cleared while its build runs
/// on a host that takes only marked tickets is barred: the build stops with
/// the pass, and is not left running.
#[test]
fn a_mark_cleared_while_a_build_runs_on_an_only_marked_host_stops_the_build() {
    let world = World::taking_only_marked(&["lane-a"]);
    let ticket = world.ticket();
    world
        .store
        .set_host_mark(ticket, Some("lane-a"), "surveyor")
        .unwrap();
    let during = |_| {
        world.store.set_host_mark(ticket, None, "surveyor").unwrap();
    };
    let jobs = Slow {
        inner: FakeJobRunner::new(),
        building: Cell::new(None),
        slow: JobKind::Build,
        slices: Cell::new(2),
        during: &during,
    };

    match world.run(ticket, &jobs) {
        Err(ConductorError::Store(StoreError::Refused { reason, .. })) => {
            assert!(reason.contains("takes only tickets marked"), "{reason}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(jobs.inner.stopped().len(), 1);
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
}

/// D-640-1: a review stopped because the host mark changed under it still
/// has its worktree put back, and `worktree.reset` names what it left.
#[test]
fn a_review_stopped_by_a_mark_has_its_strays_discarded_and_named() {
    let world = World::new();
    let ticket = world.ticket();
    let during = |_| {
        world
            .store
            .set_host_mark(ticket, Some("elsewhere"), "surveyor")
            .unwrap();
    };
    let jobs = Slow {
        inner: FakeJobRunner::new(),
        building: Cell::new(None),
        slow: JobKind::Review,
        slices: Cell::new(2),
        during: &during,
    };
    world.git.set_strays(&["review-notes.md"]);

    let result = world.run(ticket, &jobs);

    assert!(matches!(
        result,
        Err(ConductorError::Store(StoreError::Refused { .. }))
    ));
    assert_eq!(world.git.discards().len(), 1);
    let resets: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "worktree.reset")
        .collect();
    assert_eq!(resets.len(), 1);
    assert_eq!(
        resets[0].payload["paths"],
        serde_json::json!(["review-notes.md"])
    );
}

/// D-640-1: `worktree.reset` is written before the discard, so a discard cut
/// off after it began cannot lose the record: the paths cannot be found again
/// once the files are gone.
#[test]
fn worktree_reset_is_recorded_before_the_discard_runs() {
    let world = World::new();
    let ticket = world.ticket();
    let during = |_| {
        world
            .store
            .set_host_mark(ticket, Some("elsewhere"), "surveyor")
            .unwrap();
    };
    let jobs = Slow {
        inner: FakeJobRunner::new(),
        building: Cell::new(None),
        slow: JobKind::Review,
        slices: Cell::new(2),
        during: &during,
    };
    world.git.set_strays(&["review-notes.md"]);
    world.git.fail_next_discard();

    let _ = world.run(ticket, &jobs);

    let resets: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "worktree.reset")
        .collect();
    assert_eq!(resets.len(), 1);
    assert_eq!(
        resets[0].payload["paths"],
        serde_json::json!(["review-notes.md"])
    );
}
