//! Reply-only delivery of batched alerts (D-1281-3 supersedes t-1269 for
//! batches). Unrelated ticket posts and actions do not acknowledge a member;
//! replies never resolve the condition or a role-resolved alert implicitly.

use super::*;
use crate::store::alerts::{AlertKind, Raise};
use crate::store::cards::Card;

fn sweep(h: &Harness) {
    let ms = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(ms as u64));
}

impl Harness {
    fn alerted(&self, ticket: TicketId) -> (i64, i64) {
        self.jobs.hold(true);
        let alert = self
            .store
            .new_post(&NewPost {
                sender: "yardd".into(),
                addressee: Some(ROLE.into()),
                kind: PostKind::Alert,
                ticket: Some(ticket),
                reply_to: None,
                body: "t-1 stalled".into(),
            })
            .unwrap()
            .id;
        sweep(self);
        let [id] = self.tick().try_into().unwrap();
        (alert, id)
    }

    fn exit(&self, id: i64) -> EndReason {
        self.jobs.hold(false);
        self.tick();
        self.row(id).end_reason.unwrap()
    }
}

fn card() -> Card {
    Card {
        first: "Flywheel failed twice on t-1".into(),
        means: "One ticket waits.".into(),
        act: Vec::new(),
        controls: Vec::new(),
        evidence: Vec::new(),
        detail: None,
        key: None,
    }
}

#[test]
fn a_post_on_the_alerts_ticket_does_not_answer_a_batch_member() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    let (alert, id) = h.alerted(t);
    h.post_on(ROLE, "surveyor", t);
    assert_eq!(h.exit(id), EndReason::Unsettled);
    assert!(!h.store.alert_delivery_answered(alert).unwrap());
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn a_post_on_the_ticket_before_the_alert_does_not_answer_it() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    h.post_on(ROLE, "surveyor", t);
    h.tick();
    h.clock.advance(Duration::from_secs(60));
    let before = h.rows().len();
    let (_, id) = h.alerted(t);
    assert_eq!(h.exit(id), EndReason::Unsettled);
    assert_eq!(h.rows().len(), before + 1, "no in-batch retry");
}

#[test]
fn another_roles_post_on_the_ticket_does_not_answer_it() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    let (alert, id) = h.alerted(t);
    h.post_on("surveyor", "all", t);
    assert_eq!(h.exit(id), EndReason::Unsettled);
    assert!(!h.store.alert_delivery_answered(alert).unwrap());
}

#[test]
fn ticket_actions_do_not_answer_a_batch_member() {
    for (name, payload) in [
        ("unparked", json!({"by": ROLE})),
        ("job.stopped", json!({"job": 1, "by": ROLE})),
        ("findings.settled", json!({"by": ROLE, "findings": []})),
        ("close.requested", json!({"reason": "done", "by": ROLE})),
    ] {
        let h = harness("");
        let t = ticket(&h.store, "one", &[]).id;
        let (alert, id) = h.alerted(t);
        h.store.append_event(t, name, &payload).unwrap();
        assert_eq!(h.exit(id), EndReason::Unsettled, "{name}");
        assert!(!h.store.alert_delivery_answered(alert).unwrap(), "{name}");
        assert!(h.tick().is_empty(), "{name}");
    }
}

#[test]
fn another_roles_unpark_does_not_answer_it() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    let (alert, id) = h.alerted(t);
    h.store
        .append_event(t, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    assert_eq!(h.exit(id), EndReason::Unsettled);
    assert!(!h.store.alert_delivery_answered(alert).unwrap());
}

#[test]
fn a_reply_to_the_alert_answers_it_without_resolving_it() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    let (alert, id) = h.alerted(t);
    h.post(ROLE, "", PostKind::Post, Some(alert));
    assert_eq!(h.exit(id), EndReason::Settled);
    assert!(h.store.alert_delivery_answered(alert).unwrap());
    assert!(h.store.topic(alert).unwrap().open);
    sweep(&h);
    assert!(h.tick().is_empty());
}

#[test]
fn a_post_on_its_ticket_does_not_resolve_a_failed_activation_alert() {
    let h = harness("[alerts]\nactivation_failed = \"flywheel\"\n");
    let t = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    let alert = h
        .store
        .raise_alert(Raise {
            kind: AlertKind::ActivationFailed,
            key: "failed surveyor".into(),
            card: card(),
            ticket: Some(t),
            subject: Some("surveyor".into()),
            away: None,
        })
        .unwrap()
        .expect("an alert");
    assert_eq!(alert.addressee, ROLE);
    sweep(&h);
    let [id] = h.tick().try_into().unwrap();
    h.post_on(ROLE, "surveyor", t);
    assert_eq!(h.exit(id), EndReason::Unsettled);
    assert!(h.store.topic(alert.id).unwrap().open);
    assert!(h.store.open_alert("failed surveyor").unwrap().is_some());
}

#[test]
fn only_a_direct_reply_answers_a_tools_failed_alert_and_neither_post_resolves_it() {
    for reply in [true, false] {
        let mut h = harness("");
        h.jobs.hold(true);
        let alert = h.post("yardd", ROLE, PostKind::Alert, None);
        sweep(&h);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        if reply {
            h.post(ROLE, "", PostKind::Post, Some(alert));
        } else {
            h.post(ROLE, "surveyor", PostKind::Post, None);
        }
        h.writing(None);
        assert_eq!(
            h.exit(id),
            if reply {
                EndReason::Settled
            } else {
                // Its new thread awaits surveyor; the alert itself is unanswered.
                EndReason::Waiting
            }
        );
        assert_eq!(h.store.alert_delivery_answered(alert).unwrap(), reply);
        assert!(h.store.topic(alert).unwrap().open, "reply={reply}");
        assert!(h.tick().is_empty());
    }
}

#[test]
fn a_copy_of_a_condition_alert_requires_a_reply_and_stays_open() {
    let h = harness("[alerts]\nhost = [\"switchyard\", \"flywheel\"]\n");
    h.store.waiter_opened("switchyard", None).unwrap();
    let t = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.store
        .raise_alert(Raise {
            kind: AlertKind::Host,
            key: "host box".into(),
            card: card(),
            ticket: Some(t),
            subject: None,
            away: None,
        })
        .unwrap()
        .expect("an alert");
    sweep(&h);
    let [id] = h.tick().try_into().unwrap();
    let batch = h.row(id).subject().unwrap().id.unwrap();
    let [copy] = h
        .store
        .alert_batch_members(batch)
        .unwrap()
        .try_into()
        .unwrap();
    h.post_on(ROLE, "all", t);
    assert!(!h.store.alert_delivery_answered(copy).unwrap());
    h.post(ROLE, "", PostKind::Post, Some(copy));
    assert_eq!(h.exit(id), EndReason::Settled);
    assert!(h.tick().is_empty());
    assert_eq!(h.store.post(copy).unwrap().addressee, ROLE);
    assert!(h.store.topic(copy).unwrap().open);
    assert!(h.store.open_alert("host box").unwrap().is_some());
    sweep(&h);
    assert!(h.tick().is_empty());
}
