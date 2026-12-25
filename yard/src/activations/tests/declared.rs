//! t-1156: an activation that declares its own end with `yard activation
//! end`, a post to `all` put to another name, and where a role's own
//! failed-twice alert goes (roles.md section 3; D-1156-1).

use super::*;
use crate::store::{Declare, Post, StoreError};

impl Harness {
    /// The role's post to `all` on `ticket`, tagging `tags`: a root.
    fn to_all(&self, ticket: TicketId, tags: &[&str]) -> i64 {
        self.to_all_in(ticket, tags, None)
    }

    /// `to_all`, as a reply in the thread `reply_to` when given.
    fn to_all_in(&self, ticket: TicketId, tags: &[&str], reply_to: Option<i64>) -> i64 {
        let new = NewPost {
            sender: ROLE.to_string(),
            addressee: reply_to.is_none().then(|| "all".to_string()),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to,
            body: "Which way should the park go?".to_string(),
        };
        let tags: Vec<String> = tags.iter().map(|tag| tag.to_string()).collect();
        self.store.new_post_tagged(&new, &tags).unwrap().id
    }

    /// A post of the role's to `all` in no thread and on no ticket: work
    /// recorded somewhere the subject's rules do not look.
    fn elsewhere(&self) -> i64 {
        self.post(ROLE, "all", PostKind::Post, None)
    }

    fn declare(&self, id: i64, declare: Declare, why: &str) -> Result<Activation, StoreError> {
        self.store.declare_activation_end(id, &declare, why)
    }

    /// The alerts `yardd` wrote to `to`.
    fn alerts_to(&self, to: &str) -> Vec<Post> {
        let filter = PostFilter {
            addressee: to,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        let posts = self.store.read_posts(&filter).unwrap();
        posts
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.addressee == to)
            .collect()
    }
}

/// Activations 102 and 103: on a post subject, the role recorded its work
/// in another thread and judged the post needed no reply. Undeclared, the
/// pair ended `unsettled` and alerted the owner; declared, the first ends
/// `settled`, with its line on the row, and nothing alerts.
#[test]
fn a_post_subject_whose_work_went_elsewhere_ends_settled_when_declared() {
    let mut h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.elsewhere();
    let row = h
        .declare(
            id,
            Declare::Settled,
            "  recorded in the other thread; no reply owed ",
        )
        .unwrap();
    let declared = row.declared.unwrap();
    assert_eq!(declared.end, EndReason::Settled);
    assert_eq!(declared.why, "recorded in the other thread; no reply owed");
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    assert_eq!(h.rows().len(), 1);
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
}

/// The same pair undeclared still ends `unsettled` twice: with no
/// declaration the rules decide as before.
#[test]
fn the_same_post_subject_undeclared_still_ends_unsettled_twice() {
    let mut h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.writing(Some(first));
    h.elsewhere();
    h.writing(None);
    h.jobs.hold(false);
    let [second] = h.tick().try_into().unwrap();
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(second).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.alerts_to("switchyard").len() + h.alerts().len(), 1);
}

/// Activations 104 and 105: on a park, the role put its question to
/// `all` on the ticket, tagging the role it waits on. Another name is
/// subscribed to the thread, so the run ends `waiting`, with no retry and
/// no alert, declaring nothing.
#[test]
fn a_park_activation_that_asked_another_role_in_a_post_to_all_ends_waiting() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.to_all(t1, &["surveyor"]);
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    assert_eq!(h.rows().len(), 1);
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
}

/// A reply to `all` in a thread no other name is on, or a post on another
/// ticket, is put to no one: the park run still ends `unsettled`.
#[test]
fn a_post_to_all_no_one_else_follows_or_on_another_ticket_does_not_end_waiting() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.jobs.hold(true);
    // `yardd`'s thread: a lone role may reply to it (t-1466).
    let root = h.post_on("yardd", "all", t1);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.to_all_in(t1, &[], Some(root));
    h.to_all(t2, &["surveyor"]);
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
}

/// Who a post to `all` was put to is fixed when it is written: a name that
/// leaves the thread afterwards still got it, so the run ends `waiting`.
#[test]
fn a_post_to_all_counts_by_its_recipients_not_by_later_subscriptions() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    let root = h.post_on(ROLE, ROLE, t1);
    h.to_all_in(t1, &["surveyor"], Some(root));
    h.store.unsubscribe_topic(root, "surveyor").unwrap();
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
}

#[test]
fn answered_open_churn_alert_accepts_settled_declaration() {
    let h = harness(&format!("[alerts]\nchurn = \"{ROLE}\"\n"));
    let t = ticket(&h.store, "one", &[]).id;
    let name = format!("churn:{t}");
    h.store.condition_open(&name, None).unwrap();
    assert!(h.store.condition_alert(&name, 0, None).unwrap());
    let alert = h.alerts_to(ROLE).pop().unwrap().id;
    assert!(h.store.track_alert_delivery(alert, ROLE).unwrap());
    h.jobs.hold(true);
    h.store
        .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    assert!(h.declare(id, Declare::Settled, "done").is_err());
    h.post(ROLE, "", PostKind::Post, Some(alert));
    assert!(h.store.alert_delivery_answered(alert).unwrap());
    assert!(h.store.topic(alert).unwrap().open);
    h.declare(id, Declare::Settled, "replied").unwrap();
}

#[test]
fn churn_and_stall_refusals_name_reply_and_accept_it_without_closing() {
    for kind in ["churn", "stall"] {
        let h = harness(&format!("[alerts]\n{kind} = \"{ROLE}\"\n"));
        let t = ticket(&h.store, "one", &[]).id;
        let name = format!("{kind}:{t}");
        h.store.condition_open(&name, None).unwrap();
        assert!(h.store.condition_alert(&name, 0, None).unwrap());
        let alert = h.alerts_to(ROLE).pop().unwrap().id;
        assert!(h.store.track_alert_delivery(alert, ROLE).unwrap());
        h.jobs.hold(true);
        h.store
            .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
            .unwrap();
        let [id] = h.tick().try_into().unwrap();
        let refused = h
            .declare(id, Declare::Settled, "done")
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains(&format!("yard post --reply-to {alert}")),
            "{refused}"
        );
        assert!(
            !refused.contains("yard resolve") && !refused.contains("yard alert hand"),
            "{refused}"
        );
        h.post("surveyor", "", PostKind::Post, Some(alert));
        assert!(h.declare(id, Declare::Settled, "done").is_err());
        h.post(ROLE, "", PostKind::Post, Some(alert));
        h.declare(id, Declare::Settled, "replied").unwrap();
        assert!(h.store.topic(alert).unwrap().open);
    }
}

#[test]
fn role_resolved_alert_refusal_names_only_available_commands() {
    use crate::store::alerts::{AlertKind, Raise};
    use crate::store::cards::Card;

    let mut h = harness(&format!("[alerts]\nactivation_failed = \"{ROLE}\"\n"));
    h.store.waiter_opened(ROLE, None).unwrap();
    let alert = h
        .store
        .raise_alert(Raise {
            kind: AlertKind::ActivationFailed,
            key: "failure".into(),
            card: Card {
                first: "An activation failed".into(),
                means: "It needs attention".into(),
                act: vec![],
                controls: vec![],
                evidence: vec![],
                detail: None,
                key: None,
            },
            ticket: None,
            subject: None,
            away: None,
        })
        .unwrap()
        .unwrap()
        .id;
    h.jobs.hold(true);
    h.store
        .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    let refused = h
        .declare(id, Declare::Settled, "done")
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains(&format!("yard resolve {alert} --by {ROLE}")),
        "{refused}"
    );
    assert!(
        refused.contains(&format!("yard alert hand {alert}")),
        "{refused}"
    );
    h.store.hand_alert(alert, ROLE, "needs owner").unwrap();
    let refused = h
        .declare(id, Declare::Settled, "done")
        .unwrap_err()
        .to_string();
    assert!(!refused.contains("yard alert hand"), "{refused}");
    assert!(
        refused.contains(&format!("yard resolve {alert} --by {ROLE}")),
        "{refused}"
    );
    cli(&mut h, None, &["resolve", &alert.to_string(), "--by", ROLE]).unwrap();
    h.declare(id, Declare::Settled, "done").unwrap();
}

#[test]
fn nonrecipients_are_not_offered_commands_that_cannot_settle_the_alert() {
    for recipient in ["surveyor", "owner"] {
        let h = harness("");
        h.jobs.hold(true);
        let alert = h.post("yardd", recipient, PostKind::Alert, None);
        h.store
            .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
            .unwrap();
        let [id] = h.tick().try_into().unwrap();
        let refused = h
            .declare(id, Declare::Settled, "done")
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains(&format!("addressed to {recipient}")),
            "{refused}"
        );
        assert!(
            !refused.contains("yard resolve") && !refused.contains("yard post --reply-to"),
            "{refused}"
        );
        assert!(h.store.resolve_topic(alert, ROLE, None).is_err());
    }
    let h = harness("[alerts]\nchurn = \"surveyor\"\n");
    let t = ticket(&h.store, "one", &[]).id;
    let name = format!("churn:{t}");
    h.store.condition_open(&name, None).unwrap();
    assert!(h.store.condition_alert(&name, 0, None).unwrap());
    let alert = h.alerts_to("surveyor").pop().unwrap().id;
    assert!(h.store.track_alert_delivery(alert, "surveyor").unwrap());
    h.jobs.hold(true);
    h.store
        .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    let refused = h
        .declare(id, Declare::Settled, "done")
        .unwrap_err()
        .to_string();
    assert!(refused.contains("addressed to surveyor"), "{refused}");
    assert!(
        !refused.contains("yard post --reply-to") && !refused.contains("yard resolve"),
        "{refused}"
    );
    h.post(ROLE, "", PostKind::Post, Some(alert));
    assert!(!h.store.alert_delivery_answered(alert).unwrap());
    assert!(h.declare(id, Declare::Settled, "done").is_err());
}

/// `yard topic pass` is refused on an open alert, as `--settled` is, and
/// stores nothing.
#[test]
fn a_pass_on_an_open_alert_is_refused_and_stores_nothing() {
    let mut h = harness("");
    h.jobs.hold(true);
    let alert = h.post("yardd", ROLE, PostKind::Alert, None);
    // Exercise a manually requested post activation, not sweep delivery.
    h.store
        .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    let refused = h.store.pass_post(alert, "dealt").unwrap_err().to_string();
    assert!(refused.contains("alert"), "{refused}");
    assert!(h.row(id).declared.is_none());
    h.writing(None);
}

/// The same park run declaring `--waiting-on` design's stand-in ends
/// `waiting` with no post at all; the row keeps the name and the line.
#[test]
fn a_park_activation_declaring_waiting_on_a_role_ends_waiting_with_no_post() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.declare(
        id,
        Declare::WaitingOn("surveyor".to_string()),
        "asked in #8958",
    )
    .unwrap();
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    let row = h.row(id);
    assert_eq!(row.end_reason, Some(EndReason::Waiting));
    let declared = row.declared.unwrap();
    assert_eq!(declared.on.as_deref(), Some("surveyor"));
    assert_eq!(declared.why, "asked in #8958");
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
}

/// `--settled` is refused while the park is still parked, saying so, and
/// allowed once it is unparked.
#[test]
fn settled_is_refused_while_the_park_is_still_parked() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    let refused = h.declare(id, Declare::Settled, "done").unwrap_err();
    assert!(
        refused.to_string().contains("park is still open"),
        "{refused}"
    );
    assert!(h.row(id).declared.is_none());
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.declare(id, Declare::Settled, "unparked it").unwrap();
}

/// `--settled` is refused while a commitment subject is still open.
#[test]
fn settled_is_refused_while_the_commitment_is_still_open() {
    let h = harness("");
    h.jobs.hold(true);
    let t1 = ticket(&h.store, "one", &[]).id;
    let trigger = format!("ticket:{t1}:merged");
    let commitment = h.store.add_commitment(ROLE, &trigger, "look", 30).unwrap();
    let subject = crate::store::Subject::parse(&format!("due:{}", commitment.id)).unwrap();
    let id = h.store.start_activation(ROLE, subject, "owner").unwrap().id;
    h.tick();
    let refused = h.declare(id, Declare::Settled, "looked").unwrap_err();
    assert!(refused.to_string().contains("still open"), "{refused}");
}

/// The checks on a declaration: a one-line `--why`, a running activation,
/// and `--waiting-on` a configured role other than its own, or the owner.
#[test]
fn a_declaration_needs_one_line_a_running_activation_and_a_name_it_can_wait_on() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    for why in [
        "",
        "  ",
        "one\ntwo",
        &"x".repeat(crate::store::DECLARED_WHY_MAX + 1),
    ] {
        assert!(h.declare(id, Declare::Settled, why).is_err(), "{why:?}");
    }
    let declare = Declare::WaitingOn("nobody".to_string());
    assert!(h.declare(id, declare, "why").is_err());
    h.declare(
        id,
        Declare::WaitingOn("owner".to_string()),
        "asked the owner",
    )
    .unwrap();
    h.jobs.hold(false);
    h.tick();
    assert!(h.declare(id, Declare::Settled, "late").is_err());
}

/// The last declaration stands, and a write after it does not change the
/// end; `yard activation show` prints it.
#[test]
fn the_last_declaration_stands_over_writes_after_it() {
    let mut h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.declare(id, Declare::WaitingOn("surveyor".to_string()), "asked")
        .unwrap();
    h.declare(id, Declare::Settled, "answered it myself")
        .unwrap();
    // A reply in the subject's thread would end it `waiting` by the rules.
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    let row = h.row(id);
    assert_eq!(row.end_reason, Some(EndReason::Settled));
    let declared = row.declared.unwrap();
    assert_eq!(
        (declared.on, declared.why.as_str()),
        (None, "answered it myself")
    );
}

/// A failed job ends `failed` though it declared: the declaration is read
/// only on a clean exit.
#[test]
fn a_failed_job_ends_failed_though_it_declared() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [id] = h.tick().try_into().unwrap();
    h.declare(id, Declare::Settled, "done").unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Failed));
}

/// Two unsettled ends of the role on a note from the owner.
fn fails_twice(h: &Harness) {
    h.post("owner", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.tick().is_empty());
}

/// The role takes its own failed-twice alert by `[alerts]`: the alert goes
/// to the role's ratifier, here surveyor (the default for flywheel), and
/// not to the owner.
#[test]
fn a_roles_own_failed_alert_goes_to_its_ratifier_not_the_owner() {
    let h = harness("[alerts]\nactivation_failed = [\"flywheel\", \"switchyard\"]\n");
    h.store.waiter_opened("surveyor", None).unwrap();
    h.store.waiter_opened("switchyard", None).unwrap();
    fails_twice(&h);
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
    let [alert] = h.alerts_to("surveyor").try_into().unwrap();
    assert!(
        alert.body.starts_with("Flywheel failed twice on "),
        "{}",
        alert.body
    );
    // The failing role gets no copy; the rest of the list does.
    assert!(h.alerts_to(ROLE).is_empty());
    assert_eq!(h.alerts_to("switchyard").len(), 1);
}

/// With no ratifier, the next role of the list that is not the failing
/// one takes it.
#[test]
fn with_no_ratifier_the_next_role_of_the_list_takes_it() {
    let mut h = harness("[alerts]\nactivation_failed = [\"flywheel\", \"switchyard\"]\n");
    let mut routing = h.config.park_routing();
    routing.ratifiers.remove(ROLE);
    let (spare, _) = crate::store::testing::store();
    h.store = std::mem::replace(&mut h.store, spare).with_routing(routing);
    h.store.waiter_opened("switchyard", None).unwrap();
    fails_twice(&h);
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());
    assert_eq!(h.alerts_to("switchyard").len(), 1);
    assert!(h.alerts_to("surveyor").is_empty());
}

/// When the ratifier is down too, the owner has it, saying so.
#[test]
fn the_owner_gets_it_when_the_ratifier_is_down_too() {
    let mut h = harness("[alerts]\nactivation_failed = \"flywheel\"\n");
    set_up(&mut h, &["flywheel", "surveyor"]);
    fails_twice(&h);
    let [alert] = h.alerts().try_into().unwrap();
    assert!(
        alert.contains("Surveyor would have had this and is not running."),
        "{alert}"
    );
}

/// The owner's card of a role that failed twice names only a set-up role, and
/// never the one that failed (console-api.md, Alerts a role acts on).
#[test]
fn a_failed_twice_card_names_only_a_set_up_role_that_did_not_fail() {
    for (roles, looker) in [
        (vec!["coordinator"], Some("coordinator")),
        (vec!["design", "flywheel"], Some("design")),
        (vec!["flywheel"], None),
        (vec!["flywheel", "surveyor"], Some("surveyor")),
    ] {
        let mut h = harness("");
        set_up(&mut h, &roles);
        fails_twice(&h);
        let [card] = h.alerts().try_into().unwrap();
        match looker {
            Some(role) => {
                let shown = format!("{}{}", role[..1].to_uppercase(), &role[1..]);
                assert!(card.contains(&format!("{shown} looks at why.")), "{card}");
                assert!(card.contains(&format!("Ask {role}: ")), "{card}");
            }
            None => {
                assert!(!card.contains("looks at why"), "{card}");
                assert!(!card.contains("Ask "), "{card}");
                assert!(
                    card.contains("Yard will not start it again by itself."),
                    "{card}"
                );
            }
        }
        if !roles.contains(&"surveyor") {
            assert!(!card.contains("Surveyor"), "{card}");
            assert!(!card.contains("Switchyard"), "{card}");
            assert!(card.contains("No role is set up for this."), "{card}");
        }
    }
}

/// A fire of a repeating commitment is refused `--settled` while the
/// commitment is open, and one that declares `--waiting-on` ends
/// `waiting`: the declaration is read before the fire's clean-exit rule.
#[test]
fn a_repeating_fire_declaring_waiting_ends_waiting() {
    let h = harness("");
    h.store
        .add_repeating_commitment(ROLE, "post:post", "read posts", 30, Some(1))
        .unwrap();
    h.jobs.hold(true);
    h.post("surveyor", "all", PostKind::Post, None);
    h.tick();
    let id = h
        .rows()
        .into_iter()
        .find(|row| row.subject.starts_with("due:F-"))
        .expect("the fire's activation")
        .id;
    // The fire's commitment stays open: `--settled` is refused, naming it.
    let refused = h.declare(id, Declare::Settled, "done").unwrap_err();
    assert!(refused.to_string().contains("commitment C-"), "{refused}");
    assert_eq!(h.row(id).declared, None);
    h.declare(id, Declare::WaitingOn("surveyor".to_string()), "asked")
        .unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
}

/// A role may wait on its own role, and an improve run may declare a wait
/// but not a settled end.
#[test]
fn a_role_may_wait_on_its_own_role_and_an_improve_run_may_wait() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    h.declare(id, Declare::WaitingOn(ROLE.to_string()), "later")
        .unwrap();
    let subject = crate::store::Subject::parse("improve").unwrap();
    let improve = h.store.start_activation(ROLE, subject, "owner").unwrap().id;
    h.tick();
    assert!(h.declare(improve, Declare::Settled, "x").is_err());
    h.declare(improve, Declare::WaitingOn("owner".to_string()), "x")
        .unwrap();
}

/// `--settled` is refused on a repeating commitment, which stays open
/// until it is dropped.
#[test]
fn settled_is_refused_on_a_repeating_commitment() {
    let h = harness("");
    h.jobs.hold(true);
    let commitment = h
        .store
        .add_repeating_commitment(ROLE, "ticket:*:merged", "look", 30, Some(1))
        .unwrap();
    let subject = crate::store::Subject::parse(&format!("due:{}", commitment.id)).unwrap();
    let id = h.store.start_activation(ROLE, subject, "owner").unwrap().id;
    h.tick();
    let refused = h.declare(id, Declare::Settled, "looked").unwrap_err();
    assert!(refused.to_string().contains("still open"), "{refused}");
}

/// `--settled` is refused while an alert (or a thread of one) is open,
/// storing nothing, and accepted once the alert's thread is closed.
#[test]
fn settled_is_refused_while_an_alert_is_open_and_allowed_once_it_is_closed() {
    let h = harness("");
    h.jobs.hold(true);
    let alert = h.post("yardd", ROLE, PostKind::Alert, None);
    h.store
        .start_activation(ROLE, Subject::of(SubjectKind::Post, Some(alert)), "owner")
        .unwrap();
    let reply = h.post("surveyor", ROLE, PostKind::Post, Some(alert));
    h.tick();
    // One activation is on the alert's post, another on a reply in its
    // thread, whose root the lookup follows.
    let thread = crate::store::Subject::parse(&format!("post:{reply}")).unwrap();
    h.store.start_activation(ROLE, thread, "owner").unwrap();
    h.tick();
    let rows = h.rows();
    let subjects: Vec<&str> = rows.iter().map(|row| row.subject.as_str()).collect();
    for want in [alert, reply] {
        assert!(
            subjects.contains(&format!("post:{want}").as_str()),
            "{subjects:?}"
        );
    }
    for row in &rows {
        let refused = h.declare(row.id, Declare::Settled, "dealt").unwrap_err();
        assert!(refused.to_string().contains("alert"), "{row:?} {refused}");
        assert!(h.row(row.id).declared.is_none());
    }
    h.store
        .resolve_topic(alert, ROLE, Some("dealt with"))
        .unwrap();
    for row in &rows {
        let declared = h.declare(row.id, Declare::Settled, "dealt").unwrap();
        assert_eq!(declared.declared.unwrap().end, EndReason::Settled);
    }
}

/// Runs `yard <args>` against the harness store, as the activation `id`'s
/// token when given.
fn cli(h: &mut Harness, id: Option<i64>, args: &[&str]) -> Result<crate::cli::Output, String> {
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare).without_activation();
    h.store = match id {
        Some(id) => store.with_activation(id, ROLE),
        None => store,
    };
    let args = ["yard", "--config", "unused.toml"]
        .into_iter()
        .chain(args.iter().copied());
    let parsed = crate::cli::Cli::try_parse_from(args).map_err(|e| e.to_string())?;
    crate::cli::execute_store(&parsed.command, &h.store, &h.config, &mut std::io::empty())
        .map_err(|e| e.to_string())
}

/// The command: refused outside an activation and with both or neither
/// flag, declares through an activation's token, and `show` prints the
/// declaration.
#[test]
fn the_end_command_declares_and_show_prints_it() {
    let mut h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let outside = cli(
        &mut h,
        None,
        &["activation", "end", "--settled", "--why", "x"],
    );
    assert!(outside.unwrap_err().contains("activation's token"));
    for args in [
        &[
            "activation",
            "end",
            "--settled",
            "--waiting-on",
            "owner",
            "--why",
            "x",
        ][..],
        &["activation", "end", "--why", "x"][..],
    ] {
        assert!(cli(&mut h, Some(id), args).is_err(), "{args:?}");
    }
    assert!(h.row(id).declared.is_none());
    let out = cli(
        &mut h,
        Some(id),
        &[
            "activation",
            "end",
            "--waiting-on",
            "surveyor",
            "--why",
            "asked in #8958",
        ],
    )
    .unwrap();
    assert!(out.text.contains("waiting"), "{}", out.text);
    let shown = cli(&mut h, None, &["activation", "show", &id.to_string()]).unwrap();
    for word in ["waiting", "surveyor", "asked in #8958"] {
        assert!(shown.text.contains(word), "{word}: {}", shown.text);
    }
    assert_eq!(h.row(id).declared.unwrap().end, EndReason::Waiting);
}

/// A stand-up activation that declares `--waiting-on` ends `waiting`: the
/// declaration is read before the stand-up's clean-exit rule.
#[test]
fn a_standup_activation_declaring_waiting_ends_waiting() {
    use super::standup::{first_runs, improve_runs, propose, two};
    let mut h = two("");
    first_runs(&h);
    let (fly, sur) = improve_runs(&h);
    propose(&mut h, fly, ROLE, "beta: the chair's lesson");
    propose(&mut h, sur, "surveyor", "alpha: surveyor's lesson");
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let id = h
        .rows()
        .into_iter()
        .find(|row| {
            row.role == "surveyor" && row.standup.is_some() && row.subject.starts_with("topic:")
        })
        .expect("surveyor's stand-up activation")
        .id;
    h.declare(id, Declare::WaitingOn("surveyor".to_string()), "asked")
        .unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
}
