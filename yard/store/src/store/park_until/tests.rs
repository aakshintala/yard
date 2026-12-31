//! Store-local stale-snapshot protection for pending triggers.

use crate::store::testing::{store, ticket};

#[test]
fn ticket_triggers_read_named_records_after_the_baseline() {
    use super::{Pending, Stands, Trigger, Until, When};
    use crate::values::step::ParkReason;
    use serde_json::json;
    use std::collections::BTreeSet;

    let (mut store, _) = store();
    let stopped = ticket(&store, "stopped", &[]).id;
    let watched = ticket(&store, "watched", &[]).id;
    let before = store
        .append_event(watched, "parked", &json!({"reason": "ci_failed"}))
        .unwrap();
    let pending = Pending {
        ticket: stopped,
        by: "flywheel".into(),
        until: Until {
            held: 0,
            trigger: String::new(),
            set_seq: before.seq,
            set_post: 0,
            set_at: 0,
        },
        met: false,
        skip_parks: None,
    };
    for _ in 0..130 {
        store
            .append_event(watched, "parked", &json!({"reason": "job_failed"}))
            .unwrap();
        store.append_event(watched, "padding", &json!({})).unwrap();
    }
    let parked = When::Shared(Trigger::Parked(watched, Some(ParkReason::CiFailed)));
    assert!(matches!(
        store.stands(&pending, &parked, &BTreeSet::new()).unwrap(),
        Stands::Waiting
    ));
    store
        .append_event(watched, "parked", &json!({"reason": "ci_failed"}))
        .unwrap();
    store.append_event(watched, "unparked", &json!({})).unwrap();
    let operation = crate::store::testing::count_operation(&mut store);
    assert!(matches!(
        store.stands(&pending, &parked, &BTreeSet::new()).unwrap(),
        Stands::Fired
    ));
    assert!(matches!(
        store
            .stands(&pending, &When::Unparked(watched), &BTreeSet::new())
            .unwrap(),
        Stands::Fired
    ));
    assert!(operation.taken().event_rows <= 131);
}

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
