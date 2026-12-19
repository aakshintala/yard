//! How an activation ends: failed, blocked, waiting, timeout, stopped, and
//! a result that cannot be read yet (D-1071).

use super::*;

#[test]
fn a_failed_job_ends_failed_and_a_topic_the_other_side_owes_ends_waiting() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.tick();
    assert_eq!(h.row(second).end_reason, Some(EndReason::Waiting));
    assert!(h.alerts().is_empty());
}

impl Harness {
    /// The role's alert to surveyor on `ticket`: a post in no thread.
    fn alert_on(&self, ticket: TicketId) -> i64 {
        let alert = NewPost {
            sender: ROLE.to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Alert,
            ticket: Some(ticket),
            reply_to: None,
            body: "The park needs a design ruling".to_string(),
        };
        self.store.new_post(&alert).unwrap().id
    }
}

/// D-1071-1, the rehearsal's case: a park activation that alerted
/// another role and added a commitment, then ended `STATUS: BLOCKED`
/// with exit 0 (a succeeded job, `record_state`), ends `waiting` and is
/// not retried.
#[test]
fn a_blocked_park_activation_that_alerted_another_role_and_committed_ends_waiting() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        "Alerted surveyor.\nSTATUS: BLOCKED",
    );
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.alert_on(t1);
    h.store
        .add_commitment(ROLE, &format!("ticket:{t1}:merged"), "check it", 30)
        .unwrap();
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    assert_eq!(h.rows().len(), 1);
    assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));
}

/// D-1071-1: a blocked activation that wrote nothing is `unsettled`,
/// retried once; one whose write was followed by a post to its role is
/// too, since what it waited on has come.
#[test]
fn a_blocked_activation_with_no_write_or_an_answer_since_ends_unsettled() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(retry).retry_of, Some(first));
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.tick();

    let t2 = ticket(&h.store, "two", &[]).id;
    h.jobs.hold(true);
    h.park(t2);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.alert_on(t2);
    h.writing(None);
    h.clock.advance(Duration::from_secs(60));
    h.post_on("surveyor", ROLE, t2);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
}

/// D-1071-1: a commitment alone, about the subject, ends a blocked
/// activation `waiting`, with no retry.
#[test]
fn a_blocked_activation_that_only_committed_ends_waiting() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.store
        .add_commitment(ROLE, &format!("ticket:{t1}:merged"), "check it", 30)
        .unwrap();
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    assert_eq!(h.rows().len(), 1);
}

/// A post to the role written in the same millisecond after the
/// activation's own post is an answer that arrived since it.
#[test]
fn a_post_to_the_role_in_the_same_millisecond_after_its_write_is_an_answer() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.alert_on(t1);
    h.writing(None);
    h.post_on("surveyor", ROLE, t1);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
}

/// The same, when the activation's only write is a commitment.
#[test]
fn a_post_to_the_role_in_the_same_millisecond_after_a_commitment_is_an_answer() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.store
        .add_commitment(ROLE, &format!("ticket:{t1}:merged"), "check it", 30)
        .unwrap();
    h.writing(None);
    h.post_on("surveyor", ROLE, t1);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
}

/// D-1071-1: `BLOCKED: environment:` fails the job (`record_state`), and
/// the activation ends `failed` and is retried, whatever it wrote.
#[test]
fn a_blocked_environment_activation_ends_failed_and_retries() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Failed,
        JobOutput::None,
        "BLOCKED: environment: the disk is full",
    );
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.post_on(ROLE, "surveyor", t1);
    h.writing(None);
    h.jobs.hold(false);
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(retry).retry_of, Some(id));
}

#[test]
fn a_reply_to_the_owners_note_ends_waiting_though_nothing_needs_the_owner() {
    let h = harness("");
    let root = h.post("owner", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    h.tick();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    // The owner's reply starts the role on the topic.
    h.post("owner", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).subject, format!("topic:{root}"));
    h.post(ROLE, "", PostKind::Post, Some(root));
    assert!(h.store.topic(root).unwrap().needs("owner").is_none());
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    assert!(h.alerts().is_empty());
}

#[test]
fn a_reply_to_the_owner_still_ends_waiting_after_another_role_posts_to_all() {
    let h = harness("");
    let root = h.post("owner", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    h.tick();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    // The owner's reply starts the role on the topic.
    h.post("owner", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).subject, format!("topic:{root}"));
    // The role replies and tags a second role in.
    let reply = NewPost {
        sender: ROLE.to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "hello".to_string(),
    };
    h.store
        .new_post_tagged(&reply, &["surveyor".to_string()])
        .unwrap();
    // The second role answers all before the first activation exits.
    h.post("surveyor", "", PostKind::Post, Some(root));
    let topic = h.store.topic(root).unwrap();
    assert!(topic.waiting_on(ROLE).is_none());
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    assert!(h.alerts().is_empty());
}

#[test]
fn activation_max_minutes_stops_the_job_as_timeout() {
    let h = harness("activation_max_minutes = 10");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.clock.advance(Duration::from_secs(9 * 60));
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Running);
    h.clock.advance(Duration::from_secs(60));
    let [restart] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Timeout));
    assert_eq!(h.jobs.stopped(), vec![h.row(id).job_key()]);
    assert_eq!(h.row(restart).retry_of, Some(id));
}

#[test]
fn stop_ends_it_stopped_with_no_restart_and_a_later_event_starts_one() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.store.stop_activation(id).unwrap();
    assert!(h.tick().is_empty());
    let row = h.row(id);
    assert_eq!(row.end_reason, Some(EndReason::Stopped));
    assert_eq!(h.jobs.stopped(), vec![row.job_key()]);
    assert!(h.alerts().is_empty());
    assert_eq!(h.rows().len(), 1);
    h.post("surveyor", "", PostKind::Post, Some(root));
    let [next] = h.rows()[1..].to_vec().try_into().unwrap();
    assert_eq!(
        (next.subject, next.retry_of),
        (format!("topic:{root}"), None)
    );
}

#[test]
fn a_job_that_finished_before_yardd_saw_the_limit_is_not_a_timeout() {
    let h = harness("activation_max_minutes = 10");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
    h.jobs.hold(false);
    h.clock.advance(Duration::from_secs(20 * 60));
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    assert!(h.jobs.stopped().is_empty());
    assert_eq!(h.rows().len(), 1, "no retry");
}

#[test]
fn a_result_that_cannot_be_read_leaves_it_running_until_it_can() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.jobs.fail_next_result();
    assert!(h.tick().is_empty());
    let row = h.row(id);
    assert_eq!((row.state, row.tokens), (ActivationState::Running, None));
    h.tick();
    let row = h.row(id);
    assert_eq!(row.state, ActivationState::Ended);
    assert_eq!((row.tokens, row.usage.as_deref()), (Some(100), None));
    assert!(row.log.is_some());
}

#[test]
fn a_stop_whose_result_cannot_be_read_is_ended_when_it_can() {
    let h = harness("");
    h.jobs.hold(true);
    h.jobs.use_tokens(Some(40));
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.store.stop_activation(id).unwrap();
    h.jobs.fail_next_result();
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Running);
    h.tick();
    let row = h.row(id);
    assert_eq!(
        (row.end_reason, row.tokens),
        (Some(EndReason::Stopped), Some(40))
    );
    assert_eq!(row.usage, None);
}

#[test]
fn a_park_activation_waiting_on_a_topic_it_opened_ends_waiting() {
    let h = harness("");
    h.jobs.hold(true);
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    // It passes the question on, to a role that owes the next post.
    h.post_on(ROLE, "surveyor", t1);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    assert!(h.alerts().is_empty());
    assert_eq!(h.rows().len(), 1, "waiting is not retried");
}

#[test]
fn a_job_the_supervisor_cancelled_while_yardd_was_down_ends_as_a_timeout() {
    let h = harness("activation_max_minutes = 10");
    let note = "worked\nyard: the job ran past its timeout of 660 s and was cancelled\n";
    h.jobs
        .script_text(JobKind::Activation, JobState::Failed, JobOutput::None, note);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.clock.advance(Duration::from_secs(11 * 60));
    let [restart] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Timeout));
    assert_eq!(h.row(restart).retry_of, Some(id));
}
