//! The daily token cap and budget: what it holds, how it counts, and the
//! day turning.

use super::*;
use crate::store::{Declare, Ended, Exit};

fn capped_harness() -> Harness {
    let h = harness("max_tokens_per_day = 100");
    h.jobs.use_tokens(Some(100));
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    h.jobs.hold(true);
    h
}

#[test]
fn restarting_an_owner_started_run_at_the_cap_keeps_its_priority_and_model() {
    let h = capped_harness();
    let root = h.post("owner", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert!(h.row(first).uncapped);
    assert!(h.store.activation_owner_caused(first).unwrap());
    h.store.restart_role_activations(ROLE).unwrap();
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.row(next).subject, format!("post:{root}"));
    assert!(h.row(next).uncapped);
    assert!(h.store.activation_owner_caused(next).unwrap());
    assert_eq!(h.row(next).model, h.row(first).model);
}

#[test]
fn owner_closing_question_with_note_starts_asker_at_cap() {
    let h = capped_harness();
    let question = NewPost {
        sender: ROLE.into(), addressee: Some("owner".into()), kind: PostKind::Question,
        ticket: None, reply_to: None,
        body: json!({"topic":"yard", "keep_list":true, "title":"May I proceed?", "context":[], "options":[], "recommendation":"Yes."}).to_string(),
    };
    let id = h.store.new_post(&question).unwrap().id;
    h.store.close_with_note(id, "Please proceed.", &[]).unwrap();
    assert!(!h.store.topic(id).unwrap().open);
    assert_eq!(h.tick().len(), 1, "owner note should start the asker");
}

#[test]
fn owner_handover_starts_normal_run_at_cap() {
    let h = harness(
        "max_tokens_per_day = 100\nwake_models.post = { model = \"model-b-post\", effort = \"low\", family = \"family-a\" }\n",
    );
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.post("owner", ROLE, PostKind::Post, Some(root));
    h.store
        .end_activation(
            first,
            Exit::Job { succeeded: true },
            &Ended {
                tokens: Some(100),
                ..Ended::default()
            },
        )
        .unwrap();
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    assert_eq!(h.tick().len(), 1, "owner handover should start at the cap");
}

#[test]
fn undelivered_owner_post_starts_followup_at_cap() {
    let h = capped_harness();
    let root = h.post("owner", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store
        .declare_activation_end(first, &Declare::Settled, "Done.")
        .unwrap();
    h.post("owner", ROLE, PostKind::Post, Some(root));
    let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
    h.store
        .end_activation(first, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    h.store.answer_send(send.id, harness::Sent::Ended).unwrap();
    assert_eq!(
        h.tick().len(),
        1,
        "undelivered owner post should start a follow-up"
    );
}

#[test]
fn in_flight_reply_rearms_after_end_only_owner_is_uncapped() {
    for sender in ["owner", "surveyor"] {
        let h = capped_harness();
        let root = h.post("owner", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.store
            .declare_activation_end(first, &Declare::Settled, "Done.")
            .unwrap();
        h.post(sender, ROLE, PostKind::Post, Some(root));
        let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
        h.store.mark_sending(send.id, true).unwrap();
        h.store
            .end_activation(first, Exit::Job { succeeded: true }, &Ended::default())
            .unwrap();
        assert_eq!(h.store.pending_sends().unwrap().len(), 1);
        assert_eq!(h.row(first).state, ActivationState::Ended);
        h.store.answer_send(send.id, harness::Sent::Ended).unwrap();
        let [next] = h
            .rows()
            .into_iter()
            .filter(|row| row.state == ActivationState::Queued)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert_eq!(next.uncapped, sender == "owner", "{sender}");
        assert_eq!(h.tick().len(), usize::from(sender == "owner"), "{sender}");
    }
}

#[test]
fn owner_post_in_retried_capped_run_starts_retry_at_cap() {
    for exit in [
        Exit::Job { succeeded: true },
        Exit::Job { succeeded: false },
        Exit::Timeout,
        Exit::Compacted,
        Exit::Interrupted,
    ] {
        let h = harness("max_tokens_per_day = 100");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        assert!(!h.row(first).uncapped);
        h.post("owner", ROLE, PostKind::Post, Some(root));
        assert_eq!(h.store.pending_sends().unwrap().len(), 1);
        h.store
            .end_activation(
                first,
                exit,
                &Ended {
                    tokens: Some(100),
                    ..Ended::default()
                },
            )
            .unwrap();
        assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
        let [next] = h
            .rows()
            .into_iter()
            .filter(|row| row.retry_of == Some(first))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert!(next.uncapped, "{exit:?}");
        assert_eq!(h.tick(), vec![next.id], "{exit:?}");
    }
}

#[test]
fn role_reply_does_not_gain_owner_exemption() {
    let h = capped_harness();
    let root = h.post("owner", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store
        .declare_activation_end(first, &Declare::Settled, "Done.")
        .unwrap();
    h.store
        .end_activation(first, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    h.post("surveyor", ROLE, PostKind::Post, Some(root));
    assert!(h.tick().is_empty(), "a role reply must remain capped");
}

#[test]
fn owner_reply_to_ordinary_thread_starts_at_daily_cap() {
    let h = harness("max_tokens_per_day = 100");
    h.jobs.use_tokens(Some(100));
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    h.post("owner", ROLE, PostKind::Post, Some(root));
    assert_eq!(
        h.tick().len(),
        1,
        "owner reply should start despite the cap"
    );
}

#[test]
fn the_cap_holds_at_the_sum_counting_no_usage_as_zero() {
    let h = harness("max_tokens_per_day = 100");
    h.jobs.use_tokens(None);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    let row = h.row(first);
    // Unknown is not zero in the row, and so not in the JSON that
    // `yard activation list` and `show` print from it; the cap counts it
    // as zero.
    assert_eq!((row.tokens, row.usage.as_deref()), (None, Some("unknown")));
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(json["usage"], "unknown");
    assert!(json["tokens"].is_null(), "{json}");
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 0);
    h.jobs.use_tokens(Some(100));
    h.post("switchyard", ROLE, PostKind::Post, None);
    let [second] = h.tick().try_into().unwrap();
    h.store.stop_activation(second).unwrap();
    h.tick();
    assert_eq!(h.row(second).tokens, Some(100));
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    let held = h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [last] = h.rows()[2..].to_vec().try_into().unwrap();
    assert_eq!(
        (last.subject, last.state),
        (format!("topic:{held}"), ActivationState::Queued)
    );
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains("100 tokens") && alert.contains("max_tokens_per_day of 100"));
}

#[test]
fn the_day_turning_releases_held_starts_and_the_owner_is_alerted_once() {
    // No self-improvement run takes a start when the day turns.
    let h = harness("max_tokens_per_day = 100\nmax_parallel = 4\nimprove_every_hours = 0");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    let (t1, t2) = (
        ticket(&h.store, "one", &[]).id,
        ticket(&h.store, "two", &[]).id,
    );
    h.park(t1);
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.park(t1);
    h.park(t2);
    assert!(h.tick().is_empty());
    assert!(h.tick().is_empty());
    assert_eq!(h.alerts().len(), 1, "one alert for the current held starts");
    // The owner's own note is never held.
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [started] = h.tick().try_into().unwrap();
    assert_eq!(h.row(started).subject, format!("post:{note}"));
    h.post(ROLE, "", PostKind::Post, Some(note));
    assert!(h.tick().is_empty());
    assert_eq!(h.row(started).end_reason, Some(EndReason::Settled));
    h.jobs.use_tokens(Some(10));
    // The card stays open while the day lasts, and closes once it turns.
    let root = |h: &Harness| {
        let filter = PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        h.store.read_posts(&filter).unwrap()[0].id
    };
    let card = root(&h);
    h.store.close_token_caps().unwrap();
    assert!(h.store.topic(card).unwrap().open);
    h.clock.advance(DAY);
    h.store.close_token_caps().unwrap();
    let topic = h.store.topic(card).unwrap();
    assert!(!topic.open);
    assert_eq!(
        topic.replies.last().unwrap().body,
        format!(
            "A new day began: {} may work again",
            crate::store::cards::cap(ROLE)
        )
    );
    let parks: Vec<Activation> = h
        .rows()
        .into_iter()
        .filter(|row| row.subject.starts_with("park:"))
        .collect();
    // Only current parks wait for the cap; the released park never starts.
    assert_eq!(h.tick(), vec![parks[1].id, parks[2].id]);
    assert_eq!(h.row(parks[0].id).state, ActivationState::Ended);
    assert_eq!(h.row(parks[0].id).end_reason, Some(EndReason::Settled));
    assert_eq!(h.row(parks[0].id).started_at, None);
    let next = h.tick();
    assert_eq!(next.len(), 2);
    assert_eq!(h.row(next[0]).retry_of, Some(parks[1].id));
    assert_eq!(h.row(next[1]).retry_of, Some(parks[2].id));
}

#[test]
fn the_cap_counts_what_a_running_job_reported_and_across_midnight() {
    let h = harness("max_tokens_per_day = 100\nmax_parallel = 4\nactivation_max_minutes = 3000");
    h.jobs.hold(true);
    h.jobs.use_tokens(Some(100));
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).state, ActivationState::Running);
    assert_eq!(h.row(first).tokens, Some(100));
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    // Another subject waits though the role has a free place.
    h.post("switchyard", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    assert_eq!(h.alerts().len(), 1);
    // The day turns while the first still runs: its figure still counts.
    h.clock.advance(DAY);
    assert!(h.tick().is_empty());
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    assert_eq!(h.alerts().len(), 2, "one alert for the new day");
}

#[test]
fn a_manual_start_is_held_by_the_cap_unless_it_is_an_owners_note() {
    let h = harness("max_tokens_per_day = 100");
    h.jobs.use_tokens(Some(100));
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    let topic = Subject::of(SubjectKind::Topic, Some(root));
    let manual = h.store.start_activation(ROLE, topic, ROLE).unwrap();
    assert!(!manual.uncapped);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(manual.id).state, ActivationState::Queued);
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [started] = h.tick().try_into().unwrap();
    h.store.stop_activation(started).unwrap();
    h.tick();
    let again = Subject::of(SubjectKind::Post, Some(note));
    let manual = h.store.start_activation(ROLE, again, ROLE).unwrap();
    assert!(manual.uncapped);
    assert_eq!(h.tick(), vec![manual.id]);
}

#[test]
fn a_role_with_no_budget_waits_for_the_owner() {
    let h = build("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.post("surveyor", ROLE, PostKind::Alert, None);
    assert!(h.rows().is_empty());
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("post:{note}"));
}

#[test]
fn a_start_the_cap_holds_keeps_no_place_on_its_ticket_for_an_owners_note() {
    let h = harness("max_tokens_per_day = 100");
    h.jobs.use_tokens(Some(100));
    let t1 = ticket(&h.store, "one", &[]).id;
    h.post_on("surveyor", ROLE, t1);
    let [first] = h.tick().try_into().unwrap();
    // It ends unsettled with the cap used up: its restart is held.
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    let held = h.rows()[1].clone();
    assert_eq!(held.state, ActivationState::Queued);
    let note = h.post_on("owner", ROLE, t1);
    let started = h.tick();
    let owners = h.rows()[2].clone();
    assert_eq!(owners.subject, format!("post:{note}"));
    assert_eq!(started, vec![owners.id]);
    assert_eq!(h.row(held.id).state, ActivationState::Queued);
}

/// The cap's day is the owner's: it does not turn at 00:00 UTC, which is
/// 4 pm in California, but at midnight there.
#[test]
fn the_cap_counts_and_turns_by_the_day_in_the_owners_zone() {
    let h = harness("max_tokens_per_day = 100\nmax_parallel = 4\nimprove_every_hours = 0");
    h.clock.set_los_angeles();
    let at = |text| crate::store::parse_at(text).unwrap();
    for (when, tokens) in [("2026-12-24T23:59Z", 60), ("2026-12-25T00:01Z", 40)] {
        h.clock.step(at(when));
        h.jobs.use_tokens(Some(tokens));
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.store.stop_activation(id).unwrap();
        h.tick();
    }
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains("on 2026-12-24"), "{alert}");
    assert!(!alert.contains("UTC"), "{alert}");
    // The reset time is midnight Pacific, in the words a card uses.
    let resets = crate::store::cards::clock_words(at("2026-12-25T08:00Z"), h.store.now());
    let filter = PostFilter {
        addressee: "owner",
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    };
    let card = h.store.read_posts(&filter).unwrap().remove(0);
    let shown = serde_json::to_string(&card).unwrap();
    assert!(
        shown.contains(&format!("Its work waits until {resets}.")),
        "{shown}"
    );
    h.clock.step(at("2026-12-25T07:59Z"));
    h.store.close_token_caps().unwrap();
    assert!(h.store.topic(card.id).unwrap().open);
    assert!(h.tick().is_empty());
    h.clock.step(at("2026-12-25T08:00Z"));
    h.store.close_token_caps().unwrap();
    assert!(!h.store.topic(card.id).unwrap().open);
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 0);
    assert!(!h.tick().is_empty());
}

#[test]
fn a_run_on_another_machine_counts_toward_the_roles_parallel_limit() {
    let mut h = harness("max_parallel = 1\nimprove_every_hours = 0");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.config.service.host = "second".to_string();
    // Later runs are placed there, and it is where this tick starts them.
    h.store.set_routing(h.config.park_routing()).unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);

    assert!(h.tick().is_empty());

    h.store.stop_activation(first).unwrap();
    assert_eq!(h.tick().len(), 1);
}

#[test]
fn tokens_spent_on_another_machine_count_toward_the_roles_daily_cap() {
    let mut h = capped_harness();
    h.config.service.host = "second".to_string();
    // Later runs are placed there, and it is where this tick starts them.
    h.store.set_routing(h.config.park_routing()).unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);

    assert!(h.tick().is_empty());

    // A new day's cap lets it start there.
    h.clock.advance(DAY);
    assert!(!h.tick().is_empty());
}
