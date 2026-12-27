//! Which model a role's run starts on, by what woke it (roles.md section
//! 10, "The model of a session"; t-1795).

use super::*;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::second_review::SecondReviewAsk;
use crate::store::{CommitmentState, NewReach, OWNER};
use crate::types::TicketId;

const NORMAL: &str = "model-a";
const MINUTE: Duration = Duration::from_secs(60);

fn entry(key: &str, model: &str) -> String {
    format!(
        "wake_models.{key} = {{ model = \"{model}\", effort = \"low\", family = \"family-a\" }}\n"
    )
}

/// Every key set, each on a model of its own.
fn every_key() -> String {
    [
        "reminder",
        "alert",
        "status",
        "post",
        "wake_on",
        "park.job_failed",
    ]
    .map(|key| entry(key, &format!("model-b-{}", key.replace('.', "-"))))
    .concat()
}

fn model_of(h: &Harness, id: i64) -> String {
    h.row(id).model.expect("a model")
}

#[track_caller]
fn assert_on(h: &Harness, id: i64, model: &str) {
    let got = model_of(h, id);
    assert!(got.starts_with(model), "{got} is not {model}");
}

/// Advance past every timed commitment and sweep, then tick.
fn later(h: &Harness) -> Vec<i64> {
    h.clock.advance(20 * MINUTE);
    h.store.fire_due().unwrap();
    let mut started = h.tick();
    // A sweep waits for the next 10-minute boundary.
    h.clock.advance(10 * MINUTE);
    started.extend(h.tick());
    started
}

fn started_on(h: &Harness, subject: &str) -> i64 {
    h.rows()
        .iter()
        .rev()
        .find(|row| row.subject.starts_with(subject) && row.model.is_some())
        .unwrap_or_else(|| panic!("no run on {subject}: {:?}", h.rows()))
        .id
}

fn alert(h: &Harness) {
    let t = ticket(&h.store, "stalled", &[]).id;
    h.store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some(ROLE.into()),
            kind: PostKind::Alert,
            ticket: Some(t),
            reply_to: None,
            body: format!("{t} stalled"),
        })
        .unwrap();
}

fn remind(h: &Harness, trigger: &str) -> i64 {
    h.store
        .add_commitment(ROLE, trigger, "check the pull request", 30)
        .unwrap()
        .id
}

/// Wake the role for `key` and return the run it started.
fn wake(h: &mut Harness, key: &str) -> i64 {
    match key {
        "reminder" => {
            remind(h, "in:2m");
            later(h);
            started_on(h, "due:")
        }
        "alert" => {
            alert(h);
            later(h);
            started_on(h, "alerts")
        }
        "status" => {
            h.config.status.every_hours = 4;
            let t = ticket(&h.store, "one", &[]).id;
            h.park(t);
            h.tick();
            started_on(h, "status:")
        }
        "post" => {
            h.post("surveyor", ROLE, PostKind::Post, None);
            h.tick();
            started_on(h, "topic:")
        }
        "wake_on" => {
            ticket(&h.store, "new one", &[]);
            h.tick();
            h.rows().last().unwrap().id
        }
        _ => {
            let t = ticket(&h.store, "one", &[]).id;
            h.park(t);
            h.tick();
            started_on(h, "park:")
        }
    }
}

const KEYS: [&str; 6] = [
    "reminder",
    "alert",
    "status",
    "post",
    "wake_on",
    "park.job_failed",
];

fn extra(key: &str) -> &'static str {
    match key {
        "wake_on" => "wake_on = [\"ticket:*:new\"]\n",
        _ => "",
    }
}

#[test]
fn cache_wakes_are_independent_of_model_wakes() {
    for key in KEYS {
        let cache_key = if key == "post" { "topic" } else { key };
        let mut h = harness(&format!("{}wake_cache.{cache_key} = \"5m\"\n", extra(key)));
        let id = wake(&mut h, key);
        assert_eq!(h.row(id).wake_reason.as_deref(), Some(cache_key), "{key}");
        assert_eq!(h.row(id).prompt_cache.as_deref(), Some("5m"), "{key}");
    }
}

#[test]
fn with_no_table_every_wake_starts_on_the_roles_model() {
    for key in KEYS {
        let mut h = harness(extra(key));
        let id = wake(&mut h, key);
        assert_on(&h, id, NORMAL);
    }
}

#[test]
fn each_key_picks_the_model_of_its_own_wakes() {
    for key in KEYS {
        let mut h = harness(&format!("{}{}", extra(key), every_key()));
        let id = wake(&mut h, key);
        assert_on(&h, id, &format!("model-b-{}", key.replace('.', "-")));
        // One key alone leaves every other wake on the normal model.
        let other = if key == "post" { "alert" } else { "post" };
        let mut h = harness(&format!("{}{}", extra(other), entry(key, "model-b")));
        let id = wake(&mut h, other);
        assert_on(&h, id, NORMAL);
    }
}

#[test]
fn an_owners_post_and_a_reply_of_theirs_start_on_the_normal_model() {
    let h = harness(&format!(
        "{}{}",
        every_key(),
        entry("topic", "model-b-topic")
    ));
    let root = h.post(OWNER, ROLE, PostKind::Post, None);
    h.tick();
    assert_on(&h, started_on(&h, "post:"), NORMAL);
    h.clock.advance(MINUTE);
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let [id] = h.tick().try_into().unwrap();
    assert_on(&h, id, NORMAL);
}

#[test]
fn a_decision_to_ratify_starts_on_the_normal_model() {
    let h = harness(&format!(
        "{}{}",
        every_key(),
        entry("topic", "model-b-topic")
    ));
    let t = ticket(&h.store, "one", &[]).id;
    let new = NewPost {
        sender: "surveyor".into(),
        addressee: Some(ROLE.into()),
        kind: PostKind::Decision,
        ticket: Some(t),
        reply_to: None,
        body: "A ruling\nRead at: none.\nRule.".into(),
    };
    let reach = NewReach {
        major: true,
        ..NewReach::default()
    };
    h.store
        .new_post_with(&new, &[], (None, None), Some(&reach))
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    assert_on(&h, id, NORMAL);
}

#[test]
fn a_second_review_alert_and_its_reminder_start_on_the_normal_model() {
    for late in [false, true] {
        let h = harness(&every_key());
        let t = ticket(&h.store, "one", &[]).id;
        let ask = SecondReviewAsk {
            ticket: t,
            title: "one",
            pr: None,
            head: "abc123",
            paths: &[],
            check: &[".github/workflows/ci.yml".to_string()],
            role: ROLE,
        };
        match late {
            false => h.store.second_review_alert(&ask),
            true => h.store.second_review_late_alert(&ask),
        }
        .unwrap()
        .unwrap();
        later(&h);
        let row = h.rows().pop().expect("a run");
        assert_on(&h, row.id, NORMAL);
        assert_eq!(row.wake_reason.as_deref(), Some("second_review"));
    }
}

#[test]
fn a_reminder_batch_with_one_marked_reminder_runs_on_the_normal_model() {
    for marked in [false, true] {
        let h = harness(&every_key());
        remind(&h, "in:2m");
        let second = remind(&h, "in:2m");
        if marked {
            h.store.mark_commitment(second, true).unwrap();
        }
        later(&h);
        let model = if marked { NORMAL } else { "model-b-reminder" };
        assert_on(&h, started_on(&h, "due:"), model);
    }
}

#[test]
fn a_reminder_unmarked_again_runs_on_its_key() {
    let h = harness(&every_key());
    let id = remind(&h, "in:2m");
    assert!(h.store.mark_commitment(id, true).unwrap().normal_model);
    assert!(!h.store.mark_commitment(id, false).unwrap().normal_model);
    later(&h);
    assert_on(&h, started_on(&h, "due:"), "model-b-reminder");
    h.store
        .close_commitment(id, CommitmentState::Done, None)
        .unwrap();
    assert!(h.store.mark_commitment(id, true).is_err());
}

#[test]
fn a_session_moves_up_on_an_owners_post_and_stays_there() {
    let h = harness(&every_key());
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    h.tick();
    assert_on(&h, started_on(&h, "park:"), "model-b-park-job_failed");
    h.end_all(&[t]);
    h.clock.advance(MINUTE);
    h.post_on(OWNER, ROLE, t);
    let [owner] = h.tick().try_into().unwrap();
    assert_on(&h, owner, NORMAL);
    h.clock.advance(MINUTE);
    h.park(t);
    h.tick();
    assert_on(&h, started_on(&h, "park:"), NORMAL);
}

#[test]
fn a_cheap_session_moves_up_on_a_reason_with_no_key_and_stays_on_another_cheap_one() {
    for keyed in [false, true] {
        let mut models = entry("park.job_failed", "model-b-first");
        if keyed {
            models += &entry("park.ci_failed", "model-b-second");
        }
        let h = harness(&models);
        let t = ticket(&h.store, "one", &[]).id;
        h.park(t);
        h.tick();
        assert_on(&h, started_on(&h, "park:"), "model-b-first");
        h.end_all(&[t]);
        h.clock.advance(MINUTE);
        h.park_saying(t, "ci_failed");
        let [next] = h.tick().try_into().unwrap();
        assert_on(&h, next, if keyed { "model-b-first" } else { NORMAL });
    }
}

#[test]
fn a_session_whose_key_is_gone_runs_on_the_normal_model() {
    let mut h = harness(&entry("park.job_failed", "model-b-first"));
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    h.tick();
    h.end_all(&[t]);
    let other = harness(&entry("alert", "model-b-alert"));
    let models = other.config.roles.expect("roles")[ROLE].wake_models.clone();
    let roles = h.config.roles.as_mut().expect("roles");
    roles.get_mut(ROLE).unwrap().wake_models = models;
    h.clock.advance(MINUTE);
    h.park(t);
    let [next] = h.tick().try_into().unwrap();
    assert_on(&h, next, NORMAL);
}

/// t-1772: the preparation run acts on parks, so `status`, the note's key,
/// does not pick its model.
#[test]
fn a_status_notes_preparation_run_starts_on_the_normal_model() {
    let mut h = harness(&every_key());
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    for _ in 0..4 {
        h.tick();
    }
    h.config.status.every_hours = 4;
    h.tick();
    assert_on(&h, started_on(&h, "status_prep:"), NORMAL);
}

#[test]
fn topic_uses_its_entry_and_falls_back_to_post() {
    for (settings, expected) in [
        (
            format!(
                "{}{}",
                entry("post", "model-b-post"),
                entry("topic", "model-b-topic")
            ),
            "model-b-topic",
        ),
        (entry("post", "model-b-post"), "model-b-post"),
        (String::new(), NORMAL),
    ] {
        let mut h = harness(&settings);
        let id = wake(&mut h, "post");
        assert_on(&h, id, expected);
    }
}

#[test]
fn owner_reply_moves_a_cheap_topic_to_normal() {
    let h = harness(&entry("topic", "model-b-topic"));
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert_on(&h, first, "model-b-topic");
    h.clock.advance(MINUTE);
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let [next] = h.tick().try_into().unwrap();
    assert_on(&h, next, NORMAL);
}

#[test]
fn an_owners_answer_after_a_cheap_topic_runs_on_normal() {
    let mut h = harness(&entry("topic", "model-b-topic"));
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert_on(&h, first, "model-b-topic");
    h.writing(Some(first));
    let question = h.post(ROLE, OWNER, PostKind::Question, None);
    h.writing(None);
    h.post(OWNER, ROLE, PostKind::Answer, Some(question));
    let [answer] = h.tick().try_into().unwrap();
    assert_on(&h, answer, NORMAL);
}

#[test]
fn a_ratification_in_a_cheap_topic_moves_to_normal() {
    let h = harness(&entry("topic", "model-b-topic"));
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert_on(&h, first, "model-b-topic");
    let decision = NewPost {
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
        .new_post_with(&decision, &[ROLE.to_string()], (None, None), Some(&reach))
        .unwrap();
    h.store
        .declare_activation_end(first, &crate::store::Declare::Settled, "Nothing owed.")
        .unwrap();
    h.store
        .end_activation(first, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    let [next] = h.tick().try_into().unwrap();
    assert_on(&h, next, NORMAL);
}

#[test]
fn a_topic_hand_up_uses_the_normal_model() {
    let h = harness(&entry("topic", "model-b-topic"));
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert_on(&h, first, "model-b-topic");
    h.store
        .hand_up_activation(first, "Needs judgment.")
        .unwrap();
    h.store
        .end_activation(first, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    let [next] = h.tick().try_into().unwrap();
    assert_on(&h, next, NORMAL);
}

#[test]
fn status_preparation_uses_its_entry() {
    let mut h = harness(&entry("status_prep", "model-b-prep"));
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    for _ in 0..4 {
        h.tick();
    }
    h.config.status.every_hours = 4;
    h.tick();
    assert_on(&h, started_on(&h, "status_prep:"), "model-b-prep");
}

#[test]
fn a_refused_command_in_status_preparation_runs_on_normal() {
    let mut h = harness(&entry("status_prep", "model-b-prep"));
    let t = ticket(&h.store, "one", &[]).id;
    h.park_saying(t, "denied");
    for _ in 0..4 {
        h.tick();
    }
    h.config.status.every_hours = 4;
    h.tick();
    assert_on(&h, started_on(&h, "status_prep:"), NORMAL);
}

#[test]
fn a_status_preparation_hand_up_delays_the_note() {
    let mut h = harness(&entry("status_prep", "model-b-prep"));
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    for _ in 0..4 {
        h.tick();
    }
    h.jobs.hold(true);
    h.config.status.every_hours = 4;
    let [first] = h.tick().try_into().unwrap();
    assert_on(&h, first, "model-b-prep");
    h.store
        .hand_up_activation(first, "Needs judgment.")
        .unwrap();
    h.store
        .end_activation(first, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    let [next] = h.tick().try_into().unwrap();
    assert_on(&h, next, NORMAL);
    assert!(h.row(next).subject.starts_with("status_prep:"));
    assert!(
        !h.rows()
            .iter()
            .any(|row| row.subject.starts_with("status:"))
    );
    h.store
        .end_activation(next, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
    h.tick();
    assert!(
        h.rows()
            .iter()
            .any(|row| row.subject.starts_with("status:"))
    );
}

#[test]
fn a_preparation_run_has_no_cache_key_and_the_notes_own_run_takes_status() {
    let mut h = harness("prompt_cache = \"1h\"\nwake_cache.status = \"5m\"\n");
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    for _ in 0..4 {
        h.tick();
    }
    h.jobs.hold(true);
    h.config.status.every_hours = 4;
    h.tick();
    let prep = started_on(&h, "status_prep:");
    let recorded = |id| {
        let row = h.row(id);
        (row.wake_reason, row.prompt_cache)
    };
    let pair = |reason: &str, lifetime: &str| (Some(reason.into()), Some(lifetime.into()));
    assert_eq!(recorded(prep), pair("status_prep", "1h"));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(recorded(started_on(&h, "status:")), pair("status", "5m"));
}

/// An older owner post a session was given does not count by itself; one
/// no session was given does.
#[test]
fn only_an_owners_words_no_session_was_given_count() {
    let h = harness(&every_key());
    let given = h.post(OWNER, ROLE, PostKind::Post, None);
    h.tick();
    let new = h.post(OWNER, "surveyor", PostKind::Post, None);
    for (post, counts) in [(given, false), (new, true)] {
        let owners = crate::brief::Owners::default();
        let got = wake_model::gives_new_owner_words(&h.store, ROLE, vec![post], "", &owners);
        assert_eq!(got.unwrap(), counts, "P-{post}");
    }
}

#[test]
fn a_commitment_the_owner_fired_runs_normal_and_one_a_role_fired_runs_on_its_key() {
    for by in [OWNER, "surveyor"] {
        let h = harness(&every_key());
        remind(&h, "post:post");
        h.post(by, ROLE, PostKind::Post, None);
        h.tick();
        later(&h);
        let model = if by == OWNER {
            NORMAL
        } else {
            "model-b-reminder"
        };
        assert_on(&h, started_on(&h, "due:"), model);
    }
}

#[test]
fn a_commitment_fired_by_an_answer_is_judged_by_who_answered() {
    for by in [OWNER, "surveyor"] {
        let h = harness(&every_key());
        // A question to a role is of old: today's go to the owner only, so
        // only such a one has a role's answer.
        let asked = h
            .store
            .insert_old_post(&NewPost {
                sender: ROLE.into(),
                addressee: Some("surveyor".into()),
                kind: PostKind::Question,
                ticket: None,
                reply_to: None,
                body: "Which way?".into(),
            })
            .unwrap()
            .id;
        remind(&h, &format!("topic:{asked}:closed"));
        h.post(by, ROLE, PostKind::Answer, Some(asked));
        h.tick();
        later(&h);
        let model = if by == OWNER {
            NORMAL
        } else {
            "model-b-reminder"
        };
        assert_on(&h, started_on(&h, "due:"), model);
    }
}

#[test]
fn a_commitment_fired_by_a_decision_is_judged_by_who_decided() {
    for by in [OWNER, "surveyor"] {
        let h = harness(&every_key());
        remind(&h, "post:decision");
        let t = ticket(&h.store, "one", &[]).id;
        h.store
            .new_post(&NewPost {
                sender: by.into(),
                addressee: Some(ROLE.into()),
                kind: PostKind::Decision,
                ticket: Some(t),
                reply_to: None,
                body: "A ruling\nRead at: none.\nRule.".into(),
            })
            .unwrap();
        h.tick();
        later(&h);
        let model = if by == OWNER {
            NORMAL
        } else {
            "model-b-reminder"
        };
        assert_on(&h, started_on(&h, "due:"), model);
    }
}

#[test]
fn a_marked_repeating_commitment_fires_on_the_normal_model() {
    for marked in [false, true] {
        let h = harness(&every_key());
        let id = h
            .store
            .add_repeating_commitment(
                ROLE,
                "post:post",
                "check the pull request",
                30,
                Some(100_000_000),
            )
            .unwrap()
            .id;
        if marked {
            h.store.mark_commitment(id, true).unwrap();
        }
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.tick();
        later(&h);
        let model = if marked { NORMAL } else { "model-b-reminder" };
        assert_on(&h, started_on(&h, "due:"), model);
    }
}

/// How a park's owner reply stands with the role before the park's run.
enum Seen {
    Never,
    Given,
}

/// A park whose thread holds an owner's reply that woke nobody, so only what
/// the prompt gives can move the run up. Returns the run and the reply.
fn park_with_owners_reply(h: &mut Harness, seen: Seen) -> (i64, i64) {
    // An earlier session of the role, on another subject.
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [earlier] = h.tick().try_into().unwrap();
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    let reply = owners_reply_on_the_park(h, t);
    if let Seen::Given = seen {
        let session = h.row(earlier).session_id.expect("a session");
        h.store
            .record_post_deliveries(session, &[(reply, 1)], false)
            .unwrap();
    }
    h.clock.advance(MINUTE);
    h.tick();
    (started_on(h, "park:"), reply)
}

fn owners_reply_on_the_park(h: &Harness, ticket: TicketId) -> i64 {
    let root = h.store.old_park_root(ticket).unwrap();
    h.store
        .insert_old_post(&NewPost {
            sender: OWNER.into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: Some(root),
            body: "Hold the release.".into(),
        })
        .unwrap()
        .id
}

fn key_of(h: &Harness, id: i64) -> Option<String> {
    let session = h.row(id).session_id.expect("a session");
    h.store.session_wake_key(session).unwrap()
}

/// The model of the launched job that was given the owner's `post`.
#[track_caller]
fn launched_with(h: &Harness, post: i64) -> String {
    let name = format!("post P-{post} by owner");
    h.jobs
        .started()
        .into_iter()
        .filter_map(|spec| spec.activation)
        .find(|a| a.owner_messages.iter().any(|m| m.contains(&name)))
        .expect("a job given the post")
        .model
}

/// D-1795-1: the launched job's model and the session's key follow what the
/// park's prompt gives.
#[test]
fn a_fresh_park_session_is_judged_by_whether_its_owners_words_are_new() {
    for (seen, model, key) in [
        (Seen::Given, "model-b-park-job_failed", "park.job_failed"),
        (Seen::Never, NORMAL, "normal"),
    ] {
        let mut h = harness(&format!(
            "{}wake_cache.park.job_failed = \"5m\"\n",
            every_key()
        ));
        let (id, reply) = park_with_owners_reply(&mut h, seen);
        assert_eq!(h.row(id).prompt_cache.as_deref(), Some("5m"));
        assert_eq!(h.row(id).wake_reason.as_deref(), Some("park.job_failed"));
        let launched = launched_with(&h, reply);
        assert!(launched.starts_with(model), "{launched} is not {model}");
        assert_on(&h, id, model);
        assert_eq!(key_of(&h, id).as_deref(), Some(key));
    }
}

/// An owner's message the run did not take, or held for a turn a failed run
/// never had, is new again to the run that follows.
#[test]
fn an_owners_words_a_run_did_not_take_move_the_next_one_up() {
    let h = harness(&every_key());
    let t = ticket(&h.store, "one", &[]).id;
    h.park(t);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    assert_on(&h, first, "model-b-park-job_failed");
    let reply = owners_reply_on_the_park(&h, t);
    let session = h.row(first).session_id.expect("a session");
    h.store
        .record_post_deliveries(session, &[(reply, 1)], false)
        .unwrap();
    h.store
        .record_owner_messages(session, first, &[reply])
        .unwrap();
    h.jobs.use_usage(Usage {
        owner_unread: Some(1),
        ..Usage::default()
    });
    h.jobs.hold(false);
    h.tick();
    h.tick();
    let next = h.rows().pop().expect("a restart");
    assert!(next.id != first, "no restart");
    assert_on(&h, next.id, NORMAL);
    assert_eq!(key_of(&h, next.id).as_deref(), Some("normal"));
}

#[test]
fn an_unseen_owner_decision_on_a_linked_ticket_moves_a_park_to_normal() {
    let h = harness(&entry("park.job_failed", "model-b-park"));
    let subject = ticket(&h.store, "subject", &[]).id;
    let linked = ticket(&h.store, "dependency", &[]).id;
    h.store.block(subject, linked).unwrap();
    let decision = h
        .store
        .new_post_with(
            &NewPost {
                sender: OWNER.to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Decision,
                ticket: Some(linked),
                reply_to: None,
                body: "Read at: none.\nKeep the dependency unchanged.".to_string(),
            },
            &[],
            (None, None),
            Some(&NewReach::default()),
        )
        .unwrap();
    h.park(subject);
    let [id] = h.tick().try_into().unwrap();
    let spec = h.jobs.started().pop().unwrap();
    assert!(
        spec.brief
            .contains(&format!("P-{} on {linked} by owner", decision.id)),
        "{}",
        spec.brief
    );
    assert_on(&h, id, NORMAL);
    assert_eq!(key_of(&h, id).as_deref(), Some("normal"));
}

#[test]
fn an_improve_run_starts_on_the_normal_model() {
    let h = harness(&format!("improve_every_hours = 4\n{}", every_key()));
    h.post(OWNER, ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    h.jobs.hold(true);
    h.clock.advance(DAY);
    h.tick();
    assert_on(&h, started_on(&h, "improve"), NORMAL);
}

#[test]
fn a_ticket_id_names_a_session_of_its_own() {
    // Guards the assumption of the park tests above.
    let h = harness(&every_key());
    let (a, b): (TicketId, TicketId) =
        (ticket(&h.store, "a", &[]).id, ticket(&h.store, "b", &[]).id);
    h.park(a);
    h.park(b);
    h.tick();
    let sessions: Vec<_> = h.rows().iter().map(|row| row.session_id).collect();
    assert_eq!(sessions.len(), 2);
    assert!(sessions[0] != sessions[1], "{sessions:?}");
}
