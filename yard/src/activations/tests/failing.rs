//! One alert for a role that keeps failing (console-api.md, Alerts a role
//! acts on): what it gathers, when it ends and its reminder.

use super::*;
use crate::push::notice_for;
use crate::store::Post;

const TWO_ROLES: &str = "[roles.surveyor]\ncharter = {CHARTER}\n\
     model = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n\
     max_tokens_per_day = 100000000\n";

/// Fail the next `n` activation jobs.
fn fail(h: &Harness, n: usize) {
    for _ in 0..n {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
}

/// Run one activation and its retry to their ends.
fn fail_twice(h: &Harness) {
    for _ in 0..3 {
        h.tick();
    }
}

/// The alerts `yardd` wrote to `addressee`.
fn written(h: &Harness, addressee: &str) -> Vec<Post> {
    let filter = PostFilter {
        addressee,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    };
    h.store
        .read_posts(&filter)
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd" && post.addressee == addressee)
        .collect()
}

/// The lines under `root` that send the owner a push.
fn pushes(h: &Harness, root: &Post) -> Vec<String> {
    h.store
        .topic(root.id)
        .unwrap()
        .replies
        .into_iter()
        .filter(|post| notice_for(&h.store, post).unwrap().is_some())
        .map(|post| post.body)
        .collect()
}

#[test]
fn fourteen_failures_in_two_minutes_give_one_alert_that_counts_them() {
    let h = harness("");
    fail(&h, 28);
    for n in 0..14 {
        let ticket = ticket(&h.store, &format!("work {n}"), &[]).id;
        h.post_on("surveyor", ROLE, ticket);
    }
    for _ in 0..29 {
        h.clock.advance(Duration::from_secs(4));
        h.tick();
    }
    assert_eq!(h.rows().len(), 28);
    let [alert] = written(&h, "owner").try_into().unwrap();
    let detail = alert.detail.clone().unwrap_or_default();
    assert!(
        format!("{}\n{detail}", alert.body).contains("14 pieces of work are affected."),
        "{}\n{detail}",
        alert.body
    );
    let replies = h.store.topic(alert.id).unwrap().replies;
    assert_eq!(replies.len(), 13, "{replies:?}");
    for reply in &replies {
        assert!(
            reply.body.starts_with("Also failed twice on "),
            "{}",
            reply.body
        );
    }
    assert!(pushes(&h, &alert).is_empty());
}

#[test]
fn each_failing_role_has_its_own_alert() {
    let h = harness(TWO_ROLES);
    fail(&h, 8);
    for role in [ROLE, "surveyor", ROLE, "surveyor"] {
        h.post("owner", role, PostKind::Post, None);
    }
    for _ in 0..8 {
        h.tick();
    }
    assert_eq!(h.rows().len(), 8);
    let alerts = h.alerts();
    assert_eq!(alerts.len(), 2, "{alerts:?}");
    assert!(alerts.iter().all(|text| text.contains("2 pieces of work")));
}

#[test]
fn an_owner_held_alert_reminds_once_with_one_push_across_a_restart() {
    let h = harness("");
    h.store.start_yardd_run().unwrap();
    fail(&h, 4);
    h.post("surveyor", ROLE, PostKind::Post, None);
    fail_twice(&h);
    restart_yardd(&h);
    h.post("surveyor", ROLE, PostKind::Post, None);
    fail_twice(&h);
    let [alert] = written(&h, "owner").try_into().unwrap();
    h.clock.advance(Duration::from_secs(58 * 60));
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    assert!(pushes(&h, &alert).is_empty());
    h.clock.advance(Duration::from_secs(60));
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    let reminder = ["Still failing after 60 minutes: 2 pieces of work"];
    assert_eq!(pushes(&h, &alert), reminder);
    restart_yardd(&h);
    h.clock.advance(DAY);
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    assert_eq!(pushes(&h, &alert), reminder);
    assert_eq!(written(&h, "owner").len(), 1);
}

#[test]
fn a_role_held_alert_gives_the_owner_its_card_at_sixty_minutes_and_no_more() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    fail(&h, 4);
    for _ in 0..2 {
        h.post("surveyor", ROLE, PostKind::Post, None);
        fail_twice(&h);
    }
    assert!(written(&h, "owner").is_empty());
    h.clock.advance(Duration::from_secs(60 * 60));
    let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert!(
        card.body
            .contains("Still failing after 60 minutes: 2 pieces of work."),
        "{}",
        card.body
    );
    let [line] = h.store.topic(card.id).unwrap().replies.try_into().unwrap();
    assert!(
        line.body.starts_with("Also failed twice on "),
        "{}",
        line.body
    );
    assert!(pushes(&h, &card).is_empty());
    h.clock.advance(DAY);
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    assert_eq!(written(&h, "owner").len(), 1);
    assert_eq!(written(&h, "switchyard").len(), 1);
}

#[test]
fn a_failure_after_the_role_ran_well_raises_a_new_alert() {
    let h = harness("");
    fail(&h, 2);
    h.post("surveyor", ROLE, PostKind::Post, None);
    fail_twice(&h);
    assert_eq!(written(&h, "owner").len(), 1);
    // A start proves nothing: the alert ends when the run does.
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    assert_eq!(h.tick().len(), 1);
    assert_eq!(h.alert_keys().len(), 1);
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert!(h.alert_keys().is_empty());
    fail(&h, 2);
    h.post("surveyor", ROLE, PostKind::Post, None);
    fail_twice(&h);
    assert_eq!(written(&h, "owner").len(), 2);
    assert_eq!(h.alert_keys().len(), 1);
}

impl Harness {
    /// The open "failed twice" alert keys.
    fn alert_keys(&self) -> Vec<String> {
        self.store
            .open_alert_keys(crate::store::alerts::AlertKind::ActivationFailed)
            .unwrap()
    }
}
