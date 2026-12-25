//! Which model a role's run starts on, by what woke it (roles.md section
//! 10, "The model of a session"; t-1795).

use super::*;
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
    let h = harness(&every_key());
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
    let h = harness(&every_key());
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
        // A role's post also wakes the role directly, and the fired
        // commitment's run may share that wake's session and cheap model.
        let model = if by == OWNER { NORMAL } else { "model-b-" };
        assert_on(&h, started_on(&h, "due:"), model);
    }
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
