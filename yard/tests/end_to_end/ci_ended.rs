//! `ticket:<id>:ci_ended`: a role told when CI ends on a ticket's head
//! (`docs/design/roles.md`, section 2a).
//!
//! Holds: what the commitment fires with, and when an add of it is refused.
//!
//! Edit it for: a case of `ci_ended`.

use super::*;
use ci_wait::{draft_conductor, late_passed};
use yard::conductor::{check_ci_ended_add, end_unwaited_ci};
use yard::ports::github::{Check, PrSnapshot};
use yard::store::{Hold, PostFilter, PostKind, StoreError};

const ROLE: &str = "switchyard";

/// `yard commitment add --when ticket:<id>:ci_ended`, checked as yardd does.
fn add(world: &World, conductor: &Conductor<'_>, ticket: TicketId) -> Result<(), StoreError> {
    let trigger = format!("ticket:{ticket}:ci_ended");
    check_ci_ended_add::<StoreError>(&world.store, &conductor.config, &trigger, |repo, pr| {
        Ok(Some(world.code_host.fetch_pr(repo, pr).unwrap()))
    })?;
    world
        .store
        .add_commitment(ROLE, &trigger, "Look at its CI", 20)?;
    Ok(())
}

/// The dispatcher's look at the ticket.
fn look(world: &World, conductor: &Conductor<'_>, ticket: TicketId) {
    end_unwaited_ci(&world.store, &conductor.config, ticket, |repo, pr| {
        Some(world.code_host.fetch_pr(repo, pr).unwrap())
    })
    .unwrap();
}

/// The line of each `due` post to the role, oldest first.
fn told(world: &World) -> Vec<String> {
    let posts = world
        .store
        .read_posts(&PostFilter {
            addressee: ROLE,
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        })
        .unwrap();
    posts
        .iter()
        .map(|post| post.body.lines().last().unwrap().to_string())
        .collect()
}

fn assert_told(world: &World, set: &str, result: &str) {
    let told = told(world);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with(&format!("{set} on ")), "{told:?}");
    assert!(told[0].ends_with(result), "{told:?}");
}

fn refused(world: &World, conductor: &Conductor<'_>, ticket: TicketId, why: &str) {
    let error = add(world, conductor, ticket).unwrap_err().to_string();
    assert!(error.contains(why), "{error}");
}

/// A snapshot at `head` whose checks are `ci` and `late`, in these states.
fn two_checks(head: &str, ci: CheckState, late: CheckState) -> PrSnapshot {
    let mut snapshot = FakeCodeHost::snapshot(&sha(head), ci);
    let check = snapshot.checks[0].clone();
    snapshot.checks.push(Check {
        name: "late".to_string(),
        state: late,
        ..check
    });
    snapshot
}

/// A conductor whose repo requires `ci`; a repo that names no check has
/// nothing for `ci_ended` to wait for.
fn requiring_ci(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().required_checks = vec!["ci".to_string()];
    conductor
}

/// A ticket whose ready PR waits on its pending check.
fn waiting_on_ci(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    ticket
}

#[test]
fn an_add_before_the_first_push_is_told_once_that_the_required_checks_passed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    add(&world, &requiring_ci(&world), ticket).unwrap();
    assert!(told(&world).is_empty());

    let conductor = requiring_ci(&world);
    assert_eq!(conductor.run(ticket).unwrap(), done());
    look(&world, &conductor, ticket);
    assert_told(&world, "required checks", ": pass");
}

#[test]
fn a_failed_head_is_told_the_checks_that_failed_and_a_later_add_is_refused() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = requiring_ci(&world);
    world.code_host.open_with(CheckState::Pending);
    conductor.run(ticket).unwrap();
    add(&world, &conductor, ticket).unwrap();
    // Yard is waiting and the check is pending: nothing to tell.
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty());

    world
        .code_host
        .set_pr(PrNumber(1), failed_not_actions("c1"))
        .unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    look(&world, &conductor, ticket);
    assert_told(&world, "required checks", ": fail: ci");
    refused(&world, &conductor, ticket, "have ended already");
}

#[test]
fn a_failure_that_passes_on_yards_rerun_is_told_once_as_a_pass() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    add(&world, &requiring_ci(&world), ticket).unwrap();
    rerun_then(&world, ticket, 1, "c1", CheckState::Passed);
    assert!(told(&world).is_empty());

    assert_eq!(requiring_ci(&world).run(ticket).unwrap(), done());
    assert_told(&world, "required checks", ": pass");
}

#[test]
fn a_failure_main_has_too_is_told_as_a_pass_naming_it() {
    let world = World::new();
    let ticket = waiting_on_ci(&world);
    let conductor = requiring_ci(&world);
    add(&world, &conductor, ticket).unwrap();
    world.code_host.set_main_red("m-red", &["ci"]);
    let mut failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    failed.checks[0].name = "ci".to_string();
    world.code_host.set_pr(PrNumber(1), failed).unwrap();

    conductor.run(ticket).unwrap();
    assert_told(
        &world,
        "required checks",
        ": pass; also failing on main: ci",
    );
}

#[test]
fn a_draft_head_is_told_of_its_draft_checks() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    add(&world, &conductor, ticket).unwrap();

    conductor.run(ticket).unwrap();
    assert_told(&world, "draft checks", ": pass");
}

#[test]
fn a_draft_marked_ready_before_its_checks_end_is_told_of_the_required_ones() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.code_host.open_with(CheckState::Pending);
    conductor.run(ticket).unwrap();
    add(&world, &conductor, ticket).unwrap();

    world.code_host.mark_ready(REPO, PrNumber(1)).unwrap();
    world.code_host.set_pr(PrNumber(1), late_passed()).unwrap();
    conductor.run(ticket).unwrap();
    assert_told(&world, "required checks", ": pass");
}

#[test]
fn a_parked_ticket_follows_its_head_and_is_told_what_github_shows() {
    use yard::ports::github::fake::ReadyFailure;
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.code_host.fail_next_ready(ReadyFailure::Refused);
    assert!(matches!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Park(_)
    ));
    // Yard gave its verdict on the draft checks.
    refused(&world, &conductor, ticket, "have ended already");

    // Marked ready by hand, the head is judged by the required checks, which
    // have not ended; then it moves.
    world.code_host.mark_ready(REPO, PrNumber(1)).unwrap();
    let pending = two_checks("c1", CheckState::Passed, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    add(&world, &conductor, ticket).unwrap();
    look(&world, &conductor, ticket);
    let moved = two_checks("h2", CheckState::Pending, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), moved).unwrap();
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty());

    let ended = two_checks("h2", CheckState::Passed, CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), ended).unwrap();
    look(&world, &conductor, ticket);
    look(&world, &conductor, ticket);
    assert_told(
        &world,
        "required checks",
        ": fail: late; yard has not judged this head",
    );
    refused(&world, &conductor, ticket, "have ended already");
}

/// Hold the ticket, so yard is not waiting on its CI.
fn hold(world: &World, ticket: TicketId) {
    let until = Timestamp(world.store.now().0 + 86_400_000);
    world.store.release_claim(ticket, "lane-a").unwrap();
    world.store.hold(ticket, &Hold::Date { until }).unwrap();
}

#[test]
fn a_push_during_the_read_of_the_old_head_moves_the_wait_to_the_new_one() {
    let world = World::new();
    let ticket = waiting_on_ci(&world);
    let conductor = requiring_ci(&world);
    add(&world, &conductor, ticket).unwrap();
    hold(&world, ticket);

    end_unwaited_ci(&world.store, &conductor.config, ticket, |_, _| {
        world
            .store
            .append_event(ticket, "push.done", &serde_json::json!({"commit": "h2"}))
            .unwrap();
        Some(FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed))
    })
    .unwrap();
    assert!(told(&world).is_empty(), "{:?}", told(&world));

    let ended = FakeCodeHost::snapshot(&CommitSha("h2".to_string()), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), ended).unwrap();
    look(&world, &conductor, ticket);
    assert_told(
        &world,
        "required checks",
        " on h2: fail: ci; yard has not judged this head",
    );
}

#[test]
fn an_add_is_refused_when_github_shows_a_merge_yard_has_not_recorded() {
    let world = World::new();
    let ticket = waiting_on_ci(&world);
    let conductor = requiring_ci(&world);
    let mut merged = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    merged.state = PrState::Merged;
    world.code_host.set_pr(PrNumber(1), merged).unwrap();

    refused(&world, &conductor, ticket, "merged, so no CI wait is left");
    assert!(world.store.ci_waits().unwrap().is_empty());
}

#[test]
fn a_failure_with_a_check_still_pending_is_told_once_all_have_ended() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = requiring_ci(&world);
    conductor.repo_mut().required_checks = vec!["ci".to_string(), "late".to_string()];
    world.code_host.open_with(CheckState::Pending);
    conductor.run(ticket).unwrap();
    add(&world, &conductor, ticket).unwrap();

    // `ci` is no Actions job, so yard parks on it without a rerun.
    let mut failed = two_checks("c1", CheckState::Failed, CheckState::Pending);
    failed.checks[0].run = None;
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty(), "{:?}", told(&world));

    let ended = two_checks("c1", CheckState::Failed, CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), ended).unwrap();
    look(&world, &conductor, ticket);
    look(&world, &conductor, ticket);
    assert_told(
        &world,
        "required checks",
        ": fail: ci, late; yard has not judged this head",
    );
}

#[test]
fn a_failed_rerun_with_a_check_still_pending_is_not_told_yet() {
    let world = World::new().zero_fix_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = requiring_ci(&world);
    conductor.repo_mut().required_checks = vec!["ci".to_string(), "late".to_string()];
    world.code_host.open_with(CheckState::Failed);
    conductor.run(ticket).unwrap();
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.rerun");
    add(&world, &conductor, ticket).unwrap();

    let mut failed = two_checks("c1", CheckState::Failed, CheckState::Pending);
    failed.checks[0] =
        FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2).checks[0].clone();
    world.code_host.set_pr(PrNumber(1), failed.clone()).unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty(), "{:?}", told(&world));

    failed.checks[1].state = CheckState::Passed;
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    look(&world, &conductor, ticket);
    assert_told(
        &world,
        "required checks",
        ": fail: ci; yard has not judged this head",
    );
}

#[test]
fn a_ticket_held_during_a_rerun_of_a_judged_head_is_told_the_reruns_result() {
    let world = World::new().parking_ci();
    let ticket = waiting_on_ci(&world);
    let conductor = requiring_ci(&world);
    world
        .code_host
        .set_pr(PrNumber(1), failed_not_actions("c1"))
        .unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    refused(&world, &conductor, ticket, "have ended already");

    // Released while the check runs again, yard waits on the head it judged.
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
    let pending = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    add(&world, &conductor, ticket).unwrap();
    hold(&world, ticket);
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty());

    let passed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), passed).unwrap();
    look(&world, &conductor, ticket);
    assert_told(
        &world,
        "required checks",
        ": pass; yard has not judged this head",
    );
}

#[test]
fn a_ticket_held_just_after_a_rerun_is_not_told_the_old_attempts_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = requiring_ci(&world);
    world.code_host.open_with(CheckState::Failed);
    conductor.run(ticket).unwrap();
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.rerun");
    // GitHub still shows the attempt before the rerun.
    let old = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 1);
    world.code_host.set_pr(PrNumber(1), old).unwrap();
    hold(&world, ticket);
    add(&world, &conductor, ticket).unwrap();
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty(), "{:?}", told(&world));

    let passed = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    world.code_host.set_pr(PrNumber(1), passed).unwrap();
    look(&world, &conductor, ticket);
    assert_told(
        &world,
        "required checks",
        ": pass; yard has not judged this head",
    );
}

#[test]
fn an_add_is_refused_when_the_repo_names_no_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().required_checks = Vec::new();
    refused(&world, &conductor, ticket, "names no check to wait for");
}

#[test]
fn a_closed_pr_still_fires_its_open_tickets_ci_commitment_once() {
    use yard::store::CommitmentState;

    let mut routing = crate::team::team();
    routing.activating.insert(
        ROLE.to_string(),
        yard::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_minutes: 60,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let world = World::routed(routing);
    let ticket = waiting_on_ci(&world);
    let conductor = requiring_ci(&world);
    add(&world, &conductor, ticket).unwrap();
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    snapshot.state = PrState::Closed;
    world
        .code_host
        .set_pr(PrNumber(1), snapshot.clone())
        .unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(
        matches!(outcome, Outcome::Park(ref report) if report.reason == ParkReason::PrClosed),
        "{outcome:?}"
    );
    assert_eq!(world.store.ticket(ticket).unwrap().state, TicketState::Open);
    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty());

    snapshot.checks[0].state = CheckState::Passed;
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    look(&world, &conductor, ticket);
    look(&world, &conductor, ticket);

    assert_told(
        &world,
        "required checks",
        ": pass; yard has not judged this head",
    );
    assert_eq!(
        world
            .store
            .commitments(Some(ROLE), &[CommitmentState::Fired])
            .unwrap()
            .len(),
        1
    );
    let activations = world.store.activations(Some(ROLE), None).unwrap();
    assert_eq!(
        activations
            .iter()
            .filter(|activation| activation.subject.starts_with("due:"))
            .count(),
        1
    );
}

#[test]
fn a_pr_merged_first_meets_the_commitment_with_no_post() {
    let world = World::new();
    let ticket = waiting_on_ci(&world);
    let conductor = requiring_ci(&world);
    add(&world, &conductor, ticket).unwrap();
    let mut merged = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    merged.state = PrState::Merged;
    world.code_host.set_pr(PrNumber(1), merged).unwrap();

    look(&world, &conductor, ticket);
    assert!(told(&world).is_empty());
    assert!(world.store.ci_waits().unwrap().is_empty());
}

#[test]
fn a_stop_does_not_take_ci_ended_as_its_until() {
    let world = World::new();
    let waited = world.ticket(TicketKind::Task, &[]);
    let stopped = world.ticket(TicketKind::Task, &[]);
    let error = world
        .store
        .check_until(stopped, ROLE, &format!("ticket:{waited}:ci_ended"), &[])
        .unwrap_err();
    assert!(
        error.to_string().contains("only a commitment waits"),
        "{error}"
    );
}
