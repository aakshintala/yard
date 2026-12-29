//! A cheaper run hands to the normal model (roles.md section 10,
//! "Boundaries"; D-1777-1 point 3, D-1777-2).

use super::*;
use crate::store::{CommitmentState, Declare, NewReach, OWNER};

const NORMAL: &str = "model-a";
const CHEAP: &str = "model-b-post";
const CHEAP_REMINDER: &str = "model-b-reminder";

fn cheap() -> Harness {
    cheap_with("")
}

/// [`cheap`], with `more` tables after the role's.
fn cheap_with(more: &str) -> Harness {
    let models = ["post", "reminder", "alert"]
        .map(|key| {
            format!(
                "wake_models.{key} = {{ model = \"model-b-{key}\", effort = \"low\", \
                 family = \"family-a\" }}\n"
            )
        })
        .concat();
    let h = harness(&format!("{models}{more}"));
    h.jobs.hold(true);
    h
}

/// A run on the cheaper model, held running, on the topic it returns.
fn running(h: &Harness) -> (i64, i64) {
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    assert!(h.row(id).model.unwrap().starts_with(CHEAP));
    (root, id)
}

fn settle(h: &Harness, id: i64) {
    h.store
        .declare_activation_end(id, &Declare::Settled, "Nothing owed.")
        .unwrap();
    end(h, id, true);
}

fn end(h: &Harness, id: i64, succeeded: bool) {
    let exit = Exit::Job { succeeded };
    h.store.end_activation(id, exit, &Ended::default()).unwrap();
}

/// The one run that follows, and what it is told.
fn following(h: &Harness) -> (i64, String) {
    let [next] = h.tick().try_into().unwrap();
    assert!(h.row(next).model.unwrap().starts_with(NORMAL));
    let brief = h.jobs.started().pop().unwrap().brief;
    (next, brief)
}

#[test]
fn a_hand_up_queues_one_normal_run_with_the_note() {
    let h = cheap();
    let (_, id) = running(&h);
    assert!(
        h.jobs.started()[0]
            .brief
            .contains("This run is on a cheaper model")
    );
    h.store
        .hand_up_activation(id, "Which design is wanted.")
        .unwrap();
    end(&h, id, true);
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    let (next, brief) = following(&h);
    assert!(brief.contains("What it left open: Which design is wanted."));
    assert!(!brief.contains("This run is on a cheaper model"));
    let refused = h.store.hand_up_activation(next, "Again.").unwrap_err();
    assert!(refused.to_string().contains("normal model"), "{refused}");
    settle(&h, next);
    assert!(h.tick().is_empty());
}

#[test]
fn an_owners_post_mid_run_leads_to_exactly_one_normal_run() {
    // Handed up, a plain clean end, and a failed one.
    for (hands_up, succeeded) in [(true, true), (false, true), (false, false)] {
        for answer in [
            harness::Sent::Sent,
            harness::Sent::Held,
            harness::Sent::Ended,
        ] {
            let h = cheap();
            let (root, id) = running(&h);
            h.post(OWNER, ROLE, PostKind::Post, Some(root));
            h.post(OWNER, ROLE, PostKind::Post, Some(root));
            let sends = h.store.pending_sends().unwrap();
            assert_eq!(sends.len(), 2);
            for send in sends {
                assert!(send.text.starts_with(harness::NO_MORE_TURN));
                let sent = crate::sends::as_sent(&h.config.jobs.briefs, &send.text);
                assert!(sent.contains("yard activation hand-up --why"), "{sent}");
                h.store.answer_send(send.id, answer).unwrap();
            }
            if hands_up {
                h.store.hand_up_activation(id, "The post.").unwrap();
            }
            match (hands_up, succeeded) {
                (false, true) => settle(&h, id),
                _ => end(&h, id, succeeded),
            }
            let (next, brief) = following(&h);
            assert!(brief.contains("Treat each as unanswered"), "{brief}");
            // The owner's words are messages of their own, once, and none of
            // them is in yard's text.
            let posts = h.jobs.started().pop().unwrap().activation.unwrap();
            assert_eq!(posts.owner_messages.len(), 2, "{posts:?}");
            assert!(brief.contains("messages of their own: P-"), "{brief}");
            assert!(!brief.contains("while you work:"), "{brief}");
            assert!(!brief.contains("hand-up --why <line>`, saying"));
            settle(&h, next);
            assert!(h.tick().is_empty(), "{:?}", h.rows());
        }
    }
}

/// A decision is its own topic, so it is not sent into the running session:
/// it waits for a run of its own.
#[test]
fn a_decision_to_ratify_mid_run_is_the_normal_models() {
    let h = cheap_with(
        "\n[roles.surveyor]\ncharter = {CHARTER}\n\
         model = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n",
    );
    let (root, id) = running(&h);
    let new = NewPost {
        sender: "surveyor".into(),
        addressee: Some(ROLE.into()),
        kind: PostKind::Decision,
        ticket: None,
        reply_to: Some(root),
        body: "A ruling\nRead at: none.\nRule.".into(),
    };
    let reach = NewReach {
        major: true,
        ..NewReach::default()
    };
    h.store
        .new_post_with(&new, &[ROLE.to_string()], (None, None), Some(&reach))
        .unwrap();
    assert!(h.store.pending_sends().unwrap().is_empty());
    settle(&h, id);
    following(&h);
}

#[test]
fn a_run_on_the_normal_model_is_sent_a_post_as_it_is() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
    assert!(send.text.starts_with("[yard] "), "{}", send.text);
    assert!(!send.text.contains("hand-up"));
    assert!(h.store.hand_up_activation(id, "Open.").is_err());
    h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
    settle(&h, id);
    assert!(h.tick().is_empty());
}

#[test]
fn a_hand_up_from_a_reminder_batch_starts_one_of_the_open_reminders_at_once() {
    let h = cheap();
    let remind = |text: &str| h.store.add_commitment(ROLE, "in:2m", text, 30).unwrap().id;
    let (done, open) = (remind("check the first"), remind("check the second"));
    h.clock.advance(Duration::from_secs(20 * 60));
    h.store.fire_due().unwrap();
    h.tick();
    h.clock.advance(Duration::from_secs(10 * 60));
    h.tick();
    let id = h.rows().pop().unwrap().id;
    h.store
        .close_commitment(done, CommitmentState::Done, None)
        .unwrap();
    h.store.hand_up_activation(id, "A ruling.").unwrap();
    end(&h, id, true);
    let (next, brief) = following(&h);
    assert!(brief.contains("check the second"), "{brief}");
    assert!(!brief.contains("check the first"), "{brief}");
    let batch = h.row(next).subject().unwrap().id.unwrap();
    let members: Vec<i64> = h
        .store
        .current_reminders(batch)
        .unwrap()
        .iter()
        .map(|commitment| commitment.id)
        .collect();
    assert_eq!(members, [open]);
}

/// Every end D-1777-2 point 3 lists, with the message not taken mid-run.
#[test]
fn a_held_post_leads_to_one_normal_run_however_the_run_ends() {
    for ends in ["waiting", "unsettled", "timeout", "stopped"] {
        let h = cheap();
        let (root, id) = running(&h);
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
        h.store.answer_send(send.id, harness::Sent::Held).unwrap();
        match ends {
            "waiting" => {
                let waiting = Declare::WaitingOn(OWNER.to_string());
                h.store
                    .declare_activation_end(id, &waiting, "A ruling is owed.")
                    .unwrap();
                end(&h, id, true);
            }
            "unsettled" => end(&h, id, true),
            _ => {
                let exit = match ends {
                    "timeout" => Exit::Timeout,
                    _ => Exit::Stopped,
                };
                h.store.end_activation(id, exit, &Ended::default()).unwrap();
            }
        }
        let (next, _) = following(&h);
        assert_eq!(h.row(next).retry_of, None, "{ends}");
        settle(&h, next);
        assert!(h.tick().is_empty(), "{ends}: {:?}", h.rows());
    }
}

#[test]
fn the_restart_of_a_following_run_resumes_it() {
    let h = cheap();
    h.jobs.resumable();
    let (_, id) = running(&h);
    h.store.hand_up_activation(id, "The design.").unwrap();
    end(&h, id, true);
    let (next, _) = following(&h);
    end(&h, next, false);
    let [restart] = h.tick().try_into().unwrap();
    assert_eq!(h.row(restart).retry_of, Some(next));
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(!prompt.contains("What it left open"), "{prompt}");
}

#[test]
fn a_resumed_or_restored_cheaper_run_is_told_it_is_on_a_cheaper_model() {
    let h = cheap();
    h.jobs.resumable();
    let (root, id) = running(&h);
    let restored = h.restore(id, "m1");
    assert!(restored.contains("This run is on a cheaper model"));
    settle(&h, id);
    h.post("surveyor", ROLE, PostKind::Post, Some(root));
    let [next] = h.tick().try_into().unwrap();
    assert!(h.row(next).model.unwrap().starts_with(CHEAP));
    let (_, prompt) = h.jobs.resumed().pop().unwrap();
    assert!(
        prompt.contains("This run is on a cheaper model"),
        "{prompt}"
    );
}

/// A post sent the moment the run is running finds it on the cheaper model:
/// the start fails right after that, before anything else is recorded.
#[test]
fn a_run_is_recorded_as_cheaper_before_it_is_running() {
    let mut h = cheap();
    h.config.authority.auto_mode_rules = Some("/nonexistent".into());
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.state, ActivationState::Running);
    assert!(h.store.hand_over(row.id).unwrap().wake_model);
}

/// The reminder batch of two that a cheaper run is on.
fn reminding(h: &Harness) -> (i64, [i64; 2]) {
    let remind = |text: &str| h.store.add_commitment(ROLE, "in:2m", text, 30).unwrap().id;
    let both = [remind("check the first"), remind("check the second")];
    h.clock.advance(Duration::from_secs(20 * 60));
    h.store.fire_due().unwrap();
    h.tick();
    h.clock.advance(Duration::from_secs(10 * 60));
    h.tick();
    (h.rows().pop().unwrap().id, both)
}

#[test]
fn a_failed_handed_up_reminder_batch_restarts() {
    let h = cheap();
    h.jobs.resumable();
    let (id, both) = reminding(&h);
    h.store.hand_up_activation(id, "A ruling.").unwrap();
    for reminder in both {
        h.store
            .close_commitment(reminder, CommitmentState::Done, None)
            .unwrap();
    }
    end(&h, id, true);
    let (normal, _) = following(&h);
    end(&h, normal, false);
    let [restart] = h.tick().try_into().unwrap();
    assert_eq!(h.row(restart).retry_of, Some(normal));
    assert_eq!(h.jobs.resumed().len(), 1);
}

#[test]
fn a_hand_up_from_a_batch_with_nothing_left_open_still_runs() {
    // Closed before the run ends, and after its end queued the next one.
    for before_the_end in [true, false] {
        let h = cheap();
        let (id, both) = reminding(&h);
        let close = || {
            for reminder in both {
                h.store
                    .close_commitment(reminder, CommitmentState::Done, None)
                    .unwrap();
            }
        };
        h.store.hand_up_activation(id, "A ruling.").unwrap();
        if before_the_end {
            close();
        }
        end(&h, id, true);
        if !before_the_end {
            close();
        }
        let (_, brief) = following(&h);
        assert!(brief.contains("What it left open: A ruling."), "{brief}");
    }
}

#[test]
fn a_hand_up_from_a_single_reminder_closed_since_still_runs() {
    for before_the_end in [true, false] {
        let h = cheap();
        h.jobs.resumable();
        let reminder = h
            .store
            .add_commitment_on_time(ROLE, "in:2m", "the deadline", 30, false)
            .unwrap()
            .id;
        h.clock.advance(Duration::from_secs(4 * 60));
        h.store.fire_due().unwrap();
        let [id] = h.tick().try_into().unwrap();
        assert!(h.row(id).model.unwrap().starts_with(CHEAP_REMINDER));
        let close = || {
            h.store
                .close_commitment(reminder, CommitmentState::Done, None)
                .unwrap()
        };
        h.store.hand_up_activation(id, "A ruling.").unwrap();
        if before_the_end {
            close();
        }
        end(&h, id, true);
        if !before_the_end {
            close();
        }
        let (normal, brief) = following(&h);
        assert!(brief.contains("What it left open: A ruling."), "{brief}");
        end(&h, normal, false);
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(restart).retry_of, Some(normal));
        assert_eq!(h.jobs.resumed().len(), 1);
    }
}

#[test]
fn a_failed_handed_up_alert_batch_restarts_without_alerts_about_alerts() {
    for timeout in [false, true] {
        let h = cheap();
        h.jobs.resumable();
        let alert = h.post("yardd", ROLE, PostKind::Alert, None);
        let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
        h.clock.advance(Duration::from_millis(ms as u64));
        let [id] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(alert));
        h.store.hand_up_activation(id, "A ruling.").unwrap();
        end(&h, id, true);
        let (normal, _) = following(&h);
        let exit = if timeout {
            Exit::Timeout
        } else {
            Exit::Job { succeeded: false }
        };
        h.store
            .end_activation(normal, exit, &Ended::default())
            .unwrap();
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(restart).retry_of, Some(normal));
        assert_eq!(h.jobs.resumed().len(), 1);
        h.store
            .end_activation(restart, Exit::Timeout, &Ended::default())
            .unwrap();
        assert!(h.tick().is_empty());
        assert!(h.alerts().is_empty());
    }
}

#[test]
fn unanswered_alert_waits_through_handover_restart_then_returns_to_sweep() {
    for clean in [true, false] {
        let h = cheap();
        h.jobs.resumable();
        let alert = h.post("yardd", ROLE, PostKind::Alert, None);
        let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
        h.clock.advance(Duration::from_millis(ms as u64));
        let [cheap_run] = h.tick().try_into().unwrap();
        h.store.hand_up_activation(cheap_run, "A ruling.").unwrap();
        end(&h, cheap_run, true);
        let (normal, _) = following(&h);
        end(&h, normal, false);
        h.clock.advance(Duration::from_secs(10 * 60));
        h.store.sweep_alerts().unwrap();
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(restart).retry_of, Some(normal));
        h.clock.advance(Duration::from_secs(10 * 60));
        h.store.sweep_alerts().unwrap();
        assert!(h.tick().is_empty());
        let exit = if clean {
            Exit::Job { succeeded: true }
        } else {
            Exit::Timeout
        };
        h.store
            .end_activation(restart, exit, &Ended::default())
            .unwrap();
        h.clock.advance(Duration::from_secs(10 * 60));
        let [later] = h.tick().try_into().unwrap();
        let batch = h.row(later).subject().unwrap().id.unwrap();
        assert_eq!(
            h.store.current_alert_batch_members(batch).unwrap(),
            vec![alert]
        );
    }
}

#[test]
fn a_hand_up_from_an_alert_batch_takes_only_the_open_alerts() {
    for answered in [1, 2] {
        let h = cheap();
        let alerts = ["one stalled", "two stalled"].map(|body| {
            let new = NewPost {
                sender: "yardd".into(),
                addressee: Some(ROLE.into()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: body.into(),
            };
            h.store.new_post(&new).unwrap().id
        });
        // To the next sweep.
        let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
        h.clock.advance(Duration::from_millis(ms as u64));
        let [id] = h.tick().try_into().unwrap();
        for alert in &alerts[..answered] {
            h.post(ROLE, "", PostKind::Post, Some(*alert));
        }
        h.store.hand_up_activation(id, "A ruling.").unwrap();
        end(&h, id, true);
        let (next, brief) = following(&h);
        assert!(brief.contains("What it left open: A ruling."), "{brief}");
        let batch = h.row(next).subject().unwrap().id.unwrap();
        let members = h.store.current_alert_batch_members(batch).unwrap();
        assert_eq!(members, alerts[answered..]);
    }
}
