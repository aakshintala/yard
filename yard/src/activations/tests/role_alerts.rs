//! The alerts a role acts on (console-api.md Amendment 15).

use super::*;
use crate::store::Post;
use crate::store::alerts::{AlertKind, Raise};
use crate::store::cards::Card;

/// [`harness`] with `[alerts]` set by `lines`.
fn routed(lines: &str) -> Harness {
    harness(&format!("[alerts]\n{lines}\n"))
}

/// The alerts `yardd` wrote to `to`.
fn to(h: &Harness, to: &str) -> Vec<Post> {
    let filter = PostFilter {
        addressee: to,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    };
    h.store
        .read_posts(&filter)
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd" && post.addressee == to)
        .collect()
}

fn card(first: &str) -> Card {
    Card {
        first: first.to_string(),
        means: "One ticket waits.".to_string(),
        act: vec!["Nothing is needed from you: switchyard has it.".to_string()],
        controls: Vec::new(),
        evidence: vec!["Since 10:00".to_string()],
        detail: None,
        key: None,
    }
}

fn raise(h: &Harness, kind: AlertKind, key: &str, ticket: Option<TicketId>) -> Post {
    h.store
        .raise_alert(Raise {
            kind,
            key: key.to_string(),
            card: card("Box has been unreachable since 10:00"),
            ticket,
            subject: None,
            away: None,
        })
        .unwrap()
        .expect("an alert")
}

fn reply(h: &Harness, sender: &str, root: i64) -> Post {
    let id = h.post(sender, "", PostKind::Post, Some(root));
    h.store.post(id).unwrap()
}

fn closing(h: &Harness, root: i64) -> Option<String> {
    let topic = h.store.topic(root).unwrap();
    (!topic.open).then(|| topic.replies.last().unwrap().body.clone())
}

#[test]
fn github_not_answering_goes_to_switchyard_without_the_owners_lines() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let t = ticket(&h.store, "a", &[]).id;
    h.store.condition_hold("github:r", t).unwrap();
    assert!(
        h.store
            .condition_alert("github:r", 0, Some("down"))
            .unwrap()
    );
    let [alert] = to(&h, "switchyard").try_into().unwrap();
    assert!(
        alert.body.starts_with("GitHub has not answered for r for "),
        "{}",
        alert.body
    );
    assert!(!alert.body.contains("Nothing is needed"), "{}", alert.body);
    assert!(to(&h, "owner").is_empty());
}

#[test]
fn a_check_queued_too_long_goes_to_switchyard_without_the_owners_lines() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let t = ticket(&h.store, "a", &[]).id;
    h.store.condition_hold("ci-queued:r", t).unwrap();
    assert!(
        h.store
            .condition_alert("ci-queued:r", 0, Some("queued"))
            .unwrap()
    );
    let [alert] = to(&h, "switchyard").try_into().unwrap();
    assert!(
        alert
            .body
            .starts_with(&format!("{t}: CI has been queued for ")),
        "{}",
        alert.body
    );
    assert!(!alert.body.contains("Nothing is needed"), "{}", alert.body);
    assert!(to(&h, "owner").is_empty());
    // The queued check clearing closes the role's topic with the
    // clearing line.
    assert!(h.store.condition_release("ci-queued:r", t).unwrap());
    assert_eq!(
        closing(&h, alert.id).as_deref(),
        Some("Yard is no longer waiting on the queued CI for r")
    );
}

#[test]
fn a_token_cap_goes_to_the_role_that_paces_the_work() {
    let h = harness("max_tokens_per_day = 100\n[alerts]\ntoken_cap = \"switchyard\"");
    h.store.waiter_opened("switchyard", None).unwrap();
    h.jobs.use_tokens(Some(100));
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [alert] = to(&h, "switchyard").try_into().unwrap();
    assert!(
        alert
            .body
            .starts_with("Flywheel has used its tokens for today"),
        "{}",
        alert.body
    );
    assert!(to(&h, "owner").is_empty());
    // The day turning ends it.
    h.clock.advance(DAY);
    h.store.close_token_caps().unwrap();
    assert!(closing(&h, alert.id).is_some());
}

#[test]
fn an_activation_failing_twice_goes_to_switchyard() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.tick().is_empty());
    let [alert] = to(&h, "switchyard").try_into().unwrap();
    assert!(
        alert.body.starts_with("Flywheel failed twice on "),
        "{}",
        alert.body
    );
    assert!(to(&h, "owner").is_empty());
}

#[test]
fn the_roles_own_token_cap_goes_to_the_owner_at_once_saying_so() {
    let h = harness("max_tokens_per_day = 100");
    h.jobs.use_tokens(Some(100));
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [card] = to(&h, "owner").try_into().unwrap();
    assert!(
        card.body
            .contains("This is about flywheel, which would have had it."),
        "{}",
        card.body
    );
    assert!(to(&h, ROLE).is_empty());
}

#[test]
fn a_role_with_activations_and_no_token_cap_is_not_there() {
    let h = build("[alerts]\ngithub_repo = \"flywheel\"");
    let card = raise(&h, AlertKind::GithubRepo, "github:r", None);
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .contains("Flywheel would have had this and is not running."),
        "{}",
        card.body
    );
    assert!(h.rows().is_empty());
}

#[test]
fn closed_ticket_ends_role_alert_and_owner_card() {
    let h = routed("host = \"flywheel\"");
    let t = ticket(&h.store, "closed alert ticket", &[]).id;
    let alert = raise(&h, AlertKind::Host, "host closed ticket", Some(t));
    let owner = h.store.hand_alert(alert.id, ROLE, "needs hands").unwrap();
    h.store.close_ticket(t).unwrap();
    let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(ms as u64));
    h.store.sweep_alerts().unwrap();
    assert!(h.store.open_alert("host closed ticket").unwrap().is_none());
    assert!(!h.store.topic(alert.id).unwrap().open);
    assert!(!h.store.topic(owner.id).unwrap().open);
}

#[test]
fn closed_ticket_copy_ends_primary_alert_and_owner_card() {
    for queued in [false, true] {
        let h = routed("host = [\"switchyard\", \"flywheel\"]");
        h.store.waiter_opened("switchyard", None).unwrap();
        let t = ticket(&h.store, "closed copy ticket", &[]).id;
        let primary = raise(&h, AlertKind::Host, "host copied ticket", Some(t));
        let [copy] = to(&h, ROLE).try_into().unwrap();
        assert_eq!(primary.addressee, "switchyard");
        assert!(h.store.track_alert_delivery(copy.id, ROLE).unwrap());
        let owner = h
            .store
            .hand_alert(primary.id, "switchyard", "needs hands")
            .unwrap();
        let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
        h.clock.advance(Duration::from_millis(ms as u64));
        if queued {
            h.store.sweep_alerts().unwrap();
            assert_eq!(h.rows().len(), 1);
        }
        h.store.close_ticket(t).unwrap();
        if queued {
            let batch = h.rows()[0].subject().unwrap().id.unwrap();
            assert!(
                h.store
                    .current_alert_batch_members(batch)
                    .unwrap()
                    .is_empty()
            );
        } else {
            h.store.sweep_alerts().unwrap();
            assert!(h.rows().is_empty());
        }
        assert!(h.store.open_alert("host copied ticket").unwrap().is_none());
        for post in [primary.id, copy.id, owner.id] {
            assert!(
                !h.store.topic(post).unwrap().open,
                "post {post}, queued={queued}"
            );
        }
        h.clock.advance(Duration::from_secs(61 * 60));
        assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    }
}

#[test]
fn answered_alert_on_closed_ticket_is_cleared_at_next_sweep() {
    for (copy, batched) in [(false, false), (true, false), (false, true), (true, true)] {
        let h = routed(if copy {
            "host = [\"switchyard\", \"flywheel\"]"
        } else {
            "host = \"flywheel\""
        });
        if copy {
            h.store.waiter_opened("switchyard", None).unwrap();
        }
        let t = ticket(&h.store, "answered closed ticket", &[]).id;
        let primary = raise(&h, AlertKind::Host, "host answered closed", Some(t));
        let [role_post] = to(&h, ROLE).try_into().unwrap();
        let owner = h
            .store
            .hand_alert(
                primary.id,
                if copy { "switchyard" } else { ROLE },
                "needs hands",
            )
            .unwrap();
        if batched {
            let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
            h.clock.advance(Duration::from_millis(ms as u64));
            h.store.sweep_alerts().unwrap();
            let [row] = h.rows().try_into().unwrap();
            h.store
                .end_activation(row.id, Exit::Timeout, &Ended::default())
                .unwrap();
        }
        h.post(ROLE, "", PostKind::Post, Some(role_post.id));
        assert!(h.store.alert_delivery_answered(role_post.id).unwrap());
        h.store.close_ticket(t).unwrap();
        let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
        h.clock.advance(Duration::from_millis(ms as u64));
        h.store.sweep_alerts().unwrap();
        assert!(
            h.store
                .open_alert("host answered closed")
                .unwrap()
                .is_none()
        );
        for post in [primary.id, role_post.id, owner.id] {
            assert!(!h.store.topic(post).unwrap().open);
        }
        h.clock.advance(Duration::from_secs(61 * 60));
        assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    }
}

#[test]
fn a_running_role_gets_its_alert_as_a_root_and_one_activation() {
    let h = routed("host = \"flywheel\"");
    let alert = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(alert.addressee, ROLE);
    assert!(to(&h, "owner").is_empty());
    // `yardd` reads nothing, so is never subscribed.
    assert_eq!(h.store.subscribers(alert.id).unwrap(), ["flywheel"]);
    assert!(h.rows().is_empty(), "alerts wait for the clock sweep");
    let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(ms as u64));
    h.store.sweep_alerts().unwrap();
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject().unwrap().kind, SubjectKind::Alerts);
    assert_eq!(
        h.store
            .alert_batch_members(row.subject().unwrap().id.unwrap())
            .unwrap(),
        vec![alert.id]
    );
    // The role's reply is accepted, and to yardd.
    let answer = reply(&h, ROLE, alert.id);
    assert_eq!(answer.reply_to, Some(alert.id));
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn a_role_the_job_runner_cannot_start_is_not_there() {
    let h = routed("host = \"flywheel\"");
    h.store.set_runner_up(false);
    let card = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .contains("Flywheel would have had this and is not running."),
        "{}",
        card.body
    );
    assert!(h.rows().is_empty());
    // A connected waiter still reaches it.
    h.store.waiter_opened(ROLE, None).unwrap();
    let alert = raise(&h, AlertKind::Host, "host other", None);
    assert_eq!(alert.addressee, ROLE);
}

#[test]
fn a_role_whose_activations_failed_twice_and_were_not_restarted_is_not_there() {
    let h = harness("[alerts]\nhost = \"flywheel\"\n");
    h.store.waiter_opened("switchyard", None).unwrap();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.tick().is_empty());
    let [failed] = to(&h, "switchyard").try_into().unwrap();
    assert!(failed.body.starts_with("Flywheel failed twice on "));
    // Its budget is whole, yet it cannot start: the owner has it.
    let card = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .contains("Flywheel would have had this and is not running."),
        "{}",
        card.body
    );
    // Closing the failed alert is not a restart: the owner still has it.
    h.store
        .resolve_topic(failed.id, "switchyard", Some("Fixed the charter"))
        .unwrap();
    let card = raise(&h, AlertKind::Host, "host other", None);
    assert_eq!(card.addressee, "owner");
    // Once the activation starts again on the subject, it can start.
    h.post("owner", ROLE, PostKind::Post, Some(root));
    h.jobs.hold(true);
    assert_eq!(h.tick().len(), 1);
    let alert = raise(&h, AlertKind::Host, "host third", None);
    assert_eq!(alert.addressee, ROLE);
}

#[test]
fn a_start_that_launched_nothing_leaves_the_failed_alert_and_the_block_in_place() {
    let h = harness("[alerts]\nhost = \"flywheel\"\n");
    h.store.waiter_opened("switchyard", None).unwrap();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.tick().is_empty());
    let [failed] = to(&h, "switchyard").try_into().unwrap();
    h.store
        .resolve_topic(failed.id, "switchyard", Some("Fixed the charter"))
        .unwrap();
    // The activation starts again, but its job never launches.
    h.post("owner", ROLE, PostKind::Post, Some(root));
    h.jobs.fail_next_start(false);
    assert!(h.tick().is_empty());
    let card = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(card.addressee, "owner", "{}", card.body);
    // A start that launches is the restart.
    h.jobs.hold(true);
    assert_eq!(h.tick().len(), 1);
    let alert = raise(&h, AlertKind::Host, "host other", None);
    assert_eq!(alert.addressee, ROLE);
}

#[test]
fn an_alert_to_a_role_that_wakes_on_alerts_starts_one_activation() {
    let h = harness("wake_on = [\"post:alert\"]\n[alerts]\nhost = \"flywheel\"\n");
    let alert = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(alert.addressee, ROLE);
    assert!(h.rows().is_empty(), "wake_on does not bypass batching");
    let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(ms as u64));
    h.store.sweep_alerts().unwrap();
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject().unwrap().kind, SubjectKind::Alerts);
    assert_eq!(
        h.store
            .alert_batch_members(row.subject().unwrap().id.unwrap())
            .unwrap(),
        vec![alert.id]
    );
}

/// D-1075-1, 4: a role woken by `post:alert` for an alert sent to
/// another role raises no failure alert when its activation fails.
#[test]
fn a_wake_on_alert_activation_that_ends_failed_twice_posts_nothing() {
    let h = harness("wake_on = [\"post:alert\"]");
    for _ in 0..2 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    // An alert to everyone reaches the role as a wake match.
    let alert = h.post("yardd", "all", PostKind::Alert, None);
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("due:P-{alert}"));
    h.tick();
    h.tick();
    h.tick();
    assert_eq!(h.rows().len(), 2);
    assert!(
        h.store
            .open_alert_keys(AlertKind::ActivationFailed)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_good_run_on_the_topic_ends_the_failed_alert_written_for_its_root_post() {
    let h = harness("[alerts]\nactivation_failed = \"switchyard\"\n");
    h.store.waiter_opened("switchyard", None).unwrap();
    let root = h.post("owner", ROLE, PostKind::Post, None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [first] = h.tick().try_into().unwrap();
    let [second] = h.tick().try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).subject, format!("post:{root}"));
    assert_eq!(h.row(second).subject, format!("post:{root}"));
    let [failed] = to(&h, "switchyard").try_into().unwrap();
    assert!(failed.body.starts_with("Flywheel failed twice on "));
    // The owner's reply starts the role on the same subject, written
    // as the topic: a topic and its root post are one.
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.post("owner", ROLE, PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [third] = h.tick().try_into().unwrap();
    assert_eq!(h.row(third).subject, format!("topic:{root}"));
    assert!(closing(&h, failed.id).is_none(), "a start proves nothing");
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    let ended = h.row(third).end_reason;
    assert!(
        matches!(ended, Some(EndReason::Settled | EndReason::Waiting)),
        "{ended:?}"
    );
    assert!(closing(&h, failed.id).is_some());
}

#[test]
fn a_reply_after_the_sweep_read_its_list_restarts_the_time() {
    let h = routed("host = \"flywheel\"");
    let alert = raise(&h, AlertKind::Host, "host box", None);
    let id = h.store.alert_of_post(alert.id).unwrap().unwrap().id;
    h.clock.advance(Duration::from_secs(61 * 60));
    // The alert was due when the sweep listed it; the role's reply
    // committed before the sweep took the write lock.
    reply(&h, ROLE, alert.id);
    assert!(h.store.quiet_card(id, 60).unwrap().is_none());
    assert!(to(&h, "owner").is_empty());
    h.clock.advance(Duration::from_secs(61 * 60));
    let card = h.store.quiet_card(id, 60).unwrap().expect("due again");
    assert!(
        card.body
            .contains("Flywheel has had this for 2 hours and last answered 1 hour ago."),
        "{}",
        card.body
    );
}

#[test]
fn a_role_hands_its_alert_on_and_the_owners_reply_reaches_it() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let alert = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(alert.addressee, "switchyard");
    // Any role may hand it on; flywheel does.
    let card = h
        .store
        .hand_alert(alert.id, ROLE, "the box needs hands")
        .unwrap();
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .starts_with("Box has been unreachable since 10:00"),
        "{}",
        card.body
    );
    assert!(
        card.body
            .contains("Flywheel: the box needs hands\n\nOne ticket waits."),
        "{}",
        card.body
    );
    assert!(
        h.store
            .subscribers(card.id)
            .unwrap()
            .contains(&ROLE.to_string())
    );
    let answer = reply(&h, "owner", card.id);
    assert_eq!(
        (answer.addressee.as_str(), &answer.tags[..]),
        ("all", &[ROLE.to_string()][..])
    );
    // The owner has it: a second hand-on is refused.
    let again = h
        .store
        .hand_alert(alert.id, "switchyard", "still down")
        .unwrap_err();
    assert!(again.to_string().contains("already has"), "{again}");
    // Not on any other post.
    let note = h.post("surveyor", "switchyard", PostKind::Post, None);
    let other = h.store.hand_alert(note, "switchyard", "x").unwrap_err();
    assert!(other.to_string().contains("not an alert"), "{other}");
}

#[test]
fn a_hand_on_is_refused_once_the_cause_has_ended() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let alert = raise(&h, AlertKind::Host, "host box", None);
    assert_eq!(
        h.store
            .end_alerts("host box", "Box is reachable again")
            .unwrap(),
        1
    );
    let refused = h.store.hand_alert(alert.id, "switchyard", "x").unwrap_err();
    assert!(refused.to_string().contains("has ended"), "{refused}");
    assert!(to(&h, "owner").is_empty());
}

#[test]
fn the_owners_reply_on_a_card_about_a_parked_ticket_goes_to_the_parks_taker() {
    let h = harness("");
    let t = ticket(&h.store, "a", &[]).id;
    h.park(t);
    let taker = h.store.open_park(t).unwrap().expect("a park").addressee;
    let card = raise(&h, AlertKind::ActivationFailed, "failed", Some(t));
    assert_eq!(card.addressee, "owner");
    // Neither the alert's role nor the reader with no park.
    assert!(
        !["switchyard", "surveyor"].contains(&taker.as_str()),
        "{taker}"
    );
    assert_eq!(reply(&h, "owner", card.id).tags, [taker]);
}

#[test]
fn a_quiet_role_sends_the_owner_the_card_once_after_the_time() {
    let h = routed("host = \"flywheel\"\nowner_after_minutes = 60");
    let alert = raise(&h, AlertKind::Host, "host box", None);
    h.clock.advance(Duration::from_secs(30 * 60));
    reply(&h, ROLE, alert.id);
    // An hour from the alert, half an hour from the reply.
    h.clock.advance(Duration::from_secs(31 * 60));
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    h.clock.advance(Duration::from_secs(30 * 60));
    let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert!(
        card.body
            .contains("Flywheel has had this for 1 hour and last answered 1 hour ago."),
        "{}",
        card.body
    );
    h.clock.advance(Duration::from_secs(2 * 60 * 60));
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    assert_eq!(to(&h, "owner").len(), 1);
}

#[test]
fn a_role_that_never_answers_sends_it_on_and_an_ended_cause_does_not() {
    let h = routed("host = \"flywheel\"\ngithub_repo = \"flywheel\"");
    raise(&h, AlertKind::Host, "host box", None);
    raise(&h, AlertKind::GithubRepo, "github:r", None);
    h.store
        .end_alerts("github:r", "GitHub answers again")
        .unwrap();
    h.clock.advance(Duration::from_secs(60 * 60));
    let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert!(
        card.body
            .contains("Flywheel has had this for 1 hour and has not answered."),
        "{}",
        card.body
    );
}

#[test]
fn the_cause_ending_closes_the_roles_topic_and_the_owners_card() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let alert = raise(&h, AlertKind::Host, "host box", None);
    let card = h
        .store
        .hand_alert(alert.id, "switchyard", "needs hands")
        .unwrap();
    h.store
        .end_alerts("host box", "Box is reachable again")
        .unwrap();
    for root in [alert.id, card.id] {
        assert_eq!(closing(&h, root).as_deref(), Some("Box is reachable again"));
    }
}

#[test]
fn closing_a_failed_activation_alert_closes_the_owners_card() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let alert = raise(&h, AlertKind::ActivationFailed, "failed", None);
    let card = h.store.hand_alert(alert.id, "switchyard", "look").unwrap();
    h.store
        .resolve_topic(alert.id, "switchyard", Some("Restarted it"))
        .unwrap();
    assert_eq!(closing(&h, card.id).as_deref(), Some("Restarted it"));
    // Its time limit ends with it.
    h.clock.advance(DAY);
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
}

#[test]
fn a_roles_close_is_refused_while_yardd_sees_the_cause_open() {
    let h = harness("max_tokens_per_day = 100\n[alerts]\ntoken_cap = \"switchyard\"");
    h.store.waiter_opened("switchyard", None).unwrap();
    let host = raise(&h, AlertKind::Host, "host box", None);
    let cap = raise(&h, AlertKind::TokenCap, "token-cap flywheel 0", None);
    let t = ticket(&h.store, "a", &[]).id;
    h.store.condition_hold("main:example/widgets", t).unwrap();
    h.store
        .condition_alert("main:example/widgets", 0, None)
        .unwrap();
    assert!(
        h.store
            .condition_alert("main:example/widgets", 0, Some("Failed: ci."))
            .unwrap()
    );
    let [main] = to(&h, ROLE).try_into().unwrap();
    for (root, by) in [
        (host.id, "switchyard"),
        (cap.id, "switchyard"),
        (main.id, ROLE),
    ] {
        let refused = h.store.resolve_topic(root, by, None).unwrap_err();
        assert!(refused.to_string().contains("still open"), "{refused}");
    }
    // yardd may.
    h.store.resolve_topic(host.id, "yardd", None).unwrap();
    // A red main is a root its role replies on, and closes with the
    // clearing line.
    assert_eq!(reply(&h, ROLE, main.id).reply_to, Some(main.id));
    assert!(
        h.store
            .condition_release("main:example/widgets", t)
            .unwrap()
    );
    assert!(closing(&h, main.id).is_some());
}

#[test]
fn a_roles_close_is_accepted_on_a_failed_activation_or_tools_alert() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let failed = raise(&h, AlertKind::ActivationFailed, "failed", None);
    h.store
        .resolve_topic(failed.id, "switchyard", None)
        .unwrap();
    let tools = h
        .store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("switchyard".to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "tools_failed on box".to_string(),
        })
        .unwrap();
    h.store.resolve_topic(tools.id, "switchyard", None).unwrap();
}

#[test]
fn the_owner_closing_the_card_makes_no_new_one_and_the_end_writes_nothing_on_it() {
    let h = harness("");
    h.store.waiter_opened("switchyard", None).unwrap();
    let alert = raise(&h, AlertKind::Host, "host box", None);
    let owners = h
        .store
        .hand_alert(alert.id, "switchyard", "needs hands")
        .unwrap();
    h.store
        .resolve_topic(owners.id, "yardd", Some("Seen"))
        .unwrap();
    assert!(h.store.topic(alert.id).unwrap().open);
    h.clock.advance(DAY);
    assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
    let again = h.store.raise_alert(Raise {
        kind: AlertKind::Host,
        key: "host box".to_string(),
        card: card("Box has been unreachable since 10:00"),
        ticket: None,
        subject: None,
        away: None,
    });
    assert!(again.unwrap().is_none());
    let replies = h.store.topic(owners.id).unwrap().replies.len();
    h.store
        .end_alerts("host box", "Box is reachable again")
        .unwrap();
    assert_eq!(h.store.topic(owners.id).unwrap().replies.len(), replies);
    assert_eq!(
        closing(&h, alert.id).as_deref(),
        Some("Box is reachable again")
    );
    assert_eq!(to(&h, "owner").len(), 1);
}

/// D-1075-1, 4: an activation whose subject is an alert never
/// raises a failure alert of its own.
#[test]
fn an_alert_activation_that_ends_failed_twice_posts_nothing() {
    let h = harness("wake_on = [\"post:alert\"]\n[alerts]\nhost = \"flywheel\"\n");
    h.store.waiter_opened("switchyard", None).unwrap();
    for _ in 0..2 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    raise(&h, AlertKind::Host, "host box", None);
    let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(ms as u64));
    let [first] = h.tick().try_into().unwrap();
    assert!(h.tick().is_empty(), "no in-batch retry");
    h.clock.advance(Duration::from_secs(600));
    let [second] = h.tick().try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
    assert!(to(&h, "switchyard").is_empty());
    assert!(to(&h, "owner").is_empty());
    assert!(
        h.store
            .open_alert_keys(AlertKind::ActivationFailed)
            .unwrap()
            .is_empty()
    );
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 2);
}

/// The owner's card calls roles by their display names; the role's alert
/// keeps their ids, and a later name does not reword what is written.
#[test]
fn the_owners_copy_of_an_alert_uses_display_names_and_the_roles_keeps_ids() {
    let mut h = harness("");
    set_up(&mut h, &["flywheel", "surveyor", "switchyard"]);
    h.store.waiter_opened("switchyard", None).unwrap();
    let roles = [ROLE, "surveyor", "switchyard"];
    h.store.set_role_name(ROLE, "Lantern", &roles).unwrap();
    h.store
        .set_role_name("surveyor", "Signal Box", &roles)
        .unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.tick().is_empty());
    let [alert] = to(&h, "switchyard").try_into().unwrap();
    assert!(
        alert.body.starts_with("Flywheel failed twice on "),
        "{}",
        alert.body
    );
    assert!(!alert.body.contains("Lantern"), "{}", alert.body);
    h.clock.advance(Duration::from_secs(60 * 60));
    let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert!(
        card.body.starts_with("Lantern failed twice on "),
        "{}",
        card.body
    );
    let detail = card.detail.clone().unwrap_or_default();
    assert!(detail.contains("of Lantern on "), "{detail}");
    assert!(card.body.contains("Signal Box"), "{}", card.body);
    let kept = card.body.clone();
    assert!(h.store.clear_role_name(ROLE).unwrap());
    assert_eq!(h.store.post(card.id).unwrap().body, kept);
}

/// Flywheel's token cap reached, with the alert in switchyard's inbox.
fn capped() -> (Harness, Post) {
    let h = harness("max_tokens_per_day = 100\n[alerts]\ntoken_cap = \"switchyard\"");
    h.store.waiter_opened("switchyard", None).unwrap();
    let roles = [ROLE, "surveyor", "switchyard"];
    h.store.set_role_name(ROLE, "Lantern", &roles).unwrap();
    h.jobs.use_tokens(Some(100));
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [alert] = to(&h, "switchyard").try_into().unwrap();
    (h, alert)
}

#[test]
fn a_token_cap_names_the_role_to_the_owner_and_keeps_its_id_to_a_role() {
    let (h, alert) = capped();
    assert!(
        alert.body.starts_with("Flywheel has used its tokens"),
        "{}",
        alert.body
    );
    let detail = alert.detail.unwrap_or_default();
    assert!(detail.contains("flywheel used 100 tokens"), "{detail}");
    assert!(!format!("{}{detail}", alert.body).contains("Lantern"));
    h.clock.advance(Duration::from_secs(60 * 60));
    let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body.starts_with("Lantern has used its tokens"),
        "{}",
        card.body
    );
    let detail = card.detail.unwrap_or_default();
    assert!(detail.contains("Lantern used 100 tokens"), "{detail}");
}

/// The owner's card has the name the role has when the card is written, not
/// the one it had when the alert was raised.
#[test]
fn an_alert_escalated_after_a_rename_has_the_new_name() {
    for renamed in [Some("Beacon"), None] {
        let (h, _) = capped();
        let roles = [ROLE, "surveyor", "switchyard"];
        match renamed {
            Some(name) => h.store.set_role_name(ROLE, name, &roles).unwrap(),
            None => assert!(h.store.clear_role_name(ROLE).unwrap()),
        }
        h.clock.advance(Duration::from_secs(60 * 60));
        let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        let all = format!("{}\n{}", card.body, card.detail.unwrap_or_default());
        let start = format!("{} has used its tokens", renamed.unwrap_or("Flywheel"));
        assert!(all.starts_with(&start), "{all}");
        assert!(!all.contains("Lantern"), "{all}");
    }
}

/// The role that hands an alert on is a member of the owner's topic, so the
/// card there has ids only.
#[test]
fn an_alert_a_role_hands_on_has_ids_in_the_owners_card() {
    let (h, alert) = capped();
    let roles = [ROLE, "surveyor", "switchyard"];
    h.store
        .set_role_name("switchyard", "Signal Box", &roles)
        .unwrap();
    let card = h
        .store
        .hand_alert(alert.id, "switchyard", "needs a higher cap")
        .unwrap();
    let all = format!("{}\n{}", card.body, card.detail.unwrap_or_default());
    assert!(all.starts_with("Flywheel has used its tokens"), "{all}");
    assert!(all.contains("Switchyard: needs a higher cap"), "{all}");
    assert!(all.contains("flywheel used 100 tokens"), "{all}");
    for name in ["Lantern", "Signal Box"] {
        assert!(!all.contains(name), "{name} in {all}");
    }
}

/// The line that ends an alert calls the role by its name on the owner's
/// card, and by its id in a thread a role reads: the alert's own, and the
/// card a role handed on.
#[test]
fn the_line_that_ends_an_alert_names_the_role_to_the_owner_only() {
    for handed in [false, true] {
        let (h, alert) = capped();
        h.clock.advance(Duration::from_secs(60 * 60));
        let card = match handed {
            true => h.store.hand_alert(alert.id, "switchyard", "look").unwrap(),
            false => h.store.alert_owner_quiet(60).unwrap().remove(0),
        };
        h.clock.advance(DAY);
        h.store.close_token_caps().unwrap();
        let back = |name: &str| Some(format!("A new day began: {name} may work again"));
        assert_eq!(closing(&h, alert.id), back("Flywheel"));
        let name = if handed { "Flywheel" } else { "Lantern" };
        assert_eq!(closing(&h, card.id), back(name));
    }
}

#[test]
fn a_role_that_runs_well_again_or_closes_its_alert_is_named_to_the_owner_only() {
    let roles = [ROLE, "surveyor", "switchyard"];
    for closed in [false, true] {
        let h = harness("");
        h.store.waiter_opened("switchyard", None).unwrap();
        h.store.set_role_name(ROLE, "Lantern", &roles).unwrap();
        h.store
            .set_role_name("switchyard", "Signal Box", &roles)
            .unwrap();
        let key = format!("activation-failed {ROLE} post:1");
        let alert = raise(&h, AlertKind::ActivationFailed, &key, None);
        h.clock.advance(Duration::from_secs(60 * 60));
        let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        let (to_role, to_owner) = match closed {
            true => {
                h.store.resolve_topic(alert.id, "switchyard", None).unwrap();
                (None, "Signal Box closed this")
            }
            false => {
                h.store.end_failing(ROLE).unwrap();
                (Some("Flywheel ran well again"), "Lantern ran well again")
            }
        };
        if to_role.is_some() {
            assert_eq!(closing(&h, alert.id).as_deref(), to_role);
        }
        assert_eq!(closing(&h, card.id).as_deref(), Some(to_owner));
    }
}

/// So does each line of a card that holds several alerts.
#[test]
fn a_batch_of_alerts_has_the_names_of_when_it_is_written() {
    let h = routed("host = \"switchyard\"");
    h.store.waiter_opened("switchyard", None).unwrap();
    let roles = [ROLE, "surveyor", "switchyard"];
    let marks = crate::store::Labels::marks();
    let first = format!("{} lost a host", marks.start(ROLE));
    for key in ["a", "b", "c", "d"] {
        let raise = Raise {
            kind: AlertKind::Host,
            key: key.to_string(),
            card: card(&first),
            ticket: None,
            subject: None,
            away: None,
        };
        let post = h.store.raise_alert(raise).unwrap().expect("an alert");
        assert!(post.body.starts_with("Flywheel lost a host"));
    }
    h.store.set_role_name(ROLE, "Lantern", &roles).unwrap();
    h.clock.advance(Duration::from_secs(60 * 60));
    let [batch] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    let detail = batch.detail.unwrap_or_default();
    assert_eq!(
        detail.matches(" Lantern lost a host").count(),
        4,
        "{detail}"
    );
}
