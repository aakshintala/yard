//! A cheaper run hands to the normal model (roles.md section 10,
//! "Boundaries"; D-1777-1 point 3, D-1777-2).

use super::*;
use crate::store::{CommitmentState, Declare, NewReach, OWNER};

const NORMAL: &str = "model-a";
const CHEAP: &str = "model-b-post";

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
            assert_eq!(brief.matches("while you work:").count(), 2, "{brief}");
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
