//! t-823, review-rounds.md section 2c: a bug that reproduces only on a
//! host's platform is marked for that host and builds there, its local
//! check the proof; a mark that cannot be made parks `no_ci_job`.

use std::collections::BTreeMap;

use yard::conductor::HostFacts;
use yard::ports::job_runner::Diagnosis;

use super::*;

/// A diagnosis that finds the bug only on `host`'s platform, or, with
/// none, only where no host or CI job runs.
fn mac_only(world: &World, host: Option<&str>) {
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        JobOutput::Diagnosis(Diagnosis::Confirmed {
            file: "src/window.rs".to_string(),
            line: 88,
            test: Some("window::lays_out_after_size".to_string()),
            command: None,
            local: false,
            ci_job: None,
            host: host.map(str::to_string),
            written: false,
            test_patch: None,
        }),
    );
}

/// The pass of a conductor on `on`, with `marks` as the hosts in
/// `[hosts]` and why the ticket may not be marked for each.
fn run_on(world: &World, ticket: TicketId, on: &str, marks: &[(&str, Option<&str>)]) -> Report {
    let mut conductor = world.conductor(&format!("run@{on}"));
    conductor.host = on.to_string();
    let facts = HostFacts {
        marks: marks
            .iter()
            .map(|(host, why)| (host.to_string(), why.map(str::to_string)))
            .collect::<BTreeMap<_, _>>(),
        kinds: BTreeMap::new(),
        only_marked: Default::default(),
    };
    let read = || facts.clone();
    conductor.hosts = Some(&read);
    conductor.run(ticket).unwrap()
}

fn parked_seen(report: Report) -> String {
    let Outcome::Park(report) = report.outcome else {
        panic!("expected a park, got {:?}", report.outcome);
    };
    assert_eq!(report.step, Step::Diagnose);
    assert_eq!(report.reason, ParkReason::NoCiJob);
    report.seen
}

#[test]
fn a_mac_only_bug_on_the_mac_is_marked_and_built_there_with_no_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));

    assert_eq!(run_on(&world, ticket, "mac", &[("mac", None)]), done());

    let record = world.record(ticket);
    assert_eq!(
        record[2..5],
        ["diagnose.done", "ticket.marked", "build.done"]
    );
    assert!(!record.iter().any(|name| name == "parked"), "{record:?}");
    let row = world.store.ticket(ticket).unwrap();
    assert_eq!(row.host_mark.as_deref(), Some("mac"));
}

/// D-823-2 (2): a host in `[hosts]` that is not connected still counts:
/// the ticket is marked and moved, and waits under its `host:` hold.
#[test]
fn a_mac_only_bug_elsewhere_moves_to_the_mac_even_when_it_is_away() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));

    let report = run_on(&world, ticket, "test-host", &[("mac", None)]);

    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::Build,
            on: Wait::Marked("mac".to_string()),
        }
    );
    let events = world.store.events(ticket).unwrap();
    let moved = events
        .iter()
        .find(|event| event.name == "placement.moved")
        .expect("a move");
    assert_eq!(moved.payload["from"], "test-host");
    assert_eq!(moved.payload["to"], "mac");
    assert_eq!(yard::dispatcher::placed(&events), Some("mac"));
    let row = world.store.ticket(ticket).unwrap();
    assert_eq!(row.host_mark.as_deref(), Some("mac"));
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));
    assert_eq!(world.job_kinds(), [JobKind::Questions, JobKind::Diagnose]);

    // The pass that resumes it on the Mac builds there, its local check the
    // proof, and parks nowhere (F-4026).
    assert_eq!(run_on(&world, ticket, "mac", &[("mac", None)]), done());
    let record = world.record(ticket);
    assert!(record.iter().any(|name| name == "build.done"), "{record:?}");
    assert!(!record.iter().any(|name| name == "parked"), "{record:?}");
    let kinds = world.job_kinds();
    assert!(kinds.contains(&JobKind::Build), "{kinds:?}");
    assert!(kinds.contains(&JobKind::Check), "{kinds:?}");
    let row = world.store.ticket(ticket).unwrap();
    assert_eq!(row.host_mark.as_deref(), Some("mac"));
}

#[test]
fn a_mac_only_bug_with_no_mac_host_parks_as_before() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, None);

    let seen = parked_seen(run_on(&world, ticket, "test-host", &[]));

    assert_eq!(
        seen,
        "reproduces only where the local check does not run; no CI job runs there"
    );
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
}

/// D-823-2 (1): a refused mark parks, naming the host and the refusal.
#[test]
fn a_refused_mark_parks_naming_the_host_and_why() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));

    let report = run_on(
        &world,
        ticket,
        "test-host",
        &[("mac", Some("mac does not list example/widgets"))],
    );

    assert_eq!(
        parked_seen(report),
        format!(
            "reproduces only where the local check does not run; the diagnosis names host \
             mac, and {ticket} was not marked for it: mac does not list example/widgets"
        )
    );
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
    let events = world.store.events(ticket).unwrap();
    assert!(!events.iter().any(|event| event.name == "placement.moved"));
}

/// A host not in `[hosts]` is refused the same way.
#[test]
fn a_host_not_in_hosts_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));

    let seen = parked_seen(run_on(&world, ticket, "test-host", &[]));

    assert!(
        seen.ends_with("host mac is not in yardd's [hosts]"),
        "{seen}"
    );
}

/// D-823-2 (3): a hand mark naming another host stays, and the ticket
/// parks naming both hosts.
#[test]
fn a_hand_mark_for_another_host_stays_and_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    world
        .store
        .set_host_mark(ticket, Some("test-host"), "switchyard")
        .unwrap();
    mac_only(&world, Some("mac"));

    let seen = parked_seen(run_on(
        &world,
        ticket,
        "test-host",
        &[("mac", None), ("test-host", None)],
    ));

    assert!(seen.contains("the diagnosis names host mac"), "{seen}");
    assert!(seen.contains("a role marked it host:test-host"), "{seen}");
    let row = world.store.ticket(ticket).unwrap();
    assert_eq!(row.host_mark.as_deref(), Some("test-host"));
}

/// D-823-2 (3): a hand mark that already names the diagnosed host changes
/// nothing, and the ticket builds there.
#[test]
fn a_hand_mark_for_the_diagnosed_host_builds_there() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    world
        .store
        .set_host_mark(ticket, Some("mac"), "switchyard")
        .unwrap();
    mac_only(&world, Some("mac"));

    assert_eq!(run_on(&world, ticket, "mac", &[("mac", None)]), done());

    let row = world.store.ticket(ticket).unwrap();
    assert_eq!(row.host_mark.as_deref(), Some("mac"));
    let events = world.store.events(ticket).unwrap();
    assert!(!events.iter().any(|event| event.name == "placement.moved"));
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));
}

/// F-4025: a move that would give up work whose save failed is refused,
/// and the ticket parks naming the refusal; it is not moved from the branch.
#[test]
fn a_move_that_would_give_up_unsaved_work_parks_instead() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));
    world.git.fail_next_wip_saves(100);

    let seen = parked_seen(run_on(&world, ticket, "test-host", &[("mac", None)]));

    assert!(
        seen.contains(&format!("{ticket} not moved from test-host to mac")),
        "{seen}"
    );
    assert!(seen.contains("save"), "{seen}");
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
    let events = world.store.events(ticket).unwrap();
    assert!(!events.iter().any(|event| event.name == "placement.moved"));
}

/// F-4060: the diagnose brief's Hosts section gives each host's OS, or says
/// it is not known, so a diagnosis can pick the host where the bug shows.
#[test]
fn the_diagnose_brief_names_each_hosts_os() {
    use yard::config::HostKind;
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, None);
    let mut conductor = world.conductor("run@test-host");
    let facts = HostFacts {
        marks: BTreeMap::from([("mac".to_string(), None), ("box".to_string(), None)]),
        kinds: BTreeMap::from([
            ("mac".to_string(), Some(HostKind::Mac)),
            ("box".to_string(), None),
        ]),
        only_marked: Default::default(),
    };
    let read = || facts.clone();
    conductor.hosts = Some(&read);
    conductor.run(ticket).unwrap();

    let brief = world
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Diagnose)
        .expect("a diagnose job")
        .brief;
    assert!(brief.contains("box (OS not known), mac (mac)"), "{brief}");
}

/// F-4059: the local check on the diagnosed host is the proof, so a mark a
/// role cleared after the diagnosis parks the ticket before a check runs
/// anywhere else.
#[test]
fn a_mark_cleared_after_the_diagnosis_parks_before_the_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));
    run_on(&world, ticket, "test-host", &[("mac", None)]);
    world.store.set_host_mark(ticket, None, "role").unwrap();

    let report = run_on(&world, ticket, "mac", &[("mac", None)]);

    let Outcome::Park(report) = report.outcome else {
        panic!("expected a park, got {:?}", report.outcome);
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::NoCiJob);
    assert!(
        report.seen.contains("local check on host mac"),
        "{}",
        report.seen
    );
    assert!(!world.job_kinds().contains(&JobKind::Check));
}

/// D-823-11: a diagnosis refused by a conflicting hand mark, then marked
/// by hand for the diagnosed host and unparked, builds there and its check
/// on that host is the proof; a check with the ticket marked for another
/// host parks before it runs.
#[test]
fn a_hand_mark_mending_a_refusal_makes_the_check_on_that_host_the_proof() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    world
        .store
        .set_host_mark(ticket, Some("test-host"), "switchyard")
        .unwrap();
    mac_only(&world, Some("mac"));
    let marks = [("mac", None), ("test-host", None)];
    parked_seen(run_on(&world, ticket, "test-host", &marks));
    world.store.release_claim(ticket, "run@test-host").unwrap();

    world
        .store
        .set_host_mark(ticket, Some("mac"), "switchyard")
        .unwrap();
    let unpark = |world: &World| {
        world
            .store
            .append_event(ticket, "unparked", &serde_json::json!({"by": "surveyor"}))
            .unwrap();
    };
    unpark(&world);
    // The mark still names mac: the other host cannot take the ticket to
    // run a check, so a check there never starts and is no proof.
    let mut other = world.conductor("run@test-host");
    other.host = "test-host".to_string();
    let refused = other.run(ticket).unwrap_err().to_string();
    assert!(refused.contains("marked for host mac"), "{refused}");
    assert!(!world.job_kinds().contains(&JobKind::Check));
    // The mark moves off the diagnosed host before the check runs.
    world
        .store
        .set_host_mark(ticket, Some("test-host"), "switchyard")
        .unwrap();
    let Outcome::Park(report) = run_on(&world, ticket, "test-host", &marks).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::NoCiJob);
    assert!(!world.job_kinds().contains(&JobKind::Check));
    world.store.release_claim(ticket, "run@test-host").unwrap();

    // Marked for mac again, the check there is the proof.
    world
        .store
        .set_host_mark(ticket, Some("mac"), "switchyard")
        .unwrap();
    unpark(&world);
    assert_eq!(run_on(&world, ticket, "mac", &marks), done());
    assert!(world.job_kinds().contains(&JobKind::Check));
}

/// F-4489: the proof is the check on the diagnosed host, so a pass that
/// runs on another host parks before its check even when the ticket is
/// marked for the diagnosed host (a mark set while that pass was building).
#[test]
fn a_check_by_a_pass_on_another_host_is_no_proof() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);
    mac_only(&world, Some("mac"));
    run_on(&world, ticket, "test-host", &[("mac", None)]);
    world.store.release_claim(ticket, "run@test-host").ok();
    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("mac")
    );

    let mut conductor = world.conductor("run@mac");
    conductor.host = "test-host".to_string();
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::NoCiJob);
    assert!(
        report.seen.contains("runs on host test-host"),
        "{}",
        report.seen
    );
    assert!(!world.job_kinds().contains(&JobKind::Check));
}
