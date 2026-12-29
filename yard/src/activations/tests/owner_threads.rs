//! The owner's threads that start on a cheaper model (roles.md section 10,
//! "Owner threads"; t-1897).

use super::*;
use crate::ports::job_runner::{JobOutput, JobState, Usage};
use crate::store::second_review::SecondReviewAsk;
use crate::store::testing::ticket;
use crate::store::{Declare, NewReach, OWNER, ThreadMove};

const NORMAL: &str = "model-a";
const SONNET: &str = "claude-sonnet-t";
const HAIKU: &str = "claude-haiku-t";
const CORRECTION: &str = "hand-up --corrected --why";

mod picks;
mod report;

fn setting(h: &mut Harness, start: &str) {
    let entry = |model: &str| format!("{{ model = \"{model}\", family = \"anthropic\" }}");
    let text = format!(
        "start = \"{start}\"\nsonnet = {}\nhaiku = {}\n",
        entry(SONNET),
        entry(HAIKU)
    );
    role(h).owner_threads = Some(toml::from_str(&text).unwrap());
}

fn role(h: &mut Harness) -> &mut crate::config::Role {
    h.config.roles.as_mut().unwrap().get_mut(ROLE).unwrap()
}

fn threads() -> Harness {
    let mut h = harness("");
    h.jobs.hold(true);
    setting(&mut h, "sonnet");
    h
}

fn started(h: &Harness, model: &str) -> i64 {
    let [id] = h.tick().try_into().unwrap();
    let ran = h.row(id).model.unwrap();
    assert!(ran.starts_with(model), "{ran}");
    id
}

/// A new thread of the owner's, its run held on the cheaper model.
fn opened(h: &Harness) -> (i64, i64) {
    let root = h.post(OWNER, ROLE, PostKind::Post, None);
    (root, started(h, SONNET))
}

fn end(h: &Harness, id: i64) {
    let exit = Exit::Job { succeeded: true };
    h.store.end_activation(id, exit, &Ended::default()).unwrap();
}

fn settle(h: &Harness, id: i64) {
    h.store
        .declare_activation_end(id, &Declare::Settled, "Nothing owed.")
        .unwrap();
    end(h, id);
}

/// The prompt of the run started last, started fresh or resumed.
fn brief(h: &Harness) -> String {
    h.jobs.started().pop().unwrap().brief
}

fn moves(h: &Harness) -> Vec<ThreadMove> {
    h.store.thread_moves().unwrap()
}

/// The role posts in the thread from running activation `id`.
fn answer(h: &mut Harness, id: i64, root: i64) -> i64 {
    h.writing(Some(id));
    let post = h.post(ROLE, OWNER, PostKind::Post, Some(root));
    h.writing(None);
    post
}

#[test]
fn a_new_thread_starts_on_the_entry_and_keeps_it_for_follow_ups_and_other_wakes() {
    for (start, model) in [("sonnet", SONNET), ("haiku", HAIKU), ("opus", NORMAL)] {
        let mut h = threads();
        setting(&mut h, start);
        let root = h.post(OWNER, ROLE, PostKind::Post, None);
        let first = started(&h, model);
        assert_eq!(brief(&h).contains(CORRECTION), model != NORMAL);
        // A restore after a compaction says the same.
        let (restored, _, _) = crate::activations::restore(&h.store, &h.config, first).unwrap();
        assert_eq!(restored.contains(CORRECTION), model != NORMAL);
        settle(&h, first);
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let next = started(&h, model);
        settle(&h, next);
        h.post("surveyor", ROLE, PostKind::Post, Some(root));
        let other = started(&h, model);
        settle(&h, other);
        assert!(moves(&h).is_empty());
    }
}

#[test]
fn owner_thread_cache_and_resume_window() {
    for (covered, setting, minutes, resumes) in [
        (true, Some("5m"), 30, true),
        (true, Some("5m"), 61, false),
        (false, Some("5m"), 30, false),
        (true, None, 30, false),
    ] {
        let mut h = threads();
        role(&mut h).prompt_cache = Some(
            if covered && setting.is_some() {
                "1h"
            } else {
                "5m"
            }
            .into(),
        );
        role(&mut h).owner_threads.as_mut().unwrap().prompt_cache = setting.map(str::to_string);
        h.jobs.resumable();
        h.jobs.use_usage(Usage {
            last_context: Some(200_000),
            ..Usage::default()
        });
        let root = h.post(
            if covered { OWNER } else { "surveyor" },
            ROLE,
            PostKind::Post,
            None,
        );
        let first = started(&h, if covered { SONNET } else { NORMAL });
        assert_eq!(h.row(first).prompt_cache.as_deref(), Some("5m"));
        assert_eq!(
            h.jobs
                .started()
                .last()
                .unwrap()
                .activation
                .as_ref()
                .unwrap()
                .prompt_cache
                .as_deref(),
            Some("5m")
        );
        h.store
            .declare_activation_end(first, &Declare::Settled, "Done")
            .unwrap();
        h.jobs.hold(false);
        h.tick();
        h.clock.advance(Duration::from_secs(minutes * 60));
        h.jobs.hold(true);
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let next = started(&h, if covered { SONNET } else { NORMAL });
        assert_eq!(
            h.row(next).resumed,
            resumes,
            "covered={covered} setting={setting:?} minutes={minutes}"
        );
        assert_eq!(h.row(next).prompt_cache.as_deref(), Some("5m"));
        assert_eq!(
            h.jobs
                .started()
                .last()
                .unwrap()
                .activation
                .as_ref()
                .unwrap()
                .prompt_cache
                .as_deref(),
            Some("5m")
        );
    }
}

#[test]
fn owner_thread_cache_survives_a_move_and_leaves_other_wakes_alone() {
    let mut h = threads();
    role(&mut h).prompt_cache = Some("1h".into());
    role(&mut h).owner_threads.as_mut().unwrap().prompt_cache = Some("5m".into());
    let (root, first) = opened(&h);
    assert_eq!(h.row(first).prompt_cache.as_deref(), Some("5m"));
    h.store.hand_up_activation(first, "A ruling.").unwrap();
    end(&h, first);
    let moved = started(&h, NORMAL);
    assert_eq!(h.row(moved).prompt_cache.as_deref(), Some("5m"));
    assert_eq!(
        h.jobs
            .started()
            .last()
            .unwrap()
            .activation
            .as_ref()
            .unwrap()
            .prompt_cache
            .as_deref(),
        Some("5m")
    );
    settle(&h, moved);
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let after = started(&h, NORMAL);
    assert_eq!(h.row(after).prompt_cache.as_deref(), Some("5m"));
    settle(&h, after);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let other = started(&h, NORMAL);
    assert_eq!(h.row(other).prompt_cache.as_deref(), Some("1h"));
}

#[test]
fn a_thread_the_role_already_had_a_session_in_stays_on_the_normal_model() {
    let mut h = harness("");
    h.jobs.hold(true);
    let root = h.post(OWNER, ROLE, PostKind::Post, None);
    let first = started(&h, NORMAL);
    settle(&h, first);
    setting(&mut h, "sonnet");
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let next = started(&h, NORMAL);
    settle(&h, next);
    // A new thread beside it takes the setting.
    let (_, new) = opened(&h);
    settle(&h, new);
    assert!(moves(&h).is_empty());
}

#[test]
fn a_thread_a_role_started_is_not_covered() {
    let h = threads();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let first = started(&h, NORMAL);
    settle(&h, first);
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    started(&h, NORMAL);
}

#[test]
fn an_owners_post_mid_run_is_sent_as_it_is_and_starts_no_further_run() {
    let h = threads();
    let (root, id) = opened(&h);
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
    let sent = crate::sends::as_sent(&h.config.jobs.briefs, &send.text);
    assert!(!sent.contains("hand-up"), "{sent}");
    h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
    settle(&h, id);
    assert!(h.tick().is_empty(), "{:?}", h.rows());
    assert!(moves(&h).is_empty());
}

#[test]
fn a_session_whose_entry_or_setting_is_gone_runs_on_the_normal_model() {
    for off in [true, false] {
        let mut h = threads();
        let (root, id) = opened(&h);
        settle(&h, id);
        match off {
            true => role(&mut h).owner_threads = None,
            false => role(&mut h).owner_threads.as_mut().unwrap().sonnet = None,
        }
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let next = started(&h, NORMAL);
        settle(&h, next);
        // It does not go back down.
        setting(&mut h, "sonnet");
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        started(&h, NORMAL);
    }
}

#[test]
fn a_changed_start_leaves_a_session_on_its_entry() {
    let mut h = threads();
    let (root, id) = opened(&h);
    settle(&h, id);
    setting(&mut h, "haiku");
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    started(&h, SONNET);
}

#[test]
fn a_hand_up_moves_the_thread_once_and_records_it() {
    for (corrected, reason) in [(false, "asked"), (true, "corrected")] {
        let mut h = threads();
        let (root, id) = opened(&h);
        let said = answer(&mut h, id, root);
        match corrected {
            true => h.store.hand_up_corrected(id, "It was wrong.").unwrap(),
            false => h.store.hand_up_activation(id, "A ruling.").unwrap(),
        }
        // A second sign in the run does not replace the first.
        match corrected {
            true => h.store.hand_up_activation(id, "Again.").unwrap(),
            false => h.store.hand_up_corrected(id, "Again.").unwrap(),
        }
        end(&h, id);
        let next = started(&h, NORMAL);
        let told = brief(&h);
        assert!(told.contains("say plainly what you correct"), "{told}");
        assert!(told.contains(&format!("P-{said}:")), "{told}");
        assert!(!told.contains(CORRECTION), "{told}");
        assert!(h.store.hand_up_activation(next, "More.").is_err());
        let [moved] = moves(&h).try_into().unwrap();
        assert_eq!((moved.role.as_str(), moved.root), (ROLE, root));
        assert_eq!((moved.activation, moved.reason.as_str()), (id, reason));
        assert!(moved.from_model.starts_with(SONNET), "{moved:?}");
        assert!(moved.to_model.starts_with(NORMAL), "{moved:?}");
        settle(&h, next);
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        let after = started(&h, NORMAL);
        assert!(!brief(&h).contains("say plainly what you correct"));
        settle(&h, after);
        assert_eq!(moves(&h).len(), 1);
    }
}

#[test]
fn a_move_with_no_earlier_answer_asks_for_no_correction() {
    let h = threads();
    let (_, id) = opened(&h);
    h.store.hand_up_activation(id, "A design.").unwrap();
    end(&h, id);
    started(&h, NORMAL);
    assert!(!brief(&h).contains("say plainly what you correct"));
}

#[test]
fn the_owners_decision_moves_the_thread_idle_or_mid_run() {
    for mid_run in [false, true] {
        let h = threads();
        let (root, id) = opened(&h);
        if !mid_run {
            settle(&h, id);
        }
        let decision = NewPost {
            sender: OWNER.into(),
            addressee: Some(ROLE.into()),
            kind: PostKind::Decision,
            ticket: None,
            reply_to: Some(root),
            body: "Do it the other way.".into(),
        };
        h.store.new_post(&decision).unwrap();
        // A decision is its own topic: it takes its own run, not a send.
        assert!(h.store.pending_sends().unwrap().is_empty());
        if mid_run {
            settle(&h, id);
        }
        let next = started(&h, NORMAL);
        settle(&h, next);
        while let Some(more) = h.tick().pop() {
            assert!(h.row(more).model.unwrap().starts_with(NORMAL));
            settle(&h, more);
        }
        let [moved] = moves(&h).try_into().unwrap();
        assert_eq!((moved.root, moved.reason.as_str()), (root, "required"));
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        started(&h, NORMAL);
    }
}

#[test]
fn a_decision_to_ratify_takes_the_normal_model_and_moves_the_thread() {
    let h = {
        let mut h = harness(
            "\n[roles.surveyor]\ncharter = {CHARTER}\n\
             model = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n",
        );
        h.jobs.hold(true);
        setting(&mut h, "sonnet");
        h
    };
    let (root, id) = opened(&h);
    settle(&h, id);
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
    let ran: Vec<i64> = h
        .tick()
        .into_iter()
        .filter(|id| h.row(*id).role == ROLE)
        .collect();
    assert!(!ran.is_empty());
    for id in ran {
        assert!(h.row(id).model.unwrap().starts_with(NORMAL));
    }
    let [moved] = moves(&h).try_into().unwrap();
    assert_eq!((moved.root, moved.reason.as_str()), (root, "required"));
}

/// The owner's note to the role as the app sends one to Direct.
fn note(h: &Harness) -> i64 {
    let new = NewPost {
        sender: OWNER.into(),
        addressee: Some(ROLE.into()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "a note".into(),
    };
    h.store.new_post_placed(&new, &[], None, None).unwrap().id
}

/// The owner's reply with no `to` in the thread of `root`.
fn follow_up(h: &Harness, root: i64) {
    let new = NewPost {
        sender: OWNER.into(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "and also".into(),
    };
    h.store.new_post_placed(&new, &[], None, None).unwrap();
}

#[test]
fn new_direct_threads_take_the_entry_and_one_from_before_the_setting_does_not() {
    let mut h = harness("");
    h.jobs.resumable();
    h.jobs.hold(true);
    let old = note(&h);
    let first = started(&h, NORMAL);
    settle(&h, first);
    setting(&mut h, "sonnet");
    let (one, two) = (note(&h), note(&h));
    let [a, b] = h.tick().try_into().unwrap();
    assert_ne!(h.row(a).session_id, h.row(b).session_id);
    for id in [a, b] {
        assert!(h.row(id).model.unwrap().starts_with(SONNET));
    }
    // Mid-run: sent to its own thread's run, which keeps the model.
    follow_up(&h, one);
    let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
    assert_eq!(send.activation, Some(a));
    h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
    settle(&h, a);
    settle(&h, b);
    assert!(h.tick().is_empty(), "{:?}", h.rows());
    // Idle: each thread's next run takes its session and model up.
    follow_up(&h, two);
    let next = started(&h, SONNET);
    assert_eq!(h.row(next).session_id, h.row(b).session_id);
    settle(&h, next);
    follow_up(&h, old);
    let next = started(&h, NORMAL);
    assert_eq!(h.row(next).session_id, h.row(first).session_id);
    assert!(moves(&h).is_empty());
}

#[test]
fn a_move_is_on_the_audit_record() {
    let h = threads();
    let (root, id) = opened(&h);
    h.store.hand_up_activation(id, "A design.").unwrap();
    end(&h, id);
    let [record] = h.store.thread_moved_records().unwrap().try_into().unwrap();
    let [moved] = moves(&h).try_into().unwrap();
    let expected = serde_json::json!({
        "role": ROLE, "root": root, "activation": id, "reason": "asked",
        "from_model": moved.from_model, "to_model": moved.to_model, "at": moved.at,
    });
    assert_eq!(record, expected);
}

#[test]
fn the_next_brief_holds_only_what_was_posted_in_the_thread() {
    let mut h = threads();
    let (root, id) = opened(&h);
    let said = answer(&mut h, id, root);
    h.writing(Some(id));
    let elsewhere = h.post(ROLE, OWNER, PostKind::Post, None);
    h.writing(None);
    h.store.hand_up_activation(id, "A design.").unwrap();
    end(&h, id);
    let next = h.tick();
    assert!(!next.is_empty());
    let told = brief(&h);
    assert!(told.contains(&format!("P-{said}:")), "{told}");
    assert!(!told.contains(&format!("P-{elsewhere}:")), "{told}");
}

/// A question inside the owner's thread, as the board stored one before a
/// question went to the owner as a root only.
fn inner_question(h: &mut Harness, id: i64, root: i64) -> i64 {
    let question = answer(h, id, root);
    h.store.rewrite_post(question, "kind", "question");
    h.store.rewrite_post(question, "addressee", OWNER);
    question
}

#[test]
fn the_owners_answer_in_the_thread_moves_it_idle_or_mid_run() {
    for mid_run in [false, true] {
        let mut h = threads();
        let (root, id) = opened(&h);
        let question = inner_question(&mut h, id, root);
        if !mid_run {
            settle(&h, id);
        }
        h.post(OWNER, ROLE, PostKind::Answer, Some(question));
        if mid_run {
            let [send] = h.store.pending_sends().unwrap().try_into().unwrap();
            h.store.answer_send(send.id, harness::Sent::Sent).unwrap();
            // The hand-over line asks for a hand-up: the answer was first.
            h.store.hand_up_activation(id, "As told.").unwrap();
            end(&h, id);
        }
        // Mid-run, the run that was asked to hand up runs again beside the
        // answer's own run.
        let next = h.tick();
        assert_eq!(next.len(), if mid_run { 2 } else { 1 });
        for id in next {
            assert!(h.row(id).model.unwrap().starts_with(NORMAL));
            settle(&h, id);
        }
        let [moved] = moves(&h).try_into().unwrap();
        assert_eq!((moved.root, moved.reason.as_str()), (root, "required"));
        assert_eq!(h.store.thread_moved_records().unwrap().len(), 1);
    }
}

#[test]
fn a_hand_up_before_the_owners_answer_stays_the_reason() {
    let mut h = threads();
    let (root, id) = opened(&h);
    let question = inner_question(&mut h, id, root);
    h.store.hand_up_corrected(id, "It was wrong.").unwrap();
    h.post(OWNER, ROLE, PostKind::Answer, Some(question));
    let [moved] = moves(&h).try_into().unwrap();
    assert_eq!(moved.reason, "corrected");
}

/// A role's question today is a root of its own, outside the owner's thread:
/// its answer runs on the normal model and leaves the thread as it was.
#[test]
fn the_owners_answer_to_a_roles_question_takes_the_normal_model() {
    for mid_run in [false, true] {
        let mut h = threads();
        let (root, id) = opened(&h);
        h.writing(Some(id));
        let question = h.post(ROLE, OWNER, PostKind::Question, None);
        h.writing(None);
        if !mid_run {
            settle(&h, id);
        }
        h.post(OWNER, ROLE, PostKind::Answer, Some(question));
        let ran = started(&h, NORMAL);
        settle(&h, ran);
        if mid_run {
            assert!(h.store.pending_sends().unwrap().is_empty());
            settle(&h, id);
        }
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        started(&h, SONNET);
        assert!(moves(&h).is_empty());
    }
}

/// yardd writes a second-review alert as a root on its ticket, so it is
/// never in the owner's thread: it takes its own run on the normal model.
#[test]
fn a_second_review_takes_the_normal_model_beside_a_covered_thread() {
    for mid_run in [false, true] {
        let h = threads();
        let (root, id) = opened(&h);
        if !mid_run {
            settle(&h, id);
        }
        let ask = SecondReviewAsk {
            ticket: ticket(&h.store, "one", &[]).id,
            title: "one",
            pr: None,
            head: "abc123",
            paths: &[],
            check: &[".github/workflows/ci.yml".to_string()],
            role: ROLE,
        };
        let alert = h.store.second_review_alert(&ask).unwrap().unwrap();
        let ran = started(&h, NORMAL);
        assert_eq!(h.row(ran).wake_reason.as_deref(), Some("second_review"));
        h.store
            .resolve_topic(alert.id, ROLE, Some("Read."))
            .unwrap();
        settle(&h, ran);
        if mid_run {
            assert!(h.store.pending_sends().unwrap().is_empty());
            settle(&h, id);
        }
        h.post(OWNER, ROLE, PostKind::Post, Some(root));
        started(&h, SONNET);
        assert!(moves(&h).is_empty());
    }
}

fn failed() -> Exit {
    Exit::Job { succeeded: false }
}

/// What a job read back says of how it ended.
fn job_end(failure: Option<&str>, repeated_error: bool) -> Ended {
    Ended {
        failure: failure.map(str::to_string),
        // After anything the store has recorded.
        repeated_error_at: repeated_error.then_some(i64::MAX),
        ..Ended::default()
    }
}

/// End run `id` and take the one run that follows, on the normal model, with
/// no restart beside it.
fn replaced(h: &Harness, id: i64, exit: Exit, ended: &Ended) -> i64 {
    h.store.end_activation(id, exit, ended).unwrap();
    let next = started(h, NORMAL);
    assert_eq!(h.row(next).retry_of, None);
    next
}

#[test]
fn each_automatic_sign_moves_the_thread_once_with_one_replacement_run() {
    let clean = Exit::Job { succeeded: true };
    for (exit, ended, reason) in [
        (clean, job_end(None, true), "repeated_error"),
        (failed(), job_end(Some("exit 1"), false), "run_failed"),
        (Exit::Timeout, job_end(Some("timeout"), false), "run_failed"),
        // Ended cleanly with nothing posted: unsettled.
        (clean, Ended::default(), "run_failed"),
        // The first sign stored stands.
        (failed(), job_end(Some("exit 1"), true), "repeated_error"),
    ] {
        let h = threads();
        let (root, id) = opened(&h);
        let next = replaced(&h, id, exit, &ended);
        let [moved] = moves(&h).try_into().unwrap();
        assert_eq!(
            (moved.root, moved.activation, moved.reason.as_str()),
            (root, id, reason)
        );
        assert_eq!(h.store.thread_moved_records().unwrap().len(), 1);
        // A second sign, on the normal model, moves nothing and restarts as
        // any run does.
        h.store
            .end_activation(next, failed(), &job_end(Some("exit 1"), true))
            .unwrap();
        let again = started(&h, NORMAL);
        assert_eq!(h.row(again).retry_of, Some(next));
        assert_eq!(moves(&h).len(), 1);
    }
}

#[test]
fn a_hand_up_stays_the_reason_when_the_run_then_shows_trouble() {
    let h = threads();
    let (_, id) = opened(&h);
    h.store.hand_up_activation(id, "A design.").unwrap();
    replaced(&h, id, failed(), &job_end(Some("exit 1"), true));
    let [moved] = moves(&h).try_into().unwrap();
    assert_eq!(moved.reason, "asked");
}

#[test]
fn a_repeated_error_before_a_hand_up_is_the_reason() {
    let h = threads();
    let (_, id) = opened(&h);
    let repeated = h.store.now().0 - 1;
    h.store.hand_up_activation(id, "A design.").unwrap();
    // Not on the audit record until the run's end has said what came first.
    assert!(h.store.thread_moved_records().unwrap().is_empty());
    let ended = Ended {
        repeated_error_at: Some(repeated),
        ..Ended::default()
    };
    replaced(&h, id, Exit::Job { succeeded: true }, &ended);
    let [moved] = moves(&h).try_into().unwrap();
    assert_eq!(
        (moved.reason.as_str(), moved.at),
        ("repeated_error", repeated)
    );
    let records = h.store.thread_moved_records().unwrap();
    assert_eq!(records.len(), 1);
    assert!(
        format!("{records:?}").contains("repeated_error"),
        "{records:?}"
    );
}

/// The signals a job's result carries reach the move through the tick.
#[test]
fn the_tick_takes_the_signals_of_a_jobs_result() {
    let usage = |failure: Option<&str>, repeated_error_at| Usage {
        failure: failure.map(str::to_string),
        repeated_error_at,
        ..Usage::default()
    };
    let (ok, bad) = (JobState::Succeeded, JobState::Failed);
    for (state, usage, reason) in [
        (ok, usage(None, Some(1)), Some("repeated_error")),
        (bad, usage(Some("exit 1"), None), Some("run_failed")),
        (bad, usage(Some("limit"), None), None),
        (bad, usage(Some("lost"), None), None),
        (bad, usage(Some("cut"), None), None),
    ] {
        let h = threads();
        h.post(OWNER, ROLE, PostKind::Post, None);
        h.jobs.use_usage(usage.clone());
        h.jobs.script(JobKind::Activation, state, JobOutput::None);
        h.tick();
        h.jobs.hold(false);
        h.tick();
        let moved: Vec<String> = moves(&h).into_iter().map(|m| m.reason).collect();
        assert_eq!(
            moved,
            Vec::from_iter(reason.map(str::to_string)),
            "{usage:?}"
        );
    }
}

#[test]
fn a_harness_or_host_interruption_is_not_a_sign() {
    let unlaunched = Ended {
        tokens: Some(0),
        ..Ended::default()
    };
    for (exit, ended) in [
        (failed(), job_end(Some("limit"), false)),
        (failed(), job_end(Some("cut"), false)),
        (failed(), job_end(Some("lost"), false)),
        (failed(), unlaunched),
        (Exit::Interrupted, Ended::default()),
        (Exit::Compacted, Ended::default()),
    ] {
        let h = threads();
        let (_, id) = opened(&h);
        h.store.end_activation(id, exit, &ended).unwrap();
        // The usual restart, still on the cheaper model.
        let next = started(&h, SONNET);
        assert_eq!(h.row(next).retry_of, Some(id), "{exit:?} {ended:?}");
        assert!(moves(&h).is_empty(), "{exit:?} {ended:?}");
    }
}

#[test]
fn a_stopped_run_starts_nothing_whatever_it_showed() {
    let h = threads();
    let (_, id) = opened(&h);
    h.store
        .end_activation(id, Exit::Stopped, &job_end(Some("stopped"), true))
        .unwrap();
    assert!(h.tick().is_empty());
    assert!(moves(&h).is_empty());
}

#[test]
fn a_failed_run_that_had_answered_hands_its_post_to_the_next_brief() {
    let mut h = threads();
    let (root, id) = opened(&h);
    let said = answer(&mut h, id, root);
    replaced(&h, id, failed(), &job_end(Some("exit 1"), false));
    let told = brief(&h);
    assert!(told.contains("# Handed to the normal model"), "{told}");
    assert!(told.contains(&format!("P-{said}:")), "{told}");
    assert!(told.contains("say plainly what you correct"), "{told}");
}
