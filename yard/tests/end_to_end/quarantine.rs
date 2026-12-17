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
