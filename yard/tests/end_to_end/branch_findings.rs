//! t-1024: a verify's pre-existing label is checked against the merge-base.

use super::*;
use serde_json::json;

/// t-1024: a finding a verify lists as pre-existing that cites a file the
/// merge-base lacks, or a line the branch added to a file it has, stays
/// open on this ticket and files no ticket; an `elsewhere` string that does
/// so files none either. A finding on code the merge-base has is still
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
    // The two kept open went to a fix after the verify.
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
    assert_eq!(verified.payload["open"], json!([1, 2]), "{verified:?}");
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
