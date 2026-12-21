//! An alert the role answers outside the alert's own thread (t-1269,
//! D-1269-1): a post on its ticket, or the action it names, marks it
//! answered, so it wakes the role no more; only an alert a role resolves is
//! resolved by it.

use super::*;
use crate::store::alerts::{AlertKind, Raise};
use crate::store::cards::Card;

impl Harness {
    /// `yardd`'s alert to the role on `ticket`, and the activation it
    /// started, still running.
    fn alerted(&self, ticket: TicketId) -> (i64, i64) {
        self.jobs.hold(true);
        let alert = NewPost {
            sender: "yardd".to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Alert,
            ticket: Some(ticket),
            reply_to: None,
            body: "t-1 stalled".to_string(),
        };
        let alert = self.store.new_post(&alert).unwrap().id;
        let [id] = self.tick().try_into().unwrap();
        (alert, id)
    }

    /// Let the running activation exit cleanly, and return its end.
    fn exit(&self, id: i64) -> EndReason {
        self.jobs.hold(false);
        self.tick();
        self.row(id).end_reason.unwrap()
    }
}

fn card() -> Card {
    Card {
        first: "Flywheel failed twice on t-1".to_string(),
        means: "One ticket waits.".to_string(),
        act: Vec::new(),
        controls: Vec::new(),
        evidence: Vec::new(),
        detail: None,
        key: None,
    }
}

/// The role posts on the alert's ticket, from no activation: the alert is
/// answered and the activation ends settled, with no second one.
#[test]
fn a_post_on_the_alerts_ticket_answers_it() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let (_, id) = h.alerted(t1);
    h.post_on(ROLE, "surveyor", t1);
    assert_eq!(h.exit(id), EndReason::Settled);
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 1);
}

/// A post on the ticket written before the alert is no answer to it.
#[test]
fn a_post_on_the_ticket_before_the_alert_does_not_answer_it() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.post_on(ROLE, "surveyor", t1);
    h.tick();
    h.clock.advance(Duration::from_secs(60));
    let before = h.rows().len();
    let (_, id) = h.alerted(t1);
    assert_eq!(h.exit(id), EndReason::Unsettled);
    assert_eq!(h.rows().len(), before + 2, "the unsettled end is resumed");
}

/// Option A: another role's post on the ticket answers no alert it was
/// never sent.
#[test]
fn another_roles_post_on_the_ticket_does_not_answer_it() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let (_, id) = h.alerted(t1);
    h.post_on("surveyor", "all", t1);
    assert_eq!(h.exit(id), EndReason::Unsettled);
}

/// The action the alert names, recorded by the role on its ticket: an
/// unpark, a stop, a settle or a close request.
#[test]
fn the_action_the_alert_names_answers_it() {
    for (name, payload) in [
        ("unparked", json!({"by": ROLE})),
        ("job.stopped", json!({"job": 1, "by": ROLE})),
        ("findings.settled", json!({"by": ROLE, "findings": []})),
        ("close.requested", json!({"reason": "done", "by": ROLE})),
    ] {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let (_, id) = h.alerted(t1);
        h.store.append_event(t1, name, &payload).unwrap();
        assert_eq!(h.exit(id), EndReason::Settled, "{name}");
        assert!(h.tick().is_empty(), "{name}");
    }
}

/// The same action by another role is no answer from this one.
#[test]
fn another_roles_unpark_does_not_answer_it() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let (_, id) = h.alerted(t1);
    h.store
        .append_event(t1, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    assert_eq!(h.exit(id), EndReason::Unsettled);
}

/// A reply with `--reply-to` the alert still answers it, as before.
#[test]
fn a_reply_to_the_alert_answers_it() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let (alert, id) = h.alerted(t1);
    h.post(ROLE, "", PostKind::Post, Some(alert));
    assert_eq!(h.exit(id), EndReason::Settled);
}

/// A failed activation's alert, one a role resolves, is resolved by the
/// role's post on its ticket, and its time limit with it.
#[test]
fn a_post_on_its_ticket_resolves_a_failed_activation_alert() {
    let h = harness("[alerts]\nactivation_failed = \"flywheel\"\n");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    let alert = h
        .store
        .raise_alert(Raise {
            kind: AlertKind::ActivationFailed,
            key: "failed surveyor".to_string(),
            card: card(),
            ticket: Some(t1),
            subject: Some("surveyor".to_string()),
            away: None,
        })
        .unwrap()
        .expect("an alert");
    assert_eq!(alert.addressee, ROLE);
    let [id] = h.tick().try_into().unwrap();
    h.post_on(ROLE, "surveyor", t1);
    assert_eq!(h.exit(id), EndReason::Settled);
    assert!(!h.store.topic(alert.id).unwrap().open);
    assert!(h.store.open_alert("failed surveyor").unwrap().is_none());
}

/// A tools deployment failure has no ticket or role_alerts row. Both a
/// direct reply and a post elsewhere by its activation resolve its thread.
#[test]
fn an_answer_resolves_a_tools_failed_alert() {
    for reply in [true, false] {
        let mut h = harness("");
        h.jobs.hold(true);
        let alert = h
            .store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some(ROLE.to_string()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "Tools deploy 1 failed on a worker".to_string(),
            })
            .unwrap()
            .id;
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        if reply {
            h.post(ROLE, "", PostKind::Post, Some(alert));
        } else {
            h.post(ROLE, "surveyor", PostKind::Post, None);
        }
        h.writing(None);
        assert_eq!(h.exit(id), EndReason::Settled);
        assert!(!h.store.topic(alert).unwrap().open, "reply={reply}");
        assert!(h.tick().is_empty());
    }
}

/// A condition alert, here a host's, sent to the role as a copy: the
/// copy's role answers it on its ticket and is woken no more, but the
/// alert stays open until `yardd` sees the host back.
#[test]
fn a_copy_of_a_condition_alert_is_answered_but_stays_open() {
    let h = harness("[alerts]\nhost = [\"switchyard\", \"flywheel\"]\n");
    h.store.waiter_opened("switchyard", None).unwrap();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.store
        .raise_alert(Raise {
            kind: AlertKind::Host,
            key: "host box".to_string(),
            card: card(),
            ticket: Some(t1),
            subject: None,
            away: None,
        })
        .unwrap()
        .expect("an alert");
    let [id] = h.tick().try_into().unwrap();
    let copy = h.row(id).subject;
    h.post_on(ROLE, "all", t1);
    assert_eq!(h.exit(id), EndReason::Settled);
    assert!(h.tick().is_empty());
    let copy: i64 = copy.trim_start_matches("post:").parse().unwrap();
    assert_eq!(h.store.post(copy).unwrap().addressee, ROLE);
    assert!(h.store.topic(copy).unwrap().open);
    assert!(h.store.open_alert("host box").unwrap().is_some());
}
