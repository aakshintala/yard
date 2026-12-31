//! A group's members run side by side (pipeline.md section 1, "Groups"):
//! what is running at once, and what a member's end, park, stop or restart
//! does to the others.

use super::group::{GROUPED, at, finds, grouped_world, world_of};
use super::*;
use std::time::Instant;
use yard::conductor::ParkReport;
use yard::service::gate::{BuildSlots, Gated, Need, Starts};

/// The members' jobs, in `members` order.
const MEMBERS: [JobKind; 3] = [JobKind::Check, JobKind::Review, JobKind::Behaviour];

/// The world's runner, where `look` says at each look at a running job, with
/// its kind, whether it has ended; an error is the pass dying there.
/// `start` may refuse a job before it starts.
struct Watched<'a> {
    inner: &'a FakeJobRunner,
    look: &'a dyn Fn(JobKind) -> Result<bool, PortError>,
    start: &'a dyn Fn(JobKind) -> Result<(), PortError>,
}

impl JobRunner for Watched<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.inner.pick(spec)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        (self.start)(spec.kind)?;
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
        let number: usize = job.0.strip_prefix("job-").unwrap().parse().unwrap();
        match (self.look)(self.inner.started()[number - 1].kind)? {
            true => self.inner.wait_for(job, timeout),
            false => Ok(None),
        }
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

/// One pass of `ticket` that asks `look` whether each running job has ended.
fn watched(
    world: &World,
    ticket: TicketId,
    look: &dyn Fn(JobKind) -> Result<bool, PortError>,
) -> Result<Report, ConductorError> {
    started_and_watched(world, ticket, &|_| Ok(()), look)
}

fn started_and_watched(
    world: &World,
    ticket: TicketId,
    start: &dyn Fn(JobKind) -> Result<(), PortError>,
    look: &dyn Fn(JobKind) -> Result<bool, PortError>,
) -> Result<Report, ConductorError> {
    let jobs = Watched {
        inner: &world.jobs,
        look,
        start,
    };
    world.conductor_over("lane-a", &jobs).run(ticket)
}

/// The kinds of the ticket's jobs that have not ended.
fn unfinished(world: &World, ticket: TicketId) -> Vec<JobKind> {
    let rows = world.store.unfinished_jobs(ticket).unwrap();
    rows.into_iter().map(|row| row.kind).collect()
}

/// What the ticket shows as running.
fn shown(world: &World, ticket: TicketId) -> Option<String> {
    let rows = world.store.events(ticket).unwrap();
    let events: Vec<Event> = rows
        .iter()
        .map(|row| Event::from_row(row).unwrap())
        .collect();
    let facts = yard::conductor::Facts::fold(&events);
    let shape = yard::conductor::Shape {
        pipeline: world.pipelines.loaded.get("grouped").unwrap(),
        ..yard::conductor::Shape::from(&world.store.ticket(ticket).unwrap())
    };
    let running = world.store.started_jobs(ticket).unwrap();
    yard::conductor::members_at(shape, &facts, Step::Check, &running)
        .or_else(|| yard::conductor::members_at(shape, &facts, Step::Review, &running))
}

fn parked(outcome: Outcome) -> ParkReport {
    match outcome {
        Outcome::Park(report) => report,
        other => panic!("not parked: {other:?}"),
    }
}

fn counts(world: &World) -> [usize; 3] {
    MEMBERS.map(|kind| count(world, kind))
}

#[test]
fn all_members_run_at_once_on_the_builds_commit_and_the_ticket_goes_on_when_all_ended() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let together = Cell::new(false);
    let names = Mutex::new(Vec::new());
    // Once all three run they end one at a time, the check first.
    let look = |kind| {
        if !MEMBERS.contains(&kind) {
            return Ok(true);
        }
        let running = unfinished(&world, ticket);
        together.set(together.get() || running.len() == 3);
        let next = MEMBERS.iter().find(|member| running.contains(member));
        if !together.get() || next != Some(&kind) {
            return Ok(false);
        }
        names.lock().unwrap().push(shown(&world, ticket).unwrap());
        assert!(!world.record(ticket).contains(&"push.done".to_string()));
        Ok(true)
    };

    let report = watched(&world, ticket, &look).unwrap();

    assert_eq!(report, done());
    assert!(together.get());
    assert_eq!(counts(&world), [1, 1, 1]);
    let head = world.git.pushed()[0].clone();
    for kind in [JobKind::Review, JobKind::Behaviour] {
        assert_eq!(jobs_of(&world, kind)[0].head, Some(head.clone()));
    }
    assert_eq!(checked(&world, ticket), [head.0]);
    // One text for the ticket; a member that ended drops out of it.
    assert_eq!(
        *names.lock().unwrap(),
        [
            "check, code review, behaviour review",
            "code review, behaviour review",
            "behaviour review"
        ]
    );
}

#[test]
fn a_member_whose_job_cannot_start_yet_does_not_hold_back_the_others() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The check has no host while a review is still to end.
    let start = |kind| match kind {
        JobKind::Check if !(world.record(ticket).iter()).any(|name| name == "review.done") => {
            Err(PortError::HostDown {
                host: "mac".to_string(),
            })
        }
        _ => Ok(()),
    };

    let report = started_and_watched(&world, ticket, &start, &|_| Ok(true)).unwrap();

    assert_eq!(report, done());
    assert_eq!(counts(&world), [1, 1, 1]);
    let record = world.record(ticket);
    assert!(at(&record, "review.done") < at(&record, "check.done"));
}

/// The production gate, with its one build slot held: the check's start has
/// to come back at once, not queue for the slot in front of the reviews.
#[test]
fn a_member_queued_for_a_build_slot_does_not_hold_back_the_others() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let slots = BuildSlots::new(1);
    slots
        .take("other", Duration::ZERO, &Need::default())
        .unwrap();
    let starts = Starts::default();
    let started = Mutex::new(Vec::new());
    let start = |kind| {
        if MEMBERS.contains(&kind) {
            started.lock().unwrap().push(kind);
        }
        Ok(())
    };
    let (both, seen) = std::sync::mpsc::channel();
    let began = Instant::now();
    // The reviews run until the check has started, and no longer than this.
    let look = |kind| {
        let started = started.lock().unwrap();
        if matches!(kind, JobKind::Review | JobKind::Behaviour) && started.len() == 2 {
            both.send(()).ok();
        }
        Ok(!matches!(kind, JobKind::Review | JobKind::Behaviour)
            || started.contains(&JobKind::Check)
            || began.elapsed() > Duration::from_secs(90))
    };
    let jobs = Watched {
        inner: &world.jobs,
        look: &look,
        start: &start,
    };
    let gated = Gated {
        jobs: &jobs,
        slots: &slots,
        review_slots: None,
        starts: &starts,
        apply_caps: &|| Ok(()),
        clear: &|| {},
        need: &|_| Need::default(),
        store: &world.store,
        holder: "lane-a",
        lease: LEASE,
        // Far past the test's own bound: a start that queues is seen.
        queue: Duration::from_secs(600),
        retry: Duration::from_secs(5),
        spend_factor: yard::config::Limits::DEFAULT.spend_factor,
        host_check: None,
        paused: &|| None,
        remote: None,
    };

    let (report, in_time) = std::thread::scope(|scope| {
        // Frees the slot once both reviews run, or at the bound.
        let (started, slots) = (&started, &slots);
        let release = scope.spawn(move || {
            let in_time = seen.recv_timeout(Duration::from_secs(30)).is_ok();
            let first = started.lock().unwrap().clone();
            slots.free_key("other");
            (in_time, first)
        });
        let report = world.conductor_over("lane-a", &gated).run(ticket).unwrap();
        (report, release.join().unwrap())
    });

    assert_eq!(report, done());
    let (in_time, before_release) = in_time;
    assert!(in_time, "the reviews did not start while the slot was held");
    assert_eq!(before_release, [JobKind::Review, JobKind::Behaviour]);
    assert_eq!(*started.lock().unwrap(), MEMBERS_CHECK_LAST);
}

const MEMBERS_CHECK_LAST: [JobKind; 3] = [JobKind::Review, JobKind::Behaviour, JobKind::Check];

#[test]
fn two_reviews_of_one_kind_run_at_once_each_with_its_own_job() {
    let world = world_of(&GROUPED.replace(r#"kind = "behaviour""#, r#"kind = "code""#));
    let ticket = world.ticket(TicketKind::Task, &[]);
    finds(&world, JobKind::Review, "The widget drops its fourth item.");
    finds(&world, JobKind::Review, "The widget shows no count.");
    let together = Cell::new(false);
    let began = Instant::now();
    let look = |kind| {
        let running = unfinished(&world, ticket);
        let reviews = running.iter().filter(|kind| **kind == JobKind::Review);
        together.set(together.get() || reviews.count() == 2);
        // Bounded, so that reviews run one at a time fail and do not hang.
        Ok(kind != JobKind::Review || together.get() || began.elapsed() > Duration::from_secs(30))
    };

    assert_eq!(watched(&world, ticket, &look).unwrap(), done());

    assert!(together.get());
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(times(&world, ticket, "review.done"), 2);
    assert_eq!(jobs_of(&world, JobKind::Fix)[0].findings.len(), 2);
}

#[test]
fn a_verify_runs_beside_a_full_review_and_leaves_its_findings_open() {
    let two = GROUPED
        .replace(r#""code_review", "behaviour_review"]"#, r#""code_review"]"#)
        .replace(
            "[pipeline.grouped.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\n",
            "",
        );
    let mut world = world_of(&two);
    let ticket = world.ticket(TicketKind::Task, &[]);
    finds(&world, JobKind::Review, "The widget drops its fourth item.");
    // The first pass ends after the fix, with the verify still to start.
    let start = |kind| match kind {
        JobKind::Verify => Err(PortError::HostDown {
            host: "mac".to_string(),
        }),
        _ => Ok(()),
    };
    started_and_watched(&world, ticket, &start, &|_| Ok(true)).unwrap();
    assert_eq!(count(&world, JobKind::Fix), 1);
    assert_eq!(count(&world, JobKind::Verify), 0);

    // The repo gains a review that has not read the change.
    world.pipelines.loaded = yard::conductor::pipeline_load::load(GROUPED).unwrap();
    finds(&world, JobKind::Behaviour, "The screen shows no count.");
    let together = Cell::new(false);
    let look = |kind| {
        let running = unfinished(&world, ticket);
        together.set(
            together.get()
                || (running.contains(&JobKind::Verify) && running.contains(&JobKind::Behaviour)),
        );
        // The review's finding is recorded before the verify ends.
        Ok(kind != JobKind::Verify || !running.contains(&JobKind::Behaviour))
    };

    assert_eq!(watched(&world, ticket, &look).unwrap(), done());

    assert!(together.get());
    let verified = &jobs_of(&world, JobKind::Verify)[0].findings;
    assert_eq!(verified.len(), 1);
    assert!(
        verified[0]
            .body
            .starts_with("The widget drops its fourth item.")
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert_eq!(fixes[1].findings.len(), 1);
    assert_eq!(fixes[1].findings[0].body, "The screen shows no count.");
}

#[test]
fn a_reviews_stray_files_are_discarded_only_once_the_other_review_has_ended() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let looked = Cell::new(false);
    let look = |kind| {
        let running = unfinished(&world, ticket);
        Ok(match kind {
            JobKind::Review if running.contains(&JobKind::Behaviour) => {
                world
                    .git
                    .set_strays(&["notes/code.txt", "notes/screen.txt"]);
                true
            }
            JobKind::Review => false,
            JobKind::Behaviour if running.contains(&JobKind::Review) => false,
            JobKind::Behaviour => {
                // The code review has ended; this one's files still stand.
                assert_eq!(world.git.discards(), []);
                assert!(world.record(ticket).contains(&"review.done".to_string()));
                looked.set(true);
                true
            }
            _ => true,
        })
    };

    assert_eq!(watched(&world, ticket, &look).unwrap(), done());

    assert!(looked.get());
    let discards = world.git.discards();
    assert_eq!(discards.len(), 1);
    assert_eq!(discards[0].0, world.git.pushed()[0]);
    assert_eq!(discards[0].1, ["notes/code.txt", "notes/screen.txt"]);
    assert_eq!(times(&world, ticket, "worktree.reset"), 1);
}

#[test]
fn a_parked_member_parks_after_the_others_ended_and_its_unpark_reruns_only_it() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    (world.jobs).script(JobKind::Check, JobState::Failed, JobOutput::None);

    let report = parked(world.run(ticket).outcome);

    assert_eq!(
        (report.step, report.reason),
        (Step::Check, ParkReason::JobFailed)
    );
    let record = world.record(ticket);
    assert_eq!(times(&world, ticket, "review.done"), 2);
    assert!(at(&record, "member.parked") < at(&record, "parked"));
    assert_eq!(record.last().unwrap(), "parked");
    assert_eq!(times(&world, ticket, "parked"), 1);

    unpark(&world, ticket);
    assert_eq!(world.run(ticket), done());
    assert_eq!(counts(&world), [2, 1, 1]);
}

#[test]
fn a_parked_member_is_not_run_again_while_a_later_one_waits_to_start() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    (world.jobs).script(JobKind::Check, JobState::Failed, JobOutput::None);
    let down = Cell::new(true);
    let start = |kind| match kind {
        JobKind::Review if down.get() => Err(PortError::HostDown {
            host: "mac".to_string(),
        }),
        _ => Ok(()),
    };

    let report = started_and_watched(&world, ticket, &start, &|_| Ok(true)).unwrap();
    assert!(matches!(report.outcome, Outcome::Wait { .. }), "{report:?}");
    assert_eq!(counts(&world), [1, 0, 1]);

    down.set(false);
    let report = started_and_watched(&world, ticket, &start, &|_| Ok(true)).unwrap();

    assert_eq!(parked(report.outcome).reason, ParkReason::JobFailed);
    assert_eq!(counts(&world), [1, 1, 1]);
}

#[test]
fn two_parked_members_give_one_park_the_spec_gap_first_naming_both() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    (world.jobs).script(JobKind::Check, JobState::Failed, JobOutput::None);
    let output = JobOutput::Review {
        findings: vec![("The ticket names no limit.".to_string(), Cause::SpecGap)],
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    (world.jobs).script(JobKind::Behaviour, JobState::Succeeded, output);
    finds(&world, JobKind::Review, "The widget drops its fourth item.");

    let report = parked(world.run(ticket).outcome);

    assert_eq!(report.reason, ParkReason::SpecGap);
    let gap = report.seen.find("behaviour_review: spec_gap: ");
    let failed = report.seen.find("check: job_failed: ");
    assert!(gap.is_some() && gap < failed, "{}", report.seen);
    assert!(
        report.seen.contains("The ticket names no limit."),
        "{}",
        report.seen
    );
    assert_eq!(times(&world, ticket, "parked"), 1);
    // A pass without an unpark gives the same park and starts no job: no
    // member again, and no fix beside a park.
    assert_eq!(parked(world.run(ticket).outcome), report);
    assert_eq!(counts(&world), [1, 1, 1]);
    assert_eq!(count(&world, JobKind::Fix), 0);
}

#[test]
fn a_restart_with_members_running_takes_each_up_and_starts_none_twice() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let look = |kind| match MEMBERS.contains(&kind) {
        true if unfinished(&world, ticket).len() == 3 => Err(died()),
        true => Ok(false),
        false => Ok(true),
    };
    assert!(watched(&world, ticket, &look).is_err());
    assert_eq!(unfinished(&world, ticket).len(), 3);
    assert_eq!(counts(&world), [1, 1, 1]);

    restart_yardd(&world);
    let together = Cell::new(false);
    let look = |_| {
        together.set(together.get() || unfinished(&world, ticket).len() == 3);
        Ok(true)
    };
    assert_eq!(watched(&world, ticket, &look).unwrap(), done());

    assert!(together.get());
    assert_eq!(counts(&world), [1, 1, 1]);
    assert_eq!(times(&world, ticket, "review.done"), 2);
}

#[test]
fn a_stop_stops_every_running_member_and_parks_the_ticket_once() {
    let world = grouped_world();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let stopped = Cell::new(false);
    let killed = AtomicUsize::new(0);
    let look = |kind| {
        if !MEMBERS.contains(&kind) {
            return Ok(true);
        }
        if !stopped.get() && unfinished(&world, ticket).len() == 3 {
            world.git.set_strays(&["notes/code.txt"]);
            yard::cli::stop_jobs(
                &world.store,
                ticket,
                &Some("admin".to_string()),
                "testing",
                Default::default(),
                None,
                &|_| {
                    killed.fetch_add(1, Ordering::Relaxed);
                    Ok(yard::cli::JobStop::Stopped)
                },
            )
            .unwrap();
            stopped.set(true);
        }
        Ok(stopped.get())
    };
    for kind in MEMBERS {
        world.jobs.script(kind, JobState::Failed, JobOutput::None);
    }

    let report = parked(watched(&world, ticket, &look).unwrap().outcome);

    assert_eq!(report.reason, ParkReason::Stopped);
    assert_eq!(killed.load(Ordering::Relaxed), 3);
    assert_eq!(unfinished(&world, ticket), []);
    assert_eq!(counts(&world), [1, 1, 1]);
    assert_eq!(times(&world, ticket, "parked"), 1);
    // The worktree is put back once the last of the reviews is stopped.
    assert_eq!(world.git.discards().len(), 1);

    unpark(&world, ticket);
    assert_eq!(world.run(ticket), done());
    assert_eq!(counts(&world), [2, 2, 2]);
}
