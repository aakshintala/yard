//! t-978: before it files a flake ticket, the conductor reads the quarantine
//! list on main as it is now, not the branch's. A test main lists under an
//! open ticket files nothing; the sighting is noted on that ticket.

use super::*;
use yard::config::QUARANTINE_DIR;

const FLAKY: &str = "widgets::holds_three";

/// An open ticket a quarantine line can name.
fn listed(world: &World) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: "Fix the flaky widget tests".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket(&new).unwrap().id
}

/// The quarantine directory's entries, naming `FLAKY` under `ticket`: one
/// file per test, the ticket on its first line, and the `README` that is no
/// entry.
fn list(ticket: TicketId) -> Vec<(String, String)> {
    let entry = |test: &str, ticket: String| (test.to_string(), format!("{ticket}\nwhy\n"));
    vec![
        ("README".to_string(), "The quarantine.\n".to_string()),
        entry("widgets::other", "t-1".to_string()),
        entry(FLAKY, ticket.to_string()),
    ]
}

/// `entries` as the fake's setters take them.
fn refs(entries: &[(String, String)]) -> Vec<(&str, &str)> {
    let mut pairs = Vec::new();
    for (name, text) in entries {
        pairs.push((name.as_str(), text.as_str()));
    }
    pairs
}

/// Run two tickets whose local check sees `FLAKY` fail then pass: the
/// second sighting files a flake ticket unless something stops it.
fn sight_twice(world: &World) {
    for _ in [1, 2] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (state, output) = rerun_check(&[], &[FLAKY]);
        world.jobs.script(JobKind::Check, state, output);
        assert_eq!(world.run(ticket), done());
        assert_eq!(sightings(world, ticket).len(), 1);
    }
}

fn flake_tickets(world: &World) -> Vec<String> {
    let tickets = world.store.list_tickets().unwrap();
    tickets
        .into_iter()
        .map(|t| t.title)
        .filter(|title| title.starts_with("Flaky test"))
        .collect()
}

fn noted(world: &World, ticket: TicketId) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    let sighted = events.into_iter().filter(|e| e.name == "flake.sighted");
    sighted.map(|e| e.payload).collect()
}

#[test]
fn a_branch_without_the_line_flakes_a_test_main_quarantines_and_no_ticket_is_filed() {
    let world = World::new();
    let fixing = listed(&world);
    // The branch was cut before the entry landed: its own directory lacks it.
    world
        .git
        .set_branch_dir(QUARANTINE_DIR, &[("README", "# Flaky tests\n")]);
    world.git.set_main_dir(QUARANTINE_DIR, &refs(&list(fixing)));

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    let noted = noted(&world, fixing);
    assert_eq!(noted.len(), 2, "{noted:?}");
    assert_eq!(noted[0]["test"], FLAKY);
}

#[test]
fn a_line_whose_ticket_is_closed_quarantines_nothing() {
    let world = World::new();
    let fixing = listed(&world);
    world.store.close_ticket(fixing).unwrap();
    world.git.set_main_dir(QUARANTINE_DIR, &refs(&list(fixing)));

    sight_twice(&world);

    assert_eq!(flake_tickets(&world), [format!("Flaky test: {FLAKY}")]);
    assert!(noted(&world, fixing).is_empty());
}

#[test]
fn a_line_whose_ticket_is_not_found_quarantines_nothing() {
    let world = World::new();
    world
        .git
        .set_main_dir(QUARANTINE_DIR, &refs(&list(TicketId(999))));

    sight_twice(&world);

    assert_eq!(flake_tickets(&world), [format!("Flaky test: {FLAKY}")]);
}

#[test]
fn when_main_cannot_be_read_the_branchs_own_list_quarantines() {
    let world = World::new();
    let fixing = listed(&world);
    world.git.set_main_unreadable(true);
    world
        .git
        .set_branch_dir(QUARANTINE_DIR, &refs(&list(fixing)));

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

#[test]
fn when_main_has_no_list_the_branchs_own_list_quarantines() {
    let world = World::new();
    let fixing = listed(&world);
    // Main answers, with no such file: that is not a list that clears the test.
    world
        .git
        .set_branch_dir(QUARANTINE_DIR, &refs(&list(fixing)));

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

#[test]
fn the_fallback_reads_the_list_at_the_sighted_commit_not_the_branchs_later_head() {
    let world = World::new();
    let fixing = listed(&world);
    world.git.set_main_unreadable(true);
    // The branch's head reads a list without the line; only the commits the
    // checks ran on, the fake's first two, hold it.
    world
        .git
        .set_branch_dir(QUARANTINE_DIR, &[("README", "# Flaky tests\n")]);
    for sighted in ["c1", "c2"] {
        let sighted = CommitSha(sighted.to_string());
        world
            .git
            .set_dir_at(&sighted, QUARANTINE_DIR, &refs(&list(fixing)));
    }

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

/// F-4415: a branch cut before the list became a directory holds the old
/// file `yard/scripts/quarantine.txt`; with main unreadable, that is read.
#[test]
fn the_fallback_reads_the_old_list_file_a_branch_cut_before_the_directory_holds() {
    let world = World::new();
    let fixing = listed(&world);
    world.git.set_main_unreadable(true);
    let old = format!("# Flaky tests\n\nwidgets::other t-1\n{FLAKY} {fixing}\n");
    world.git.set_branch_dir(
        "yard/scripts",
        &[("quarantine.txt", &old), ("check.sh", "#!/bin/sh\n")],
    );

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

/// F-4420: main still keeps the old file `quarantine.txt` and has listed a
/// test since the branch was cut; the branch's own list lacks it. Main's file
/// is read before the branch's, so the sighting is noted on the listed ticket.
#[test]
fn a_main_that_still_keeps_the_old_list_file_quarantines_a_test_only_main_lists() {
    let world = World::new();
    let fixing = listed(&world);
    let main_old = format!("# Flaky tests\n\nwidgets::other t-1\n{FLAKY} {fixing}\n");
    world.git.set_main_dir(
        "yard/scripts",
        &[("quarantine.txt", &main_old), ("check.sh", "#!/bin/sh\n")],
    );
    let branch_old = "# Flaky tests\n\nwidgets::other t-1\n";
    world
        .git
        .set_branch_dir("yard/scripts", &[("quarantine.txt", branch_old)]);

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

/// F-4416: with `file_flake_tickets = false` a sighting of a test main
/// quarantines is still noted on the listed ticket; nothing is filed.
#[test]
fn with_file_flake_tickets_off_a_quarantined_sighting_is_still_noted_on_the_listed_ticket() {
    let world = World::new();
    let fixing = listed(&world);
    world.git.set_main_dir(QUARANTINE_DIR, &refs(&list(fixing)));

    for _ in [1, 2] {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (state, output) = rerun_check(&[], &[FLAKY]);
        world.jobs.script(JobKind::Check, state, output);
        let report = world.run_with(ticket, |config| config.file_flake_tickets = false);
        assert_eq!(report, done());
    }

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

/// t-1228: the app folder of the quarantine directory.
fn app_dir() -> String {
    format!("{QUARANTINE_DIR}/app")
}

/// Drive `ticket` through a merge-checking conductor whose branch holds
/// `branch` in the app folder and whose main holds `main` there.
fn merge_with(
    world: &World,
    ticket: TicketId,
    main: &[(&str, &str)],
    branch: &[(&str, &str)],
) -> Outcome {
    world.git.set_main_dir(&app_dir(), main);
    world.git.set_branch_dir(&app_dir(), branch);
    // The branch was cut from main as it stands, unless a test says not.
    world
        .git
        .set_dir_at(&CommitSha("c0".to_string()), &app_dir(), main);
    drive_with(world, &merge_checked(world), ticket)
}

/// The park `outcome` is at the merge step, with what it saw.
fn refused_at_merge(outcome: &Outcome) -> String {
    let Outcome::Park(report) = outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.step, Step::Merge);
    assert_eq!(report.reason, ParkReason::JobFailed);
    report.seen.clone()
}

#[test]
fn a_branch_adding_an_entry_that_names_a_closed_ticket_is_refused_at_merge() {
    let world = World::new();
    let fixing = listed(&world);
    world.store.close_ticket(fixing).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = format!("{fixing}\nflaky on the box\n");

    let outcome = merge_with(&world, ticket, &[], &[(FLAKY, text.as_str())]);

    let seen = refused_at_merge(&outcome);
    let path = format!("{}/{FLAKY}", app_dir());
    assert!(
        seen.contains(&format!("{path} names {fixing}, which is closed")),
        "{seen}"
    );
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_branch_changing_an_entry_to_name_its_own_ticket_is_refused_at_merge() {
    let world = World::new();
    let fixing = listed(&world);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let was = format!("{fixing}\n");
    let now = format!("{ticket}\n");

    let outcome = merge_with(
        &world,
        ticket,
        &[(FLAKY, was.as_str())],
        &[(FLAKY, now.as_str())],
    );

    let seen = refused_at_merge(&outcome);
    assert!(
        seen.contains(&format!("names {ticket}, this ticket")),
        "{seen}"
    );
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn an_added_or_changed_entry_naming_a_missing_ticket_is_refused_but_unchanged_is_not() {
    let missing = "t-999999999\n";
    let path = format!("{}/{FLAKY}", app_dir());

    for changing in [false, true] {
        let world = World::new();
        let fixing = listed(&world);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let old = format!("{fixing}\n");
        let main = if changing {
            vec![(FLAKY, old.as_str())]
        } else {
            vec![]
        };
        let outcome = merge_with(&world, ticket, &main, &[(FLAKY, missing)]);
        let seen = refused_at_merge(&outcome);
        assert!(
            seen.contains(&format!("{path} names t-999999999, which does not exist")),
            "{seen}"
        );
        assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    }

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let entries = [(FLAKY, missing)];
    let branch = [
        (FLAKY, missing),
        ("widgets::unticketed", "no ticket here\n"),
    ];
    assert_eq!(merge_with(&world, ticket, &entries, &branch), Outcome::Done);
}

#[test]
fn a_branch_adding_an_entry_that_names_an_open_ticket_merges() {
    let world = World::new();
    let fixing = listed(&world);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = format!("{fixing}\n");

    let outcome = merge_with(&world, ticket, &[], &[(FLAKY, text.as_str())]);

    assert_eq!(outcome, Outcome::Done);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    assert!(world.store.stale_quarantine().unwrap().is_empty());
}

#[test]
fn an_entry_on_main_naming_a_closed_ticket_does_not_refuse_the_merge_and_is_listed() {
    let world = World::new();
    let fixing = listed(&world);
    world.store.close_ticket(fixing).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = format!("{fixing}\n");
    let entries = [("README", "The quarantine.\n"), (FLAKY, text.as_str())];

    let outcome = merge_with(&world, ticket, &entries, &entries);

    assert_eq!(outcome, Outcome::Done);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    let stale = world.store.stale_quarantine().unwrap();
    assert_eq!(stale.len(), 1, "{stale:?}");
    assert_eq!(stale[0].path, format!("{}/{FLAKY}", app_dir()));
    assert_eq!(stale[0].ticket, fixing);
    assert_eq!(stale[0].repo, REPO);
}

#[test]
fn a_change_made_only_on_main_does_not_refuse_the_branch() {
    let world = World::new();
    let fixing = listed(&world);
    let old = world.ticket(TicketKind::Task, &[]);
    world.store.close_ticket(old).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let was = format!("{old}\n");
    let repointed = format!("{fixing}\n");
    let base = CommitSha("c0".to_string());

    // Main repointed the entry; the branch kept the old copy.
    world
        .git
        .set_main_dir(&app_dir(), &[(FLAKY, repointed.as_str())]);
    world
        .git
        .set_branch_dir(&app_dir(), &[(FLAKY, was.as_str())]);
    world
        .git
        .set_dir_at(&base, &app_dir(), &[(FLAKY, was.as_str())]);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    // Main deleted it; the branch kept the old copy.
    let world = World::new();
    let old = world.ticket(TicketKind::Task, &[]);
    world.store.close_ticket(old).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let was = format!("{old}\n");
    world.git.set_main_dir(&app_dir(), &[]);
    world
        .git
        .set_branch_dir(&app_dir(), &[(FLAKY, was.as_str())]);
    world
        .git
        .set_dir_at(&base, &app_dir(), &[(FLAKY, was.as_str())]);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
}

#[test]
fn a_main_that_cannot_be_read_stops_the_gate_instead_of_passing_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = format!("{ticket}\n");
    world
        .git
        .set_branch_dir(&app_dir(), &[(FLAKY, text.as_str())]);
    world.git.set_main_unreadable(true);

    let result = merge_checked(&world).run(ticket);

    assert!(result.is_err(), "{result:?}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn main_entries_naming_an_open_ticket_are_recorded_for_status_to_filter() {
    let world = World::new();
    let fixing = listed(&world);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = format!("{fixing}\n");
    let entries = [(FLAKY, text.as_str())];
    assert_eq!(
        merge_with(&world, ticket, &entries, &entries),
        Outcome::Done
    );
    let held = world.store.stale_quarantine().unwrap();
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].ticket, fixing);
}
