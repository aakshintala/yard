//! t-940, repos.md section 2 (`mac_checks`): a CI failure only in the
//! repo's macOS checks sends the next fix job to a connected Mac host, by
//! the mark and move t-823 made for a diagnosis, and its brief says why.
//! With no Mac host connected, the ticket parks naming the platform.

use std::collections::BTreeMap;

use yard::conductor::HostFacts;
use yard::config::HostKind;

use super::*;

const MAC_CHECK: &str = "check-macos";

/// The PR at `head` with each check in `failed` failed on attempt `attempt`
/// and each in `passed` passed.
fn checks_at(
    head: &str,
    failed: &[&str],
    passed: &[&str],
    attempt: u32,
) -> yard::ports::github::PrSnapshot {
    let mut snapshot = FakeCodeHost::snapshot_at(&sha(head), CheckState::Failed, attempt);
    let check = snapshot.checks[0].clone();
    let failed = failed.iter().map(|name| yard::ports::github::Check {
        name: name.to_string(),
        ..check.clone()
    });
    let passed = passed.iter().map(|name| yard::ports::github::Check {
        name: name.to_string(),
        state: CheckState::Passed,
        ..check.clone()
    });
    snapshot.checks = failed.chain(passed).collect();
    snapshot
}

/// The pass of a conductor on `on` for a repo whose `mac_checks` is
/// `check-macos`, with `hosts` as yardd's hosts: each with its kind, or
/// `None` when it is not connected.
fn run_on(world: &World, ticket: TicketId, on: &str, hosts: &[(&str, Option<HostKind>)]) -> Report {
    run_on_with_linux(world, ticket, on, hosts, &["app", "app-tests (3)"])
}

fn run_on_with_linux(
    world: &World,
    ticket: TicketId,
    on: &str,
    hosts: &[(&str, Option<HostKind>)],
    linux: &[&str],
) -> Report {
    run_on_with_patterns(world, ticket, on, hosts, &[MAC_CHECK], linux)
}

fn run_on_with_patterns(
    world: &World,
    ticket: TicketId,
    on: &str,
    hosts: &[(&str, Option<HostKind>)],
    mac: &[&str],
    linux: &[&str],
) -> Report {
    // The ticket's first lane holds its claim; a pass elsewhere claims it
    // as run@<host>.
    let holder = match on {
        "test-host" => "lane-a".to_string(),
        _ => format!("run@{on}"),
    };
    let mut conductor = world.conductor(&holder);
    conductor.host = on.to_string();
    conductor.repo_mut().mac_checks = mac.iter().map(|name| name.to_string()).collect();
    conductor.repo_mut().linux_checks = linux.iter().map(|name| name.to_string()).collect();
    let facts = HostFacts {
        marks: hosts
            .iter()
            .map(|(host, _)| (host.to_string(), None))
            .collect::<BTreeMap<_, _>>(),
        kinds: hosts
            .iter()
            .map(|(host, kind)| (host.to_string(), *kind))
            .collect::<BTreeMap<_, _>>(),
        only_marked: Default::default(),
    };
    let read = || facts.clone();
    conductor.hosts = Some(&read);
    conductor.run(ticket).unwrap()
}

/// A ticket whose PR at `c1` failed `failed` with `passed` green, was
/// rerun by wait_ci, and failed the same way again.
fn failed_after_rerun(world: &World, failed: &[&str], passed: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    for check in failed {
        world
            .code_host
            .add_failed_log(&sha("c1"), check, "test screens::sidebar ... FAILED");
    }
    world
        .code_host
        .set_pr(PrNumber(1), checks_at("c1", failed, passed, 1))
        .unwrap();
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    world
        .code_host
        .set_pr(PrNumber(1), checks_at("c1", failed, passed, 2))
        .unwrap();
    ticket
}

const HOSTS: &[(&str, Option<HostKind>)] = &[
    ("test-host", Some(HostKind::Linux)),
    ("mac", Some(HostKind::Mac)),
];

#[test]
fn wildcard_platform_checks_match_parts_and_literal_brackets() {
    for (on, mac, linux, failed, should_move) in [
        ("mac", vec!["mac (*)"], vec!["tests (*)"], "tests (4)", true),
        ("mac", vec!["mac (*)"], vec!["tests (*)"], "check", false),
        ("mac", vec!["mac (*)"], vec!["tests [*]"], "tests [4]", true),
        ("mac", vec!["mac (*)"], vec!["tests [*]"], "tests 4", false),
        (
            "test-host",
            vec!["mac (*)"],
            vec!["tests (*)"],
            "mac (4)",
            true,
        ),
        (
            "test-host",
            vec!["mac [*]"],
            vec!["tests (*)"],
            "mac [4]",
            true,
        ),
        (
            "test-host",
            vec!["mac [*]"],
            vec!["tests (*)"],
            "mac 4",
            false,
        ),
    ] {
        let world = World::new();
        let ticket = failed_after_rerun(&world, &[failed], &[]);
        if on == "mac" {
            world
                .store
                .move_placement(ticket, "test-host", "mac", "yardd", false)
                .unwrap();
        }
        run_on_with_patterns(&world, ticket, on, HOSTS, &mac, &linux);
        let events = world.store.events(ticket).unwrap();
        let placed = yard::dispatcher::placed(&events);
        let expected = if should_move {
            if on == "mac" { "test-host" } else { "mac" }
        } else {
            on
        };
        assert_eq!(placed, Some(expected), "{failed} on {on}");
    }
}

#[test]
fn a_check_matching_both_platforms_does_not_move_on_either_host() {
    for on in ["mac", "test-host"] {
        let world = World::new();
        let ticket = failed_after_rerun(&world, &["tests (4)"], &[]);
        if on == "mac" {
            world
                .store
                .move_placement(ticket, "test-host", "mac", "yardd", false)
                .unwrap();
        }
        run_on_with_patterns(&world, ticket, on, HOSTS, &["tests (*)"], &["tests (4)*"]);
        assert_eq!(
            yard::dispatcher::placed(&world.store.events(ticket).unwrap()),
            Some(on)
        );
        let fixes = jobs_of(&world, JobKind::Fix);
        assert_eq!(fixes.len(), 1);
        assert!(!fixes[0].brief.contains("CI fails only on"));
    }
}

#[test]
fn an_unsaved_move_keeps_the_mac_mark_and_runs_the_fix_with_a_warning() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &["app"], &[]);
    world
        .store
        .move_placement(ticket, "test-host", "mac", "yardd", false)
        .unwrap();
    // A later finished job has no wip save, so moving would lose its work.
    let run = world.store.start_run(ticket, "mac").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(job.id, JobState::Succeeded, "log", None)
        .unwrap();
    world.store.end_run(run, "done").unwrap();
    let before = world
        .store
        .events(ticket)
        .unwrap()
        .iter()
        .filter(|e| e.name == "ticket.marked")
        .count();

    run_on(&world, ticket, "mac", HOSTS);

    let events = world.store.events(ticket).unwrap();
    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("mac")
    );
    assert_eq!(yard::dispatcher::placed(&events), Some("mac"));
    assert_eq!(
        events.iter().filter(|e| e.name == "ticket.marked").count(),
        before
    );
    assert!(!events.iter().any(|e| e.name == "parked"));
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("may not reproduce here"));
}

#[test]
fn linux_ci_moves_a_yardd_marked_ticket_off_mac_and_explains_it() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &["app", "app-tests (3)"], &[]);
    world
        .store
        .move_placement(ticket, "test-host", "mac", "yardd", false)
        .unwrap();
    let report = run_on(&world, ticket, "mac", HOSTS);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::Fix,
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
    assert_eq!(
        yard::dispatcher::placed(&world.store.events(ticket).unwrap()),
        Some("test-host")
    );
    run_on(&world, ticket, "test-host", HOSTS);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("CI fails only on Linux"));
}

#[test]
fn linux_ci_keeps_a_roles_mark_and_falls_back_without_a_linux_host() {
    for role in [true, false] {
        let world = World::new();
        let ticket = failed_after_rerun(&world, &["app"], &[]);
        world
            .store
            .move_placement(
                ticket,
                "test-host",
                "mac",
                if role { "role" } else { "yardd" },
                false,
            )
            .unwrap();
        let hosts = if role {
            HOSTS
        } else {
            &[("mac", Some(HostKind::Mac))][..]
        };
        run_on(&world, ticket, "mac", hosts);
        assert_eq!(
            world.store.ticket(ticket).unwrap().host_mark.as_deref(),
            Some("mac")
        );
        let fixes = jobs_of(&world, JobKind::Fix);
        assert_eq!(fixes.len(), 1);
        assert!(fixes[0].brief.contains("may not reproduce here"));
    }
}

#[test]
fn mixed_linux_ci_failure_does_not_move_or_add_platform_text() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &["app", "other"], &[]);
    world
        .store
        .move_placement(ticket, "test-host", "mac", "yardd", false)
        .unwrap();
    run_on(&world, ticket, "mac", HOSTS);
    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("mac")
    );
    assert!(
        !jobs_of(&world, JobKind::Fix)[0]
            .brief
            .contains("CI fails only on Linux")
    );
}

#[test]
fn linux_routing_unset_keeps_the_mac_and_has_no_note() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &["app"], &[]);
    world
        .store
        .move_placement(ticket, "test-host", "mac", "yardd", false)
        .unwrap();
    run_on_with_linux(&world, ticket, "mac", HOSTS, &[]);
    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("mac")
    );
    assert!(
        !jobs_of(&world, JobKind::Fix)[0]
            .brief
            .contains("CI fails only on Linux")
    );
}

#[test]
fn a_failure_only_in_check_macos_sends_the_fix_job_to_the_mac_and_says_why() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &[MAC_CHECK], &["check", "lint"]);

    let report = run_on(&world, ticket, "test-host", HOSTS);

    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::Fix,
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
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));

    // The pass on the Mac starts the fix job there, its brief naming the
    // macOS-only failure.
    run_on(&world, ticket, "mac", HOSTS);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("## CI fails only on mac"), "{brief}");
    assert!(brief.contains("CI failed only in `check-macos`"), "{brief}");
    assert!(brief.contains("runs on mac, a mac host"), "{brief}");
    assert!(brief.contains("screens::sidebar ... FAILED"), "{brief}");
    let record = world.record(ticket);
    assert!(record.iter().any(|name| name == "fix.done"), "{record:?}");
    assert!(!record.iter().any(|name| name == "parked"), "{record:?}");
}

#[test]
fn with_no_connected_mac_host_the_ticket_parks_naming_the_platform() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &[MAC_CHECK], &["check"]);

    // The Mac is in `[hosts]` but not connected.
    let hosts = [("test-host", Some(HostKind::Linux)), ("mac", None)];
    let report = run_on(&world, ticket, "test-host", &hosts);

    let Outcome::Park(report) = report.outcome else {
        panic!("expected a park, got {:?}", report.outcome);
    };
    assert_eq!(report.step, Step::Fix);
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(
        report.seen,
        format!(
            "CI fails only in `check-macos`, which run on mac, and no connected mac host \
             can take {ticket}: connect one, or mark the ticket for one"
        )
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
}

#[test]
fn a_failure_on_linux_too_is_fixed_where_it_is() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &[MAC_CHECK, "check"], &[]);

    run_on(&world, ticket, "test-host", HOSTS);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(!fixes[0].brief.contains("CI fails only on mac"));
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
}

#[test]
fn a_linux_check_that_main_also_fails_still_keeps_the_fix_on_linux() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &[MAC_CHECK, "check"], &[]);
    // Main's own red names the Linux check, so the ticket's failure is
    // recorded as `check-macos` alone.
    world.code_host.set_main_red("m-red", &["check"]);

    run_on(&world, ticket, "test-host", HOSTS);

    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(!fixes[0].brief.contains("CI fails only on mac"));
}

#[test]
fn a_hand_mark_set_after_the_read_is_kept_and_the_ticket_parks() {
    let world = World::new();
    let ticket = failed_after_rerun(&world, &[MAC_CHECK], &["check"]);
    // The role's mark lands after `to_mac` read the (empty) mark and before
    // its write: the host facts are read in between, and the write under
    // the claim must meet the mark.
    let mut conductor = world.conductor("lane-a");
    conductor.host = "test-host".to_string();
    conductor.repo_mut().mac_checks = vec![MAC_CHECK.to_string()];
    let store = &world.store;
    let read = || {
        store
            .set_host_mark(ticket, Some("test-host"), "role")
            .unwrap();
        HostFacts {
            marks: HOSTS.iter().map(|(h, _)| (h.to_string(), None)).collect(),
            kinds: HOSTS.iter().map(|(h, k)| (h.to_string(), *k)).collect(),
            only_marked: Default::default(),
        }
    };
    conductor.hosts = Some(&read);
    let report = conductor.run(ticket).unwrap();

    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("test-host")
    );
    assert!(
        matches!(report.outcome, Outcome::Park(_)),
        "{:?}",
        report.outcome
    );
}

#[test]
fn a_ruled_fix_for_a_mac_only_failure_with_no_ci_fix_round_goes_to_the_mac() {
    use yard::store::DecisionKind;

    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    super::close_and_reruns::rerun_then(&world, ticket, 1, "c1", CheckState::Pending);
    // A failed check outside Actions: no yardd round, so the park is the
    // role's to rule on.
    let mut failed = checks_at("c1", &[MAC_CHECK], &["check"], 1);
    for check in &mut failed.checks {
        check.run = None;
    }
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(parked) = run_on(&world, ticket, "test-host", HOSTS).outcome else {
        panic!("expected a park");
    };
    assert_eq!(parked.reason, ParkReason::CiFailed);

    world
        .store
        .record_decision(
            ticket,
            DecisionKind::Role,
            "Fix it",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap();
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: Some("D-1-1".to_string()),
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

    let report = run_on(&world, ticket, "test-host", HOSTS);
    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::Fix,
            on: Wait::Marked("mac".to_string()),
        }
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());

    run_on(&world, ticket, "mac", HOSTS);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].brief.contains("## CI fails only on mac"));
}
