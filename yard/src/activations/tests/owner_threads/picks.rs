//! The owner's model and effort picks (roles.md section 10, "The owner's
//! pick"; t-2623).

use super::*;

fn pick(h: &Harness, root: i64, model: &str, effort: &str) {
    h.store
        .set_thread_pick(root, Some(model), Some(effort))
        .unwrap();
}

#[test]
fn fiber_to_picked_opus_and_back_starts_fresh_without_cheaper_notes() {
    let mut h = threads();
    role(&mut h).model = Some(
        toml::from_str("model = 'fiber/codex/test'\nfamily = 'openai'\neffort = 'medium'").unwrap(),
    );
    role(&mut h).owner_threads = Some(toml::from_str("start = 'model'\nopus = { model = 'claude-opus-test', family = 'anthropic', effort = 'low' }").unwrap());
    h.jobs.resumable();
    let root = h.post(OWNER, ROLE, PostKind::Post, None);
    let first = started(&h, "fiber/codex/test");
    let prior = answer(&mut h, first, root);
    settle(&h, first);
    pick(&h, root, "opus", "high");
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let opus = started(&h, "claude-opus-test");
    assert_eq!(h.row(opus).model.as_deref(), Some("claude-opus-test:high"));
    assert!(!h.row(opus).resumed);
    assert!(brief(&h).contains(&format!("P-{prior}")));
    assert!(!brief(&h).contains("The owner picked this model"));
    let (restored, _, _) = crate::activations::restore(&h.store, &h.config, opus).unwrap();
    assert!(!restored.contains("The owner picked this model"));
    assert!(h.store.hand_up_activation(opus, "A ruling.").is_err());
    let opus_post = answer(&mut h, opus, root);
    settle(&h, opus);
    pick(&h, root, "auto", "auto");
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let again = started(&h, "fiber/codex/test");
    assert!(!h.row(again).resumed);
    assert!(brief(&h).contains(&format!("P-{opus_post}")));
    settle(&h, again);
}

#[test]
fn start_opus_uses_the_entry_when_configured() {
    let mut h = threads();
    role(&mut h).model =
        Some(toml::from_str("model = 'fiber/codex/test'\nfamily = 'openai'").unwrap());
    role(&mut h).owner_threads = Some(
        toml::from_str(
            "start = 'opus'\nopus = { model = 'claude-opus-test', family = 'anthropic' }",
        )
        .unwrap(),
    );
    h.post(OWNER, ROLE, PostKind::Post, None);
    let id = started(&h, "claude-opus-test");
    settle(&h, id);
}

#[test]
fn a_message_switches_a_running_fiber_thread_to_opus_and_back() {
    let mut h = threads();
    role(&mut h).model =
        Some(toml::from_str("model = 'fiber/codex/test'\nfamily = 'openai'").unwrap());
    role(&mut h).owner_threads = Some(
        toml::from_str(
            "start = 'model'\nopus = { model = 'claude-opus-test', family = 'anthropic' }",
        )
        .unwrap(),
    );
    h.jobs.resumable();
    let root = h.post(OWNER, ROLE, PostKind::Post, None);
    let mut run = started(&h, "fiber/codex/test");
    for (pick, model) in [("opus", "claude-opus-test"), ("auto", "fiber/codex/test")] {
        h.store.with_pick(Some(pick.into()), None, || {
            h.post(OWNER, ROLE, PostKind::Post, Some(root))
        });
        let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
        assert!(
            crate::sends::as_sent(&h.config.jobs.briefs, &send.text)
                .contains("a following run takes this")
        );
        h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        settle(&h, run);
        run = started(&h, model);
        assert!(!h.row(run).resumed);
    }
    settle(&h, run);
}

#[test]
fn stored_opus_without_an_entry_still_runs_the_fiber_model() {
    let mut h = threads();
    role(&mut h).model =
        Some(toml::from_str("model = 'fiber/codex/test'\nfamily = 'openai'").unwrap());
    role(&mut h).owner_threads = Some(toml::from_str("start = 'model'").unwrap());
    let root = h.store.with_pick(Some("opus".into()), None, || {
        h.post(OWNER, ROLE, PostKind::Post, None)
    });
    let id = started(&h, "fiber/codex/test");
    let role = h.config.role(ROLE);
    let normal = role
        .model
        .as_ref()
        .unwrap()
        .get(crate::types::Tier::Normal)
        .first()
        .unwrap();
    let next = crate::activations::next_thread_model(
        &h.store,
        &role,
        ROLE,
        root,
        h.row(id).session_id,
        normal,
    )
    .unwrap();
    assert_eq!(next.model, "fiber/codex/test");
    settle(&h, id);
}

#[test]
fn ticket_comment_runs_take_the_recorded_threads_model_and_effort() {
    for recorded in [false, true] {
        let mut h = threads();
        role(&mut h).owner_threads = Some(toml::from_str(&format!(
            "start = \"sonnet\"\nsonnet = {{ model = \"{SONNET}\", family = \"anthropic\" }}\nhaiku = {{ model = \"{HAIKU}\", effort = \"low\", family = \"anthropic\" }}\n"
        )).unwrap());
        let ticket = ticket(&h.store, "one", &[]).id;
        let root = h.post_on(OWNER, ROLE, ticket);
        if recorded {
            h.store.open_comment_thread(ticket, root, ROLE).unwrap();
        }
        pick(&h, root, "haiku", "high");
        let first = started(&h, if recorded { HAIKU } else { NORMAL });
        assert_eq!(h.row(first).ticket, Some(ticket));
        if recorded {
            assert_eq!(h.row(first).model.as_deref(), Some("claude-haiku-t:high"));
            settle(&h, first);
            pick(&h, root, "haiku", "medium");
            h.post(OWNER, ROLE, PostKind::Post, Some(root));
            let later = started(&h, HAIKU);
            assert_eq!(h.row(later).ticket, Some(ticket));
            assert_eq!(h.row(later).model.as_deref(), Some("claude-haiku-t:medium"));
        }
    }
}

#[test]
fn a_picked_model_holds_through_every_sign_and_refuses_a_hand_up() {
    let clean = Exit::Job { succeeded: true };
    for (exit, ended) in [
        (clean, job_end(None, true)),
        (failed(), job_end(Some("exit 1"), false)),
    ] {
        let h = threads();
        let (root, id) = opened(&h);
        settle(&h, id);
        pick(&h, root, "haiku", "auto");
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let id = started(&h, HAIKU);
        let told = brief(&h);
        assert!(told.contains("The owner picked this model"), "{told}");
        assert!(!told.contains(CORRECTION), "{told}");
        assert!(h.store.hand_up_activation(id, "A ruling.").is_err());
        assert!(h.store.hand_up_corrected(id, "It was wrong.").is_err());
        h.store.end_activation(id, exit, &ended).unwrap();
        let next = started(&h, HAIKU);
        assert!(moves(&h).is_empty(), "{next}");
    }
}

#[test]
fn a_pick_changed_mid_run_leaves_that_runs_trouble_and_hand_up_alone() {
    for (was, then, runs) in [("haiku", "auto", HAIKU), ("auto", "haiku", SONNET)] {
        let picked = was != "auto";
        for hands_up in [true, false] {
            let h = threads();
            let (root, id) = opened(&h);
            settle(&h, id);
            pick(&h, root, was, "auto");
            h.post(OWNER, ROLE, PostKind::Post, Some(root));
            let id = started(&h, runs);
            pick(&h, root, then, "auto");
            if hands_up {
                let refused = h.store.hand_up_activation(id, "A ruling.").is_err();
                assert_eq!(refused, picked, "{was} to {then}");
            } else {
                h.store
                    .end_activation(id, failed(), &job_end(Some("exit 1"), false))
                    .unwrap();
                assert_eq!(moves(&h).is_empty(), picked, "{was} to {then}");
            }
        }
    }
}

#[test]
fn a_post_sent_mid_run_moves_by_the_runs_starting_pick_and_says_a_changed_one() {
    for (was, then, runs) in [
        ("auto", "haiku", SONNET),
        ("haiku", "auto", HAIKU),
        ("auto", "auto", SONNET),
    ] {
        let mut h = threads();
        let (root, id) = opened(&h);
        settle(&h, id);
        pick(&h, root, was, "auto");
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let id = started(&h, runs);
        let question = inner_question(&mut h, id, root);
        pick(&h, root, then, "auto");
        let told = |post: PostKind, to: i64| {
            h.post(OWNER, ROLE, post, Some(to));
            let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
            h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
            crate::sends::as_sent(&h.config.jobs.briefs, &send.text)
        };
        let answer = told(PostKind::Answer, question);
        assert_eq!(moves(&h).is_empty(), was != "auto", "{was} to {then}");
        let repicked = answer.contains("a following run takes this");
        assert_eq!(repicked, was != then, "{was} to {then}: {answer}");
        // The move is not itself a change of the pick.
        let plain = told(PostKind::Post, root);
        let repicked = plain.contains("a following run takes this");
        assert_eq!(repicked, was != then, "{was} to {then}: {plain}");
    }
}

#[test]
fn auto_after_a_normal_run_stays_there_and_before_one_goes_on_from_start() {
    for (first, then) in [("opus", NORMAL), ("haiku", SONNET)] {
        let h = threads();
        let (root, id) = opened(&h);
        settle(&h, id);
        for (model, runs) in [
            (first, if first == "opus" { NORMAL } else { HAIKU }),
            ("auto", then),
        ] {
            pick(&h, root, model, "auto");
            h.post(OWNER, ROLE, PostKind::Post, Some(root));
            let id = started(&h, runs);
            settle(&h, id);
        }
    }
}

#[test]
fn a_pick_changed_mid_run_makes_one_following_run_only_with_a_message() {
    for message in [true, false] {
        let h = threads();
        let (root, id) = opened(&h);
        match message {
            // As a write does: the post and its pick in one.
            true => h.store.with_pick(Some("opus".into()), None, || {
                h.post(OWNER, ROLE, PostKind::Post, Some(root));
            }),
            false => pick(&h, root, "opus", "auto"),
        }
        if message {
            let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
            let sent = crate::sends::as_sent(&h.config.jobs.briefs, &send.text);
            assert!(sent.starts_with(harness::NO_MORE_TURN), "{sent}");
            assert!(sent.contains("a following run takes this"), "{sent}");
            h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        }
        settle(&h, id);
        if message {
            let next = started(&h, NORMAL);
            let told = brief(&h);
            assert!(told.contains("treat each as unanswered"), "{told}");
            assert!(!told.contains("# Handed to the normal model"), "{told}");
            settle(&h, next);
        }
        assert!(h.tick().is_empty(), "{:?}", h.rows());
        assert!(moves(&h).is_empty());
    }
}

#[test]
fn effort_and_combined_changes_mid_run_follow_once_only_when_messaged() {
    for (model, effort, message, expected, resumed) in [
        (None, "high", true, "claude-sonnet-t:high", true),
        (Some("opus"), "high", true, "model-a:high", false),
        (None, "high", false, "", false),
    ] {
        let mut h = threads();
        role(&mut h).owner_threads = Some(toml::from_str(
            "start = \"sonnet\"\nsonnet = { model = \"claude-sonnet-t\", effort = \"low\", family = \"anthropic\" }\n",
        ).unwrap());
        h.jobs.resumable();
        let (root, first) = opened(&h);
        if message {
            h.store
                .with_pick(model.map(str::to_string), Some(effort.into()), || {
                    h.post(OWNER, ROLE, PostKind::Post, Some(root));
                });
            let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
            assert!(
                crate::sends::as_sent(&h.config.jobs.briefs, &send.text)
                    .contains("a following run takes this")
            );
            h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        } else {
            h.store.set_thread_pick(root, model, Some(effort)).unwrap();
        }
        settle(&h, first);
        if message {
            let [next] = h.tick().try_into().unwrap();
            assert_eq!(h.row(next).model.as_deref(), Some(expected));
            assert_eq!(h.row(next).resumed, resumed);
            settle(&h, next);
        }
        assert!(h.tick().is_empty(), "{:?}", h.rows());
    }
}

#[test]
fn an_auto_model_effort_pick_survives_a_move_up() {
    let mut h = threads();
    role(&mut h).owner_threads = Some(toml::from_str(
        "start = \"sonnet\"\nsonnet = { model = \"claude-sonnet-t\", effort = \"low\", family = \"anthropic\" }\n",
    ).unwrap());
    let root = h.store.with_pick(None, Some("high".into()), || {
        h.post(OWNER, ROLE, PostKind::Post, None)
    });
    let first = started(&h, SONNET);
    assert_eq!(h.row(first).model.as_deref(), Some("claude-sonnet-t:high"));
    h.store.hand_up_activation(first, "A ruling.").unwrap();
    end(&h, first);
    let next = started(&h, NORMAL);
    assert_eq!(h.row(next).model.as_deref(), Some("model-a:high"));
    assert_eq!(
        h.store.thread_pick(root).unwrap(),
        ("auto".into(), "high".into())
    );
    assert_eq!(moves(&h).len(), 1);
    settle(&h, next);
}

#[test]
fn an_effort_change_keeps_the_conversation_and_a_model_change_does_not() {
    let mut h = threads();
    let entry = |model: &str| {
        format!("{{ model = \"{model}\", effort = \"low\", family = \"anthropic\" }}")
    };
    let text = format!(
        "start = \"sonnet\"\nsonnet = {}\nhaiku = {{ model = \"{HAIKU}\", family = \"anthropic\" }}\n",
        entry(SONNET)
    );
    role(&mut h).owner_threads = Some(toml::from_str(&text).unwrap());
    h.jobs.resumable();
    let (root, first) = opened(&h);
    settle(&h, first);
    for (model, effort, recorded, resumed, mid_run) in [
        ("auto", "high", format!("{SONNET}:high"), true, false),
        // Changed by a message into the run before.
        ("auto", "medium", format!("{SONNET}:medium"), true, true),
        // An entry with no effort takes no pick.
        ("haiku", "high", HAIKU.to_string(), false, false),
    ] {
        if !mid_run {
            pick(&h, root, model, effort);
            h.post(OWNER, ROLE, PostKind::Post, Some(root));
        }
        let [id] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).model, Some(recorded), "{model} {effort}");
        assert_eq!(h.row(id).resumed, resumed, "{model} {effort}");
        if model == "auto" && effort == "high" {
            h.store.with_pick(None, Some("medium".into()), || {
                h.post(OWNER, ROLE, PostKind::Post, Some(root));
            });
            let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
            h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
        }
        settle(&h, id);
    }
}
