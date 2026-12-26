//! Imported work placed at check without a recorded build (t-1895).

use super::*;

#[test]
fn imported_ticket_checks_and_reviews_the_worktree_head() {
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some("yard/imported".to_string()),
        ..Moved::default()
    });
    world.git.set_head(sha("imported-head"));
    place_at(&world, ticket, "check", "Check the imported work.");

    let outcome = drive(&world, ticket);
    assert_eq!(outcome, Outcome::Done);
    let rows = world.store.events(ticket).unwrap();
    let at = |name: &str| rows.iter().position(|row| row.name == name).unwrap();
    assert!(at("ticket.placed") < at("claim.done"));
    assert!(at("claim.done") < at("worktree.moved"));
    assert!(at("worktree.moved") < at("check.done"));
    assert!(at("check.done") < at("review.done"));
    assert_eq!(
        rows[at("worktree.moved")].payload["commit"],
        "imported-head"
    );
    assert_eq!(rows[at("check.done")].payload["commit"], "imported-head");
    assert_eq!(rows[at("review.done")].payload["commit"], "imported-head");
    assert!(
        !rows
            .iter()
            .any(|row| row.name == "build.done" || row.name == "fix.done")
    );
}
