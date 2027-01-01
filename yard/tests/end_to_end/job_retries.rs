use super::*;

#[test]
fn a_failed_build_shows_its_hub_connection_error_in_the_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let failure = "helper connection: cannot connect to hub socket: connection refused";
    world.jobs.use_usage(yard::ports::job_runner::Usage {
        failure: Some(failure.to_string()),
        ..Default::default()
    });
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(
        report
            .seen
            .contains("cannot connect to hub socket: connection refused"),
        "{}",
        report.seen
    );
}

pub(super) fn unpark(world: &World, ticket: TicketId) {
    let by = "lane".to_string();
    append(
        world,
        ticket,
        &Event::Unparked {
            by,
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        },
    );
}

/// The commits the ticket's `check.done` records name, oldest first.
pub(super) fn checked(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == "check.done")
        .map(|event| event.payload["commit"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_commit_made_in_the_worktree_after_a_parked_check_is_checked_and_pushed_once() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);

    // A person repairs the branch with a commit in the worktree and unparks.
    world.git.set_head(sha("h1"));
    unpark(&world, ticket);
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let moved = record.iter().position(|name| name == "worktree.moved");
    let moved = moved.unwrap();
    assert_eq!(
        record[moved..moved + 3],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert_eq!(checked(&world, ticket), ["h1"]);
    assert_eq!(world.git.pushed(), [sha("h1")]);
}

#[test]
fn a_commit_made_while_the_check_runs_is_not_recorded_as_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let moved = Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Check && !moved.replace(true) {
            world.git.set_head(sha("h1"));
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());

    // The first check ran on c1 and saw the head move: only the second, on
    // h1, is recorded, and only h1 is pushed.
    let kinds = world.job_kinds();
    let checks = kinds.iter().filter(|kind| **kind == JobKind::Check).count();
    assert_eq!(checks, 2);
    assert_eq!(checked(&world, ticket), ["h1"]);
    assert_eq!(world.git.pushed(), [sha("h1")]);
}

#[test]
fn a_check_left_behind_on_an_earlier_commit_is_discarded_and_the_new_head_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // A check started on A, then the conductor died with its job unfinished
    // in the store while the detached check ran on. Someone commits B.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let stale = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    world.store.set_job_commit(stale.id, &sha("A")).unwrap();
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Check,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let handle = world.jobs.start(&stale.key, &spec).unwrap();
    world.store.set_job_handle(stale.id, &handle.0).unwrap();
    world.git.set_head(sha("B"));
    // t-456: the job it discards keeps what its runner reports it used.
    let usage = yard::ports::job_runner::Usage {
        input_tokens: Some(10),
        cost_usd: Some(0.5),
        cost_estimated: Some(false),
        harness: Some("claude".to_string()),
        ..Default::default()
    };
    world.jobs.use_usage(usage.clone());

    assert_eq!(world.run(ticket), done());

    // The check on A is not B's pass: it is stopped and ended, and a fresh
    // check on B is the one recorded.
    assert_eq!(world.jobs.stopped(), std::slice::from_ref(&stale.key));
    let jobs = world.store.jobs(ticket).unwrap();
    let ended = jobs.iter().find(|job| job.id == stale.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert_eq!(ended.usage, usage);
    let checks = world.store.events(ticket).unwrap();
    let check = checks
        .iter()
        .find(|event| event.name == "check.done")
        .unwrap();
    assert_ne!(check.payload["job"], stale.id.0);
    assert_eq!(checked(&world, ticket), ["B"]);
    let fresh = jobs.iter().find(|job| job.commit == Some(sha("B")));
    assert_eq!(fresh.unwrap().kind, JobKind::Check);
    assert_eq!(world.git.pushed(), [sha("B")]);
}

#[test]
fn the_push_loop_from_the_incident_parks_and_after_an_unpark_reaches_the_ci_wait() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.code_host.open_with(CheckState::Pending);
    let pr = world.code_host.open_pr(&open_pr(&worktree, "c0")).unwrap();
    // The record as the incident left it: a fix at A checked at A, while the
    // worktree was at B, then B pushed again and again.
    let mut events = vec![
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("c0"),
            node: None,
        },
        Event::Checked {
            job: JobId(3),
            commit: sha("c0"),
            receipt: None,
        },
        Event::Pushed { commit: sha("c0") },
        Event::PrOpened { pr },
        Event::CiPassed { commit: sha("c0") },
        Event::Fixed {
            job: JobId(4),
            commit: sha("A"),
            round: 1,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            evidence_notes: Vec::new(),
            claims: Vec::new(),
            node: None,
        },
        Event::Checked {
            job: JobId(5),
            commit: sha("A"),
            receipt: None,
        },
    ];
    events.extend((0..5).map(|_| Event::Pushed { commit: sha("B") }));
    for event in &events {
        append(&world, ticket, event);
    }
    world.git.set_head(sha("B"));
    let pending = FakeCodeHost::snapshot(&sha("B"), CheckState::Pending);
    world.code_host.set_pr(pr, pending).unwrap();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Push);
    assert_eq!(report.reason, ParkReason::NoProgress);
    assert!(report.seen.contains("push.done"), "{}", report.seen);
    // A pass without an unpark parks again and pushes nothing.
    assert_eq!(world.run(ticket).outcome, Outcome::Park(report));
    assert!(world.git.pushed().is_empty());

    unpark(&world, ticket);
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    let record = world.record(ticket);
    assert_eq!(record[record.len() - 2..], ["worktree.moved", "check.done"]);
    assert_eq!(checked(&world, ticket).last().unwrap(), "B");
    assert!(world.git.pushed().len() <= 1);
}

const REFUSED: &str = "hub rejected prompt: the prompt was refused\n";

pub(super) fn refused(world: &World, kind: JobKind) {
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, REFUSED);
}

/// The payloads of the ticket's `job.retried` events, oldest first.
pub(super) fn retries(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == "job.retried")
        .map(|event| event.payload)
        .collect()
}

pub(super) fn count(world: &World, kind: JobKind) -> usize {
    world.job_kinds().iter().filter(|k| **k == kind).count()
}

#[test]
fn a_refused_prompt_is_retried_once_and_the_ticket_goes_on_when_the_retry_passes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    let retries = retries(&world, ticket);
    assert_eq!(retries.len(), 1);
    let first = world.store.jobs(ticket).unwrap();
    let first = first
        .iter()
        .find(|job| job.kind == JobKind::Review)
        .unwrap();
    assert_eq!(retries[0]["job"], first.id.0);
    assert_eq!(retries[0]["kind"], "review");
    assert_eq!(retries[0]["rule"], "hub_rejected_prompt");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn a_second_refusal_parks_and_the_park_names_the_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Review);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Review);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("retried once"), "{}", report.seen);
    assert!(
        report.seen.contains("hub_rejected_prompt"),
        "{}",
        report.seen
    );
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_job_that_failed_after_reaching_a_model_parks_with_no_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = "I read the diff.\nhub rejected prompt: quoted\nSTATUS: BLOCKED\n";
    world
        .jobs
        .script_text(JobKind::Review, JobState::Failed, JobOutput::None, text);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(report.seen, "the review job failed");
    assert_eq!(count(&world, JobKind::Review), 1);
    assert!(retries(&world, ticket).is_empty());
}

/// yardd's alerts to the role `[alerts] host` names, oldest first.
fn host_alerts(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "switchyard",
            after: 0,
            kind: Some(yard::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd")
        .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
        .collect()
}

/// Five review jobs in a row on one host that fail before any model turn,
/// with the same error once ids and numbers are stripped, stop review on
/// that entry on that host and raise one alert (models.md, amendment
/// 2026-12-11). The build runs on there, review runs on another host, and a
/// resume lets the waiting ticket go on.
#[test]
fn five_identical_instant_failures_stop_a_step_on_its_host_and_alert_once() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    for n in 1..=5 {
        let text = format!("hub rejected prompt: request {n}0{n} was refused\n");
        world
            .jobs
            .script_text(JobKind::Review, JobState::Failed, JobOutput::None, &text);
    }
    // Each ticket's review fails, and its one retry fails too: two failures
    // a ticket, which park it.
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::JobFailed);
        assert!(world.store.dispatch_stops().unwrap().is_empty());
    }
    assert!(host_alerts(&world).is_empty());

    // The fifth stops review on r-1 on this host: the ticket waits, and one
    // alert names the error.
    let third = world.ticket(TicketKind::Task, &[]);
    let report = world.run(third);
    let Outcome::Wait {
        step: Step::Review,
        on: Wait::DispatchStopped(JobKind::Review, why),
    } = &report.outcome
    else {
        panic!("expected a dispatch_stopped wait: {report:?}");
    };
    assert!(why[0].contains("dispatch stopped on test-host"), "{why:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(
        (stops[0].host.as_str(), stops[0].step()),
        ("test-host", "code_review:r-1".to_string())
    );
    let alerts = host_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains("hub rejected prompt: request # was refused"),
        "{}",
        alerts[0]
    );
    assert_eq!(count(&world, JobKind::Review), 5);

    // Another pass there starts no review and raises no second alert; a new
    // ticket's build still runs there.
    let builds = count(&world, JobKind::Build);
    let fourth = world.ticket(TicketKind::Task, &[]);
    for ticket in [third, fourth] {
        let report = world.run(ticket);
        assert!(
            matches!(
                report.outcome,
                Outcome::Wait {
                    on: Wait::DispatchStopped(..),
                    ..
                }
            ),
            "{report:?}"
        );
    }
    assert_eq!(count(&world, JobKind::Review), 5);
    assert_eq!(count(&world, JobKind::Build), builds + 1);
    assert_eq!(host_alerts(&world).len(), 1);

    // Another host runs review on r-1 as before.
    let fifth = world.ticket(TicketKind::Task, &[]);
    let mut other = world.conductor("lane-b");
    other.host = "other-host".to_string();
    assert_eq!(other.run(fifth).unwrap(), done());

    // A resume ends the stop: the waiting ticket goes on.
    world
        .store
        .resume_dispatch("test-host", "code_review:r-1", "flywheel")
        .unwrap();
    assert_eq!(world.run(third), done());
    assert_eq!(host_alerts(&world).len(), 1);
}

/// A job cut before any model turn (a restart, a kill) is neither a success
/// nor a different error: four identical instant failures, a cut build and
/// one more identical failure stop the step at the fifth.
#[test]
fn a_build_cut_before_a_model_turn_leaves_the_run_of_instant_failures() {
    let world = World::new();
    let error = "hub rejected prompt: request 1 was refused";
    for n in 0..4 {
        world
            .store
            .dispatch_failed(
                "test-host",
                "build",
                "b-1",
                yard::types::JobId(2000 + n),
                error,
                5,
            )
            .unwrap();
    }
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("b-1", "b")]);
    world.jobs.use_tokens(None);
    world.jobs.script_cut(JobKind::Build);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Failed,
        JobOutput::None,
        &format!("{error}\n"),
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::DispatchStopped(JobKind::Build, _),
                ..
            }
        ),
        "{outcome:?}"
    );
    let steps: Vec<String> = world
        .store
        .dispatch_stops()
        .unwrap()
        .iter()
        .map(|stop| stop.step())
        .collect();
    assert_eq!(steps, ["build:b-1"]);
}

/// The format pipeline with its code review named `audit`.
fn audit_pipelines() -> yard::conductor::pipeline_load::RepoPipelines {
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace("code_review", "audit");
    yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    }
}

/// A review that a pipeline names `audit` stops under that name, and
/// nothing is counted for the built-in `code_review` (D-548-1: a stop is of
/// the pipeline node and model).
#[test]
fn identical_instant_failures_of_a_renamed_review_stop_it_under_its_node() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    for n in 1..=5 {
        let text = format!("hub rejected prompt: request {n}0{n} was refused\n");
        world
            .jobs
            .script_text(JobKind::Review, JobState::Failed, JobOutput::None, &text);
    }
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let Outcome::Park(report) = drive_on(&world, ticket, audit_pipelines(), &|_| {}) else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::JobFailed);
    }
    let third = world.ticket(TicketKind::Task, &[]);
    let outcome = drive_on(&world, third, audit_pipelines(), &|_| {});
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Review,
                on: Wait::DispatchStopped(JobKind::Review, _),
            }
        ),
        "{outcome:?}"
    );
    let steps: Vec<String> = world
        .store
        .dispatch_stops()
        .unwrap()
        .iter()
        .map(|stop| stop.step())
        .collect();
    assert_eq!(steps, ["audit:r-1"]);
    assert_eq!(host_alerts(&world).len(), 1);
}

/// A verify of a renamed review's findings counts, and stops, under that
/// review's node: four failures there and one verify failure stop
/// `audit:v-1`, where the built-in `code_review` has none.
#[test]
fn identical_instant_failures_of_a_verify_stop_it_under_the_renamed_review() {
    let world = World::new();
    let error = "hub rejected prompt: request 1 was refused";
    for n in 0..4 {
        world
            .store
            .dispatch_failed(
                "test-host",
                "audit",
                "v-1",
                yard::types::JobId(2000 + n),
                error,
                5,
            )
            .unwrap();
    }
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("v-1", "b")]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        notes: Vec::new(),
        findings: vec![(
            "The parser splits on every comma.".to_string(),
            Cause::Implementation,
        )],
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world.jobs.script_text(
        JobKind::Verify,
        JobState::Failed,
        JobOutput::None,
        &format!("{error}\n"),
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let outcome = drive_on(&world, ticket, audit_pipelines(), &|_| {});
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Verify,
                on: Wait::DispatchStopped(JobKind::Verify, _),
            }
        ),
        "{outcome:?}"
    );
    let steps: Vec<String> = world
        .store
        .dispatch_stops()
        .unwrap()
        .iter()
        .map(|stop| stop.step())
        .collect();
    assert_eq!(steps, ["audit:v-1"]);
    assert_eq!(host_alerts(&world).len(), 1);
}

/// The fake job runner, with its starts of `kind` refused `refuse` times, its
/// reviews sent to the review worker when `routed`, and `on_pick` called
/// after each pick of a review.
struct Sending<'a> {
    inner: &'a FakeJobRunner,
    store: &'a Store,
    kind: JobKind,
    refuse: std::cell::Cell<u32>,
    routed: bool,
    on_pick: Option<&'a dyn Fn()>,
}

impl JobRunner for Sending<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        let picked = self.inner.pick(spec);
        if let (JobKind::Review, Some(on_pick)) = (spec.kind, self.on_pick) {
            on_pick();
        }
        picked
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.inner.check_command()
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.inner.reads_result(kind)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if spec.kind == self.kind && self.refuse.get() > 0 {
            self.refuse.set(self.refuse.get() - 1);
            return Err(PortError::Failed {
                port: "job_runner",
                message: "the runner refused the job".to_string(),
            });
        }
        if self.routed && spec.kind == JobKind::Review {
            let head = spec.head.clone().unwrap_or(CommitSha(String::new()));
            self.store.order_review(key, &head).unwrap();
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

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        (self.routed && kind == JobKind::Review).then(|| "worker:review".to_string())
    }
}

/// A conductor over `jobs`, on `host`, that stops a step after `after`
/// instant failures.
fn stopping<'a>(
    world: &'a World,
    jobs: &'a dyn JobRunner,
    host: &str,
    after: u32,
) -> Conductor<'a> {
    let mut conductor = world.conductor_over("lane-a", jobs);
    conductor.host = host.to_string();
    conductor.config_mut().dispatch_stop_after = after;
    conductor
}

/// The next `n` jobs of `kind` fail as a harness that does not start does:
/// the job's text empty, its message in the harness's own error output, no
/// tokens used.
fn fail_to_start(world: &World, kind: JobKind, n: u32) {
    for n in 0..n {
        fail_with(
            world,
            kind,
            &format!("claude {n}: No such file or directory (os error {n})"),
        );
    }
}

/// The next job of `kind` fails as one that never started does, with `error`.
fn fail_with(world: &World, kind: JobKind, error: &str) {
    world.jobs.use_tokens(None);
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, "");
    world.jobs.script_errors(kind, error);
}

/// Whether `report` is a wait on a dispatch stop at the `kind` step.
fn stopped_at(report: &Report, kind: JobKind) -> bool {
    matches!(
        &report.outcome,
        Outcome::Wait { on: Wait::DispatchStopped(at, _), .. } if *at == kind
    )
}

/// A harness that does not start leaves its message in the harness's own
/// error output and the job's text empty, with no tokens used: that is an
/// instant failure too, whatever its text says. The job that makes the stop
/// is ended, once, and not taken up again after a resume.
#[test]
fn a_harness_that_fails_to_start_stops_a_step_from_its_error_output() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    fail_to_start(&world, JobKind::Review, 2);
    let (first, second) = (
        world.ticket(TicketKind::Task, &[]),
        world.ticket(TicketKind::Task, &[]),
    );
    let report = stopping(&world, &world.jobs, "test-host", 2)
        .run(first)
        .unwrap();
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    let report = stopping(&world, &world.jobs, "test-host", 2)
        .run(second)
        .unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert!(
        stops[0].error.contains("No such file or directory"),
        "{}",
        stops[0].error
    );
    // The job that made the stop ended, and none is left to adopt.
    let reviews: Vec<_> = world
        .store
        .jobs(second)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .collect();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].state, Some(JobState::Failed));
    assert!(
        world
            .store
            .unfinished_job(second, JobKind::Review)
            .unwrap()
            .is_none()
    );
    // After a resume the next pass starts a new job.
    world
        .store
        .resume_dispatch("test-host", "code_review:r-1", "flywheel")
        .unwrap();
    world.jobs.use_tokens(Some(100));
    assert_eq!(world.run(second), done());
    assert_eq!(count(&world, JobKind::Review), 3);
}

/// A job that goes past a model turn and ends blocked ends the run of
/// instant failures: three in all, with it between, do not stop a step that
/// stops at three in a row.
#[test]
fn a_job_that_ends_blocked_after_a_model_turn_resets_the_run() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    let fails = |at: u32| {
        fail_to_start(&world, JobKind::Review, 1);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let report = stopping(&world, &world.jobs, "test-host", 3)
            .run(ticket)
            .unwrap();
        assert!(
            matches!(report.outcome, Outcome::Park(_)),
            "{at}: {report:?}"
        );
    };
    fails(1);
    fails(2);
    // A review that took its turn, then ended blocked.
    let blocked = world.ticket(TicketKind::Task, &[]);
    world.jobs.use_tokens(Some(100));
    world.jobs.script(
        JobKind::Review,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Environment,
            text: "cargo test killed: signal 9".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    let Outcome::Park(report) = stopping(&world, &world.jobs, "test-host", 3)
        .run(blocked)
        .unwrap()
        .outcome
    else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    fails(3);
    fails(4);
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    assert!(host_alerts(&world).is_empty());
    // One more is the third in a row.
    fail_to_start(&world, JobKind::Review, 1);
    let last = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &world.jobs, "test-host", 3)
        .run(last)
        .unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
}

/// A start the runner refuses counts once for its job, however often the next
/// pass tries it again: it is one job, and a stop needs `after` of them.
#[test]
fn a_job_refused_again_and_again_counts_once() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(3),
        routed: false,
        on_pick: None,
    };
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = stopping(&world, &jobs, "test-host", 2);
    for _ in 0..3 {
        assert!(conductor.run(ticket).is_err());
    }
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    let reviews: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .collect();
    assert_eq!(reviews.len(), 1, "one job, taken up again");
    // The job is taken at last and fails at once: still the one job.
    fail_with(&world, JobKind::Review, "the runner refused the job");
    let report = conductor.run(ticket).unwrap();
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    // Another job's failure is the second, and stops the step.
    fail_with(&world, JobKind::Review, "the runner refused the job");
    let other = world.ticket(TicketKind::Task, &[]);
    let report = conductor.run(other).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    assert_eq!(host_alerts(&world).len(), 1);
}

/// The refusal that makes a stop ends its job: no pass takes it up again
/// after a resume.
#[test]
fn the_refused_job_that_makes_a_stop_is_ended() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    // One job fails at once with what a refusal says; the next is refused.
    fail_with(&world, JobKind::Review, "the runner refused the job");
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(0),
        routed: false,
        on_pick: None,
    };
    let first = world.ticket(TicketKind::Task, &[]);
    let conductor = stopping(&world, &jobs, "test-host", 2);
    assert!(matches!(
        conductor.run(first).unwrap().outcome,
        Outcome::Park(_)
    ));
    jobs.refuse.set(1);
    let second = world.ticket(TicketKind::Task, &[]);
    let report = conductor.run(second).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    assert!(
        world
            .store
            .unfinished_job(second, JobKind::Review)
            .unwrap()
            .is_none()
    );
    world
        .store
        .resume_dispatch("test-host", "code_review", "flywheel")
        .unwrap();
    world.jobs.use_tokens(Some(100));
    assert_eq!(conductor.run(second).unwrap(), done());
}

/// A review the review worker runs fails the same wherever its ticket is
/// placed: tickets on two hosts together stop it on the worker, and the stop
/// and its alert name the worker, not a ticket's host.
#[test]
fn reviews_sent_to_the_review_worker_stop_on_the_worker_not_on_a_ticket_host() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    fail_to_start(&world, JobKind::Review, 4);
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(0),
        routed: true,
        on_pick: None,
    };
    // Two failures from tickets on one host, one from a ticket on another:
    // three on the worker, though no ticket host has more than two.
    for host in ["host-a", "host-a"] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let report = stopping(&world, &jobs, host, 3).run(ticket).unwrap();
        assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    }
    assert!(world.store.dispatch_stops().unwrap().is_empty());
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &jobs, "host-b", 3).run(ticket).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0].host, "worker:review");
    let alerts = host_alerts(&world);
    assert_eq!(alerts.len(), 1);
    assert!(
        alerts[0].contains("yard host resume worker:review code_review:r-1"),
        "{}",
        alerts[0]
    );
    // A ticket on any other host waits at its review too.
    let other = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &jobs, "host-c", 3).run(other).unwrap();
    assert!(stopped_at(&report, JobKind::Review), "{report:?}");
}

/// A check repair runs as a build job but is its own step: its instant
/// failures stop `repair`, not `build`, and a build that goes well between
/// does not end their run.
#[test]
fn a_check_repair_is_stopped_as_the_repair_node_not_as_a_build() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("b-1", "a")]);
    let mut report = None;
    for _ in 0..2 {
        // Each ticket's build runs and its check fails; the repair does not
        // start.
        world.jobs.use_tokens(None);
        world.jobs.script(
            JobKind::Check,
            JobState::Failed,
            timed_out(&[], &[], &[], false),
        );
        world
            .jobs
            .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
        world
            .jobs
            .script_text(JobKind::Build, JobState::Failed, JobOutput::None, "");
        // Error output is given a job in turn: the build's has none.
        world.jobs.script_errors(JobKind::Build, "");
        world
            .jobs
            .script_errors(JobKind::Build, "the harness did not start");
        let ticket = world.ticket(TicketKind::Task, &[]);
        report = Some(
            stopping(&world, &world.jobs, "test-host", 2)
                .run(ticket)
                .unwrap(),
        );
    }
    let report = report.unwrap();
    assert!(stopped_at(&report, JobKind::Build), "{report:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(
        stops.iter().map(|stop| stop.step()).collect::<Vec<_>>(),
        ["repair:b-1"]
    );
    assert!(
        world
            .store
            .dispatch_stopped("test-host", "build")
            .unwrap()
            .is_empty()
    );
}

/// The threshold is the one in force now: a setting changed while a pass runs
/// is the one its later failures use.
#[test]
fn a_changed_dispatch_stop_after_is_used_by_the_pass_in_progress() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    fail_to_start(&world, JobKind::Review, 2);
    let mut now = world.conductor("lane-a");
    now.config_mut().dispatch_stop_after = 2;
    let now = now.config.clone();
    let fresh = || now.clone();
    let mut last = None;
    for _ in 0..2 {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let mut conductor = stopping(&world, &world.jobs, "test-host", 50);
        conductor.fresh = Some(&fresh);
        last = Some(conductor.run(ticket).unwrap());
    }
    assert!(stopped_at(&last.unwrap(), JobKind::Review));
}

/// A stop another lane records after a pick but before the start bars the
/// pick's entry: no job starts on it.
#[test]
fn a_stop_recorded_after_the_pick_keeps_the_job_from_starting() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("r-1", "b")]);
    let landed = std::cell::Cell::new(false);
    let stop = || {
        if landed.replace(true) {
            return;
        }
        for n in 1..=5 {
            world
                .store
                .dispatch_failed(
                    "test-host",
                    "code_review",
                    "r-1",
                    yard::types::JobId(1000 + n),
                    "refused",
                    5,
                )
                .unwrap();
        }
    };
    let jobs = Sending {
        inner: &world.jobs,
        store: &world.store,
        kind: JobKind::Review,
        refuse: std::cell::Cell::new(0),
        routed: false,
        on_pick: Some(&stop),
    };
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = stopping(&world, &jobs, "test-host", 5).run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::DispatchStopped(JobKind::Review, _),
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(count(&world, JobKind::Review), 0);
}

/// The second review is its own step: its instant failures stop
/// `second_review` on the model, not `code_review` on it, which keeps
/// running for other tickets.
#[test]
fn second_review_failures_stop_their_own_step_not_the_code_review() {
    use yard::ports::job_runner::JobOutput;
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let mut last = None;
    for _ in 0..2 {
        // The first review ends well; the second fails before a model turn.
        world.jobs.script(
            JobKind::Review,
            JobState::Succeeded,
            JobOutput::Review {
                findings: Vec::new(),
                blocks_main: Vec::new(),
                notes: Vec::new(),
            },
        );
        world.jobs.script_errors(JobKind::Review, "");
        fail_with(&world, JobKind::Review, "this host refuses harness fiber");
        let ticket = world.ticket(TicketKind::Task, &[]);
        let mut conductor = second_review_conductor(&world);
        conductor.config_mut().dispatch_stop_after = 2;
        last = Some(conductor.run(ticket).unwrap());
    }
    let last = last.unwrap();
    assert!(stopped_at(&last, JobKind::Review), "{last:?}");
    let stops = world.store.dispatch_stops().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(
        (stops[0].node.as_str(), stops[0].model.as_str()),
        ("second_review", "c-1")
    );
    assert!(
        world
            .store
            .dispatch_stop("test-host", "code_review", "c-1")
            .unwrap()
            .is_none()
    );
}

/// A pass that dies just after the review's retry has started, with
/// `job.retried` in the record.
fn dies_once_the_retry_starts(world: &World, ticket: TicketId) {
    let reviews = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Review {
            reviews.set(reviews.get() + 1);
            if reviews.get() == 2 {
                return Err(died());
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(matches!(
        conductor.run(ticket),
        Err(ConductorError::Port(_))
    ));
    assert_eq!(retries(world, ticket).len(), 1);
}

#[test]
fn a_pass_that_dies_between_the_refusal_and_recording_the_retry_still_retries_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Review);

    // lane-a's claim is gone when its refused review ends: it writes
    // neither the job's end nor `job.retried`.
    assert!(claim_lost(outlasted(&world, ticket, JobKind::Review)));
    assert!(retries(&world, ticket).is_empty());

    // lane-b waits on that review, records its retry, and parks when the
    // retry is refused too: two reviews, one retry.
    let Outcome::Park(report) = world.conductor("lane-b").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("retried once"), "{}", report.seen);
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_restart_while_the_retry_runs_waits_on_it_and_retries_no_more() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Review);
    dies_once_the_retry_starts(&world, ticket);

    // The next pass, on a fresh conductor, waits on the retry it finds
    // running; refused again, it parks and starts no third run.
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("retried once"), "{}", report.seen);
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_restart_after_the_retry_is_recorded_starts_it_and_goes_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    dies_once_the_retry_starts(&world, ticket);

    assert_eq!(world.run(ticket), done());
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}

#[test]
fn a_refusal_retried_on_one_commit_is_retried_again_on_a_later_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "src/widget.rs:9: a fifth item is dropped silently";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    // The first verify adds a finding, so a second fix runs on the first
    // fix's commit.
    let first = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: vec!["src/widget.rs:12: the fix leaks the handle".to_string()],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, first);
    // Each fix is refused once, and its retry passes.
    refused(&world, JobKind::Fix);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);
    refused(&world, JobKind::Fix);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(count(&world, JobKind::Fix), 4);
    let retries = retries(&world, ticket);
    assert_eq!(retries.len(), 2, "{retries:?}");
    assert!(retries.iter().all(|retry| retry["kind"] == "fix"));
    assert_ne!(retries[0]["commit"], retries[1]["commit"]);
    assert_eq!(retries[1]["commit"], "c2");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn each_job_kind_gets_its_own_retry_on_a_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Review);
    refused(&world, JobKind::Behaviour);

    assert_eq!(world.run(ticket), done());

    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(count(&world, JobKind::Behaviour), 2);
    let retries = retries(&world, ticket);
    let kinds: Vec<_> = retries.iter().map(|retry| &retry["kind"]).collect();
    assert_eq!(kinds, ["review", "review-behaviour"]);
    assert_eq!(retries[0]["commit"], retries[1]["commit"]);
}

#[test]
fn a_commit_by_hand_found_at_the_merge_step_is_checked_and_reviewed_before_merge() {
    // Git has nothing to merge after the commit.
    commit_by_hand_at_the_merge_step(MergeMain::UpToDate);
}

#[test]
fn a_commit_by_hand_at_the_merge_step_is_not_hidden_under_a_merge_of_main() {
    // Main would merge cleanly onto the commit, as m1: no merge runs on it.
    commit_by_hand_at_the_merge_step(MergeMain::Merged(sha("m1")));
}

/// A PR conflicting at the merge step parks once its repair leaves markers;
/// someone commits x9 in the worktree, not a merge of main, and unparks.
/// `merge` is what merging main would then give. x9 is checked, pushed and
/// reviewed twice before merge.
fn commit_by_hand_at_the_merge_step(merge: MergeMain) {
    let world = World::publish_first();
    world.git.set_repair(FakeRepair::Markers);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");

    world.git.set_merge_main(merge);
    world.git.set_head(sha("x9"));
    let by = serde_json::json!({ "by": "lane" });
    world.store.append_event(ticket, "unparked", &by).unwrap();
    world.run(ticket);
    let record = world.record(ticket);
    assert_eq!(
        record[record.len() - 3..],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert!(!record.contains(&"wait_ci.merged_main".to_string()));

    let green = FakeCodeHost::snapshot(&sha("x9"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    // Both reviews ran again on x9 before the merge approved it.
    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|seen| **seen == kind).count();
    assert_eq!(count(JobKind::Review), 2);
    assert_eq!(count(JobKind::Behaviour), 2);
    let record = world.record(ticket);
    let moved = record.iter().position(|name| name == "worktree.moved");
    let merged = record.iter().position(|name| name == "merge.done");
    let reviews = record
        .iter()
        .enumerate()
        .filter(|(at, name)| *name == "review.done" && Some(*at) > moved && Some(*at) < merged);
    assert_eq!(reviews.count(), 2);
    assert_eq!(
        world.code_host.statuses(),
        [(sha("x9"), ReviewStatus::Approved)]
    );
}

/// The fake runner, except that the first time a `kind` job's result is
/// read, lane-b takes the ticket: the job has ended and lane-a has not yet
/// written what it led to, so that write fails as a crash there would.
pub(super) struct LoseClaimOnResult<'a> {
    pub(super) world: &'a World,
    pub(super) ticket: TicketId,
    pub(super) kind: JobKind,
    pub(super) fired: Cell<bool>,
}

impl JobRunner for LoseClaimOnResult<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.world.jobs.start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.world.jobs.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.world.jobs.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.world.jobs.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let started = self.world.jobs.started();
        let index: usize = job.0.strip_prefix("job-").unwrap().parse().unwrap();
        if started[index - 1].kind == self.kind && !self.fired.replace(true) {
            self.world.clock.advance(LEASE);
            let store = &self.world.store;
            store.claim(self.ticket, "lane-b", LEASE).unwrap();
        }
        self.world.jobs.result(job)
    }
}

/// Claude Code's words for a context that filled up.
const FULL: &str = "Autocompact is thrashing: the context refilled to the limit within 3 turns \
                    of the previous compact, 3 times in a row.";

/// The reading limits a retried job carries (t-1525): the heading, the line
/// cap, one file per call, the output cap, and writing before reading on.
const LIMITS: [&str; 5] = [
    "## Read in smaller parts",
    "Read at most 200 lines per call.",
    "One file per call",
    "Cap what every search, command and test prints at 6000 bytes",
    "Write each part's code and tests to files before you read for the next part.",
];

/// Which of the `kind` jobs so far carried the reading limits: every one of
/// them, in its brief and in what a compaction puts back, or none in either.
pub(super) fn limited(world: &World, kind: JobKind) -> Vec<bool> {
    let carried = |job: &JobSpec| {
        let restore = job.lane.restore.as_deref().unwrap_or_default();
        let held = LIMITS.map(|limit| [job.brief.contains(limit), restore.contains(limit)]);
        let all = held == [[true; 2]; 5];
        assert!(all || held == [[false; 2]; 5], "{held:?}");
        all
    };
    jobs_of(world, kind).iter().map(carried).collect()
}

/// The retry rules on `ticket` so far.
fn rules(world: &World, ticket: TicketId) -> Vec<String> {
    let retries = retries(world, ticket);
    let rules = retries.iter().map(|retry| retry["rule"].as_str().unwrap());
    rules.map(str::to_string).collect()
}

#[test]
fn a_build_that_fills_its_context_twice_parks_and_an_unpark_grants_one_more_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    fail_with(&world, JobKind::Build, FULL);
    fail_with(&world, JobKind::Build, FULL);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("was retried once"), "{}", report.seen);
    assert!(report.seen.contains("filled it again"), "{}", report.seen);
    // The text is empty, so the park names the log that holds the cause.
    let [log] = &report.logs[..] else {
        panic!("one log: {:?}", report.logs);
    };
    assert!(std::fs::read_to_string(log).unwrap().contains(FULL));
    assert_eq!(limited(&world, JobKind::Build), [false, true]);
    // The retry is a new session.
    let retry = jobs_of(&world, JobKind::Build).remove(1);
    assert_eq!(retry.lane.resume, None);
    assert_eq!(rules(&world, ticket), ["context_full"]);

    unpark(&world, ticket);
    fail_with(&world, JobKind::Build, FULL);
    assert_eq!(world.run(ticket), done());

    assert_eq!(limited(&world, JobKind::Build), [false, true, false, true]);
    assert_eq!(rules(&world, ticket), ["context_full", "context_full"]);
}

/// A `fresh` node's retry keeps the limits over a compaction too, and its
/// session still ends with it: it is not recorded as the lane's.
#[test]
fn the_retry_of_a_fresh_node_s_full_context_keeps_the_limits_over_a_compaction() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    fail_with(&world, JobKind::Build, FULL);
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"build\"\n",
            "brief = \"build\"\nsession = \"fresh\"\n",
        );
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };

    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);

    assert_eq!(limited(&world, JobKind::Build), [false, true]);
    assert_eq!(rules(&world, ticket), ["context_full"]);
    let events = world.store.events(ticket).unwrap();
    let picked: Vec<_> = events
        .iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| (&event.payload["session"], &event.payload["why"]))
        .take(2)
        .collect();
    assert_eq!(picked[0].0, "fresh");
    assert_eq!(picked[1], (&"fresh".into(), &"context".into()));
    // The lane's session is still the questions job's, the first of all.
    let lane = world.store.lane_session(ticket).unwrap().unwrap();
    assert_eq!(world.job_kinds()[0], JobKind::Questions);
    assert_eq!(lane.job.as_deref(), Some("job-1"));
}

#[test]
fn the_retry_of_a_full_context_gets_no_other_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    fail_with(&world, JobKind::Build, FULL);
    // A refused prompt alone would be retried.
    refused(&world, JobKind::Build);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert!(report.seen.contains("failed too"), "{}", report.seen);
    assert_eq!(count(&world, JobKind::Build), 2);
    assert_eq!(rules(&world, ticket), ["context_full"]);
}

#[test]
fn a_merge_repair_that_fills_its_context_is_retried_once_then_parks_saying_so() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    fail_with(&world, JobKind::Fix, FULL);
    fail_with(&world, JobKind::Fix, FULL);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(report.seen.contains("filled it again"), "{}", report.seen);
    let [log] = &report.logs[..] else {
        panic!("one log: {:?}", report.logs);
    };
    assert!(std::fs::read_to_string(log).unwrap().contains(FULL));
    assert_eq!(limited(&world, JobKind::Fix), [false, true]);
}
