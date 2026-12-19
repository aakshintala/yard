//! Failed activations: the one retry, the "failed twice" alert, its key,
//! and what closes or answers the subject before it is raised (D-1075, t-1114).

use super::*;

/// t-1114: an activation left running across a restart of `yardd`,
/// whose job the restart cut off, ends `interrupted`: after an
/// unsettled one on the same subject it raises no "failed twice"
/// alert and is queued again.
#[test]
fn an_activation_cut_off_by_a_restart_after_an_unsettled_one_is_queued_again_with_no_alert() {
    let h = harness("");
    h.store.start_yardd_run().unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);
    // The first exits without posting: unsettled, and started again.
    let [first] = h.tick().try_into().unwrap();
    // The restart is running when yardd restarts, and its job is lost.
    h.jobs.script_cut(JobKind::Activation);
    let [second] = h.tick().try_into().unwrap();
    h.jobs.hold(true);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).state, ActivationState::Running);
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(second).retry_of, Some(first));
    restart_yardd(&h);
    h.jobs.hold(false);
    let [third] = h.tick().try_into().unwrap();
    assert_eq!(h.row(second).end_reason, Some(EndReason::Interrupted));
    assert_eq!(h.row(third).retry_of, Some(second));
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
    // A real failure after it is the second in a row: the interrupted
    // one is skipped, so it alerts (D-1114-1, 3).
    assert!(h.tick().is_empty());
    assert_eq!(h.row(third).end_reason, Some(EndReason::Unsettled));
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{third}")) && alert.contains("twice"));
}

/// A failed resume of an interrupted activation is the free one, as a
/// failed resume of a settled one: its fresh start still gets its retry.
#[test]
fn a_failed_resume_of_an_interrupted_activation_does_not_use_up_the_fresh_starts_retry() {
    let h = harness("");
    h.jobs.resumable();
    h.store.start_yardd_run().unwrap();
    h.jobs.script_cut(JobKind::Activation);
    h.jobs.hold(true);
    h.park(ticket(&h.store, "one", &[]).id);
    let [first] = h.tick().try_into().unwrap();
    restart_yardd(&h);
    h.jobs.hold(false);
    for _ in 0..2 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    let [resumed] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Interrupted));
    assert_eq!(h.row(resumed).retry_of, Some(first));
    assert!(h.row(resumed).resumed);
    let [fresh] = h.tick().try_into().unwrap();
    assert_eq!(h.row(fresh).retry_of, Some(resumed));
    // The fresh start fails: it is restarted once, and nothing alerts.
    let [again] = h.tick().try_into().unwrap();
    assert_eq!(h.row(fresh).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(again).retry_of, Some(fresh));
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
}

/// D-1114-1, 2: a job the new run saw still running, that ends lost
/// later while yardd stays up, is a real failure and alerts.
#[test]
fn a_job_that_survived_the_restart_and_is_lost_later_fails_and_alerts() {
    let h = harness("");
    h.store.start_yardd_run().unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.jobs.script_cut(JobKind::Activation);
    let [second] = h.tick().try_into().unwrap();
    h.jobs.hold(true);
    assert!(h.tick().is_empty());
    restart_yardd(&h);
    // The new run finds it still running.
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).state, ActivationState::Running);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
}

/// D-1114-1, 2: a job lost while yardd stays up is a real failure, and
/// a second one in a row still alerts.
#[test]
fn a_job_lost_while_yardd_stays_up_fails_and_a_second_alerts() {
    let h = harness("");
    h.store.start_yardd_run().unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.script_cut(JobKind::Activation);
    h.jobs.script_cut(JobKind::Activation);
    let [first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
}

/// t-1075: a ticket closed while its park activation fails a second
/// time raises no "failed twice" alert, and nothing restarts.
#[test]
fn closing_a_ticket_with_two_failed_activations_on_it_raises_no_alert() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    for _ in 0..2 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    h.store.close_ticket(t1).unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 2);
}

/// D-1075-1: a topic closed before its activation fails a second time
/// raises no alert; an open one still does.
#[test]
fn a_topic_closed_before_the_second_failure_raises_no_alert() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    for _ in 0..4 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    let [_first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));

    h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    h.tick();
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains("twice"), "{alert}");
}

impl Harness {
    /// Script `n` failed activation jobs.
    fn fail(&self, n: usize) {
        for _ in 0..n {
            self.jobs
                .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        }
    }

    /// The open "failed twice" alert keys.
    fn failed_keys(&self) -> Vec<String> {
        self.store
            .open_alert_keys(crate::store::alerts::AlertKind::ActivationFailed)
            .unwrap()
    }
}

/// D-1075-1: a park released while its activation runs raises no
/// alert on its second failure; an open one does.
#[test]
fn a_park_released_before_the_second_failure_raises_no_alert() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.fail(4);
    h.park(t1);
    h.tick();
    h.tick();
    h.tick();
    assert_eq!(h.failed_keys().len(), 1);
    h.park(t2);
    h.tick();
    h.tick();
    h.store.append_event(t2, "unparked", &json!({})).unwrap();
    h.tick();
    assert_eq!(h.failed_keys().len(), 1);
}

/// D-1075-1: a post the role answered raises no alert on a second
/// failure, and restarts nothing.
#[test]
fn a_post_answered_before_the_failure_raises_no_alert_and_restarts_nothing() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.fail(2);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert!(h.failed_keys().is_empty());
    assert_eq!(h.rows().len(), 1);
}

/// D-1075-1: a ticket closed while the first activation runs gets no
/// restart when it fails.
#[test]
fn a_ticket_closed_during_the_first_failure_restarts_nothing() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.fail(1);
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    h.store.close_ticket(t1).unwrap();
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert_eq!(h.rows().len(), 1);
    assert!(h.failed_keys().is_empty());
}

/// D-1075-1, 1 and 2: after the alert ends, closed by its role's topic
/// or by the owner's card, one new failure raises nothing and two raise
/// exactly one more.
#[test]
fn a_resolved_alert_restarts_the_count() {
    for role_closes in [true, false] {
        let h = harness("");
        // With its role present the alert goes to it; with none, to
        // the owner's card.
        if role_closes {
            h.store.waiter_opened("switchyard", None).unwrap();
        }
        let t1 = ticket(&h.store, "one", &[]).id;
        h.fail(6);
        h.park(t1);
        h.tick();
        h.tick();
        h.tick();
        let [key] = h.failed_keys().try_into().unwrap();
        match role_closes {
            true => {
                let filter = PostFilter {
                    addressee: "switchyard",
                    after: 0,
                    kind: Some(PostKind::Alert),
                    open_questions: false,
                };
                let [alert] = h.store.read_posts(&filter).unwrap().try_into().unwrap();
                h.store
                    .resolve_topic(alert.id, "switchyard", Some("seen"))
                    .unwrap();
            }
            false => {
                h.store.end_alerts(&key, "closed").unwrap();
            }
        }
        assert!(h.failed_keys().is_empty(), "{key}");
        // One new failure raises nothing yet; its retry's makes one.
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.park(t1);
        h.tick();
        h.tick();
        assert!(h.failed_keys().is_empty());
        h.tick();
        assert_eq!(h.failed_keys().len(), 1);
    }
}

impl Harness {
    /// A commitment of the role on `ticket`, fired at once by a merge.
    fn fire(&self, ticket: TicketId) -> i64 {
        let id = self
            .store
            .add_commitment(ROLE, &format!("ticket:{ticket}:merged"), "follow up", 30)
            .unwrap()
            .id;
        self.store
            .append_event(ticket, "merge.done", &json!({}))
            .unwrap();
        id
    }

    /// Run a fired activation through its failure and its retry's.
    fn fail_twice(&self) {
        self.tick();
        self.tick();
        self.tick();
    }
}

/// D-1075-1: a commitment done or dropped before its activation fails
/// a second time raises no alert; an open one does.
#[test]
fn a_commitment_done_or_dropped_before_the_second_failure_raises_no_alert() {
    use crate::store::CommitmentState::{Done, Dropped};
    for state in [Some(Done), Some(Dropped), None] {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.fail(2);
        let commitment = h.fire(t1);
        h.tick();
        h.tick();
        if let Some(state) = state {
            h.store
                .close_commitment(commitment, state, Some("done with it"))
                .unwrap();
        }
        h.tick();
        let want = usize::from(state.is_none());
        assert_eq!(h.failed_keys().len(), want, "{state:?}");
    }
}

/// D-1075-1, 3: failures of commitments on one ticket share a key, and
/// another ticket's is its own.
#[test]
fn commitments_on_one_ticket_share_a_failed_alert_key() {
    let h = harness("");
    let (t1, t2) = (
        ticket(&h.store, "one", &[]).id,
        ticket(&h.store, "two", &[]).id,
    );
    h.fail(6);
    h.fire(t1);
    h.fail_twice();
    assert_eq!(h.failed_keys().len(), 1);
    h.fire(t1);
    h.fail_twice();
    assert_eq!(h.failed_keys().len(), 1);
    h.fire(t2);
    h.fail_twice();
    assert_eq!(h.failed_keys().len(), 2);
}

/// D-1075-2, 4969: a post the role answers while its retry runs raises no
/// alert when that retry fails; an unanswered one still does.
#[test]
fn a_post_answered_while_the_retry_runs_raises_no_alert_when_it_fails() {
    for answered in [true, false] {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.fail(2);
        h.jobs.hold(true);
        h.tick();
        h.jobs.hold(false);
        let [retry] = h.tick().try_into().unwrap();
        h.jobs.hold(true);
        if answered {
            h.post(ROLE, "", PostKind::Post, Some(root));
        }
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Failed));
        assert_eq!(h.failed_keys().len(), usize::from(!answered), "{answered}");
        assert_eq!(h.rows().len(), 2, "{answered}");
    }
}

/// D-1075-2, 4970: wake_on matches and a commitment on one ticket share
/// one key per role; another role or ticket has its own.
#[test]
fn wake_matches_and_commitments_share_a_key_per_role_and_ticket() {
    let wake = "wake_on = [\"ticket:*:merged\"]\n";
    let h = harness(&format!(
        "{wake}[roles.surveyor]\ncharter = {{CHARTER}}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n{wake}"
    ));
    let (t1, t2) = (
        ticket(&h.store, "one", &[]).id,
        ticket(&h.store, "two", &[]).id,
    );
    let drain = || {
        for _ in 0..8 {
            h.tick();
        }
    };
    let keys = |role: &str, t: TicketId| {
        h.failed_keys()
            .iter()
            .filter(|key| **key == format!("activation-failed {role} ticket:{t}"))
            .count()
    };
    // One wake match for each role: two keys, one each.
    h.fail(4);
    h.store.append_event(t1, "merge.done", &json!({})).unwrap();
    drain();
    assert_eq!(h.failed_keys().len(), 2);
    assert_eq!((keys(ROLE, t1), keys("surveyor", t1)), (1, 1));
    // A commitment and another wake match on t1 fail on the same keys.
    h.fail(6);
    h.fire(t1);
    drain();
    assert_eq!(h.failed_keys().len(), 2);
    // Another ticket is its own key for each role.
    h.fail(4);
    h.store.append_event(t2, "merge.done", &json!({})).unwrap();
    drain();
    assert_eq!(h.failed_keys().len(), 4);
    assert_eq!((keys(ROLE, t2), keys("surveyor", t2)), (1, 1));
}

/// D-1075-1, 2: after the alert ends, two new failures on the same key
/// raise it once more, and one raises nothing; whether its role closed
/// the topic or yardd ended it.
#[test]
fn a_resolved_alert_is_raised_again_on_the_same_key_by_two_new_failures() {
    for role_closes in [true, false] {
        let h = harness("");
        if role_closes {
            h.store.waiter_opened("switchyard", None).unwrap();
        }
        let t1 = ticket(&h.store, "one", &[]).id;
        h.fail(6);
        h.fire(t1);
        h.fail_twice();
        let [key] = h.failed_keys().try_into().unwrap();
        match role_closes {
            true => {
                let filter = PostFilter {
                    addressee: "switchyard",
                    after: 0,
                    kind: Some(PostKind::Alert),
                    open_questions: false,
                };
                let [alert] = h.store.read_posts(&filter).unwrap().try_into().unwrap();
                h.store
                    .resolve_topic(alert.id, "switchyard", Some("seen"))
                    .unwrap();
            }
            false => {
                h.store.end_alerts(&key, "closed").unwrap();
            }
        }
        assert!(h.failed_keys().is_empty());
        h.fire(t1);
        h.tick();
        h.tick();
        assert!(h.failed_keys().is_empty());
        h.tick();
        assert_eq!(h.failed_keys(), vec![key]);
    }
}

/// D-1075-1: a new event that came while the retry ran starts nothing
/// when the ticket closed meanwhile.
#[test]
fn a_ticket_closed_while_the_retry_ran_with_a_new_event_starts_no_follow_up() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    h.fail(2);
    h.jobs.hold(true);
    h.tick();
    h.jobs.hold(false);
    let [retry] = h.tick().try_into().unwrap();
    h.jobs.hold(true);
    // A park moved to the role comes while its retry runs: the live
    // activation on the same park subject is marked to run again.
    h.store
        .append_event(t1, "park.moved", &json!({ "to": ROLE }))
        .unwrap();
    assert!(h.row(retry).again);
    h.store.close_ticket(t1).unwrap();
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(retry).end_reason, Some(EndReason::Failed));
    assert_eq!(h.rows().len(), 2);
    assert!(h.failed_keys().is_empty());
}
