//! How an activation ends: failed, blocked, waiting, timeout, stopped, and
//! a result that cannot be read yet (D-1071).

use super::*;

#[test]
fn restarting_a_post_includes_its_later_thread_posts() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("owner", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    let other = h.post("surveyor", ROLE, PostKind::Post, Some(root));
    let follow = h.post("owner", ROLE, PostKind::Post, Some(root));
    h.store.restart_role_activations(ROLE).unwrap();
    h.tick();
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Stopped));
    let jobs = h.jobs.started();
    let brief = &jobs.last().unwrap().brief;
    assert!(brief.contains(&format!("P-{follow}")), "{brief}");
    assert!(brief.contains(&format!("P-{other}")), "{brief}");
    let messages = &jobs
        .last()
        .unwrap()
        .activation
        .as_ref()
        .unwrap()
        .owner_messages;
    assert!(
        messages.iter().any(|message| message
            .starts_with(&format!("[yard] post P-{follow} by owner "))
            && message.ends_with("hello")),
        "{messages:?}"
    );
}

#[test]
fn restarting_a_role_stops_running_work_and_only_restarts_unanswered_subjects() {
    let mut h = harness("max_parallel = 3\n");
    h.jobs.hold(true);
    let first = h.post("owner", ROLE, PostKind::Post, None);
    let second = h.post("owner", ROLE, PostKind::Post, None);
    let started = h.tick();
    assert_eq!(started.len(), 2);
    let answered = started
        .iter()
        .copied()
        .find(|id| h.row(*id).subject == format!("post:{second}"))
        .unwrap();
    h.writing(Some(answered));
    h.post(ROLE, "", PostKind::Post, Some(second));
    h.writing(None);
    assert_eq!(h.store.restart_role_activations(ROLE).unwrap(), 2);
    // Repeating the request while cancellation is pending does not duplicate work.
    assert_eq!(h.store.restart_role_activations(ROLE).unwrap(), 2);
    h.tick();
    h.tick();
    let rows = h.rows();
    for id in started {
        assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    }
    let retried: Vec<_> = rows
        .iter()
        .filter(|row| row.state == ActivationState::Running)
        .collect();
    assert_eq!(retried.len(), 1);
    assert_eq!(retried[0].subject, format!("post:{first}"));
}

#[test]
fn a_restart_distinguishes_owner_replies_in_the_subject_from_other_threads() {
    for same_thread in [true, false] {
        let mut h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let other = if same_thread {
            root
        } else {
            h.post("surveyor", "owner", PostKind::Post, None)
        };
        h.post("owner", "", PostKind::Post, Some(other));
        let [run] = h.tick().try_into().unwrap();
        h.writing(Some(run));
        h.post(ROLE, "", PostKind::Post, Some(other));
        h.writing(None);
        h.store.restart_role_activations(ROLE).unwrap();
        h.tick();
        let next: Vec<_> = h
            .rows()
            .into_iter()
            .filter(|r| r.state == ActivationState::Running && r.subject == format!("topic:{root}"))
            .collect();
        assert_eq!(
            next.len(),
            usize::from(!same_thread),
            "same_thread={same_thread}"
        );
    }
}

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
/// another role and added a commitment, then exited 0 (its `STATUS:
/// BLOCKED` line is not read), ends `waiting` and is not retried.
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

/// A self-only FYI has no other recipient to wait on (finding 217).
#[test]
fn a_self_fyi_does_not_make_an_open_park_wait() {
    let mut h = harness("");
    let ticket = ticket(&h.store, "park", &[]).id;
    h.jobs.hold(true);
    h.park(ticket);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.store
        .write_post_fyi(
            &NewPost {
                sender: ROLE.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "note".to_string(),
            },
            &[],
            &[ROLE.to_string()],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    h.writing(None);
    h.jobs.hold(false);
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(retry).retry_of, Some(id));
}

/// D-1071-1: a commitment alone ends a blocked activation waiting.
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

/// An activation's text is never read for a status (roles.md section
/// 3): one that exits 0 with a last line `STATUS: BLOCKED` ends
/// `settled` when it unparked its ticket, and `unsettled` when it wrote
/// nothing.
#[test]
fn an_activation_ending_status_blocked_ends_by_the_store_alone() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        "Unparked it.\nSTATUS: BLOCKED",
    );
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));

    let t2 = ticket(&h.store, "two", &[]).id;
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        "Looked.\nSTATUS: BLOCKED",
    );
    h.park(t2);
    let [id] = h.tick().try_into().unwrap();
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(retry).retry_of, Some(id));
}

/// An `unsettled` end is restarted once by resuming the same session
/// with one line naming the subject and what would settle it; a second
/// `unsettled` end in a row posts the `activation_failed` alert.
#[test]
fn an_unsettled_end_resumes_its_session_once_with_one_line_then_alerts() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert_eq!(Some(from.0), h.row(first).handle);
    assert_eq!(
        prompt,
        format!(
            "Owner: available. Away is not approval; anything needing the owner's yes still waits.\n\n{t1}'s park is still open: unpark it, answer it, or post why you can't."
        )
    );
    let row = h.row(retry);
    assert_eq!(
        (row.retry_of, row.resumes, row.resumed),
        (Some(first), Some(first), true)
    );
    assert!(h.alerts().is_empty());
    assert!(h.tick().is_empty());
    assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.jobs.resumed().len(), 1);
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{retry}")) && alert.contains("twice"));
}

/// The one-line resume shows the session nothing new, so its cursor and
/// fixed-part hash stay as the first activation left them.
#[test]
fn an_unsettled_resume_keeps_the_sessions_cursor_and_hash() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let sid = h.row(first).session_id.unwrap();
    let (seq, hash) = {
        let s = h.store.role_session(sid).unwrap();
        (s.shown_seq, s.fixed_hash)
    };
    // A write after the first activation started.
    ticket(&h.store, "two", &[]);
    let [retry] = h.tick().try_into().unwrap();
    assert!(h.row(retry).resumed);
    let s = h.store.role_session(sid).unwrap();
    assert_eq!((s.shown_seq, s.fixed_hash), (seq, hash));
}

/// The one-line resume shows no decision, so its decision horizon is the
/// first activation's, and a decision recorded between them is guarded
/// until read.
#[test]
fn an_unsettled_resume_keeps_the_decision_horizon() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let seen = h.store.seen_at_of(first);
    assert!(seen.is_some());
    h.decide(t1, "Cut it.");
    let [retry] = h.tick().try_into().unwrap();
    assert!(h.row(retry).resumed);
    assert_eq!(h.store.seen_at_of(retry), seen);
    // The retry's own decision is refused until it reads the earlier one.
    h.writing(Some(retry));
    let refused =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.decide(t1, "Keep it.")));
    assert!(refused.is_err());
}

/// F-5122: the resumed process can record a decision as soon as it
/// runs, so its horizon is the earlier activation's before the resume
/// is launched, not after.
#[test]
fn an_unsettled_resume_has_the_decision_horizon_before_it_launches() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let seen = h.store.seen_at_of(first);
    h.decide(t1, "Cut it.");
    h.jobs.on_resume(|| panic!("launching"));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.tick()));
    assert!(stopped.is_err());
    let retry = h.rows().into_iter().find(|row| row.retry_of == Some(first));
    assert_eq!(h.store.seen_at_of(retry.unwrap().id), seen);
}

/// F-5122: a resume that does not launch starts fresh with the horizon
/// a fresh start has, not the earlier activation's.
#[test]
fn a_refused_one_line_resume_starts_fresh_with_its_own_horizon() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let seen = h.store.seen_at_of(first);
    h.decide(t1, "Cut it.");
    h.jobs.refuse_resumes();
    let [fresh] = h.tick().try_into().unwrap();
    assert!(!h.row(fresh).resumed);
    assert_ne!(h.store.seen_at_of(fresh), seen);
}

/// The resume of an `unsettled` end that fails after it launched starts
/// fresh, as a failed resume does; that fresh start's failure is the
/// second in a row.
#[test]
fn a_failed_resume_of_an_unsettled_end_starts_fresh_once() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [resumed] = h.tick().try_into().unwrap();
    assert!(h.row(resumed).resumed);
    let [fresh] = h.tick().try_into().unwrap();
    assert_eq!(h.row(resumed).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(fresh).retry_of, Some(resumed));
    assert!(!h.row(fresh).resumed);
    assert_eq!(h.jobs.resumed().len(), 1);
    assert!(h.alerts().is_empty());
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{fresh}")) && alert.contains("twice"));
}

/// The fake runner is told the job failed, as a non-zero exit is: the
/// activation ends `failed` and is retried, whatever it wrote.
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
    h.store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            ..reply.clone()
        })
        .unwrap();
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
fn an_owner_answer_to_a_roles_question_starts_the_role_with_the_answer_as_subject() {
    let h = harness("");
    let question = h.post(ROLE, "owner", PostKind::Question, None);
    let answer = h
        .store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question),
            body: "yes".to_string(),
        })
        .unwrap()
        .id;
    h.tick();
    let subjects: Vec<_> = h.rows().iter().map(|r| r.subject.clone()).collect();
    assert!(subjects.contains(&format!("post:{answer}")), "{subjects:?}");
}

/// `sender`'s `kind` post to `to`, a reply to `reply_to`.
fn reply_to_role(h: &Harness, sender: &str, to: &str, kind: PostKind, reply_to: i64) -> i64 {
    h.store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind,
            ticket: None,
            reply_to: Some(reply_to),
            body: "text".to_string(),
        })
        .unwrap()
        .id
}

#[test]
fn an_owner_decision_in_a_thread_starts_the_role_with_the_decision_as_subject() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    let reply = h.post("surveyor", ROLE, PostKind::Post, Some(root));
    h.tick();
    let decision = reply_to_role(&h, "owner", ROLE, PostKind::Decision, reply);
    let subjects: Vec<_> = h.rows().iter().map(|r| r.subject.clone()).collect();
    assert!(
        subjects.contains(&format!("post:{decision}")),
        "{subjects:?}"
    );
}

#[test]
fn an_owner_answer_in_an_attached_topic_starts_nothing() {
    let h = harness("attach_stale_secs = 60");
    let question = h.post(ROLE, "owner", PostKind::Question, None);
    h.store.attach_topic(question, ROLE).unwrap();
    let before = h.rows().len();
    reply_to_role(&h, "owner", ROLE, PostKind::Answer, question);
    assert_eq!(h.rows().len(), before);
}

#[test]
fn a_reply_to_a_role_in_a_settled_thread_starts_it_when_idle() {
    let h = harness("");
    let question = h.post(ROLE, "owner", PostKind::Question, None);
    reply_to_role(&h, "owner", ROLE, PostKind::Answer, question);
    for row in h.rows() {
        h.store.stop_activation(row.id).unwrap();
    }
    h.tick();
    let reply = h.post("surveyor", ROLE, PostKind::Post, Some(question));
    let queued = h
        .rows()
        .into_iter()
        .filter(|r| r.state == ActivationState::Queued);
    let subjects: Vec<_> = queued.map(|r| r.subject).collect();
    assert_eq!(subjects, vec![format!("topic:{question}")], "reply {reply}");
}

#[test]
fn a_reply_to_a_role_in_a_settled_thread_queues_it_while_the_role_is_busy() {
    let h = harness("");
    h.jobs.hold(true);
    let question = h.post(ROLE, "owner", PostKind::Question, None);
    reply_to_role(&h, "owner", ROLE, PostKind::Answer, question);
    h.tick();
    h.post("surveyor", ROLE, PostKind::Post, Some(question));
    let subjects: Vec<_> = h.rows().into_iter().map(|r| r.subject).collect();
    assert!(
        subjects.contains(&format!("topic:{question}")),
        "{subjects:?}"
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

/// A reply on a related ticket answers no batch member: the batch ends
/// unsettled and starts nothing until the next clock sweep.
#[test]
fn a_reply_outside_the_alerts_thread_starts_no_second_activation() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.jobs.hold(true);
    let alert = NewPost {
        sender: "yardd".to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Alert,
        ticket: Some(t1),
        reply_to: None,
        body: "t-1 stalled".to_string(),
    };
    h.store.new_post(&alert).unwrap();
    let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(ms as u64));
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.post_on(ROLE, "surveyor", t2);
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 1);
}
