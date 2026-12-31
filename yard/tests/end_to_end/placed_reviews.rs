//! A role places a ticket at a review it already passed (pipeline.md, "How
//! the position is derived"): the review runs again, in full, on the head,
//! and the ticket merges only once it has ended (t-1773).

use super::*;

/// The text of each placing decision.
const WHY: &str = "t1773 read the retry path again";

fn hold(world: &World, ticket: TicketId, set: bool) {
    let why = set.then_some("measure first");
    world
        .store
        .set_merge_hold(ticket, set, "flywheel", why)
        .unwrap();
}

/// A ticket with every review approved and CI green, stopped at its merge by
/// a hold that is then cleared: its next pass would merge it.
pub(super) fn ready_to_merge(world: &World, conductor: &Conductor<'_>) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    hold(world, ticket, true);
    let outcome = drive_with(world, conductor, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MergeHeld(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    hold(world, ticket, false);
    ticket
}

/// The record from the ticket's first placement on.
fn since_placed(world: &World, ticket: TicketId) -> Vec<String> {
    let mut record = world.record(ticket);
    let placed = record.iter().position(|name| name == "ticket.placed");
    record.split_off(placed.expect("no ticket.placed"))
}

/// No merge came before the `reviews` reviews after the placement ended.
#[track_caller]
fn merged_after_reviews(world: &World, ticket: TicketId, reviews: usize) {
    let record = since_placed(world, ticket);
    let merged = record.iter().position(|name| name == "merge.done");
    let merged = merged.unwrap_or_else(|| panic!("no merge in {record:?}"));
    let read = |names: &[String]| names.iter().filter(|n| *n == "review.done").count();
    assert_eq!(read(&record[..merged]), reviews, "{record:?}");
    assert_eq!(read(&record), reviews, "{record:?}");
    assert_eq!(world.code_host.squashes().len(), 1);
}

/// The jobs started from the `from`th on.
fn jobs_from(world: &World, from: usize) -> Vec<JobSpec> {
    world.jobs.started().split_off(from)
}

fn kinds(jobs: &[JobSpec]) -> Vec<JobKind> {
    jobs.iter().map(|job| job.kind).collect()
}

#[test]
fn a_ticket_placed_at_its_code_review_runs_both_reviews_again_before_the_merge() {
    let world = World::new();
    let ticket = ready_to_merge(&world, &world.conductor("lane-a"));
    let started = world.jobs.started().len();
    place_at(&world, ticket, "code_review", WHY);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let jobs = jobs_from(&world, started);
    assert_eq!(kinds(&jobs), [JobKind::Review, JobKind::Behaviour]);
    let head = CommitSha(pushed_head(&world, ticket));
    for job in &jobs {
        assert_eq!(job.head.as_ref(), Some(&head));
        assert!(job.findings.is_empty());
        assert!(job.brief.contains(WHY), "{}", job.brief);
        assert!(job.brief.contains("D-1-1"), "{}", job.brief);
    }
    merged_after_reviews(&world, ticket, 2);
}

#[test]
fn a_ticket_placed_at_its_behaviour_review_runs_only_that_one_again() {
    let world = World::new();
    let ticket = ready_to_merge(&world, &world.conductor("lane-a"));
    let started = world.jobs.started().len();
    place_at(&world, ticket, "behaviour_review", WHY);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let jobs = jobs_from(&world, started);
    assert_eq!(kinds(&jobs), [JobKind::Behaviour]);
    assert!(jobs[0].brief.contains(WHY), "{}", jobs[0].brief);
    merged_after_reviews(&world, ticket, 1);
}

/// The new review's finding is fixed and verified, and neither the fix's
/// head nor the verify makes the placement run its review a second time.
#[test]
fn a_finding_of_a_placed_review_is_fixed_and_verified_before_the_merge() {
    let world = World::new();
    let ticket = ready_to_merge(&world, &world.conductor("lane-a"));
    let started = world.jobs.started().len();
    one_finding(&world);
    place_at(&world, ticket, "code_review", WHY);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let kinds = kinds(&jobs_from(&world, started));
    let count = |kind| kinds.iter().filter(|k| **k == kind).count();
    assert_eq!(kinds[0], JobKind::Review);
    assert_eq!(count(JobKind::Review), 1, "{kinds:?}");
    assert_eq!(count(JobKind::Behaviour), 1, "{kinds:?}");
    assert_eq!(count(JobKind::Fix), 1, "{kinds:?}");
    assert_eq!(count(JobKind::Verify), 1, "{kinds:?}");
    let record = since_placed(&world, ticket);
    let at = |name: &str| record.iter().position(|event| event == name).unwrap();
    assert!(at("review.done") < at("fix.done"));
    assert!(at("fix.done") < at("verify.done"));
    assert!(at("verify.done") < at("merge.done"));
}

/// The evidence's case: the ticket is placed under a merge hold. The review
/// runs while the hold is on, and once it is cleared the ticket merges with
/// no further review.
#[test]
fn a_ticket_placed_under_a_merge_hold_is_reviewed_while_held() {
    let world = World::new();
    let ticket = ready_to_merge(&world, &world.conductor("lane-a"));
    hold(&world, ticket, true);
    let started = world.jobs.started().len();
    place_at(&world, ticket, "code_review", WHY);

    let outcome = drive(&world, ticket);

    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MergeHeld(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    let both = [JobKind::Review, JobKind::Behaviour];
    assert_eq!(kinds(&jobs_from(&world, started)), both);
    hold(&world, ticket, false);
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(kinds(&jobs_from(&world, started)), both);
    merged_after_reviews(&world, ticket, 2);
}

/// The placement lands while the merge pass runs its merge check, after the
/// pass read the record: the call is not made until the reviews ran.
#[test]
fn a_placement_during_the_merge_pass_stops_that_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.code_host.queue_base_heads(&["b1", "b1", "b1", "b1"]);
    // The first check job is the ticket's own; the second is the merge check.
    let checks = Cell::new(0);
    let squashes = Cell::new(usize::MAX);
    let started = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                squashes.set(world.code_host.squashes().len());
                place_at(&world, ticket, "code_review", WHY);
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = world.conductor_over("lane-a", &jobs);
    let repo = conductor.repo_mut();
    repo.merge_check = Some("scripts/merge-check.sh".to_string());
    repo.migrations = None;
    repo.generated = Vec::new();

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    assert_eq!(squashes.get(), 0);
    merged_after_reviews(&world, ticket, 2);
}

/// A placement while the merge call runs is refused and writes nothing. The
/// call here ends without a merge, so the ticket can then be placed.
#[test]
fn a_placement_during_the_merge_call_is_refused() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let refusal = std::cell::RefCell::new(String::new());
    let place = || {
        let placed = world
            .store
            .place_ticket(ticket, "code_review", "flywheel", "D-1-1", |_| Ok(()));
        refusal.replace(placed.unwrap_err().to_string());
    };
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &place,
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        code_host: &github,
        ..world.conductor("lane-a")
    };

    let outcome = drive_with(&world, &conductor, ticket);

    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MergeRefused(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    let refusal = refusal.into_inner();
    assert!(refusal.contains("merge call is under way"), "{refusal}");
    assert!(!world.record(ticket).contains(&"ticket.placed".to_string()));

    place_at(&world, ticket, "code_review", WHY);
    assert_eq!(drive(&world, ticket), Outcome::Done);
    merged_after_reviews(&world, ticket, 2);
}

/// D-1773-1: on a due, unapproved head whose second review has run, a
/// placement there runs that review again and no other; one at an earlier
/// review leaves the second review read.
#[test]
fn a_ticket_placed_at_a_second_review_that_ran_runs_it_again() {
    for (node, expected) in [
        ("second_review", vec![JobKind::Review]),
        ("code_review", vec![JobKind::Review, JobKind::Behaviour]),
    ] {
        let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
        world
            .git
            .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
        // A merge GitHub refuses once leaves the ticket at its merge with the
        // second review read: a hold would stop it before that review is due.
        let github = Limited {
            inner: &world.code_host,
            on_open: Cell::new(false),
            on_read: Cell::new(false),
            after_read: &|| {},
            before_open: &|| {},
            before_merge: &|| {},
            refusals: Cell::new(1),
            runs_down: Cell::new(false),
        };
        let conductor = Conductor {
            code_host: &github,
            ..second_review_conductor(&world)
        };
        let ticket = world.ticket(TicketKind::Task, &[]);
        let outcome = drive_with(&world, &conductor, ticket);
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    on: Wait::MergeRefused(_),
                    ..
                }
            ),
            "{outcome:?}"
        );
        let reviewed = |from: usize| -> Vec<serde_json::Value> {
            let events = world.store.events(ticket).unwrap();
            (events.iter().skip(from))
                .filter(|event| event.name == "review.done")
                .map(|event| event.payload["node"].clone())
                .collect()
        };
        assert!(reviewed(0).contains(&serde_json::json!("second_review")));
        let started = world.jobs.started().len();
        let events = world.store.events(ticket).unwrap().len();
        place_at(&world, ticket, node, WHY);

        let outcome = drive_with(&world, &second_review_conductor(&world), ticket);

        assert_eq!(outcome, Outcome::Done, "{node}");
        let jobs = jobs_from(&world, started);
        assert_eq!(kinds(&jobs), expected, "{node}");
        assert!(jobs[0].brief.contains(WHY), "{}", jobs[0].brief);
        let second = reviewed(events).contains(&serde_json::json!("second_review"));
        assert_eq!(second, node == "second_review");
        merged_after_reviews(&world, ticket, expected.len());
    }
}

/// A review job begun before the placement read the head without the
/// decision: it is discarded, and a new one runs.
#[test]
fn a_review_that_started_before_the_placement_does_not_answer_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let placed = Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Review && !placed.replace(true) {
            place_at(&world, ticket, "code_review", WHY);
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };

    let outcome = drive_with(&world, &world.conductor_over("lane-a", &jobs), ticket);

    assert_eq!(outcome, Outcome::Done);
    let reviews = jobs_of(&world, JobKind::Review);
    assert_eq!(reviews.len(), 2, "{:?}", world.record(ticket));
    assert!(!reviews[0].brief.contains(WHY));
    assert!(reviews[1].brief.contains(WHY));
    assert_eq!(count(&world, JobKind::Behaviour), 1);
}

/// A review run again because of a placement, finding nothing on the same
/// head, closes no finding that was open: the finding still goes to a fix and
/// its verify before the merge.
#[test]
fn a_finding_open_at_a_placement_is_not_closed_by_the_new_review() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let outcome = drive(&world, ticket);
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let open = world.store.open_findings(ticket).unwrap();
    assert_eq!(open.len(), 1);
    let started = world.jobs.started().len();
    place_at(&world, ticket, "code_review", WHY);
    world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let kinds = kinds(&jobs_from(&world, started));
    assert_eq!(kinds[0], JobKind::Review, "{kinds:?}");
    assert!(kinds.contains(&JobKind::Fix), "{kinds:?}");
    assert!(kinds.contains(&JobKind::Verify), "{kinds:?}");
    let record = since_placed(&world, ticket);
    let at = |name: &str| record.iter().position(|event| event == name).unwrap();
    assert!(at("fix.done") < at("merge.done"), "{record:?}");
    assert!(at("verify.done") < at("merge.done"), "{record:?}");
}

/// Runs `hook` when the conductor asks whether it can run a job of a kind:
/// after it wrote the job's order and before it reserves the job.
struct BeforeReserve<'a> {
    inner: &'a FakeJobRunner,
    hook: &'a dyn Fn(JobKind),
}

impl JobRunner for BeforeReserve<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.inner.pick(spec)
    }
    fn check_command(&self) -> Option<Vec<String>> {
        self.inner.check_command()
    }
    fn reads_result(&self, kind: JobKind) -> bool {
        (self.hook)(kind);
        self.inner.reads_result(kind)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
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
}

#[test]
fn placement_at_build_before_diagnose_reservation_starts_no_diagnose() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    let placed = Cell::new(false);
    let hook = |kind| {
        if kind == JobKind::Diagnose && !placed.replace(true) {
            place_at(&world, ticket, "build", WHY);
        }
    };
    let jobs = BeforeReserve {
        inner: &world.jobs,
        hook: &hook,
    };
    let _ = drive_with(&world, &world.conductor_over("lane-a", &jobs), ticket);
    assert!(placed.get());
    let kinds = world.job_kinds();
    assert!(!kinds.contains(&JobKind::Diagnose), "{kinds:?}");
    assert!(kinds.contains(&JobKind::Build), "{kinds:?}");
}

/// A changed position must beat a review or check that has not yet been recorded.
#[test]
fn placement_at_build_before_review_or_check_reservation_runs_build_first() {
    for old_kind in [JobKind::Review, JobKind::Check] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let at = Cell::new(None);
        let hook = |kind| {
            if kind == old_kind && at.get().is_none() {
                at.set(Some(world.jobs.started().len()));
                place_at(&world, ticket, "build", WHY);
            }
        };
        let jobs = BeforeReserve {
            inner: &world.jobs,
            hook: &hook,
        };
        let outcome = drive_with(&world, &world.conductor_over("lane-a", &jobs), ticket);
        assert_eq!(outcome, Outcome::Done, "{old_kind:?}");
        let started = world.jobs.started();
        let after = &started[at.get().expect("old step not reached")..];
        assert_eq!(
            after.first().map(|job| job.kind),
            Some(JobKind::Build),
            "{old_kind:?}"
        );
    }
}

/// The placement lands after the review's order was written and before its job
/// exists: that order is not sent, and the one that is carries the decision.
#[test]
fn a_placement_before_the_review_job_is_reserved_is_carried_by_its_order() {
    for (node, at_kind) in [
        ("code_review", JobKind::Review),
        ("behaviour_review", JobKind::Behaviour),
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let placed = Cell::new(false);
        let hook = |kind| {
            if kind == at_kind && !placed.replace(true) {
                place_at(&world, ticket, node, WHY);
            }
        };
        let jobs = BeforeReserve {
            inner: &world.jobs,
            hook: &hook,
        };

        let outcome = drive_with(&world, &world.conductor_over("lane-a", &jobs), ticket);

        assert_eq!(outcome, Outcome::Done, "{node}");
        let reviews = jobs_of(&world, at_kind);
        assert_eq!(reviews.len(), 1, "{node}: {:?}", world.record(ticket));
        assert!(reviews[0].brief.contains(WHY), "{}", reviews[0].brief);
    }
}
