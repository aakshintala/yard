use super::*;

/// Order O7 (`docs/design/order.md`, Amendment 2026-12-09): `example/widgets`
/// names `release.yml` as the workflow whose runs hold its merges, with
/// `more` added to the table.
fn release_world(name: &str, more: &str) -> World {
    World::with(name, |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
            + "\n[repos.\"example/widgets\".release_hold]\nworkflow = \"release.yml\"\n"
            + more
    })
}

/// How long until the release runs are read again.
const RELEASE_READ: Duration = yard::dispatcher::release::READ_EVERY;

/// Put run `id` of `release.yml` on main, created `id` seconds in, completed
/// with `conclusion`, or running with none; its jobs are `jobs`.
fn release_run(
    world: &World,
    id: i64,
    event: &str,
    conclusion: Option<&str>,
    jobs: &[(&str, &str)],
) {
    let github = world.lanes.code_host.lock().unwrap();
    github.put_workflow_run(
        "release.yml",
        yard::ports::github::WorkflowRun {
            id,
            attempt: 1,
            event: event.to_string(),
            branch: "main".to_string(),
            status: match conclusion {
                Some(_) => "completed",
                None => "in_progress",
            }
            .to_string(),
            conclusion: conclusion.map(str::to_string),
            created_at: Timestamp(id * 1000),
            url: format!("https://github.com/example/widgets/actions/runs/{id}"),
        },
    );
    github.set_run_jobs(
        yard::ports::github::RunAttempt {
            run: id,
            attempt: 1,
        },
        jobs,
    );
}

/// The tickets holding `release:example/widgets`, when it is open.
fn release_holders(world: &World) -> Option<Vec<TicketId>> {
    let open = world.store.open_conditions().unwrap();
    let release = open
        .into_iter()
        .find(|c| c.name == "release:example/widgets");
    release.map(|condition| condition.tickets)
}

/// The reason and cause `ticket` waits with now.
pub(super) fn waits_with(world: &World, ticket: TicketId) -> (String, Option<String>) {
    let wait = world
        .store
        .open_wait(ticket)
        .unwrap()
        .expect("no open wait");
    (wait.reason, wait.cause)
}

/// The `cause` of each `main.hold_passed` on `ticket`.
fn hold_causes(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .filter(|event| event.name == "main.hold_passed")
        .map(|event| event.payload["cause"].as_str().unwrap().to_string())
        .collect()
}

/// `yardd`'s posts to flywheel of `kind`.
pub(super) fn to_flywheel(world: &World, kind: yard::store::PostKind) -> Vec<yard::store::Post> {
    let mut posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts
        .retain(|post| post.kind == kind && post.sender == "yardd" && post.addressee == "flywheel");
    posts
}

/// `ticket` starts on a red release run, builds, passes its checks and
/// waits at its merge.
fn held_at_merge(world: &mut World, ticket: TicketId) {
    assert!(world.tick().contains(&ticket));
    pr_green(world, ticket);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(ticket), "wait_ci.done");
}

/// A marked ticket starts, passes its checks and merges through the hold.
fn fix_merges(world: &mut World, title: &str) -> TicketId {
    let fix = world.ticket(title, TicketKind::Task);
    mark_fixes_main(world, fix, "the nightly fails to publish");
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    pr_green(world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    fix
}

#[test]
fn a_red_release_run_holds_unmarked_merges_and_lets_each_marked_fix_through() {
    let mut world = release_world("release-red", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("build", "success"), ("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);
    assert_eq!(
        waits_with(&world, a),
        ("merge".to_string(), Some("release_red".to_string()))
    );
    assert_eq!(release_holders(&world), Some(vec![a]));

    // Two fixes, marked one after the other, each merge through the hold.
    let first = fix_merges(&mut world, "fix");
    let second = fix_merges(&mut world, "second fix");
    for fix in [first, second] {
        assert_eq!(hold_passed(&world, fix), ["merge"]);
        assert_eq!(hold_causes(&world, fix), ["release"]);
    }
    assert_eq!(
        reports(&world),
        [first, second].map(|fix| format!(
            "{fix} merged while the release run is red, as its fix (marked by surveyor: the nightly fails to publish)"
        ))
    );
    // A fix's merge does not end the hold.
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "wait_ci.done");
    assert_eq!(release_holders(&world), Some(vec![a]));
}

#[test]
fn a_later_counting_run_that_passes_ends_the_hold_and_the_held_ticket_merges() {
    let mut world = release_world("release-green", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("build", "success"), ("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);

    // flywheel is told at once, with the run, linked, and its failed jobs.
    let alerts = to_flywheel(&world, yard::store::PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(
        alerts[0].headline(),
        "The nightly release is red on example/widgets, so merges are held"
    );
    assert!(
        alerts[0]
            .body
            .contains("Run 1 (https://github.com/example/widgets/actions/runs/1) failed: publish."),
        "{}",
        alerts[0].body
    );
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("repo example/widgets:\n  release: red since ")
            && status.text.contains(", run 1, 1 merges held"),
        "{}",
        status.text
    );
    assert_eq!(status.value["release"][0]["state"], "red");

    // A later dispatched run passes: the hold ends and the ticket merges.
    release_run(
        &world,
        2,
        "workflow_dispatch",
        Some("success"),
        &[("build", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(release_holders(&world), None);
    let closed: Vec<String> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(yard::store::resolves)
        .map(|post| post.body)
        .collect();
    assert!(
        closed.contains(&"A release run passed on example/widgets. Merges go on.".to_string()),
        "{closed:?}"
    );
    assert!(
        world.ask(&["status"]).text.contains("release: green"),
        "{}",
        world.ask(&["status"]).text
    );
}

#[test]
fn a_green_run_that_skipped_the_named_jobs_does_not_end_the_hold() {
    let mut world = release_world("release-skipped", "jobs = [\"preflight\"]\n");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("preflight", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);

    // The nightly found main unchanged and skipped its work: still held.
    release_run(
        &world,
        2,
        "schedule",
        Some("success"),
        &[("preflight", "skipped")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "wait_ci.done");
    assert_eq!(release_holders(&world), Some(vec![a]));

    // A rerun of the first that passes, with its work done, ends it.
    {
        let github = world.lanes.code_host.lock().unwrap();
        github.put_workflow_run(
            "release.yml",
            yard::ports::github::WorkflowRun {
                id: 1,
                attempt: 2,
                event: "schedule".to_string(),
                branch: "main".to_string(),
                status: "completed".to_string(),
                conclusion: Some("success".to_string()),
                created_at: Timestamp(1000),
                url: String::new(),
            },
        );
        // The skipped one is gone from the listing; the rerun is newest.
        github.put_workflow_run(
            "release.yml",
            yard::ports::github::WorkflowRun {
                id: 2,
                attempt: 1,
                event: "push".to_string(),
                branch: "main".to_string(),
                status: "completed".to_string(),
                conclusion: Some("success".to_string()),
                created_at: Timestamp(2000),
                url: String::new(),
            },
        );
        github.set_run_jobs(
            yard::ports::github::RunAttempt { run: 1, attempt: 2 },
            &[("preflight", "success")],
        );
    }
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn a_head_that_fails_its_own_checks_during_the_hold_goes_to_its_rerun_and_fix_as_on_any_day() {
    let mut world = release_world("release-fix-round", "");
    // The fix round's brief is read from the world's own briefs directory.
    let briefs = world.dir.join("briefs");
    std::fs::create_dir_all(&briefs).unwrap();
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/fix-ci.md"),
        briefs.join("fix-ci.md"),
    )
    .unwrap();
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    let head = world
        .lanes
        .git
        .lock()
        .unwrap()
        .pushed()
        .last()
        .cloned()
        .unwrap();
    let failed = FakeCodeHost::snapshot(&head, CheckState::Failed);
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .set_pr(yard::types::PrNumber(1), failed)
        .unwrap();
    world.clock.advance(WAIT);
    world.tick();
    // It goes on as on any day: its failed checks are rerun, not waited on.
    assert_eq!(
        world.lanes.code_host.lock().unwrap().reruns(),
        std::slice::from_ref(&head)
    );
    assert_ne!(waits_with(&world, a).0, "main_red");
    // The rerun fails too: a fix_ci round starts, as on a green day, and
    // it never waits on the release run or on main.
    let failed = FakeCodeHost::snapshot_at(&head, CheckState::Failed, 2);
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .set_pr(yard::types::PrNumber(1), failed)
        .unwrap();
    world.clock.advance(WAIT);
    world.tick();
    let events = world.store.events(a).unwrap();
    let failed = events
        .iter()
        .rfind(|event| event.name == "wait_ci.failed")
        .expect("no CI failure");
    assert_eq!(failed.payload["checks"], serde_json::json!(["ci"]));
    world.clock.advance(WAIT);
    world.tick();
    let events = world.store.events(a).unwrap();
    let failed = events
        .iter()
        .rposition(|event| event.name == "wait_ci.failed")
        .expect("no CI failure");
    assert_eq!(events[failed].payload["checks"], serde_json::json!(["ci"]));
    // The fix round starts: a job follows the failure, and nothing waits.
    world.clock.advance(WAIT);
    world.tick();
    let events = world.store.events(a).unwrap();
    assert!(
        events[failed..]
            .iter()
            .any(|event| event.name == "job.started"),
        "no fix_ci job started: {:?}",
        events[failed..].iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    assert!(!events.iter().any(|event| event.name == "parked"));
    assert_eq!(release_holders(&world), Some(vec![]));
    assert_eq!(main_holders(&world), None);
}

#[test]
fn with_main_red_and_the_release_run_red_an_unmarked_ticket_merges_once_both_clear() {
    let mut world = release_world("release-and-main", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("publish", "failure")],
    );
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);
    assert_eq!(waits_with(&world, a).0, "main_red");

    // Main is green; the release run is still red.
    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    world.observe_main(false);
    world.tick();
    assert_eq!(world.last_event(a), "wait_ci.done");
    assert_eq!(
        waits_with(&world, a),
        ("merge".to_string(), Some("release_red".to_string()))
    );

    release_run(
        &world,
        2,
        "schedule",
        Some("success"),
        &[("publish", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn before_the_first_read_no_unmarked_ticket_merges_and_a_failed_read_keeps_the_last_state() {
    let mut world = release_world("release-unread", "");
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .fail_workflow_reads(true);
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);
    assert_eq!(
        waits_with(&world, a),
        ("merge".to_string(), Some("release_red".to_string()))
    );
    let status = world.ask(&["status"]).text;
    assert!(status.contains("release: not read yet"), "{status}");
    // The failed read is the `github` condition's.
    let open_names = |world: &World| -> Vec<String> {
        let open = world.store.open_conditions().unwrap();
        open.into_iter().map(|c| c.name).collect()
    };
    let names = open_names(&world);
    assert!(
        names.contains(&"github:example/widgets".to_string()),
        "{names:?}"
    );
    assert!(names.contains(&"github".to_string()), "{names:?}");

    // The first read succeeds and finds the nightly green.
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .fail_workflow_reads(false);
    release_run(
        &world,
        1,
        "schedule",
        Some("success"),
        &[("publish", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    let names = open_names(&world);
    assert!(
        !names.contains(&"github:example/widgets".to_string()),
        "{names:?}"
    );
    assert!(!names.contains(&"github".to_string()), "{names:?}");

    // The next nightly fails; a read that fails after it keeps it red,
    // though a later run has passed meanwhile.
    release_run(
        &world,
        2,
        "schedule",
        Some("failure"),
        &[("publish", "failure")],
    );
    world.clock.advance(RELEASE_READ);
    let b = world.ticket("b", TicketKind::Task);
    held_at_merge(&mut world, b);
    world
        .lanes
        .code_host
        .lock()
        .unwrap()
        .fail_workflow_reads(true);
    release_run(
        &world,
        3,
        "schedule",
        Some("success"),
        &[("publish", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(b), "wait_ci.done");
    assert_eq!(release_holders(&world), Some(vec![b]));
}

#[test]
fn a_repo_with_no_release_hold_makes_neither_read_and_merges_as_before() {
    let mut world = World::new("release-none");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    pr_green(&world, a);
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.lanes.code_host.lock().unwrap().workflow_reads(), 0);
    assert_eq!(world.ask(&["status"]).value["release"], json!([]));
}
