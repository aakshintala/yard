use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::store::testing::{store, ticket};

/// A ticket whose close parked `workflow_edit`, holding `commit`, in a
/// store that reads `remote` as the head of every ref it asks for.
#[test]
fn approving_an_old_permissions_card_does_not_cancel_the_current_head() {
    let (store, clock) = store();
    let id = ticket(&store, "one", &[]).id;
    let mut store = store.with_branch_heads(Arc::new(|_, _| Ok(Some(CommitSha("head-2".into())))));
    let edits = WorkflowEdits {
        paths: vec![".github/workflows/check.yml".into()],
        permissions: vec![".github/workflows/check.yml".into()],
        changes: vec![],
    };
    // Replay the two persisted held pushes, with a fix round between them.
    let mut questions = Vec::new();
    for head in ["head-1", "head-2"] {
        let question = store.ask_owner(id, &edits).unwrap();
        questions.push(question);
        store
            .append_event(
                id,
                PUSH_HELD,
                &json!({
                    "commit": head, "branch": "yard/t-1", "remote": null,
                    "paths": edits.paths, "permissions": edits.permissions, "question": question
                }),
            )
            .unwrap();
        store
            .append_event(
                id,
                "parked",
                &json!({
                    "step": "push", "reason": "workflow_edit", "seen": "held", "logs": []
                }),
            )
            .unwrap();
    }
    for question in [questions[1], questions[0]] {
        clock.advance(std::time::Duration::from_secs(1));
        let answer = store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: "A. Approve".into(),
            })
            .unwrap();
        store.record_owner_write(answer.id, "test", false).unwrap();
        if question == questions[1] {
            assert!(
                store.owner_approved(id, questions[1]).unwrap(),
                "current approval must count before the old answer"
            );
        }
    }
    let answers = store.owner_answers(YARDD).unwrap();
    assert!(answers.iter().all(|answer| answer.approves));
    for _ in 0..100 {
        store.append_event(id, "padding", &json!({})).unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    let current = answers
        .iter()
        .find(|answer| answer.post.reply_to == Some(questions[1]))
        .unwrap();
    assert!(store.workflow_approval_holds(id, &current.post).unwrap());
    assert!(operation.taken().event_rows < 10);
    eprintln!(
        "approval states: {:?}",
        answers
            .iter()
            .map(|answer| (answer.post.reply_to, answer.approves, answer.holds))
            .collect::<Vec<_>>()
    );
    let result = store.unpark_why(id, "switchyard", false, None, || Ok(()));
    assert!(result.is_ok(), "current head was approved: {result:?}");
    assert!(
        store
            .events(id)
            .unwrap()
            .iter()
            .any(|row| row.name == "push.done" && row.payload["commit"] == "head-2")
    );
}

#[test]
fn workflow_park_lookup_ignores_unrelated_history_and_release() {
    let (mut store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    store
        .append_event(
            id,
            "parked",
            &json!({"step":"push", "reason":"workflow_edit", "seen":"held", "logs":[]}),
        )
        .unwrap();
    for _ in 0..100 {
        store.append_event(id, "padding", &json!({})).unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    assert!(store.parked_workflow_edit(id).unwrap());
    assert!(operation.taken().event_rows < 10);
    store.append_event(id, "unparked", &json!({})).unwrap();
    assert!(!store.parked_workflow_edit(id).unwrap());
}

#[test]
fn withdrawing_questions_does_not_read_unrelated_history() {
    let (mut store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    for _ in 0..100 {
        store.append_event(id, "padding", &json!({})).unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    store.withdraw_permissions(id).unwrap();
    assert!(operation.taken().event_rows < 10);
}

#[test]
fn new_held_head_withdraws_the_old_question() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let store = store.with_branch_heads(Arc::new(|_, _| Ok(Some(CommitSha("head-3".into())))));
    let lease = std::time::Duration::from_secs(600);
    store.claim(id, "lane", lease).unwrap();
    let held = Held {
        ticket: id,
        holder: "lane",
        lease,
    };
    let edits = WorkflowEdits {
        paths: vec![".github/workflows/check.yml".into()],
        permissions: vec![".github/workflows/check.yml".into()],
        changes: vec![],
    };
    let first = store
        .hold_push(held, &CommitSha("head-1".into()), "branch", None, &edits)
        .unwrap()
        .unwrap();
    let second = store
        .hold_push(held, &CommitSha("head-2".into()), "branch", None, &edits)
        .unwrap()
        .unwrap();
    assert_ne!(first, second);
    assert!(matches!(
        store.refuse_settled(first),
        Err(StoreError::Settled(_))
    ));
    assert!(store.refuse_settled(second).is_ok());

    let safe = WorkflowEdits {
        permissions: vec![],
        ..edits
    };
    assert!(
        store
            .hold_push(held, &CommitSha("head-3".into()), "branch", None, &safe)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.refuse_settled(second),
        Err(StoreError::Settled(_))
    ));
    store
        .append_event(
            id,
            "parked",
            &json!({"step": "push", "reason": "workflow_edit", "seen": "held", "logs": []}),
        )
        .unwrap();
    let unpark = store
        .unpark_why(id, "switchyard", false, None, || Ok(()))
        .unwrap();
    assert_eq!(unpark.name, "unparked");
}

#[test]
fn another_question_cannot_approve_and_a_later_no_replaces_approval() {
    let (store, clock) = store();
    let id = ticket(&store, "one", &[]).id;
    let edits = WorkflowEdits {
        paths: vec![".github/workflows/check.yml".into()],
        permissions: vec![".github/workflows/check.yml".into()],
        changes: vec![],
    };
    let first = store.ask_owner(id, &edits).unwrap();
    let second = store.ask_owner(id, &edits).unwrap();
    let third = store.ask_owner(id, &edits).unwrap();
    for question in [first, second, third] {
        store
            .append_event(id, PUSH_HELD, &json!({"question": question}))
            .unwrap();
    }
    let answer = |question, body: &str| {
        clock.advance(std::time::Duration::from_secs(1));
        let post = store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: body.into(),
            })
            .unwrap();
        store.record_owner_write(post.id, "test", false).unwrap();
    };
    answer(first, "A. Approve");
    assert!(!store.owner_approved(id, second).unwrap());
    answer(second, "A. Approve");
    assert!(store.owner_approved(id, second).unwrap());
    answer(third, "B. Decline");
    assert!(!store.owner_approved(id, second).unwrap());
}

#[test]
fn later_session_answer_replaces_workflow_approval() {
    let (store, clock) = store();
    let id = ticket(&store, "one", &[]).id;
    let edits = WorkflowEdits {
        paths: vec![".github/workflows/check.yml".into()],
        permissions: vec![".github/workflows/check.yml".into()],
        changes: vec![],
    };
    let question = store.ask_owner(id, &edits).unwrap();
    store
        .append_event(id, PUSH_HELD, &json!({"question": question}))
        .unwrap();
    let answer = store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question),
            body: "A. Approve".into(),
        })
        .unwrap();
    store.record_owner_write(answer.id, "test", false).unwrap();
    assert!(store.owner_approved(id, question).unwrap());
    clock.advance(std::time::Duration::from_secs(1));
    store
        .record_owner_said(&crate::store::OwnerSaid {
            ticket: Some(id),
            topic: None,
            text: "Do not proceed.",
            recorded_by: "coordinator",
            said_at: store.now(),
        })
        .unwrap();
    assert!(!store.owner_approved(id, question).unwrap());
}

/// A remote-head read must not prevent an unrelated connection from writing.
#[test]
fn hand_push_restart_allows_writes_during_branch_read() {
    let dir = crate::store::testing::TempDir::new("workflow_edits", "restart_write");
    let path = dir.join("store.db");
    let (_, clock) = store();
    let store = Store::prepare(Store::connect(&path).unwrap(), clock)
        .unwrap()
        .with_routing(crate::store::testing::routing());
    let id = ticket(&store, "one", &[]).id;
    store
        .conn
        .execute_batch("CREATE TABLE restart_probe (value INTEGER)")
        .unwrap();
    store
        .append_event(
            id,
            PUSH_HELD,
            &json!({
                "commit": "c1", "branch": "yard/t-1", "paths": [],
                "permissions": [], "question": null, "remote": null
            }),
        )
        .unwrap();
    store
        .append_event(
            id,
            "parked",
            &json!({
                "step": "push", "reason": "workflow_edit", "seen": "held", "logs": []
            }),
        )
        .unwrap();
    let store = store.with_branch_heads(Arc::new(move |_, _| {
        let other = rusqlite::Connection::open(&path).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        let result = other.execute("INSERT INTO restart_probe VALUES (1)", []);
        assert!(
            result.is_ok(),
            "unrelated write blocked during branch read: {result:?}"
        );
        Ok(Some(CommitSha("c1".into())))
    }));
    store
        .unpark_why(id, "switchyard", false, Some("pushed by hand"), || Ok(()))
        .unwrap();
}

#[test]
fn ruling_allows_writes_during_branch_read() {
    let dir = crate::store::testing::TempDir::new("workflow_edits", "ruling_write");
    let path = dir.join("store.db");
    let (_, clock) = store();
    let store = Store::prepare(Store::connect(&path).unwrap(), clock)
        .unwrap()
        .with_routing(crate::store::testing::routing());
    let id = ticket(&store, "one", &[]).id;
    store
        .conn
        .execute_batch("CREATE TABLE ruling_probe (value INTEGER)")
        .unwrap();
    store
        .append_event(
            id,
            PUSH_HELD,
            &json!({"commit": "c1", "branch": "b", "remote": null}),
        )
        .unwrap();
    store
        .append_event(
            id,
            "parked",
            &json!({"step": "push", "reason": "workflow_edit", "seen": "held", "logs": []}),
        )
        .unwrap();
    let store = store.with_branch_heads(Arc::new(move |_, _| {
        let other = rusqlite::Connection::open(&path).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        other
            .execute("INSERT INTO ruling_probe VALUES (1)", [])
            .unwrap();
        Ok(Some(CommitSha("c1".into())))
    }));
    store
        .unpark_with_ruling(
            id,
            crate::store::DecisionKind::Role,
            "switchyard",
            "pushed",
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();
}

#[test]
fn restart_refuses_if_park_changes_during_branch_read() {
    let dir = crate::store::testing::TempDir::new("workflow_edits", "restart_changed");
    let path = dir.join("store.db");
    let (_, clock) = store();
    let store = Store::prepare(Store::connect(&path).unwrap(), clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::routing());
    let id = ticket(&store, "one", &[]).id;
    store
        .append_event(
            id,
            PUSH_HELD,
            &json!({"commit": "c1", "branch": "b", "remote": null}),
        )
        .unwrap();
    store
        .append_event(
            id,
            "parked",
            &json!({"step": "push", "reason": "workflow_edit", "seen": "held", "logs": []}),
        )
        .unwrap();
    let store = store.with_branch_heads(Arc::new(move |_, _| {
        let other = Store::prepare(Store::connect(&path).unwrap(), clock.clone()).unwrap();
        other
            .append_event(
                id,
                "parked",
                &json!({"step": "push", "reason": "workflow_edit", "seen": "new", "logs": []}),
            )
            .unwrap();
        Ok(Some(CommitSha("c1".into())))
    }));
    let error = store
        .unpark_why(id, "switchyard", false, Some("pushed"), || Ok(()))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("changed while its branch was read")
    );
    assert!(
        !store
            .events(id)
            .unwrap()
            .iter()
            .any(|row| row.name == "unparked")
    );
}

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
    let closed = crate::values::git::closed_ref(id);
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
