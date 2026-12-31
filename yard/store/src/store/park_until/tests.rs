//! Store-local stale-snapshot protection for pending triggers.

use crate::store::testing::{store, ticket};

#[test]
fn a_replaced_trigger_is_not_settled_from_a_stale_snapshot() {
    use super::Pending;
    use std::collections::BTreeSet;
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let hosts = ["a".to_string()];
    let until = store
        .check_until(id, "flywheel", "host:a:free", &hosts)
        .unwrap();
    store.set_until(id, "flywheel", &until).unwrap();
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({
                "step": "questions", "reason": "stopped", "seen": "stopped", "logs": []
            }),
        )
        .unwrap();
    store.fire_host_free("a").unwrap();
    let copied = Pending {
        ticket: id,
        by: "flywheel".to_string(),
        until,
        met: true,
        skip_parks: Some(id),
    };
    let replacement = store
        .check_until(id, "flywheel", "deploy:done", &hosts)
        .unwrap();
    store.set_until(id, "flywheel", &replacement).unwrap();
    store
        .joined(|| store.settle_until(&copied, &BTreeSet::from(["a"])))
        .unwrap();
    assert_eq!(
        store.pending_until(id).unwrap().as_deref(),
        Some("deploy:done")
    );
    assert!(
        !store
            .events(id)
            .unwrap()
            .iter()
            .any(|event| event.name == "unparked")
    );
}
