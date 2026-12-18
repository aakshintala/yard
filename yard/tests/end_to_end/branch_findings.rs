//! t-1024: a verify's pre-existing label is checked against the merge-base.

use super::*;
use serde_json::json;

/// t-1024: a finding a verify lists as pre-existing that cites a file the
/// merge-base lacks, or a line the branch added to a file it has, stays
/// open on this ticket and files no ticket; an `elsewhere` string that does
/// so files none either, and is an open finding with the cause `branch`
/// (t-1034). A finding on code the merge-base has is still
/// filed, with the cause `older`.
#[test]
fn a_finding_on_code_the_branch_added_stays_on_the_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_branch_adds(&["app/src/ui/needs.rs", "src/widget.rs:40"]);
    verify_files(
        &world,
        &[
            "app/src/ui/needs.rs:12: the Unread section never clears",
            "src/widget.rs:40: the new loop never ends",
            "src/widget.rs:4: the widget crashes on an empty list",
        ],
        &["src/widget.rs:40-41: the new loop leaks a handle"],
        &[],
    );

    drive(&world, ticket);

    let filed = world.store.list_tickets().unwrap();
    let bodies: Vec<&str> = filed[1..].iter().map(|t| t.body.as_str()).collect();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert!(bodies[0].starts_with("src/widget.rs:4:"), "{bodies:?}");
    let findings = world.store.findings(ticket).unwrap();
    let cause = |id: i64| {
        findings
            .iter()
            .find(|f| f.id == FindingId(id))
            .unwrap()
            .cause
    };
    assert_eq!(cause(1), Cause::Implementation);
    assert_eq!(cause(2), Cause::Implementation);
    assert_eq!(cause(3), Cause::Older);
    assert_eq!(cause(4), Cause::Branch);
    // The three kept open went to a fix after the verify.
    let kinds: Vec<JobKind> = world.jobs.started().iter().map(|s| s.kind).collect();
    let verify = kinds.iter().position(|k| *k == JobKind::Verify).unwrap();
    assert!(kinds[verify..].contains(&JobKind::Fix), "{kinds:?}");
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    assert_eq!(verified.payload["open"], json!([1, 2, 4]), "{verified:?}");
    assert_eq!(
        verified.payload["causes"]["4"],
        json!("branch"),
        "{verified:?}"
    );
    let warning = verified.payload["warning"].as_str().unwrap();
    for cited in [
        "finding 1 cites code",
        "finding 2 cites code",
        "elsewhere:0 cites code",
    ] {
        assert!(warning.contains(cited), "{warning}");
    }
    assert!(!warning.contains("finding 3"), "{warning}");
}

/// t-1024: a cited range is checked whole, and every `<path>:<line>` a
/// finding cites is checked, not the first alone.
#[test]
fn a_range_and_a_second_citation_are_checked_whole() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_branch_adds(&["src/widget.rs:250", "src/new.rs:12"]);
    verify_files(
        &world,
        &[
            "src/widget.rs:1-300: the loop leaks a handle",
            "src/old.rs:4: calls src/new.rs:12, which leaks",
            "src/widget.rs:1-300000: the whole file is slow",
            "src/old.rs:4: crashes on an empty list",
        ],
        &[],
        &[],
    );

    drive(&world, ticket);

    let filed = world.store.list_tickets().unwrap();
    let bodies: Vec<&str> = filed[1..].iter().map(|t| t.body.as_str()).collect();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert!(bodies[0].starts_with("src/old.rs:4: crashes"), "{bodies:?}");
}

/// t-1024: a branch-added finding the verify gave the cause `environment`
/// takes `implementation`, so it goes to a fix and does not read as a verify
/// on a broken host that defers the rest.
#[test]
fn a_branch_added_finding_with_cause_environment_takes_implementation() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_branch_adds(&["src/widget.rs:40"]);
    let text = "src/widget.rs:40: the new loop never ends";
    world.jobs.script(
        JobKind::Behaviour,
        JobState::Succeeded,
        JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(text.to_string(), Cause::Implementation)],
            notes: Vec::new(),
        },
    );
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: vec![FindingId(1)],
            causes: vec![(FindingId(1), Cause::Environment)],
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: vec![(FindingId(1), "`cargo test`: exit 101".to_string())],
        },
    );

    drive(&world, ticket);

    let findings = world.store.findings(ticket).unwrap();
    assert_eq!(findings[0].cause, Cause::Implementation);
    let kinds: Vec<JobKind> = world.jobs.started().iter().map(|s| s.kind).collect();
    assert!(kinds.contains(&JobKind::Fix), "{kinds:?}");
}

/// t-1034: an `elsewhere` string on a line the branch added, outside the
/// round's diff, is an open finding on this ticket for its next fix round,
/// not a dropped warning; and it files no ticket.
#[test]
fn an_elsewhere_string_on_branch_code_becomes_an_open_finding() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_branch_adds(&["src/widget.rs:40"]);
    let text = "src/widget.rs:40-41: the new loop leaks a handle";
    verify_files(
        &world,
        &["src/old.rs:4: crashes on an empty list"],
        &[text],
        &[],
    );

    drive(&world, ticket);

    let filed = world.store.list_tickets().unwrap();
    assert_eq!(filed.len(), 2, "only the main-code finding is filed");
    let findings = world.store.findings(ticket).unwrap();
    assert!(
        findings.iter().any(|f| f.body == text),
        "no open finding for the branch's own line: {findings:?}"
    );
}
