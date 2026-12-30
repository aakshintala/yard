//! `yard topic pass` (roles.md section 3, "How an activation ends";
//! D-1142-1), through the engine: `flywheel` follows `surveyor`'s Direct
//! thread, and the owner's note there quotes `flywheel` but is surveyor's
//! to answer.

use super::*;
use crate::store::Declare;

const OTHER: &str = "surveyor";

/// A harness where `flywheel` and `surveyor` both activate, with
/// `flywheel` subscribed to a Direct thread of surveyor's that it posted
/// in, whose root is returned.
fn subscribed() -> (Harness, i64) {
    let h = harness(&format!(
        "max_tokens_per_day = 100000000\n\
         \n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n"
    ));
    let root = note_to(&h, OTHER, None, None).id;
    h.store.subscribe_topic(root, ROLE).unwrap();
    h.post(ROLE, "owner", PostKind::Post, Some(root));
    // Surveyor asks the role again (the helper tags it), so a quiet end on
    // the thread does not read as waiting on others.
    h.post(OTHER, "owner", PostKind::Post, Some(root));
    // The run that starts is over, settled, before the owner writes again.
    h.jobs.hold(true);
    h.tick();
    for row in h.rows() {
        if row.state == ActivationState::Running {
            let declare = Declare::Settled;
            h.store
                .declare_activation_end(row.id, &declare, "done")
                .unwrap();
        }
    }
    h.jobs.hold(false);
    h.tick();
    (h, root)
}

/// The owner's note to `to`, in the thread of root `thread` when given.
/// There it quotes the role's last post, which starts the role (t-3019).
fn note_to(
    h: &Harness,
    to: &str,
    thread: Option<i64>,
    ticket: Option<TicketId>,
) -> crate::store::Post {
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Post,
        ticket,
        reply_to: thread,
        body: "A couple of pieces of feedback from the mobile app:".to_string(),
    };
    let quoted = thread.and_then(|root| {
        let replies = h.store.topic(root).unwrap().replies;
        let own = replies.iter().rfind(|reply| reply.sender == ROLE);
        own.map(|post| post.id)
    });
    h.store
        .with_quote(quoted, || h.store.new_post_placed(&new, &[], None, None))
        .unwrap()
}

/// The running activation of `ROLE`.
fn running(h: &Harness) -> i64 {
    let rows = h.rows();
    let [row] = rows
        .iter()
        .filter(|row| row.role == ROLE && row.state == ActivationState::Running)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    row.id
}

/// The alerts that name `ROLE`.
fn role_alerts(h: &Harness) -> Vec<String> {
    let name = "Flywheel";
    (h.alerts().into_iter())
        .filter(|alert| alert.contains(name) || alert.contains(ROLE))
        .collect()
}

/// The ticket's case: two owner notes in a row in another role's Direct
/// thread, each read and passed with no post, end `settled` twice, start
/// no restart of the role and raise no "failed twice" alert.
#[test]
fn two_passes_in_a_row_on_an_owner_note_settle_and_alert_nothing() {
    let (mut h, root) = subscribed();
    let mut ended = Vec::new();
    for _ in 0..2 {
        let post = note_to(&h, OTHER, Some(root), None);
        assert_eq!((post.topic, post.addressee.as_str()), (Some(root), OTHER));
        h.jobs.hold(true);
        h.tick();
        let id = running(&h);
        assert_eq!(h.row(id).subject, format!("topic:{root}"));
        h.writing(Some(id));
        let pass = h
            .store
            .pass_post(post.id, " surveyor owns this topic ")
            .unwrap();
        assert_eq!(pass.why, "surveyor owns this topic");
        assert_eq!(pass.unsubscribe, Some(root));
        let output = super::standup::yard(
            &h,
            &["topic", "pass", &post.id.to_string(), "--why", "not mine"],
        );
        assert!(
            output
                .text
                .contains(&format!("yard topic unsubscribe {root}")),
            "{}",
            output.text
        );
        h.writing(None);
        h.jobs.hold(false);
        h.tick();
        let row = h.row(id);
        assert_eq!(row.end_reason, Some(EndReason::Settled));
        let declared = row.declared.clone().expect("a pass is a declaration");
        assert_eq!(
            (declared.end, declared.post, declared.why.as_str()),
            (EndReason::Settled, Some(post.id), "not mine")
        );
        // The activations list shows the pass and why.
        let line = crate::cli::activation_line(&row);
        assert!(
            line.contains(&format!(
                "declared: settled (passed post {}): not mine",
                post.id
            )),
            "{line}"
        );
        ended.push(id);
        h.clock.advance(Duration::from_secs(60));
    }
    assert!(role_alerts(&h).is_empty(), "{:?}", role_alerts(&h));
    let retries = (h.rows().into_iter())
        .filter(|row| row.role == ROLE && ended.iter().any(|id| row.retry_of == Some(*id)))
        .count();
    assert_eq!(retries, 0);
    // The pass draws no row on the topic.
    let topic = h.store.topic(root).unwrap();
    let own = topic.replies.iter().filter(|reply| reply.sender == ROLE);
    assert_eq!(own.count(), 1, "only the post the notes quote");
}

/// Without the pass, the same quiet end is `unsettled`, restarted, and the
/// second alerts, as before: what the pass is for.
#[test]
fn a_quiet_end_with_no_pass_is_still_unsettled_and_alerts_twice() {
    let (h, root) = subscribed();
    note_to(&h, OTHER, Some(root), None);
    h.jobs.hold(true);
    h.tick();
    let id = running(&h);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    h.tick();
    let [alert] = role_alerts(&h).try_into().unwrap();
    assert!(alert.contains("twice"), "{alert}");
}

/// A post the owner addressed to the role by name, or wrote in its
/// Direct thread, needs a reply: the pass is refused with that reason
/// and records nothing (D-1142-1, 2).
#[test]
fn a_pass_on_the_owners_note_to_the_role_is_refused() {
    for ticketed in [false, true] {
        let (mut h, _) = subscribed();
        let own = h.post(ROLE, "owner", PostKind::Post, None);
        let t1 = ticket(&h.store, "one", &[]).id;
        let thread = (!ticketed).then_some(own);
        let post = note_to(&h, ROLE, thread, ticketed.then_some(t1));
        match ticketed {
            false => assert_eq!(post.topic, Some(own)),
            true => assert_eq!((post.topic, post.addressee.as_str()), (None, ROLE)),
        }
        h.jobs.hold(true);
        h.tick();
        let id = running(&h);
        h.writing(Some(id));
        let refused = h
            .store
            .pass_post(post.id, "nothing")
            .unwrap_err()
            .to_string();
        h.writing(None);
        assert!(refused.contains("needs a reply, not a pass"), "{refused}");
        assert_eq!(h.row(id).declared, None);
    }
}

/// A pass names the post the activation was woken on, runs from an
/// activation's token, and gives a reason of one line.
#[test]
fn a_pass_is_refused_off_its_subject_without_a_token_or_without_a_reason() {
    let (mut h, root) = subscribed();
    let post = note_to(&h, OTHER, Some(root), None);
    let elsewhere = h.post(OTHER, "owner", PostKind::Post, None);
    h.jobs.hold(true);
    h.tick();
    let id = running(&h);
    let refused = h.store.pass_post(post.id, "x").unwrap_err().to_string();
    assert!(refused.contains("activation's token"), "{refused}");
    h.writing(Some(id));
    let refused = h.store.pass_post(elsewhere, "x").unwrap_err().to_string();
    assert!(
        refused.contains(&format!("is not what A-{id} was woken on (topic:{root})")),
        "{refused}"
    );
    for why in ["", "  ", "two\nlines"] {
        let refused = h.store.pass_post(post.id, why).unwrap_err().to_string();
        assert!(refused.contains("--why is one line"), "{refused}");
    }
    // Surveyor's post after the role's own is in the window too.
    let asked = h.store.topic(root).unwrap().replies;
    let asked = asked
        .iter()
        .rfind(|reply| reply.sender == OTHER)
        .unwrap()
        .id;
    h.store.pass_post(asked, "surveyor's to answer").unwrap();
    h.writing(None);
    assert_eq!(
        h.row(id).declared.and_then(|declared| declared.post),
        Some(asked)
    );
}

/// The owner's `all` post in the role's own Direct thread needs a reply:
/// a pass on any such post of the window is refused.
#[test]
fn a_pass_on_an_owner_post_in_the_roles_own_direct_thread_is_refused() {
    let (mut h, _) = subscribed();
    let own = h.post(ROLE, "owner", PostKind::Post, None);
    let posts = ["a lead-in", "and the rest"].map(|body| {
        let new = NewPost {
            sender: "owner".to_string(),
            addressee: Some("all".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(own),
            body: body.to_string(),
        };
        h.store.new_post_placed(&new, &[], None, None).unwrap().id
    });
    h.jobs.hold(true);
    h.tick();
    let id = running(&h);
    h.writing(Some(id));
    for target in posts {
        let refused = h.store.pass_post(target, "x").unwrap_err().to_string();
        assert!(refused.contains("needs a reply, not a pass"), "{refused}");
    }
    h.writing(None);
    assert_eq!(h.row(id).declared, None);
}

/// A post the role already answered is not what woke it: after the role
/// posted in the topic, a pass on an older post is refused.
#[test]
fn a_pass_on_a_post_before_the_roles_own_reply_is_refused() {
    let (mut h, root) = subscribed();
    let old = note_to(&h, OTHER, Some(root), None);
    h.store
        .new_post_placed(
            &NewPost {
                sender: ROLE.to_string(),
                addressee: Some("all".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(root),
                body: "noted".to_string(),
            },
            &[],
            None,
            None,
        )
        .unwrap();
    let fresh = note_to(&h, OTHER, Some(root), None);
    h.jobs.hold(true);
    h.tick();
    let id = running(&h);
    h.writing(Some(id));
    let refused = h.store.pass_post(old.id, "x").unwrap_err().to_string();
    assert!(refused.contains("is not what"), "{refused}");
    h.store.pass_post(fresh.id, "x").unwrap();
    h.writing(None);
}

/// A past owner request or a thread the role started must not suggest leaving.
#[test]
fn a_pass_does_not_suggest_leaving_an_owned_or_owner_addressed_thread() {
    for owner_addressed in [false, true] {
        let mut h = super::standup::two("");
        let root = if owner_addressed {
            let root = note_to(&h, ROLE, None, None).id;
            h.jobs.hold(true);
            h.tick();
            let initial = running(&h);
            h.writing(Some(initial));
            h.store
                .new_post_placed(
                    &NewPost {
                        sender: ROLE.to_string(),
                        addressee: None,
                        kind: PostKind::Post,
                        ticket: None,
                        reply_to: Some(root),
                        body: "answered".to_string(),
                    },
                    &[],
                    None,
                    None,
                )
                .unwrap();
            h.writing(None);
            h.jobs.hold(false);
            h.tick();
            root
        } else {
            h.post(ROLE, "all", PostKind::Post, None)
        };
        let fresh = h
            .store
            .new_post_placed(
                &NewPost {
                    sender: OTHER.to_string(),
                    addressee: None,
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: Some(root),
                    body: "follow-up".to_string(),
                },
                &[ROLE.to_string()],
                None,
                None,
            )
            .unwrap();
        h.jobs.hold(true);
        h.tick();
        let id = running(&h);
        h.writing(Some(id));
        let pass = h.store.pass_post(fresh.id, "nothing to add").unwrap();
        assert_eq!(pass.unsubscribe, None);
        let output = super::standup::yard(
            &h,
            &[
                "topic",
                "pass",
                &fresh.id.to_string(),
                "--why",
                "nothing to add",
            ],
        );
        assert!(!output.text.contains("unsubscribe"), "{}", output.text);
    }
}

/// Runs one activation on an owner note to `OTHER`'s topic, with `calls`
/// made inside it in order, and returns its row after it ended.
fn ends_after(calls: impl Fn(&Harness, i64, i64)) -> Activation {
    let (mut h, root) = subscribed();
    let post = note_to(&h, OTHER, Some(root), None);
    h.jobs.hold(true);
    h.tick();
    let id = running(&h);
    h.writing(Some(id));
    calls(&h, id, post.id);
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    h.row(id)
}

/// `yard topic pass` is `yard activation end --settled`: one declaration,
/// the last one standing in either order.
#[test]
fn the_last_of_a_waiting_declaration_and_a_pass_stands() {
    use crate::store::Declare;
    let wait = |h: &Harness, id: i64| {
        let declare = Declare::WaitingOn(OTHER.to_string());
        h.store
            .declare_activation_end(id, &declare, "waiting on it")
            .unwrap();
    };
    let row = ends_after(|h, id, post| {
        wait(h, id);
        h.store.pass_post(post, "nothing to add").unwrap();
    });
    assert_eq!(row.end_reason, Some(EndReason::Settled));
    let declared = row.declared.unwrap();
    assert_eq!(
        (declared.on, declared.why.as_str()),
        (None, "nothing to add")
    );
    assert!(declared.post.is_some());

    let row = ends_after(|h, id, post| {
        h.store.pass_post(post, "nothing to add").unwrap();
        wait(h, id);
    });
    assert_eq!(row.end_reason, Some(EndReason::Waiting));
    let declared = row.declared.unwrap();
    assert_eq!(declared.on.as_deref(), Some(OTHER));
    assert_eq!(declared.post, None, "a later declaration drops the pass");
}

/// `yard activation end --settled` and `yard topic pass` write the same
/// declaration but for the post.
#[test]
fn a_settled_declaration_and_a_pass_store_the_same_end() {
    use crate::store::Declare;
    let by_end = ends_after(|h, id, _| {
        let settled = Declare::Settled;
        h.store
            .declare_activation_end(id, &settled, "nothing to add")
            .unwrap();
    });
    let by_pass = ends_after(|h, _, post| {
        h.store.pass_post(post, "nothing to add").unwrap();
    });
    assert_eq!(by_end.end_reason, by_pass.end_reason);
    let (end, pass) = (by_end.declared.unwrap(), by_pass.declared.unwrap());
    assert_eq!((end.end, end.on, end.why), (pass.end, pass.on, pass.why));
}
