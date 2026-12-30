use crate::StoreConfig;
use super::*;
use yard::ports::github::{RunAttempt, WorkflowRun};
use yard::store::PostKind;

const READ: Duration = yard::dispatcher::release::READ_EVERY;

/// `example/widgets` lists `nightly.yml` as a workflow that alerts, with
/// `more` added to its table.
fn alert_world(name: &str, more: &str) -> World {
    World::with(name, |text| {
        text + "\n[[repos.\"example/widgets\".alert_workflows]]\nworkflow = \"nightly.yml\"\n"
            + more
    })
}

/// A world on `tables` whose flywheel `yardd` starts, so an alert to it can
/// queue an activation; the charter's path, to remove.
fn activating_world(name: &str, tables: &str) -> (std::path::PathBuf, World) {
    let (charter, role) = enforce::coordinator_role(name);
    let role = role.replace("[roles.coordinator]", "[roles.flywheel]");
    let world = World::with(name, |text| text + tables + &role);
    (charter, world)
}

/// Whether flywheel has an activation for its one alert, with no sweep run.
fn started_for_the_alert(world: &World) -> bool {
    let alerts = to_flywheel(world, PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    let subject = format!("post:{}", alerts[0].id);
    let activations = world.store.activations(Some("flywheel"), None).unwrap();
    activations
        .iter()
        .any(|activation| activation.subject == subject)
}

/// Put attempt `attempt` of run `id` of `nightly.yml` on main, created `id`
/// seconds in, completed with `conclusion`; its jobs are `jobs`.
fn nightly(world: &World, id: i64, attempt: u32, conclusion: &str, jobs: &[(&str, &str)]) {
    let github = world.lanes.code_host.lock().unwrap();
    github.put_workflow_run(
        "nightly.yml",
        WorkflowRun {
            id,
            attempt,
            event: "schedule".to_string(),
            branch: "main".to_string(),
            status: "completed".to_string(),
            conclusion: Some(conclusion.to_string()),
            created_at: Timestamp(id * 1000),
            url: format!("https://github.com/example/widgets/actions/runs/{id}"),
        },
    );
    github.set_run_jobs(RunAttempt { run: id, attempt }, jobs);
}

fn read_again(world: &mut World) {
    world.clock.advance(READ);
    world.tick();
}

/// The alert conditions open for the listed workflow, oldest run first.
fn open_alerts(world: &World) -> Vec<String> {
    let mut open: Vec<String> = world
        .store
        .open_conditions()
        .unwrap()
        .into_iter()
        .map(|condition| condition.name)
        .filter(|name| name.starts_with("workflow:"))
        .collect();
    open.sort();
    open
}

fn alert_name(run: i64, attempt: u32) -> String {
    format!("workflow:example/widgets:nightly.yml:{run}.{attempt}")
}

/// `yardd` stops and starts on `config`.
fn restart(world: &mut World, config: Config) {
    world.shared = Arc::new(Shared::new(1));
    world.dispatcher = Dispatcher::new(
        config,
        world.clock.clone(),
        world.lanes.clone(),
        world.shared.clone(),
    )
    .unwrap();
    world.store.start_yardd_run().unwrap();
}

#[test]
fn a_failed_nightly_starts_the_repos_role_at_once_and_holds_no_merge() {
    let (charter, mut world) = activating_world(
        "workflow-red",
        "\n[[repos.\"example/widgets\".alert_workflows]]\nworkflow = \"nightly.yml\"\n",
    );
    nightly(
        &world,
        1,
        1,
        "failure",
        &[("build", "success"), ("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert!(world.tick().contains(&a));

    // One tick, no sweep: the alert is posted and the activation queued.
    let alerts = to_flywheel(&world, PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(
        alerts[0].headline(),
        "nightly.yml failed on example/widgets"
    );
    assert!(
        alerts[0]
            .body
            .contains("Run 1 (https://github.com/example/widgets/actions/runs/1) failed: publish."),
        "{}",
        alerts[0].body
    );
    assert!(started_for_the_alert(&world));

    // The merge is not held.
    pr_green(&world, a);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.ask(&["status"]).value["release"], json!([]));
    let _ = std::fs::remove_file(charter);
}

#[test]
fn a_release_alert_starts_the_repos_role_at_once() {
    let (charter, mut world) = activating_world(
        "workflow-release",
        "\n[repos.\"example/widgets\".release_hold]\nworkflow = \"nightly.yml\"\n",
    );
    nightly(&world, 1, 1, "failure", &[("publish", "failure")]);
    world.tick();
    assert!(started_for_the_alert(&world));
    let _ = std::fs::remove_file(charter);
}

#[test]
fn a_run_attempt_alerts_once_and_a_failed_rerun_or_newer_run_alerts_again() {
    let mut world = alert_world("workflow-once", "");
    nightly(&world, 1, 1, "failure", &[("publish", "failure")]);
    world.tick();
    read_again(&mut world);
    let config = world.config().clone();
    restart(&mut world, config.clone());
    read_again(&mut world);
    assert_eq!(to_flywheel(&world, PostKind::Alert).len(), 1);

    nightly(&world, 1, 2, "timed_out", &[("publish", "timed_out")]);
    read_again(&mut world);
    assert_eq!(to_flywheel(&world, PostKind::Alert).len(), 2);

    nightly(&world, 2, 1, "startup_failure", &[]);
    read_again(&mut world);
    assert_eq!(to_flywheel(&world, PostKind::Alert).len(), 3);
    assert_eq!(
        open_alerts(&world),
        [alert_name(1, 1), alert_name(1, 2), alert_name(2, 1)]
    );

    // A later pass closes them all, and the old red alerts no more.
    nightly(&world, 3, 1, "success", &[("publish", "success")]);
    read_again(&mut world);
    assert_eq!(open_alerts(&world), Vec::<String>::new());
    restart(&mut world, config);
    read_again(&mut world);
    assert_eq!(to_flywheel(&world, PostKind::Alert).len(), 3);
}

#[test]
fn the_first_read_alerts_only_the_newest_counting_run_and_only_if_it_is_red() {
    let mut world = alert_world("workflow-first-red", "");
    for id in 1..=3 {
        nightly(&world, id, 1, "failure", &[("publish", "failure")]);
    }
    world.tick();
    assert_eq!(open_alerts(&world), [alert_name(3, 1)]);
    assert_eq!(to_flywheel(&world, PostKind::Alert).len(), 1);

    let mut world = alert_world("workflow-first-green", "");
    for id in 1..=2 {
        nightly(&world, id, 1, "failure", &[("publish", "failure")]);
    }
    nightly(&world, 3, 1, "success", &[("publish", "success")]);
    world.tick();
    assert_eq!(open_alerts(&world), Vec::<String>::new());
    assert_eq!(to_flywheel(&world, PostKind::Alert), []);
}

#[test]
fn a_skipped_named_job_does_not_keep_a_failure_quiet_or_let_a_green_run_close_it() {
    let mut world = alert_world("workflow-jobs", "jobs = [\"publish\"]\n");
    nightly(
        &world,
        1,
        1,
        "failure",
        &[("preflight", "failure"), ("publish", "skipped")],
    );
    world.tick();
    assert_eq!(open_alerts(&world), [alert_name(1, 1)]);

    nightly(
        &world,
        2,
        1,
        "success",
        &[("preflight", "success"), ("publish", "skipped")],
    );
    read_again(&mut world);
    assert_eq!(open_alerts(&world), [alert_name(1, 1)]);

    nightly(
        &world,
        3,
        1,
        "success",
        &[("preflight", "success"), ("publish", "success")],
    );
    read_again(&mut world);
    assert_eq!(open_alerts(&world), Vec::<String>::new());
}

#[test]
fn a_workflow_taken_off_the_list_has_its_alert_closed() {
    let mut world = alert_world("workflow-unlisted", "");
    nightly(&world, 1, 1, "failure", &[("publish", "failure")]);
    world.tick();
    assert_eq!(open_alerts(&world), [alert_name(1, 1)]);

    let mut config = world.config().clone();
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .alert_workflows
        .clear();
    restart(&mut world, config);
    read_again(&mut world);
    assert_eq!(open_alerts(&world), Vec::<String>::new());
}
