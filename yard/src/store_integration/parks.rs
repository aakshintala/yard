//! Yard-facing store scenarios. Edit for integration coverage, not SQL invariants.

use crate::store::{EventRow, ParkRouting, Store};
use crate::types::TicketId;
use serde_json::json;

fn park(store: &Store, id: TicketId, reason: &str, seen: &str) -> EventRow {
    let payload = json!({"step": "build", "reason": reason, "seen": seen, "logs": []});
    store.append_event(id, "parked", &payload).unwrap()
}

fn routing(roles: &[&str], workflows: &[&str], parks: &[(&str, &str)]) -> ParkRouting {
    ParkRouting {
        roles: roles.iter().map(|role| role.to_string()).collect(),
        parks: parks
            .iter()
            .map(|(reason, role)| (reason.to_string(), role.to_string()))
            .collect(),
        workflows: workflows.iter().map(|role| role.to_string()).collect(),
        ..crate::store::testing::routing()
    }
}

/// D-1064-1: a park wakes its taker, the repo's role, and the improve
/// run's `parks` input of each role (`improve::input_text`) holds the
/// parks of its own repo and none of the other's.
#[test]
fn each_roles_improve_parks_input_holds_only_its_own_repos_parks() {
    let activating = || crate::store::Activating {
        wake_on: Vec::new(),
        max_parallel: 4,
        max_tokens_per_day: None,
        improve_every_hours: 0,
        always_max_bytes: 8000,
    };
    let mut routed = routing(&["alpha", "beta"], &[], &[]);
    routed.repo_roles = [
        ("example/a".to_string(), "alpha".to_string()),
        ("example/b".to_string(), "beta".to_string()),
    ]
    .into();
    routed.activating = [
        ("alpha".to_string(), activating()),
        ("beta".to_string(), activating()),
    ]
    .into();
    let store = crate::store::testing::store().0.with_routing(routed);
    let mut a = crate::store::testing::new_ticket("a stopped", &[]);
    a.repo = "example/a".to_string();
    let mut b = crate::store::testing::new_ticket("b stopped", &[]);
    b.repo = "example/b".to_string();
    let a = store.new_ticket_by(Some("owner"), &a).unwrap().id;
    let b = store.new_ticket_by(Some("owner"), &b).unwrap().id;
    park(&store, a, "too_big", "big");
    park(&store, b, "too_big", "big");
    let input = |role: &str| crate::improve::input_text(&store, role, "parks").unwrap();
    let (alpha, beta) = (input("alpha"), input("beta"));
    assert!(
        alpha.contains(&format!("{a} ")) && !alpha.contains(&format!("{b} ")),
        "{alpha}"
    );
    assert!(
        beta.contains(&format!("{b} ")) && !beta.contains(&format!("{a} ")),
        "{beta}"
    );
}
