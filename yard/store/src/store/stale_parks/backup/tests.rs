use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::store::alerts::{AlertKind, Raise};
use crate::store::cards::Card;
use crate::store::testing::{routing, store, ticket};
use crate::store::{DecisionKind, Hold, NewPost, OWNER, Post, PostKind, Store};
use crate::values::clock::Clock;
use crate::values::clock::fake::FakeClock;
use crate::values::ids::{TicketId, Timestamp};

const HOUR: Duration = Duration::from_secs(3_600);
const MINUTE: Duration = Duration::from_secs(60);

/// A `ci_failed` park, which flywheel takes and surveyor backs up.
fn parked(store: &Store) -> (TicketId, i64) {
    let id = ticket(store, "Fix the socket path", &[]).id;
    let payload = json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
    (id, store.open_park(id).unwrap().unwrap().id)
}

fn present(store: &Store, roles: &[&str]) {
    for role in roles {
        store.waiter_opened(role, None).unwrap();
    }
}

fn pass(store: &Store) -> Vec<Post> {
    store.alert_stale_parks(4, 30).unwrap()
}

/// The owner's cards a quiet pass and a stale pass write.
fn tick(store: &Store) -> Vec<Post> {
    let mut written = store.alert_owner_quiet(30).unwrap();
    written.extend(pass(store));
    written
}

fn to_owner(posts: Vec<Post>) -> Vec<Post> {
    posts
        .into_iter()
        .filter(|post| post.addressee == OWNER)
        .collect()
}

fn text(post: &Post) -> String {
    format!("{}\n{}", post.body, post.detail.clone().unwrap_or_default())
}

/// The backup's alert of a park four hours old, flywheel and surveyor
/// both there.
fn sent_to_backup(store: &Store, clock: &FakeClock) -> (TicketId, Post) {
    present(store, &["flywheel", "surveyor"]);
    let (id, _) = parked(store);
    clock.advance(HOUR * 4);
    let mut written = pass(store);
    assert_eq!(written.len(), 1);
    (id, written.remove(0))
}

#[test]
fn a_stale_park_alerts_the_backup_that_is_there() {
    let (store, clock) = store();
    let (id, alert) = sent_to_backup(&store, &clock);
    assert_eq!(alert.addressee, "surveyor");
    assert_eq!(alert.ticket, Some(id));
    let text = text(&alert);
    for part in ["t-1", "ci_failed", "flywheel", "4 hours", "nothing"] {
        assert!(text.contains(part), "{part} in {text}");
    }
    assert!(tick(&store).is_empty(), "once");
}

#[test]
fn the_owner_has_it_at_once_with_no_backup() {
    let (store, clock) = store();
    let mut routing = routing();
    routing.ratifiers.clear();
    routing.alerts = serde_json::from_value(json!({"activation_failed": ["flywheel"]})).unwrap();
    let store = store.with_routing(routing);
    present(&store, &["flywheel", "surveyor"]);
    parked(&store);
    clock.advance(HOUR * 4);
    let written = pass(&store);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].addressee, OWNER);
    assert!(
        text(&written[0]).contains("no backup role"),
        "{}",
        text(&written[0])
    );
}

/// The owner's card calls the taker by its display name; the backup's alert
/// has the id.
#[test]
fn a_stale_park_names_its_taker_to_the_owner_only() {
    let roles = ["flywheel", "surveyor"];
    let (alone, clock) = store();
    let mut routing = routing();
    routing.ratifiers.clear();
    routing.alerts = serde_json::from_value(json!({"activation_failed": ["flywheel"]})).unwrap();
    let alone = alone.with_routing(routing);
    alone.set_role_name("flywheel", "Lantern", &roles).unwrap();
    present(&alone, &roles);
    parked(&alone);
    clock.advance(HOUR * 4);
    let [card] = pass(&alone).try_into().unwrap();
    assert_eq!(card.addressee, OWNER);
    let said = text(&card);
    for part in [
        "; Lantern has not acted\n",
        "Lantern has not acted on it for",
        "Lantern last declared",
    ] {
        assert!(said.contains(part), "{part} in {said}");
    }
    assert!(!said.to_lowercase().contains("flywheel"), "{said}");

    let (backed, clock) = store();
    backed.set_role_name("flywheel", "Lantern", &roles).unwrap();
    let (_, alert) = sent_to_backup(&backed, &clock);
    assert_eq!(alert.addressee, "surveyor");
    let said = text(&alert);
    assert!(said.contains("; flywheel has not acted\n"), "{said}");
    assert!(!said.contains("Lantern"), "{said}");
}

/// So does the line that clears each: the owner's card has the name, the
/// backup's alert the id.
#[test]
fn the_line_that_clears_a_stale_park_names_its_taker_to_the_owner_only() {
    let roles = ["flywheel", "surveyor"];
    let last = |store: &Store, root: i64| {
        let topic = store.topic(root).unwrap();
        topic.replies.last().unwrap().body.clone()
    };
    let act = |store: &Store, clock: &FakeClock, id: TicketId| {
        clock.advance(MINUTE);
        store
            .record_decision(
                id,
                DecisionKind::Role,
                "Wait.",
                None,
                Some("flywheel"),
                None,
            )
            .unwrap();
        assert!(tick(store).is_empty());
    };
    let (alone, clock) = store();
    let mut routing = routing();
    routing.ratifiers.clear();
    routing.alerts = serde_json::from_value(json!({"activation_failed": ["flywheel"]})).unwrap();
    let alone = alone.with_routing(routing);
    alone.set_role_name("flywheel", "Lantern", &roles).unwrap();
    present(&alone, &roles);
    let (id, _) = parked(&alone);
    clock.advance(HOUR * 4);
    let [card] = pass(&alone).try_into().unwrap();
    assert_eq!(card.addressee, OWNER);
    act(&alone, &clock, id);
    assert_eq!(last(&alone, card.id), "Lantern acted on the park.");

    let (backed, clock) = store();
    backed.set_role_name("flywheel", "Lantern", &roles).unwrap();
    let (id, alert) = sent_to_backup(&backed, &clock);
    clock.advance(HOUR);
    let [card] = tick(&backed).try_into().unwrap();
    assert_eq!(card.addressee, OWNER);
    act(&backed, &clock, id);
    assert_eq!(last(&backed, alert.id), "Flywheel acted on the park.");
    assert_eq!(last(&backed, card.id), "Lantern acted on the park.");
}

#[test]
fn the_owner_has_it_at_once_when_the_backup_is_not_there() {
    let (store, clock) = store();
    present(&store, &["flywheel"]);
    parked(&store);
    clock.advance(HOUR * 4);
    let written = pass(&store);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].addressee, OWNER);
    assert!(
        text(&written[0]).contains("Surveyor"),
        "{}",
        text(&written[0])
    );
}

#[test]
fn a_backup_silent_for_an_hour_alerts_the_owner_once() {
    let (store, clock) = store();
    let (id, alert) = sent_to_backup(&store, &clock);
    clock.advance(MINUTE * 30);
    // A note does not count, and does not restart the hour.
    store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(id),
            reply_to: Some(alert.id),
            body: "looking".into(),
        })
        .unwrap();
    clock.advance(MINUTE * 29);
    assert!(tick(&store).is_empty(), "not before 60 minutes");
    clock.advance(MINUTE);
    let written = tick(&store);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].addressee, OWNER);
    assert!(
        text(&written[0]).contains("has not acted"),
        "{}",
        text(&written[0])
    );
    clock.advance(HOUR);
    assert!(tick(&store).is_empty());
    // An acted-on park closes it wherever it went.
    store
        .append_event(id, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    assert!(tick(&store).is_empty());
    for post in [alert.id, written[0].id] {
        assert!(!store.topic(post).unwrap().replies.is_empty(), "{post}");
    }
    assert!(
        store
            .alert_of_post(alert.id)
            .unwrap()
            .unwrap()
            .ended_at
            .is_some()
    );
}

#[test]
fn a_backup_closes_it_only_with_a_reason_and_then_the_owner_hears_nothing() {
    let (store, clock) = store();
    let (_, alert) = sent_to_backup(&store, &clock);
    let refused = store.resolve_topic(alert.id, "surveyor", None).unwrap_err();
    assert!(refused.to_string().contains("needs a reason"), "{refused}");
    store
        .resolve_topic(alert.id, "surveyor", Some("CI is being fixed"))
        .unwrap();
    clock.advance(HOUR * 2);
    assert!(tick(&store).is_empty());
}

#[test]
fn a_ruling_by_the_backup_closes_its_alert() {
    let (store, clock) = store();
    let (id, alert) = sent_to_backup(&store, &clock);
    clock.advance(MINUTE);
    store
        .record_decision(
            id,
            DecisionKind::Role,
            "Wait for the runner.",
            None,
            Some("surveyor"),
            None,
        )
        .unwrap();
    assert!(pass(&store).is_empty());
    assert!(
        store
            .alert_of_post(alert.id)
            .unwrap()
            .unwrap()
            .ended_at
            .is_some()
    );
    clock.advance(HOUR * 2);
    assert!(to_owner(tick(&store)).is_empty());
}

#[test]
fn a_handed_alert_is_the_owners_card() {
    let (store, clock) = store();
    let (_, alert) = sent_to_backup(&store, &clock);
    let card = store
        .hand_alert(alert.id, "surveyor", "The owner holds the key.")
        .unwrap();
    assert_eq!(card.addressee, OWNER);
    assert!(store.hand_alert(alert.id, "surveyor", "again").is_err());
    clock.advance(HOUR * 2);
    assert!(tick(&store).is_empty());
}

/// Declare `waiting` for flywheel on the park of `id`.
fn declare_wait(store: &Store, id: TicketId) {
    store
        .conn
        .execute(
            "INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at,
                 started_at, ended_at, end_reason, declared, declared_on, started_by)
             VALUES ('flywheel', 'park', '1', ?1, 'ended', ?2, ?2, ?2, 'waiting', 'waiting',
                 'switchyard', 'yardd')",
            rusqlite::params![id.0, store.now().0],
        )
        .unwrap();
}

/// A park four hours old whose backup alert surveyor closed.
fn closed_by_backup(store: &Store, clock: &FakeClock) -> TicketId {
    let (id, alert) = sent_to_backup(store, clock);
    store
        .resolve_topic(alert.id, "surveyor", Some("CI is being fixed"))
        .unwrap();
    id
}

#[test]
fn a_park_of_a_day_alerts_the_owner_once_whatever_was_declared() {
    let (store, clock) = store();
    let id = closed_by_backup(&store, &clock);
    declare_wait(&store, id);
    clock.advance(HOUR * 19 + MINUTE * 59);
    assert!(to_owner(tick(&store)).is_empty());
    clock.advance(MINUTE);
    let written = to_owner(tick(&store));
    assert_eq!(written.len(), 1);
    let text = text(&written[0]);
    for part in ["flywheel", "ci_failed", "waiting on switchyard", "1 day"] {
        assert!(text.to_lowercase().contains(part), "{part} in {text}");
    }
    crate::store::cards::tests::assert_budget("parked a day", &written[0].body);
    clock.advance(HOUR * 30);
    assert!(to_owner(tick(&store)).is_empty(), "once a park");
}

#[test]
fn a_held_ticket_or_an_open_owner_question_gets_no_day_alert() {
    let (store, clock) = store();
    let held = closed_by_backup(&store, &clock);
    store.hold(held, &Hold::Sighting).unwrap();
    // An older hold can coexist with a park, including one recorded after
    // the hold. Neither stale nor day-old alerts should disturb the owner.
    store
        .append_event(
            held,
            "parked",
            &json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []}),
        )
        .unwrap();
    clock.advance(HOUR * 21);
    assert!(tick(&store).is_empty());

    let (asked, _) = parked(&store);
    store
        .new_post(&NewPost {
            sender: "flywheel".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Question,
            ticket: Some(asked),
            reply_to: None,
            body: "Should the table exist at all?".into(),
        })
        .unwrap();
    clock.advance(HOUR * 25);
    assert!(tick(&store).is_empty());
    store.clear_hold(held, Some(&Hold::Sighting)).unwrap();
    assert!(
        !to_owner(tick(&store)).is_empty(),
        "the park alerts once its hold ends"
    );

    // A pre-existing backup alert must not later be handed to the owner for
    // a legacy park whose sighting hold was recorded without an unpark.
    let (legacy, clock) = crate::store::testing::store();
    let (id, alert) = sent_to_backup(&legacy, &clock);
    legacy.insert_hold(id, &Hold::Sighting).unwrap();
    clock.advance(HOUR * 25);
    assert!(to_owner(tick(&legacy)).is_empty());
    assert!(alert_ended(&legacy, alert.id));
}

#[test]
fn an_owner_card_open_at_a_day_counts_as_the_day_alert() {
    let (store, clock) = store();
    present(&store, &["flywheel"]);
    parked(&store);
    clock.advance(HOUR * 4);
    let card = pass(&store).remove(0);
    clock.advance(HOUR * 20);
    assert!(tick(&store).is_empty());
    let lines: Vec<String> = store
        .topic(card.id)
        .unwrap()
        .replies
        .into_iter()
        .map(|reply| reply.body)
        .collect();
    assert!(
        lines.iter().any(|line| line.contains("24-hour alert")),
        "{lines:?}"
    );
    assert!(tick(&store).is_empty());
}

#[test]
fn a_move_keeps_the_day_clock_and_closes_a_day_card_without_a_second() {
    let (store, clock) = store();
    let mut routing = routing();
    routing.roles = vec!["flywheel".into(), "switchyard".into(), "surveyor".into()];
    let store = store.with_routing(routing);
    let id = closed_by_backup(&store, &clock);
    store
        .move_park(id, "switchyard", "flywheel", None, || Ok(()))
        .unwrap();
    present(&store, &["switchyard"]);
    clock.advance(HOUR * 20);
    let written = to_owner(tick(&store));
    let day: Vec<&Post> = written
        .iter()
        .filter(|post| post.body.contains("still parked"))
        .collect();
    assert_eq!(day.len(), 1, "24 hours from the park, not from the move");
    let card = day[0].id;
    clock.advance(MINUTE);
    store
        .move_park(id, "flywheel", "switchyard", None, || Ok(()))
        .unwrap();
    tick(&store);
    assert!(!store.topic(card).unwrap().replies.is_empty(), "closed");
    clock.advance(HOUR * 30);
    assert!(
        tick(&store)
            .iter()
            .all(|post| !post.body.contains("still parked"))
    );
}

#[test]
fn a_failing_taker_holds_the_day_alert_back() {
    let (store, clock) = store();
    present(&store, &["flywheel", "surveyor"]);
    let failing = store
        .raise_alert(Raise {
            kind: AlertKind::ActivationFailed,
            key: "activation-failed flywheel post:1".to_string(),
            card: Card {
                first: "Flywheel failed twice".to_string(),
                means: "One post waits.".to_string(),
                act: vec!["Look at it.".to_string()],
                controls: Vec::new(),
                evidence: Vec::new(),
                detail: None,
                key: None,
            },
            ticket: None,
            subject: None,
            away: None,
        })
        .unwrap()
        .unwrap();
    assert_eq!(failing.addressee, OWNER);
    let id = store
        .open_alert("activation-failed flywheel post:1")
        .unwrap()
        .unwrap()
        .id;
    parked(&store);
    clock.advance(HOUR * 25);
    assert!(pass(&store).is_empty());
    assert_eq!(store.alert_work_count(id).unwrap(), 1);
    store.end_failing("flywheel").unwrap();
    let written = pass(&store);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].addressee, OWNER);
}

#[test]
fn the_clocks_survive_a_restart() {
    let dir = crate::store::testing::TempDir::new("stale_parks", "restart");
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let open = || {
        let store = Store::open(&path, clock.clone())
            .unwrap()
            .with_routing(routing());
        present(&store, &["flywheel", "surveyor"]);
        store
    };
    let store = open();
    let (id, alert) = sent_to_backup(&store, &clock);
    drop(store);

    clock.advance(HOUR);
    let store = open();
    let written = tick(&store);
    assert_eq!(written.len(), 1, "60 minutes after it was sent");
    assert_eq!(written[0].addressee, OWNER);
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    tick(&store);
    assert!(store.alert_of_post(alert.id).unwrap().is_some());

    // A second park, whose backup alert is closed with a reason.
    let (_, parked_at) = (parked(&store), clock.now());
    clock.advance(HOUR * 4);
    let second = pass(&store).remove(0);
    store
        .resolve_topic(second.id, "surveyor", Some("CI is being fixed"))
        .unwrap();
    drop(store);

    clock.advance(HOUR * 20);
    assert_eq!(clock.now().0 - parked_at.0, (HOUR * 24).as_millis() as i64);
    let store = open();
    let day = tick(&store);
    assert_eq!(day.len(), 1, "24 hours after it parked");
    assert!(day[0].body.contains("still parked"), "{}", day[0].body);
}

/// A post by `role` in the topic `topic` of `id`.
fn reply(store: &Store, id: TicketId, role: &str, topic: i64) {
    store
        .new_post(&NewPost {
            sender: role.into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(id),
            reply_to: Some(topic),
            body: "looking".into(),
        })
        .unwrap();
}

fn rule(store: &Store, id: TicketId, role: &str) {
    let text = "Wait for the runner.";
    store
        .record_decision(id, DecisionKind::Role, text, None, Some(role), None)
        .unwrap();
}

/// Whether the owner's card `card` still asks for the owner.
fn card_open(store: &Store, card: i64) -> bool {
    let open = store.open_cards("").unwrap();
    open.iter().any(|(_, root)| *root == card)
}

fn alert_ended(store: &Store, post: i64) -> bool {
    let alert = store.alert_of_post(post).unwrap().unwrap();
    alert.ended_at.is_some()
}

#[test]
fn a_takers_post_or_declared_wait_does_not_close_the_backups_alert() {
    for declares in [false, true] {
        let (store, clock) = store();
        present(&store, &["flywheel", "surveyor"]);
        let (id, _) = parked(&store);
        let thread = store
            .old_park_thread(id, "flywheel", &[], "parked")
            .unwrap();
        clock.advance(HOUR * 4);
        let alert = pass(&store).remove(0);
        assert_eq!(alert.addressee, "surveyor");
        clock.advance(MINUTE);
        match declares {
            true => declare_wait(&store, id),
            false => reply(&store, id, "flywheel", thread),
        }
        assert!(tick(&store).is_empty());
        assert!(!alert_ended(&store, alert.id), "declares: {declares}");
        clock.advance(MINUTE * 59);
        let written = to_owner(tick(&store));
        assert_eq!(written.len(), 1, "declares: {declares}");
        // Nor does it take the owner's card back.
        clock.advance(MINUTE);
        match declares {
            true => declare_wait(&store, id),
            false => reply(&store, id, "flywheel", thread),
        }
        tick(&store);
        assert!(card_open(&store, written[0].id), "declares: {declares}");
    }
}

#[test]
fn only_an_action_on_the_park_closes_the_backups_alert() {
    for role in ["surveyor", "flywheel"] {
        for (name, acts) in [
            ("placement.moved", false),
            ("ticket.marked", false),
            ("note", false),
            ("findings.settled", true),
            ("question.answered", true),
            ("questions.answered", true),
            ("unparked", true),
        ] {
            let (store, clock) = store();
            let (id, alert) = sent_to_backup(&store, &clock);
            clock.advance(MINUTE);
            store.append_event(id, name, &json!({"by": role})).unwrap();
            pass(&store);
            assert_eq!(alert_ended(&store, alert.id), acts, "{name} by {role}");
            clock.advance(HOUR);
            let written = to_owner(tick(&store));
            assert_eq!(written.is_empty(), acts, "{name} by {role}");
        }
    }
}

#[test]
fn a_ruling_by_the_taker_or_a_move_closes_the_backups_alert() {
    for moves in [false, true] {
        let (store, clock) = store();
        let (id, alert) = sent_to_backup(&store, &clock);
        clock.advance(MINUTE);
        match moves {
            true => {
                store
                    .move_park(id, "surveyor", "flywheel", None, || Ok(()))
                    .unwrap();
            }
            false => rule(&store, id, "flywheel"),
        }
        pass(&store);
        assert!(alert_ended(&store, alert.id), "moves: {moves}");
        clock.advance(HOUR);
        assert!(to_owner(tick(&store)).is_empty(), "moves: {moves}");
    }
}

/// A park whose stale card the owner had before 24 hours, now counted as its
/// 24-hour alert: sent to the owner at once, or by the backup's hand.
fn counted(store: &Store, clock: &FakeClock, handed: bool) -> (TicketId, i64) {
    let (id, card) = match handed {
        true => {
            let (id, alert) = sent_to_backup(store, clock);
            let card = store.hand_alert(alert.id, "surveyor", "Yours.").unwrap();
            (id, card.id)
        }
        false => {
            present(store, &["flywheel"]);
            let (id, _) = parked(store);
            clock.advance(HOUR * 4);
            (id, pass(store).remove(0).id)
        }
    };
    clock.advance(HOUR * 20);
    assert!(to_owner(tick(store)).is_empty(), "counted");
    assert!(card_open(store, card));
    clock.advance(MINUTE);
    (id, card)
}

#[test]
fn a_counted_card_stays_open_after_a_ruling_and_closes_as_a_day_alert() {
    for handed in [false, true] {
        for end in ["hold", "question", "move", "unpark"] {
            let (store, clock) = store();
            let (id, card) = counted(&store, &clock, handed);
            rule(&store, id, "flywheel");
            declare_wait(&store, id);
            assert!(to_owner(tick(&store)).is_empty());
            assert!(card_open(&store, card), "a ruling leaves it: {handed}");
            clock.advance(MINUTE);
            match end {
                "hold" => {
                    store.hold(id, &Hold::Sighting).unwrap();
                }
                "question" => {
                    store
                        .new_post(&NewPost {
                            sender: "flywheel".into(),
                            addressee: Some(OWNER.into()),
                            kind: PostKind::Question,
                            ticket: Some(id),
                            reply_to: None,
                            body: "Should the table exist at all?".into(),
                        })
                        .unwrap();
                }
                "move" => {
                    store
                        .move_park(id, "surveyor", "flywheel", None, || Ok(()))
                        .unwrap();
                }
                _ => {
                    store
                        .append_event(id, "unparked", &json!({"by": "flywheel"}))
                        .unwrap();
                }
            }
            assert!(to_owner(tick(&store)).is_empty(), "{end}");
            assert!(!card_open(&store, card), "{end}, handed: {handed}");
        }
    }
}

#[test]
fn a_hold_closes_a_counted_card_whose_stale_alert_is_open() {
    let (store, clock) = store();
    let (id, card) = counted(&store, &clock, true);
    store.hold(id, &Hold::Sighting).unwrap();
    tick(&store);
    assert!(!card_open(&store, card));
}

#[test]
fn a_batch_card_stays_open_while_it_counts_for_a_ticket() {
    let (store, clock) = store();
    present(&store, &["flywheel", "surveyor"]);
    let ids: Vec<TicketId> = (0..4).map(|_| parked(&store).0).collect();
    clock.advance(HOUR * 4);
    assert_eq!(pass(&store).len(), 4);
    clock.advance(HOUR);
    let cards = to_owner(tick(&store));
    assert_eq!(cards.len(), 1, "one card for four alerts");
    let card = cards[0].id;
    clock.advance(HOUR * 19);
    assert!(to_owner(tick(&store)).is_empty(), "it counts for each");
    clock.advance(MINUTE);
    for id in &ids {
        rule(&store, *id, "flywheel");
    }
    assert!(to_owner(tick(&store)).is_empty());
    assert!(card_open(&store, card), "a ruling on each leaves it");
    for id in &ids[..3] {
        store.hold(*id, &Hold::Sighting).unwrap();
    }
    tick(&store);
    assert!(card_open(&store, card), "it counts for the fourth");
    store.hold(ids[3], &Hold::Sighting).unwrap();
    tick(&store);
    assert!(!card_open(&store, card));
}

#[test]
fn a_hold_on_every_ticket_closes_a_batch_card_with_its_alerts_open() {
    let (store, clock) = store();
    present(&store, &["flywheel", "surveyor"]);
    let ids: Vec<TicketId> = (0..4).map(|_| parked(&store).0).collect();
    clock.advance(HOUR * 4);
    pass(&store);
    clock.advance(HOUR);
    let card = to_owner(tick(&store)).remove(0).id;
    clock.advance(HOUR * 19);
    tick(&store);
    for id in &ids {
        store.hold(*id, &Hold::Sighting).unwrap();
    }
    tick(&store);
    assert!(!card_open(&store, card));
}
