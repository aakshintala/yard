//! Attached sessions: a heartbeat on a topic holds activations back, and
//! attaching drops what was queued.

use super::*;

#[test]
fn restart_never_starts_a_run_beside_an_attached_session() {
    let h = harness("attach_stale_secs = 60");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.store.attach_topic(root, ROLE).unwrap();
    h.store.restart_role_activations(ROLE).unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn post_trigger_does_not_start_beside_an_attached_session() {
    let h = harness("attach_stale_secs = 60\nwake_on = [\"post:post\"]");
    let root = h.post(ROLE, "owner", PostKind::Post, None);
    h.store.attach_topic(root, ROLE).unwrap();
    h.post("owner", ROLE, PostKind::Post, Some(root));
    let started = h.tick();
    assert!(started.is_empty(), "started {started:?}: {:?}", h.rows());
}

#[test]
fn attaching_withdraws_queued_post_triggers_for_the_thread() {
    let h = harness("attach_stale_secs = 60\nwake_on = [\"post:post\"]");
    let root = h.post("owner", "all", PostKind::Post, None);
    let reply = h.post("owner", ROLE, PostKind::Post, Some(root));
    assert!(
        h.rows()
            .iter()
            .any(|row| row.subject == format!("due:P-{root}"))
    );
    assert!(
        h.rows()
            .iter()
            .any(|row| row.subject == format!("due:P-{reply}"))
    );
    h.store.attach_topic(root, ROLE).unwrap();
    assert!(h.rows().is_empty());
    assert!(h.tick().is_empty());
}

#[test]
fn a_typed_answer_note_does_not_trigger_on_an_attached_topic() {
    let h = harness("attach_stale_secs = 60\nwake_on = [\"post:post\"]");
    let root = h.post(ROLE, "owner", PostKind::Question, None);
    h.store.attach_topic(root, ROLE).unwrap();
    h.store.before_answer("surveyor", || {
        h.post("owner", ROLE, PostKind::Post, Some(root))
    });
    assert!(h.rows().is_empty());
    assert!(h.tick().is_empty());
}

#[test]
fn a_reply_in_an_attached_topic_starts_nothing_until_the_heartbeat_is_stale() {
    let h = harness("attach_stale_secs = 60");
    let root = h.post("owner", "surveyor", PostKind::Post, None);
    h.store.attach_topic(root, ROLE).unwrap();
    let tagged = h.store.new_post_tagged(
        &NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: "over to you".to_string(),
        },
        &[ROLE.to_string()],
    );
    tagged.unwrap();
    assert!(h.rows().is_empty());
    let refused = h.store.attach_topic(root, "switchyard").unwrap_err();
    assert!(refused.to_string().contains(ROLE));
    h.clock.advance(Duration::from_secs(61));
    h.post("owner", ROLE, PostKind::Post, Some(root));
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("topic:{root}"));
}

#[test]
fn an_owners_reply_in_a_park_topic_with_a_session_attached_starts_nothing() {
    let h = harness("attach_stale_secs = 60");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.store.stop_activation(id).unwrap();
    h.tick();
    let topic = h.store.old_park_root(t1).unwrap();
    h.store.attach_topic(topic, ROLE).unwrap();
    h.post("owner", ROLE, PostKind::Post, Some(topic));
    assert_eq!(h.rows().len(), 1, "{:?}", h.rows());
    h.clock.advance(Duration::from_secs(61));
    h.post("owner", ROLE, PostKind::Post, Some(topic));
    assert_eq!(h.rows().len(), 2);
}

#[test]
fn a_manual_start_on_an_attached_topic_is_refused_until_the_heartbeat_goes_stale() {
    let h = harness("attach_stale_secs = 60");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.store.attach_topic(root, ROLE).unwrap();
    assert!(h.rows().is_empty());
    let subject = Subject::of(SubjectKind::Topic, Some(root));
    let error = h
        .store
        .start_activation(ROLE, subject, "owner")
        .unwrap_err();
    assert!(error.to_string().contains("attached"), "{error}");
    assert!(h.rows().is_empty() && h.tick().is_empty());
    h.clock.advance(Duration::from_secs(61));
    h.store.start_activation(ROLE, subject, "owner").unwrap();
    assert_eq!(h.tick().len(), 1);
}

#[test]
fn a_reply_to_an_owners_ticketless_note_while_it_runs_starts_no_second_on_the_topic() {
    let h = harness("");
    h.jobs.hold(true);
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).subject, format!("post:{note}"));
    h.post("owner", ROLE, PostKind::Post, Some(note));
    let [row] = h.rows().try_into().unwrap();
    // The reply is an event on the running subject, sent to it.
    assert!(waits_to_be_sent(&h.store, &row), "{row:?}");
    assert_eq!(h.tick().len(), 0);
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn attaching_drops_the_queued_activations_of_the_threads_posts_and_park() {
    let h = harness("");
    let note = h.post("owner", ROLE, PostKind::Post, None);
    assert_eq!(h.rows()[0].subject, format!("post:{note}"));
    h.store.attach_topic(note, ROLE).unwrap();
    assert!(h.rows().is_empty() && h.tick().is_empty());
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    assert_eq!(h.rows().len(), 1);
    let topic = h.store.old_park_root(t1).unwrap();
    h.store.attach_topic(topic, ROLE).unwrap();
    assert!(h.rows().is_empty() && h.tick().is_empty());
}

#[test]
fn an_activation_that_ends_after_an_attach_starts_no_restart_or_follow_up() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.post("surveyor", "", PostKind::Post, Some(root));
    assert!(waits_to_be_sent(&h.store, &h.row(id)));
    h.store.attach_topic(root, ROLE).unwrap();
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    // Unsettled, with an event while it ran, and nothing starts.
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.rows().len(), 1);
    assert!(h.alerts().is_empty());
}
