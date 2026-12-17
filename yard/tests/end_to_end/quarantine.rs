//! t-978: before it files a flake ticket, the conductor reads the quarantine
//! list on main as it is now, not the branch's. A test main lists under an
//! open ticket files nothing; the sighting is noted on that ticket.

use super::*;
use yard::config::QUARANTINE_LIST;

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

/// The quarantine list naming `FLAKY` under `ticket`.
fn list(ticket: TicketId) -> String {
    format!("# Flaky tests\n\nwidgets::other t-1\n{FLAKY} {ticket}\n")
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
    // The branch was cut before the line landed: its own list lacks it.
    world
        .git
        .set_branch_text(QUARANTINE_LIST, "# Flaky tests\n");
    world.git.set_main_text(QUARANTINE_LIST, &list(fixing));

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
    world.git.set_main_text(QUARANTINE_LIST, &list(fixing));

    sight_twice(&world);

    assert_eq!(flake_tickets(&world), [format!("Flaky test: {FLAKY}")]);
    assert!(noted(&world, fixing).is_empty());
}

#[test]
fn a_line_whose_ticket_is_not_found_quarantines_nothing() {
    let world = World::new();
    world
        .git
        .set_main_text(QUARANTINE_LIST, &list(TicketId(999)));

    sight_twice(&world);

    assert_eq!(flake_tickets(&world), [format!("Flaky test: {FLAKY}")]);
}

#[test]
fn when_main_cannot_be_read_the_branchs_own_list_quarantines() {
    let world = World::new();
    let fixing = listed(&world);
    world.git.set_main_unreadable(true);
    world.git.set_branch_text(QUARANTINE_LIST, &list(fixing));

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}

#[test]
fn when_main_has_no_list_the_branchs_own_list_quarantines() {
    let world = World::new();
    let fixing = listed(&world);
    // Main answers, with no such file: that is not a list that clears the test.
    world.git.set_branch_text(QUARANTINE_LIST, &list(fixing));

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
        .set_branch_text(QUARANTINE_LIST, "# Flaky tests\n");
    for sighted in ["c1", "c2"] {
        let sighted = CommitSha(sighted.to_string());
        world
            .git
            .set_text_at(&sighted, QUARANTINE_LIST, &list(fixing));
    }

    sight_twice(&world);

    assert!(flake_tickets(&world).is_empty());
    assert_eq!(noted(&world, fixing).len(), 2);
}
