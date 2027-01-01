//! `yard job stop` (#181): a job stopped while its pass waits on it parks the
//! ticket `stopped` for flywheel, with no retry and no check repair.

use crate::hermetic;
use crate::team;
use yard::store::testing::TicketEvents;

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use yard::cli::{JobStop, stop_jobs};
use yard::conductor::{Conductor, Event, Outcome, ParkReason};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick,
};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

const REPO: &str = "example/widgets";

const LEASE: Duration = Duration::from_secs(600);

/// The fake runner, except that the first wait on a job of `kind` finds it
/// still running and calls `during`, as `yard job stop` would arrive then.
struct Stopped<'a> {
    inner: FakeJobRunner,
    kind: JobKind,
    job: RefCell<Option<JobHandle>>,
    waited: Cell<bool>,
    during: &'a dyn Fn(&FakeJobRunner),
    await_stop: Option<&'a dyn Fn()>,
}

impl JobRunner for Stopped<'_> {
    fn await_stop(&self, _ticket: TicketId) {
        if self.waited.get()
            && let Some(wait) = self.await_stop
        {
            wait();
        }
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.inner.pick(spec)
    }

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
    clock: Arc<FakeClock>,
    passes: std::path::PathBuf,
    store: Store,
    code_host: FakeCodeHost,
    git: FakeGit,
}

impl World {
    fn new(name: &str) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let passes = hermetic::temp_path(&format!("stop-{name}"));
        let _ = std::fs::remove_dir_all(&passes);
        World {
            clock: clock.clone(),
            passes,
            store: Store::in_memory(clock)
                .unwrap()
                .with_routing(yard::store::ParkRouting {
                    repo_roles: [("example/widgets".to_string(), "flywheel".to_string())].into(),
                    ..team::team()
                }),
            code_host: FakeCodeHost::new(),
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

    /// One pass in which the first job of `kind`, scripted to end in
    /// `state`, is stopped by `yard job stop` while the pass waits on it.
    fn run_stopping(
        &self,
        ticket: TicketId,
        kind: JobKind,
        state: JobState,
        output: JobOutput,
    ) -> Outcome {
        self.run_stopping_with(ticket, kind, state, output, &|_| {})
    }

    /// [`World::run_stopping`] with `setup` run on the runner first.
    fn run_stopping_with(
        &self,
        ticket: TicketId,
        kind: JobKind,
        state: JobState,
        output: JobOutput,
        setup: &dyn Fn(&FakeJobRunner),
    ) -> Outcome {
        let during = |inner: &FakeJobRunner| {
            let by = Some("admin".to_string());
            stop_jobs(
                &self.store,
                ticket,
                &by,
                "testing",
                Default::default(),
                None,
                &|key| {
                    inner.stop(key)?;
                    Ok(JobStop::Stopped)
                },
            )
            .unwrap();
        };
        let jobs = Stopped {
            inner: FakeJobRunner::new(),
            kind,
            job: RefCell::new(None),
            waited: Cell::new(false),
            during: &during,
            await_stop: None,
        };
        setup(&jobs.inner);
        jobs.inner.script(kind, state, output);
        let outcome = self.run(ticket, &jobs);
        assert_eq!(jobs.inner.stopped().len(), 1);
        outcome
    }

    fn run(&self, ticket: TicketId, jobs: &dyn JobRunner) -> Outcome {
        let conductor = Conductor {
            fresh: None,
            hosts: None,
            others: None,
            store: &self.store,
            code_host: &self.code_host,
            jobs,
            git: &self.git,
            holder: "lane-a".to_string(),
            host: "test-host".to_string(),
            passes: self.passes.clone(),
            repo: REPO.to_string(),
            config: std::sync::Arc::new({
                let mut config = yard::conductor::settings::testing::config_leased(REPO, LEASE);
                let repo = config.repos.get_mut(REPO).expect("the helper names REPO");
                repo.receipt_days = 0;
                config
            }),
            retake: None,
            told_main_red: Default::default(),
        };
        conductor.run(ticket).unwrap().outcome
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
fn a_stop_that_ends_a_dirty_build_before_its_record_keeps_the_reason_and_until() {
    use std::sync::mpsc;
    use yard::cli::UntilArg;
    use yard::ports::git::WorktreeState;
    use yard::types::CommitSha;

    let path = hermetic::temp_path("stop-dirty-race-db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&path, clock.clone())
        .unwrap()
        .with_routing(team::team());
    let world = World {
        clock: clock.clone(),
        passes: hermetic::temp_path("stop-dirty-race-main"),
        store,
        code_host: FakeCodeHost::new(),
        git: FakeGit::new(),
    };
    let ticket = world.ticket();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    let (ended_tx, ended_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let worker = World {
            clock: clock.clone(),
            passes: hermetic::temp_path("stop-dirty-race-worker"),
            store: Store::open(&path, clock)
                .unwrap()
                .with_routing(team::team()),
            code_host: FakeCodeHost::new(),
            git: FakeGit::new(),
        };
        let stop_rx = RefCell::new(stop_rx);
        let during = |inner: &FakeJobRunner| {
            worker.git.set_uncommitted(&["src/new.rs"]);
            worker.git.track_changes();
            worker.git.touch();
            ready_tx.send(()).unwrap();
            let key: String = stop_rx.borrow().recv().unwrap();
            inner.stop(&key).unwrap();
        };
        let reached = Cell::new(false);
        let await_stop = || {
            if !reached.replace(true) {
                ended_tx.send(()).unwrap();
                resume_rx.recv().unwrap();
            }
        };
        let jobs = Stopped {
            inner: FakeJobRunner::new(),
            kind: JobKind::Build,
            job: RefCell::new(None),
            waited: Cell::new(false),
            during: &during,
            await_stop: Some(&await_stop),
        };
        jobs.inner
            .script(JobKind::Build, JobState::Failed, JobOutput::None);
        let outcome = worker.run(ticket, &jobs);
        // If the conductor never waits on the fence, finish its pass first
        // to expose the old race without leaving either thread blocked.
        if !reached.get() {
            ended_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
        }
        if matches!(outcome, Outcome::Wait { .. }) {
            worker.run(ticket, &jobs);
        }
    });
    ready_rx.recv().unwrap();
    let until = UntilArg {
        trigger: Some("at:2030-01-01T00:00Z"),
        hosts: &[],
    };
    stop_jobs(
        &world.store,
        ticket,
        &Some("flywheel".to_string()),
        "weekend hold",
        until,
        Some(WorktreeState {
            head: CommitSha("abc123".to_string()),
            uncommitted: vec!["src/new.rs".to_string()],
        }),
        &|key| {
            stop_tx.send(key.to_string()).unwrap();
            ended_rx.recv().unwrap();
            Ok(JobStop::Stopped)
        },
    )
    .unwrap();
    resume_tx.send(()).unwrap();
    thread.join().unwrap();
    let rows = world.store.events(ticket).unwrap();
    let parks: Vec<_> = rows.iter().filter(|row| row.name == "parked").collect();
    assert_eq!(parks.len(), 1, "{parks:?}");
    assert_eq!(parks[0].payload["reason"], "stopped", "{parks:?}");
    assert_eq!(parks[0].payload["stopped_by"], "flywheel");
    assert!(
        parks[0].payload.to_string().contains("weekend hold"),
        "{parks:?}"
    );
    assert_eq!(
        world.store.pending_until(ticket).unwrap().as_deref(),
        Some("at:2030-01-01T00:00Z")
    );
}

#[test]
fn a_stopped_build_parks_with_job_failed_naming_who_stopped_it() {
    let world = World::new("build");
    let ticket = world.ticket();

    let outcome = world.run_stopping(ticket, JobKind::Build, JobState::Failed, JobOutput::None);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let park = the_park(&world, ticket);
    assert_eq!(park.reason, ParkReason::Stopped);
    assert_eq!(park.seen, "the build job was stopped by admin: testing");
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
        exit: "exit 101".to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    };

    let outcome = world.run_stopping(ticket, JobKind::Check, JobState::Failed, output);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let park = the_park(&world, ticket);
    assert_eq!(park.reason, ParkReason::Stopped);
    assert_eq!(park.seen, "the check job was stopped by admin: testing");
    let repaired = world
        .events(ticket)
        .into_iter()
        .any(|event| matches!(event, Event::CheckFailed { .. }));
    assert!(!repaired);
}

/// Review finding: a job that ended well after `yard job stop` chose it,
/// before the stop reached it, still parks: the stop was accepted.
#[test]
fn a_stopped_job_that_ended_well_still_parks() {
    let world = World::new("succeeded");
    let ticket = world.ticket();

    let outcome = world.run_stopping(ticket, JobKind::Build, JobState::Succeeded, JobOutput::None);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let park = the_park(&world, ticket);
    assert_eq!(park.reason, ParkReason::Stopped);
    assert_eq!(park.seen, "the build job was stopped by admin: testing");
    let built = world
        .events(ticket)
        .into_iter()
        .any(|event| matches!(event, Event::Built { .. }));
    assert!(!built);
}

/// A stand-in `claude` harness: run 1, the question pass, is done with no
/// questions; every later run never ends and gives no output, until it is
/// stopped or its directory is gone.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
bin=$(dirname "$0")
n=$(( $(cat "$bin/count" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$bin/count"
head -n 1 > /dev/null
if [ "$n" -eq 1 ]; then cat "$bin/questions.jsonl"; exit 0; fi
while [ -d "$bin" ]; do sleep 0.05; done
"#;

/// A runner that starts every job in `worktree`, whatever its spec says.
struct InWorktree<'a> {
    runner: &'a dyn JobRunner,
    worktree: std::path::PathBuf,
}

impl InWorktree<'_> {
    fn spec(&self, spec: &JobSpec) -> JobSpec {
        JobSpec {
            models: None,
            worktree: self.worktree.clone(),
            ..spec.clone()
        }
    }
}

impl JobRunner for InWorktree<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.runner.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.runner.start(key, &self.spec(spec))
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.runner.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.runner.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.runner.wait(job)
    }
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.runner.wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.runner.result(job)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.runner.can_resume(job)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.runner.resume(key, from, &self.spec(spec), prompt)
    }
}

/// #181, the ticket's test: a build whose harness never ends parks with
/// `job_failed` once past `job_timeout_secs`, through the live runner, and
/// its supervisor ends.
#[test]
fn a_build_that_never_ends_parks_with_job_failed_after_the_timeout() {
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;
    use yard::config::Harness;
    use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner, Model};

    let world = World::new("timeout");
    let root = world.passes.with_extension("root");
    let _ = std::fs::remove_dir_all(&root);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let text = "Read it.\n\nSTATUS: DONE";
    let result = serde_json::json!({
        "type": "result", "is_error": false, "session_id": "s-1", "result": text,
        "usage": {"input_tokens": 1, "output_tokens": 1},
    });
    std::fs::write(bin.join("questions.jsonl"), format!("{result}\n")).unwrap();
    let model = Model {
        harness: None,
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
        quota_key: None,
        equal: false,
    };
    let mut models = HashMap::new();
    for tier in Tier::ALL {
        for kind in [JobKind::Questions, JobKind::Diagnose, JobKind::Build] {
            models.insert((kind, tier), vec![model.clone()]);
        }
    }
    let harness = Harnesses {
        table: [(
            "claude".to_string(),
            Harness {
                program: claude.display().to_string(),
                models: vec!["example/".to_string()],
                carries_env: true,
                cache_ttl_minutes: None,
            },
        )]
        .into(),
        // Past the timeout: the job's limit is what stops it.
        idle_secs: 3600,
        tool_idle_secs: 3600,
        refuse: Vec::new(),
        session_log: Default::default(),
    };
    hermetic::no_rustc_wrapper(&root);
    let jobs = LiveJobRunner::new(LiveConfig {
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        sender_uid: None,
        test_threads: 4,
        yard: env!("CARGO_BIN_EXE_yard").into(),
        // The test's own PATH, as a config's [jobs] path names its toolchain's.
        path: hermetic::path_with(&["git", "sh"]),
        state: root.join("state"),
        briefs: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .into(),
        models,
        check: "true".to_string(),
        check_split: None,
        check_tests: None,
        format: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        job_timeout: Some(Duration::from_secs(2)),
        session_keep_days: 60,
        harness,
        cache_max_gb: None,
        measure_build: false,
    });
    // The fake git's worktree is a relative path nothing made; the harness
    // is started in it, so the jobs run in a real dir instead.
    let worktree = root.join("worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    let jobs = InWorktree {
        runner: &jobs,
        worktree,
    };
    let ticket = world.ticket();
    // This runner's jobs cannot reach `yard job end`: the question pass,
    // job-1, reads as no questions.
    let outcome = world.run(ticket, &jobs);

    let build = world.store.jobs(ticket).unwrap();
    let build = build.iter().find(|job| job.kind == JobKind::Build).unwrap();
    let dir = root.join("state").join(&build.key);
    let lock = std::fs::read_to_string(dir.join("lock")).unwrap();
    let supervisor = lock.split_whitespace().next().unwrap().parse().unwrap();
    let gone = yard::ports::job_runner::live::wait_gone(supervisor, Duration::from_secs(60));
    assert!(gone.unwrap(), "the supervisor did not end");
    let marker = std::fs::read_to_string(dir.join("timeout")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&root);
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let park = the_park(&world, ticket);
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(park.seen, "the build job failed");
    assert!(!marker.is_empty(), "the job was not marked timed out");
}

#[test]
fn a_ticket_with_no_job_running_has_nothing_to_stop() {
    let world = World::new("none");
    let ticket = world.ticket();
    let by = Some("admin".to_string());

    let refused = stop_jobs(
        &world.store,
        ticket,
        &by,
        "testing",
        Default::default(),
        None,
        &|_| Ok(JobStop::Stopped),
    );

    let Err(error) = refused else {
        panic!("a stop with no job running succeeded");
    };
    let error = error.to_string();
    assert!(error.contains("has no job running"), "{error}");
    assert!(world.events(ticket).is_empty());
}

/// A job that fails to stop records nothing, and does not keep the ticket's
/// other jobs from being stopped and recorded.
#[test]
fn a_job_that_fails_to_stop_records_nothing_and_the_others_are_stopped() {
    let world = World::new("partial");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let first = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let second = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let by = Some("admin".to_string());
    let stopped = RefCell::new(Vec::new());

    let result = stop_jobs(
        &world.store,
        ticket,
        &by,
        "testing",
        Default::default(),
        None,
        &|key| {
            stopped.borrow_mut().push(key.to_string());
            if key == first.key {
                return Err(PortError::Failed {
                    port: "job runner",
                    message: "no".to_string(),
                }
                .into());
            }
            Ok(JobStop::Stopped)
        },
    );

    assert!(result.is_err());
    assert_eq!(*stopped.borrow(), vec![first.key, second.key]);
    let recorded: Vec<_> = world
        .events(ticket)
        .into_iter()
        .filter_map(|event| match event {
            Event::JobStopped { job, .. } => Some(job),
            _ => None,
        })
        .collect();
    assert_eq!(recorded, vec![second.id]);
}

/// `job.stopped` is written for a job when the loop reaches it, not for all
/// jobs before the loop: a process that ends after job 1 is stopped leaves
/// job 2 with no `job.stopped`, so startup finds it unfinished.
#[test]
fn a_stop_is_recorded_when_the_loop_reaches_the_job() {
    let world = World::new("per-job");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let first = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let second = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let by = Some("admin".to_string());
    let seen = RefCell::new(Vec::new());

    stop_jobs(
        &world.store,
        ticket,
        &by,
        "testing",
        Default::default(),
        None,
        &|key| {
            // The process ending here is the loop returning: what the record
            // holds now is what a restart finds.
            let recorded: Vec<_> = world
                .events(ticket)
                .into_iter()
                .filter_map(|event| match event {
                    Event::JobStopped { job, .. } => Some(job),
                    _ => None,
                })
                .collect();
            seen.borrow_mut().push((key.to_string(), recorded));
            Ok(JobStop::Stopped)
        },
    )
    .unwrap();

    assert_eq!(
        *seen.borrow(),
        vec![(first.key, vec![]), (second.key, vec![first.id]),]
    );
}

/// A job that ended by itself before its stop began gets no `job.stopped`,
/// and the command names it and fails.
#[test]
fn a_job_that_ended_by_itself_is_named_and_fails() {
    let world = World::new("ended");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let first = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let second = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let by = Some("admin".to_string());

    let error = stop_jobs(
        &world.store,
        ticket,
        &by,
        "testing",
        Default::default(),
        None,
        &|key| {
            if key == first.key {
                // The second job ends by itself while the first is stopped,
                // before the loop reaches it.
                world
                    .store
                    .finish_job(second.id, JobState::Succeeded, "", None)
                    .unwrap();
                world.clock.advance(Duration::from_secs(1));
            }
            Ok(JobStop::Stopped)
        },
    )
    .unwrap_err()
    .to_string();

    assert!(
        error.contains(&format!(
            "job {} had already ended (succeeded); not stopped",
            second.id
        )),
        "{error}"
    );
    assert!(
        error.contains(&format!("stopped build job {}", first.id)),
        "{error}"
    );
    assert_eq!(stopped_jobs(&world, ticket), vec![first.id]);
}

/// A job whose end the stop caused, recorded by the conductor before the
/// append runs, is still recorded as stopped: the end was the stop's.
#[test]
fn a_job_that_ends_because_of_its_stop_is_recorded_as_stopped() {
    let world = World::new("caused");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let by = Some("admin".to_string());

    let output = stop_jobs(
        &world.store,
        ticket,
        &by,
        "testing",
        Default::default(),
        None,
        &|_| {
            world.clock.advance(Duration::from_millis(5));
            world
                .store
                .finish_job(job.id, JobState::Failed, "", None)
                .unwrap();
            Ok(JobStop::Stopped)
        },
    )
    .unwrap();

    assert!(
        output
            .text
            .contains(&format!("stopped build job {}", job.id)),
        "{}",
        output.text
    );
    assert_eq!(stopped_jobs(&world, ticket), vec![job.id]);
}

/// A job that ended by itself is still named when another job's stop fails.
#[test]
fn an_ended_job_is_named_even_when_another_stop_fails() {
    let world = World::new("ended-and-failed");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let first = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let second = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let by = Some("admin".to_string());

    let error = stop_jobs(
        &world.store,
        ticket,
        &by,
        "testing",
        Default::default(),
        None,
        &|key| {
            if key == first.key {
                world
                    .store
                    .finish_job(second.id, JobState::Succeeded, "", None)
                    .unwrap();
                world.clock.advance(Duration::from_secs(1));
                return Err(PortError::Failed {
                    port: "job runner",
                    message: "no".to_string(),
                }
                .into());
            }
            Ok(JobStop::Stopped)
        },
    )
    .unwrap_err()
    .to_string();

    assert!(
        error.contains(&format!(
            "job {} had already ended (succeeded); not stopped",
            second.id
        )),
        "{error}"
    );
    assert!(error.contains("no"), "{error}");
    assert!(world.events(ticket).is_empty());
}

fn stopped_jobs(world: &World, ticket: TicketId) -> Vec<yard::types::JobId> {
    world
        .events(ticket)
        .into_iter()
        .filter_map(|event| match event {
            Event::JobStopped { job, .. } => Some(job),
            _ => None,
        })
        .collect()
}

/// Identities ticket 17: a stop says why, records what the worktree held,
/// and reports to flywheel, the repo's role, which the ticket parks
/// `stopped` for when no `parks` list holds `stopped` (D-1064-1).
#[test]
fn a_stop_records_its_reason_and_the_worktree_and_reports_to_flywheel() {
    use yard::ports::git::WorktreeState;
    use yard::store::{PostFilter, PostKind};
    use yard::types::CommitSha;

    let world = World::new("why");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let by = Some("coordinator".to_string());
    let state = WorktreeState {
        head: CommitSha("abc123".to_string()),
        uncommitted: vec!["src/new.rs".to_string()],
    };

    stop_jobs(
        &world.store,
        ticket,
        &by,
        "wrong approach",
        Default::default(),
        Some(state),
        &|_| Ok(JobStop::Stopped),
    )
    .unwrap();

    let recorded = world
        .events(ticket)
        .into_iter()
        .find_map(|event| match event {
            Event::JobStopped {
                job,
                by,
                why,
                head,
                uncommitted,
            } => Some((job, by, why, head, uncommitted)),
            _ => None,
        });
    assert_eq!(
        recorded,
        Some((
            job.id,
            "coordinator".to_string(),
            Some("wrong approach".to_string()),
            Some(CommitSha("abc123".to_string())),
            vec!["src/new.rs".to_string()],
        ))
    );
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Post),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].sender, "coordinator");
    assert_eq!(reports[0].ticket, Some(ticket));
    assert!(
        reports[0].body.contains("wrong approach"),
        "{}",
        reports[0].body
    );
}

#[test]
fn flywheels_own_stop_sends_no_report_and_a_stop_needs_a_reason() {
    use yard::store::{PostFilter, PostKind};

    let world = World::new("own");
    let ticket = world.ticket();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let by = Some("flywheel".to_string());

    let blank = stop_jobs(
        &world.store,
        ticket,
        &by,
        "  ",
        Default::default(),
        None,
        &|_| Ok(JobStop::Stopped),
    );
    assert!(blank.is_err(), "a stop with no reason went through");
    assert!(world.events(ticket).is_empty());

    stop_jobs(
        &world.store,
        ticket,
        &by,
        "done with it",
        Default::default(),
        None,
        &|_| Ok(JobStop::Stopped),
    )
    .unwrap();
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Post),
            open_questions: false,
        })
        .unwrap();
    assert!(reports.is_empty(), "{reports:?}");
}

/// D-458-1: the stop's report goes to the role that takes the `stopped`
/// park, whichever role a `parks` list names, and none goes when that role
/// is the stopper.
#[test]
fn the_stop_report_goes_to_the_role_that_takes_the_stopped_park() {
    use std::collections::BTreeMap;
    use yard::store::{ParkRouting, PostFilter, PostKind};

    let routing = ParkRouting {
        roles: vec![
            "flywheel".to_string(),
            "switchyard".to_string(),
            "surveyor".to_string(),
        ],
        parks: BTreeMap::from([("stopped".to_string(), "switchyard".to_string())]),
        ..team::team()
    };
    let mut world = World::new("routed");
    let plain = std::mem::replace(
        &mut world.store,
        Store::in_memory(world.clock.clone()).unwrap(),
    );
    world.store = plain.with_routing(routing);
    let reports = |to: &str| {
        world
            .store
            .read_posts(&PostFilter {
                addressee: to,
                after: 0,
                kind: Some(PostKind::Post),
                open_questions: false,
            })
            .unwrap()
    };
    let ticket = world.ticket();
    let stop = |by: &str| {
        let run = world.store.start_run(ticket, "test-host").unwrap();
        world.store.new_job(run, ticket, JobKind::Build).unwrap();
        stop_jobs(
            &world.store,
            ticket,
            &Some(by.to_string()),
            "wrong approach",
            Default::default(),
            None,
            &|_| Ok(JobStop::Stopped),
        )
        .unwrap();
    };

    // The taker is the stopper: no report.
    stop("switchyard");
    assert!(reports("switchyard").is_empty());
    assert!(reports("flywheel").is_empty());

    // Another role stops it: the taker gets the report.
    stop("surveyor");
    let to_taker = reports("switchyard");
    assert_eq!(to_taker.len(), 1, "{to_taker:?}");
    assert_eq!(to_taker[0].sender, "surveyor");
    assert!(reports("flywheel").is_empty());

    // Flywheel stops it: the role that takes the park gets the report.
    stop("flywheel");
    let to_taker = reports("switchyard");
    assert_eq!(to_taker.len(), 2, "{to_taker:?}");
    assert_eq!(to_taker[1].sender, "flywheel");
    assert!(reports("flywheel").is_empty());
}

/// A `stopped` park goes to the role whose `parks` list holds `stopped`,
/// and to the repo's role when no list holds it (D-1064-1).
#[test]
fn a_stopped_park_goes_to_the_role_a_parks_list_names() {
    use std::collections::BTreeMap;
    use yard::conductor::ParkReason;
    use yard::store::ParkRouting;

    let roles = vec!["flywheel".to_string(), "switchyard".to_string()];
    let repo_roles = BTreeMap::from([("example/widgets".to_string(), "flywheel".to_string())]);
    let routed = ParkRouting {
        repo_roles: repo_roles.clone(),
        roles: roles.clone(),
        parks: BTreeMap::from([
            ("stopped".to_string(), "switchyard".to_string()),
            ("job_failed".to_string(), "switchyard".to_string()),
        ]),
        ..team::team()
    };
    let widgets = Some("example/widgets");
    assert_eq!(routed.taker_in("stopped", None, widgets), "switchyard");
    let unrouted = ParkRouting {
        roles,
        repo_roles,
        parks: BTreeMap::from([("job_failed".to_string(), "switchyard".to_string())]),
        ..team::team()
    };
    assert_eq!(unrouted.taker_in("stopped", None, widgets), "flywheel");

    let mut world = World::new("taker");
    let plain = std::mem::replace(
        &mut world.store,
        Store::in_memory(world.clock.clone()).unwrap(),
    );
    world.store = plain.with_routing(routed);
    let ticket = world.ticket();
    yard::dispatcher::park_here(&world.store, ticket, ParkReason::Stopped, "by hand".into())
        .unwrap();
    let parks = world.store.parks().unwrap();
    assert_eq!(parks.len(), 1, "{parks:?}");
    assert_eq!(parks[0].taker, "switchyard");
}

/// An open `stopped` park keeps its taker when stopped again, so the report
/// goes to that taker, not to the role routing now names.
#[test]
fn the_stop_report_goes_to_the_taker_an_open_stopped_park_keeps() {
    use std::collections::BTreeMap;
    use yard::store::{ParkRouting, PostFilter, PostKind};

    let mut world = World::new("taker");
    let ticket = world.ticket();
    // Parked while no list holds `stopped`: the repo's role, flywheel, takes it.
    yard::dispatcher::park_here(&world.store, ticket, ParkReason::Stopped, "by hand".into())
        .unwrap();
    assert_eq!(world.store.parks().unwrap()[0].taker, "flywheel");

    let plain = std::mem::replace(
        &mut world.store,
        Store::in_memory(world.clock.clone()).unwrap(),
    );
    world.store = plain.with_routing(ParkRouting {
        roles: vec![
            "flywheel".to_string(),
            "switchyard".to_string(),
            "surveyor".to_string(),
        ],
        parks: BTreeMap::from([("stopped".to_string(), "switchyard".to_string())]),
        ..team::team()
    });
    let run = world.store.start_run(ticket, "test-host").unwrap();
    world.store.new_job(run, ticket, JobKind::Build).unwrap();
    stop_jobs(
        &world.store,
        ticket,
        &Some("surveyor".to_string()),
        "wrong approach",
        Default::default(),
        None,
        &|_| Ok(JobStop::Stopped),
    )
    .unwrap();
    let reports = |to: &str| {
        world
            .store
            .read_posts(&PostFilter {
                addressee: to,
                after: 0,
                kind: Some(PostKind::Post),
                open_questions: false,
            })
            .unwrap()
            .len()
    };
    assert_eq!((reports("flywheel"), reports("switchyard")), (1, 0));
}

/// A job stopped after a model turn went past one: it ends the run of
/// instant failures of its step, so four in all, with it between, leave the
/// next identical failure the first of a new run, not the fifth.
#[test]
fn a_job_stopped_after_a_model_turn_ends_the_run_of_instant_failures() {
    let world = World::new("run");
    let ticket = world.ticket();
    let failed = |job: i64, after: u32| {
        world
            .store
            .dispatch_failed(
                "test-host",
                "build",
                "m-1",
                yard::types::JobId(1000 + job),
                "this host refuses harness fiber",
                after,
            )
            .unwrap()
    };
    for job in 1..=4 {
        assert!(failed(job, 5).is_none());
    }
    let outcome = world.run_stopping_with(
        ticket,
        JobKind::Build,
        JobState::Failed,
        JobOutput::None,
        &|inner| {
            inner.use_list(
                JobKind::Build,
                Tier::Normal,
                vec![yard::ports::job_runner::live::Model {
                    harness: None,
                    model: "m-1".to_string(),
                    effort: None,
                    family: "a".to_string(),
                    provider: "p-a".to_string(),
                    quota_key: None,
                    equal: false,
                }],
            );
            inner.use_tokens(Some(100));
        },
    );
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    assert_eq!(the_park(&world, ticket).reason, ParkReason::Stopped);
    // The fifth identical failure is the first of a new run.
    assert!(failed(5, 5).is_none());
    assert!(world.store.dispatch_stops().unwrap().is_empty());
}
