//! Token authority across dispatcher parks and stops. Edit for these scenarios.
use crate::store::testing::TicketEvents;
use crate::store::testing::store;
use crate::store::{NewToken, Store};
use crate::types::TicketId;
use serde_json::json;
const LEASE: std::time::Duration = std::time::Duration::from_secs(60);
fn new(identity: &str, hash: &str) -> NewToken {
    NewToken {
        identity: identity.to_string(),
        hash: hash.to_string(),
        scope: json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    }
}

fn lane(store: &Store, ticket: TicketId, holder: &str, hash: &str) -> i64 {
    store.issue_lane_token(ticket, holder, hash).unwrap().id
}

fn works(store: &Store, id: i64) -> bool {
    store.token_used(id, "socket:1").unwrap()
}

#[test]
fn a_park_keeps_the_claim_so_a_token_minted_for_it_works_until_the_lease_ends() {
    let (store, clock) = store();
    let t = crate::store::testing::ticket(&store, "a", &[]).id;
    store.claim(t, "run@box", LEASE).unwrap();
    let old = lane(&store, t, "run@box", "h1");
    crate::dispatcher::park_here(
        &store,
        t,
        crate::conductor::ParkReason::JobFailed,
        "the build failed".to_string(),
    )
    .unwrap();
    let new = lane(&store, t, "run@box", "h2");
    assert_ne!(old, new);
    assert!(works(&store, new));
    assert!(works(&store, old));
    clock.advance(LEASE);
    assert!(!works(&store, new));
}

#[test]
fn a_stop_revokes_the_lanes_tokens_and_keeps_the_claim() {
    let (store, _) = store();
    let t = crate::store::testing::ticket(&store, "a", &[]).id;
    let other = crate::store::testing::ticket(&store, "b", &[]).id;
    store.claim(t, "run@box", LEASE).unwrap();
    store.claim(other, "run@box", LEASE).unwrap();
    let id = lane(&store, t, "run@box", "h1");
    let bystander = lane(&store, other, "run@box", "h2");
    crate::dispatcher::park_stopped(&store, t, "flywheel", "stuck".to_string()).unwrap();
    assert!(store.is_claimed(t).unwrap());
    assert!(!works(&store, id));
    assert!(works(&store, bystander));
    let row = store.token_by_hash("h1").unwrap().unwrap();
    assert_eq!(row.revoked_by.as_deref(), Some("flywheel"));
    let events = store.events(t).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "stopped");
    // The lane started after the unpark runs with a fresh token.
    let fresh = lane(&store, t, "run@box", "h3");
    assert!(works(&store, fresh));
}

#[test]
fn a_lane_token_is_not_issued_to_a_stopped_lane_or_a_claim_that_moved_on() {
    let (store, _) = store();
    let t = crate::store::testing::ticket(&store, "a", &[]).id;
    store.claim(t, "run@box", LEASE).unwrap();
    let generation = store.live_claim_gen(t).unwrap().unwrap();
    let mut issue = new("lane:t-1", "h1");
    issue.ticket = Some(t);
    issue.claim_gen = Some(generation);
    assert!(
        store
            .issue_lane_token_unless_stopped(&issue, "yardd")
            .unwrap()
            .is_some()
    );
    crate::dispatcher::park_stopped(&store, t, "flywheel", "stuck".to_string()).unwrap();
    assert!(!works(&store, 1));
    // A git call that read the claim before the stop and issues after it:
    // the claim is kept, the stop is not.
    issue.hash = "h2".to_string();
    assert!(
        store
            .issue_lane_token_unless_stopped(&issue, "yardd")
            .unwrap()
            .is_none()
    );
    assert!(store.token_by_hash("h2").unwrap().is_none());
    assert!(store.live_tokens().unwrap().is_empty());
    // Another generation of the claim is not the one the token is for.
    let other = crate::store::testing::ticket(&store, "b", &[]).id;
    store.claim(other, "run@box", LEASE).unwrap();
    let mut stale = new("lane:t-2", "h3");
    stale.ticket = Some(other);
    stale.claim_gen = Some(generation);
    assert!(
        store
            .issue_lane_token_unless_stopped(&stale, "yardd")
            .unwrap()
            .is_none()
    );
}
