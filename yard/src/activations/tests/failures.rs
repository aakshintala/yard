//! Failed activations: the one retry, the "failed twice" alert, its key,
//! and what closes or answers the subject before it is raised (D-1075, t-1114).

use super::*;
use crate::StoreConfig;

#[test]
fn failed_closed_ticket_commitment_restarts() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    h.store
        .add_commitment(ROLE, &format!("ticket:{t}:closed"), "follow up", 30)
        .unwrap();
    h.fail(2);
    h.store.close_ticket(t).unwrap();
    let [first] = h.tick().try_into().unwrap();
    let next = h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert_eq!(next.len(), 1, "failed commitment should restart: {next:?}");
    assert_eq!(h.row(next[0]).retry_of, Some(first));
}

#[test]
fn closed_ticket_commitments_retry_all_bad_ends() {
    for trigger in ["closed", "merged", "live"] {
        for (exit, reason) in [
            (Exit::Compacted, EndReason::Compacted),
            (Exit::Job { succeeded: false }, EndReason::Failed),
            (Exit::Timeout, EndReason::Timeout),
            (Exit::Job { succeeded: true }, EndReason::Unsettled),
            (Exit::Interrupted, EndReason::Interrupted),
        ] {
            let mut h = harness("");
            let t = ticket(&h.store, "one", &[]).id;
            let on = match trigger {
                "live" => format!("live:{t}"),
                _ => format!("ticket:{t}:{trigger}"),
            };
            h.store.add_commitment(ROLE, &on, "follow up", 30).unwrap();
            if trigger != "closed" {
                h.store
                    .append_event(t, "merge.done", &json!({"pr": 1, "commit": "aaaaaaaaaaaa"}))
                    .unwrap();
            }
            h.store.close_ticket(t).unwrap();
            if trigger == "live" {
                h.store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
            }
            h.jobs.hold(true);
            let [first] = h.tick().try_into().unwrap();
            let wrote = if reason == EndReason::Compacted {
                h.writing(Some(first));
                let wrote = h.post(ROLE, "surveyor", PostKind::Post, None);
                h.writing(None);
                Some(wrote)
            } else {
                None
            };
            h.store
                .end_activation(first, exit, &Ended::default())
                .unwrap();
            assert_eq!(h.row(first).end_reason, Some(reason), "{on}");
            let queued: Vec<_> = h
                .rows()
                .into_iter()
                .filter(|row| row.retry_of == Some(first))
                .collect();
            assert_eq!(queued.len(), 1, "{on} {reason:?}");
            if reason == EndReason::Compacted {
                let alerts = h.role_alerts();
                assert!(
                    alerts
                        .iter()
                        .any(|a| a.contains(&format!("post P-{}", wrote.unwrap()))),
                    "{alerts:?}"
                );
            }
            let started = h.tick();
            assert!(
                started.contains(&queued[0].id),
                "{on} {reason:?}: {started:?}"
            );
            if reason == EndReason::Compacted {
                assert!(!h.row(queued[0].id).resumed);
            }
        }
    }
}

#[test]
fn closed_ticket_commitment_second_failure_alerts_and_stops() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    h.store
        .add_commitment(ROLE, &format!("ticket:{t}:closed"), "follow up", 30)
        .unwrap();
    h.fail(2);
    h.store.close_ticket(t).unwrap();
    let [first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    assert_eq!(h.row(second).retry_of, Some(first));
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    assert!(h.rows().iter().all(|row| row.retry_of != Some(second)));
    assert!(h.alerts().iter().any(|alert| alert.contains("twice")));
}

#[test]
fn settled_closed_ticket_commitment_suppresses_bad_end_and_queued_retry() {
    use crate::store::CommitmentState::{Done, Dropped};
    for state in [Done, Dropped] {
        for before_end in [true, false] {
            let h = harness("");
            let t = ticket(&h.store, "one", &[]).id;
            let c = h
                .store
                .add_commitment(ROLE, &format!("ticket:{t}:closed"), "follow up", 30)
                .unwrap();
            h.store.close_ticket(t).unwrap();
            h.jobs.hold(true);
            let [first] = h.tick().try_into().unwrap();
            if before_end {
                h.store
                    .close_commitment(c.id, state, Some("finished"))
                    .unwrap();
            }
            h.store
                .end_activation(first, Exit::Compacted, &Ended::default())
                .unwrap();
            if !before_end {
                h.store
                    .close_commitment(c.id, state, Some("finished"))
                    .unwrap();
            }
            let started = h.tick();
            assert!(
                started.iter().all(|id| h.row(*id).retry_of != Some(first)),
                "{state:?}"
            );
            if before_end {
                assert!(h.role_alerts().is_empty());
                assert!(h.rows().iter().all(|row| row.retry_of != Some(first)));
            } else {
                let retry = h
                    .rows()
                    .into_iter()
                    .find(|row| row.retry_of == Some(first))
                    .unwrap();
                assert_eq!(retry.end_reason, Some(EndReason::Settled));
            }
            assert!(h.alerts().is_empty());
        }
    }
}

#[test]
fn three_zero_token_start_failures_hold_later_activations() {
    let h = harness("");
    h.jobs.use_tokens(Some(0));
    for _ in 0..4 {
        h.jobs.script_errors(
            JobKind::Activation,
            "earlier diagnostic\nclaude: Permission denied (os error 13)\n\n",
        );
    }
    h.fail(4);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    h.post("owner", ROLE, PostKind::Post, None);
    let [third] = h.tick().try_into().unwrap();
    let started = h.tick();
    assert_eq!(h.row(third).end_reason, Some(EndReason::Failed));
    assert!(
        started.is_empty(),
        "host should be held, but started {started:?}"
    );
    let hold = h
        .alerts()
        .into_iter()
        .find(|text| text.contains("are held"))
        .unwrap();
    assert!(hold.contains("claude: Permission denied (os error 13)"));
    assert!(!hold.contains("earlier diagnostic"));
}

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

#[test]
fn a_hold_tripped_by_synchronous_launch_errors_stops_the_same_batch() {
    let h = harness("max_parallel = 4");
    for _ in 0..4 {
        h.post("surveyor", ROLE, PostKind::Post, None);
    }
    let original = h.rows();
    assert_eq!(original.len(), 4);
    std::fs::remove_file(h.config.role(ROLE).charter.unwrap()).unwrap();
    assert!(h.tick().is_empty());
    assert!(h.store.activations_held().unwrap());
    assert_eq!(
        original
            .iter()
            .filter(|row| h.row(row.id).state == ActivationState::Ended)
            .count(),
        3
    );
    assert_eq!(h.row(original[3].id).state, ActivationState::Queued);
    assert!(h.jobs.started().is_empty());
}

#[test]
fn a_held_host_waits_without_retries_and_resume_releases_queued_work() {
    let h = harness("");
    h.jobs.use_tokens(Some(0));
    h.fail(4);
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    h.tick();
    h.post("owner", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.store.activations_held().unwrap());
    let holds: Vec<_> = h
        .alerts()
        .into_iter()
        .filter(|text| text.contains("are held"))
        .collect();
    assert_eq!(holds.len(), 1);
    assert!(holds[0].contains(&h.config.service.host));
    assert!(holds[0].contains("yard activation resume"));
    let queued = h
        .rows()
        .iter()
        .filter(|row| row.state == ActivationState::Queued)
        .count();
    assert!(queued > 0);
    h.clock.advance(Duration::from_secs(24 * 60 * 60));
    assert!(h.tick().is_empty());
    assert_eq!(
        h.alerts()
            .into_iter()
            .filter(|text| text.contains("are held"))
            .count(),
        1
    );
    h.store.resume_activations().unwrap();
    assert!(!h.store.activations_held().unwrap());
    assert!(!h.tick().is_empty());
}

#[test]
fn zero_token_failures_are_shared_across_roles_on_the_host() {
    let h = harness(
        "\n[roles.surveyor]\ncharter = {CHARTER}\nmax_tokens_per_day = 100000000\nmodel = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n",
    );
    for (index, role) in [ROLE, "surveyor", ROLE].into_iter().enumerate() {
        h.post("owner", role, PostKind::Post, None);
        let row = h
            .rows()
            .into_iter()
            .find(|row| row.role == role && row.state == ActivationState::Queued)
            .expect("the role has queued work");
        h.store
            .end_activation(
                row.id,
                crate::store::Exit::Job { succeeded: false },
                &crate::store::Ended {
                    tokens: Some(0),
                    ..crate::store::Ended::default()
                },
            )
            .unwrap();
        assert_eq!(h.store.activations_held().unwrap(), index == 2);
    }
    assert!(h.tick().is_empty());
}

#[test]
fn positive_or_unknown_usage_does_not_trip_the_zero_token_hold() {
    for tokens in [Some(100), None] {
        let h = harness("");
        h.jobs.use_tokens(tokens);
        h.fail(4);
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.tick();
        h.tick();
        h.tick();
        h.post("owner", ROLE, PostKind::Post, None);
        h.tick();
        assert!(!h.tick().is_empty());
        assert!(!h.store.activations_held().unwrap());
    }
}

impl Harness {
    /// Script `n` failed activation jobs.
    pub(super) fn fail(&self, n: usize) {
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

#[test]
fn an_answered_post_timeout_restarts() {
    let control = harness("");
    control.post("surveyor", ROLE, PostKind::Post, None);
    control.jobs.hold(true);
    let [first] = control.tick().try_into().unwrap();
    control
        .store
        .end_activation(first, Exit::Timeout, &Ended::default())
        .unwrap();
    assert_eq!(
        control
            .rows()
            .iter()
            .filter(|row| row.retry_of == Some(first))
            .count(),
        1
    );

    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store
        .end_activation(first, Exit::Timeout, &Ended::default())
        .unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Timeout));
    let retries: Vec<_> = h
        .rows()
        .into_iter()
        .filter(|row| row.retry_of == Some(first))
        .collect();
    assert_eq!(retries.len(), 1, "answered post timeout should restart");
    let retry = retries[0].id;
    h.store
        .end_activation(retry, Exit::Timeout, &Ended::default())
        .unwrap();
    assert_eq!(h.failed_keys().len(), 1, "a second timeout alerts");
    assert!(h.rows().iter().all(|row| row.retry_of != Some(retry)));
}

#[test]
fn an_answered_topic_timeout_restarts() {
    let h = harness("");
    let root = h.post("surveyor", "other", PostKind::Post, None);
    h.store.subscribe_topic(root, ROLE).unwrap();
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).subject, format!("topic:{root}"));
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store
        .end_activation(first, Exit::Timeout, &Ended::default())
        .unwrap();
    assert_eq!(
        h.rows()
            .iter()
            .filter(|row| row.retry_of == Some(first))
            .count(),
        1
    );
}

#[test]
fn a_timeout_after_declaring_settled_or_passing_does_not_restart() {
    for pass in [false, true] {
        let mut h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        if pass {
            h.writing(Some(first));
            h.store.pass_post(root, "nothing to add").unwrap();
            h.writing(None);
        } else {
            h.post(ROLE, "", PostKind::Post, Some(root));
            h.store
                .declare_activation_end(first, &crate::store::Declare::Settled, "done")
                .unwrap();
        }
        h.store
            .end_activation(first, Exit::Timeout, &Ended::default())
            .unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Timeout));
        assert!(
            h.rows().iter().all(|row| row.retry_of != Some(first)),
            "pass={pass}"
        );
        assert!(h.failed_keys().is_empty());
    }
}

#[test]
fn a_post_after_declaring_settled_wakes_again_after_timeout() {
    for delivery in [None, Some(harness::Sent::Sent), Some(harness::Sent::Held)] {
        let h = harness("");
        let root = h.post("owner", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store
            .declare_activation_end(first, &crate::store::Declare::Settled, "done")
            .unwrap();
        let later = h.post("owner", ROLE, PostKind::Post, Some(root));
        let send = h
            .store
            .pending_sends()
            .unwrap()
            .into_iter()
            .find(|send| send.item == format!("P-{later}"))
            .expect("later post is sent to the running role");
        if let Some(delivery) = delivery {
            h.store.answer_send(send.id, delivery).unwrap();
        }
        h.store
            .end_activation(first, Exit::Timeout, &Ended::default())
            .unwrap();
        assert!(
            h.rows()
                .iter()
                .any(|row| row.id != first && row.state == ActivationState::Queued && row.uncapped),
            "later owner post must wake the role without the daily cap"
        );
    }
}

#[test]
fn a_post_after_a_pass_wakes_again_but_a_later_declaration_settles_it() {
    for redeclare in [false, true] {
        let mut h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.writing(Some(first));
        h.store.pass_post(root, "nothing to add").unwrap();
        h.writing(None);
        let later = h.post("owner", ROLE, PostKind::Post, Some(root));
        let send = h
            .store
            .pending_sends()
            .unwrap()
            .into_iter()
            .find(|send| send.item == format!("P-{later}"))
            .unwrap();
        h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        if redeclare {
            h.post(ROLE, "", PostKind::Post, Some(root));
            h.store
                .declare_activation_end(first, &crate::store::Declare::Settled, "done")
                .unwrap();
        }
        h.store
            .end_activation(first, Exit::Timeout, &Ended::default())
            .unwrap();
        assert_eq!(
            h.rows()
                .iter()
                .any(|row| row.id != first && row.state == ActivationState::Queued),
            !redeclare
        );
    }
}

#[test]
fn an_owner_post_still_exempts_a_timeout_follow_up_after_a_role_post() {
    for pending in [false, true] {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store
            .declare_activation_end(first, &crate::store::Declare::Settled, "done")
            .unwrap();
        let owner = h.post("owner", ROLE, PostKind::Post, Some(root));
        let send = h
            .store
            .pending_sends()
            .unwrap()
            .into_iter()
            .find(|send| send.item == format!("P-{owner}"))
            .unwrap();
        h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        let role_post = h.post("surveyor", ROLE, PostKind::Post, Some(root));
        if !pending {
            let send = h
                .store
                .pending_sends()
                .unwrap()
                .into_iter()
                .find(|send| send.item == format!("P-{role_post}"))
                .unwrap();
            h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        }
        h.store
            .end_activation(first, Exit::Timeout, &Ended::default())
            .unwrap();
        let next = h
            .rows()
            .into_iter()
            .find(|row| row.id != first && row.state == ActivationState::Queued)
            .unwrap();
        assert!(next.uncapped, "pending={pending}");
        assert!(
            h.store.activation_owner_caused(next.id).unwrap(),
            "pending={pending}"
        );
    }
}

#[test]
fn delivered_owner_post_does_not_exempt_a_later_role_post() {
    for redeclare in [false, true] {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store
            .declare_activation_end(first, &crate::store::Declare::Settled, "done")
            .unwrap();
        let owner = h.post("owner", ROLE, PostKind::Post, Some(root));
        let send = h
            .store
            .pending_sends()
            .unwrap()
            .into_iter()
            .find(|s| s.item == format!("P-{owner}"))
            .unwrap();
        h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        if redeclare {
            h.store
                .declare_activation_end(first, &crate::store::Declare::Settled, "done again")
                .unwrap();
        }
        h.post("surveyor", ROLE, PostKind::Post, Some(root));
        let exit = if redeclare {
            Exit::Timeout
        } else {
            Exit::Job { succeeded: true }
        };
        h.store
            .end_activation(first, exit, &Ended::default())
            .unwrap();
        let next = h
            .rows()
            .into_iter()
            .find(|row| row.id != first && row.state == ActivationState::Queued)
            .unwrap();
        assert!(!next.uncapped);
        assert!(!h.store.activation_owner_caused(next.id).unwrap());
    }
}

#[test]
fn a_pending_post_is_not_settled_by_a_declaration_it_never_reached() {
    for earlier in [false, true] {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        if earlier {
            h.store
                .declare_activation_end(first, &crate::store::Declare::Settled, "first")
                .unwrap();
        }
        let later = h.post("owner", ROLE, PostKind::Post, Some(root));
        assert!(
            h.store
                .pending_sends()
                .unwrap()
                .iter()
                .any(|s| s.item == format!("P-{later}"))
        );
        h.store
            .declare_activation_end(first, &crate::store::Declare::Settled, "done")
            .unwrap();
        h.store
            .end_activation(first, Exit::Timeout, &Ended::default())
            .unwrap();
        let next = h
            .rows()
            .into_iter()
            .find(|row| row.id != first && row.state == ActivationState::Queued)
            .unwrap();
        assert!(next.uncapped);
        assert!(h.store.activation_owner_caused(next.id).unwrap());
    }
}

#[test]
fn a_closed_ticket_or_resolved_topic_suppresses_a_settled_timeout_follow_up() {
    for close_ticket in [false, true] {
        let h = harness("");
        let t = ticket(&h.store, "one", &[]).id;
        let root = h.post_on("surveyor", ROLE, t);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store
            .declare_activation_end(first, &crate::store::Declare::Settled, "done")
            .unwrap();
        h.post("owner", ROLE, PostKind::Post, Some(root));
        if close_ticket {
            h.store.close_ticket(t).unwrap();
        } else {
            h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
        }
        h.store
            .end_activation(first, Exit::Timeout, &Ended::default())
            .unwrap();
        assert!(
            h.rows()
                .iter()
                .all(|row| row.id == first || row.state != ActivationState::Queued)
        );
    }
}

#[test]
fn a_timeout_on_a_resolved_thread_does_not_restart() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
    h.store
        .end_activation(first, Exit::Timeout, &Ended::default())
        .unwrap();
    assert!(h.rows().iter().all(|row| row.retry_of != Some(first)));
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

/// D-1075-1, 3: failures of commitments on one ticket share a key; another
/// ticket's joins the role's open alert (console-api.md).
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
    assert_eq!(h.failed_keys().len(), 1);
    let alerts = h.alerts();
    assert!(alerts[0].contains("2 pieces of work"), "{alerts:?}");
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
    // Another ticket joins each role's open alert.
    h.fail(4);
    h.store.append_event(t2, "merge.done", &json!({})).unwrap();
    drain();
    assert_eq!(h.failed_keys().len(), 2);
    assert_eq!((keys(ROLE, t2), keys("surveyor", t2)), (0, 0));
    let alerts = h.alerts();
    assert!(
        alerts.iter().all(|text| text.contains("2 pieces of work")),
        "{alerts:?}"
    );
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
