use super::*;
use crate::store::journal::tests::running;
use crate::store::testing::store;

fn ask(activation: i64) -> PermissionAsk {
    PermissionAsk {
        activation,
        tool: "Bash".to_string(),
        input: r#"{"command":"git push --force"}"#.to_string(),
        removed: 2,
        reason: "I need to push the fix".to_string(),
        session: Some("s-1".to_string()),
        input_hash: "abc".to_string(),
    }
}

fn waiting(asked: Asked) -> PermissionRequest {
    match asked {
        Asked::Waiting(request) => *request,
        Asked::OverLimit => panic!("refused for the limit"),
    }
}

#[test]
fn an_ask_stores_the_request_and_a_post_to_the_owner() {
    let (store, _) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    let request = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    assert_eq!(request.state, "waiting");
    assert_eq!(request.removed, 2);
    assert_eq!(request.role, "flywheel");
    assert_eq!(request.expires_at.0 - request.asked_at.0, 600_000);
    let post = store.post(request.post.unwrap()).unwrap();
    assert_eq!(post.kind, PostKind::Permission);
    assert_eq!(
        (post.sender.as_str(), post.addressee.as_str()),
        ("flywheel", "owner")
    );
    assert!(post.body.contains("2 values hidden"), "{}", post.body);
    let topic = store.topic(post.id).unwrap();
    assert!(topic.open);
    // Its card is gone, so it puts nothing in Needs you (t-1184).
    assert!(topic.needs("owner").is_none());
    let events = store.permission_events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "permission.asked");
    assert_eq!(events[0].1["tool"], "Bash");
    assert_eq!(events[0].1["input_hash"], "abc");
    assert_eq!(events[0].1["activation"], activation);
}

#[test]
fn two_asks_from_one_turn_are_two_requests() {
    let (store, _) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    let first = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    let second = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    assert_ne!(first.id, second.id);
    assert_ne!(first.post, second.post);
}

#[test]
fn an_answer_is_taken_once_and_closes_the_topic() {
    let (store, clock) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    let request = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    clock.advance(std::time::Duration::from_millis(1_500));
    let answered = store
        .answer_permission(request.id, false, Some("not today"), "owner")
        .unwrap();
    assert_eq!(answered.state, "denied");
    assert_eq!(answered.note.as_deref(), Some("not today"));
    let topic = store.topic(request.post.unwrap()).unwrap();
    assert!(!topic.open);
    assert!(topic.needs("owner").is_none());
    let again = store.answer_permission(request.id, true, None, "owner");
    assert!(matches!(again, Err(StoreError::PermissionAnswered(id)) if id == request.id));
    let events = store.permission_events().unwrap();
    assert_eq!(events[1].0, "permission.answered");
    assert_eq!(events[1].1["answer"], "deny");
    assert_eq!(events[1].1["by"], "owner");
    assert_eq!(events[1].1["waited_ms"], 1_500);
}

#[test]
fn an_allow_keeps_no_note() {
    let (store, _) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    let request = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    let answered = store
        .answer_permission(request.id, true, Some("x"), "owner")
        .unwrap();
    assert_eq!((answered.state.as_str(), answered.note), ("allowed", None));
}

#[test]
fn an_expired_request_refuses_an_answer_and_says_why() {
    let (store, _) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    let request = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    let expired = store
        .expire_permission(request.id, ExpiredWhy::Timeout)
        .unwrap()
        .unwrap();
    assert_eq!(
        (expired.state.as_str(), expired.why.as_deref()),
        ("expired", Some("timeout"))
    );
    assert_eq!(
        store
            .expire_permission(request.id, ExpiredWhy::Timeout)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.answer_permission(request.id, true, None, "owner"),
        Err(StoreError::PermissionAnswered(_))
    ));
    assert!(!store.topic(request.post.unwrap()).unwrap().open);
    let events = store.permission_events().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].0, "permission.expired");
    assert_eq!(events[1].1["why"], "timeout");
}

/// An owner's answer past the deadline, before anything polled, is refused
/// and the request is kept as expired with `why` `timeout`.
#[test]
fn a_late_answer_before_any_poll_is_refused_and_records_the_timeout() {
    let (store, clock) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    let request = waiting(store.ask_permission(&ask(activation), 600_000, 5).unwrap());
    clock.advance(std::time::Duration::from_millis(600_000));
    assert!(matches!(
        store.answer_permission(request.id, true, None, "owner"),
        Err(StoreError::PermissionAnswered(id)) if id == request.id
    ));
    let kept = store.permission_request(request.id).unwrap();
    assert_eq!(
        (kept.state.as_str(), kept.why.as_deref()),
        ("expired", Some("timeout"))
    );
    assert!(!store.topic(request.post.unwrap()).unwrap().open);
    let events = store.permission_events().unwrap();
    assert_eq!(
        events.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        ["permission.asked", "permission.expired"]
    );
    assert_eq!(events[1].1["why"], "timeout");
}

/// `yardd` expires a request past its wait on its own tick, with no client
/// polling it.
#[test]
fn the_tick_expires_requests_past_their_wait_and_leaves_the_rest() {
    let (store, clock) = store();
    let one = running(&store, "flywheel", "topic:1", None);
    let two = running(&store, "surveyor", "topic:2", None);
    let early = waiting(store.ask_permission(&ask(one), 1_000, 5).unwrap());
    let late = waiting(store.ask_permission(&ask(two), 600_000, 5).unwrap());
    assert!(store.expire_due_permissions().unwrap().is_empty());
    clock.advance(std::time::Duration::from_millis(1_000));
    assert_eq!(store.expire_due_permissions().unwrap(), vec![early.id]);
    let early = store.permission_request(early.id).unwrap();
    assert_eq!(
        (early.state.as_str(), early.why.as_deref()),
        ("expired", Some("timeout"))
    );
    assert_eq!(store.permission_request(late.id).unwrap().state, "waiting");
    assert!(store.expire_due_permissions().unwrap().is_empty());
}

#[test]
fn expiring_an_activations_requests_leaves_the_others() {
    let (store, _) = store();
    let one = running(&store, "flywheel", "topic:1", None);
    let two = running(&store, "surveyor", "topic:2", None);
    let first = waiting(store.ask_permission(&ask(one), 600_000, 5).unwrap());
    let second = waiting(store.ask_permission(&ask(two), 600_000, 5).unwrap());
    let ids = store
        .expire_permissions(Some(one), ExpiredWhy::SessionEnded)
        .unwrap();
    assert_eq!(ids, vec![first.id]);
    assert_eq!(
        store.permission_request(second.id).unwrap().state,
        "waiting"
    );
    let ids = store.expire_permissions(None, ExpiredWhy::Restart).unwrap();
    assert_eq!(ids, vec![second.id]);
    let request = store.permission_request(second.id).unwrap();
    assert_eq!(request.why.as_deref(), Some("restart"));
}

#[test]
fn past_the_open_limit_nothing_is_stored_and_the_refusal_is_counted() {
    let (store, _) = store();
    let one = running(&store, "flywheel", "topic:1", None);
    let two = running(&store, "surveyor", "topic:2", None);
    waiting(store.ask_permission(&ask(one), 600_000, 2).unwrap());
    waiting(store.ask_permission(&ask(two), 600_000, 2).unwrap());
    let posts = |store: &Store| -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM posts", [], |row| row.get(0))
            .unwrap()
    };
    let before = posts(&store);
    assert_eq!(
        store.ask_permission(&ask(two), 600_000, 2).unwrap(),
        Asked::OverLimit
    );
    assert_eq!(posts(&store), before);
    assert_eq!(store.activation(two).unwrap().permissions_refused, 1);
    assert_eq!(store.activation(one).unwrap().permissions_refused, 0);
    let rows: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM permission_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 2);
}

#[test]
fn an_activation_not_running_asks_nothing() {
    let (store, _) = store();
    let activation = running(&store, "flywheel", "topic:1", None);
    store
        .conn
        .execute(
            "UPDATE activations SET state = 'ended', end_reason = 'settled' WHERE id = ?1",
            [activation],
        )
        .unwrap();
    assert!(store.ask_permission(&ask(activation), 600_000, 5).is_err());
}

#[test]
fn no_one_writes_a_permission_post_by_hand() {
    let (store, _) = store();
    let refused = store.new_post(&crate::store::NewPost {
        sender: "flywheel".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Permission,
        ticket: None,
        reply_to: None,
        body: "x".to_string(),
    });
    assert!(matches!(refused, Err(StoreError::PermissionByPost)));
}
