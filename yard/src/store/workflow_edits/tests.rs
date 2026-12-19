use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::store::testing::{store, ticket};

/// A ticket whose close parked `workflow_edit`, holding `commit`, in a
/// store that reads `remote` as the head of every ref it asks for.
fn held_close(remote: Option<&str>) -> (Store, TicketId, Arc<Mutex<Vec<String>>>) {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (log, head) = (asked.clone(), remote.map(|sha| CommitSha(sha.to_string())));
    let store = store.with_branch_heads(Arc::new(move |_, branch| {
        log.lock().unwrap().push(branch.to_string());
        Ok(head.clone())
    }));
    store
        .append_event(id, CLOSE_HELD, &json!({"commit": "saved-1", "paths": []}))
        .unwrap();
    let parked =
        json!({"step": "after_merge", "reason": "workflow_edit", "seen": "held", "logs": []});
    store.append_event(id, "parked", &parked).unwrap();
    (store, id, asked)
}

/// A held close's hand push is recorded as a branch push is: the sha `yardd`
/// read on `refs/yard/closed/<ticket>` is on the unpark, with the text.
#[test]
fn an_unpark_after_a_held_close_hand_push_records_its_sha() {
    let (store, id, asked) = held_close(Some("saved-1"));
    let row = store
        .unpark_why(id, "switchyard", false, Some("pushed by hand"), || Ok(()))
        .unwrap();
    assert_eq!(row.payload["pushed"], "saved-1");
    assert_eq!(row.payload["ruling"], "pushed by hand");
    let closed = crate::ports::git::closed_ref(id);
    assert_eq!(*asked.lock().unwrap(), [closed]);
}

/// Nothing pushed, or something else on the ref: the unpark goes on, as
/// before, and records no sha it did not see.
#[test]
fn an_unpark_after_a_held_close_with_nothing_pushed_records_no_sha() {
    for remote in [None, Some("elsewhere")] {
        let (store, id, _) = held_close(remote);
        let row = store
            .unpark_why(id, "switchyard", false, Some("closing anyway"), || Ok(()))
            .unwrap();
        assert!(row.payload.get("pushed").is_none(), "{:?}", row.payload);
    }
}

/// A role's unpark with a ruling of a pushed `workflow_edit` park succeeds
/// and the ruling is the reason (t-1061).
#[test]
fn a_ruling_unparks_a_pushed_workflow_edit_park() {
    let (store, id, _) = held_close(Some("c1"));
    let held = json!({"commit": "c1", "branch": "yard/t-1", "paths": [], "permissions": [], "question": null, "remote": null});
    store.append_event(id, PUSH_HELD, &held).unwrap();
    let parked = json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
    store.append_event(id, "parked", &parked).unwrap();
    let result = store.unpark_with_ruling(
        id,
        crate::store::DecisionKind::Role,
        "coordinator",
        "pushed it",
        None,
        None,
        false,
        None,
        || Ok(()),
    );
    assert!(result.is_ok(), "{result:?}");
}
