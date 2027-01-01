//! Clock sweeps, launch rechecks and reply-only next-sweep delivery.
use super::*;

fn boundary(h: &Harness) {
    let wait = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(wait as u64));
}

fn alert(h: &Harness, name: &str) -> (TicketId, i64) {
    let t = ticket(&h.store, name, &[]).id;
    let post = h
        .store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some(ROLE.into()),
            kind: PostKind::Alert,
            ticket: Some(t),
            reply_to: None,
            body: format!("{t} stalled: {name}"),
        })
        .unwrap()
        .id;
    (t, post)
}

#[test]
fn three_stalls_one_minute_apart_launch_once_at_the_clock_boundary() {
    let h = harness("");
    boundary(&h);
    h.clock.advance(Duration::from_secs(1));
    let mut posts = Vec::new();
    for name in ["one", "two", "three"] {
        posts.push(alert(&h, name));
        assert!(h.tick().is_empty());
        h.clock.advance(Duration::from_secs(60));
    }
    assert!(h.rows().is_empty());
    boundary(&h);
    let [id] = h.tick().try_into().unwrap();
    let row = h.row(id);
    assert_eq!(row.subject().unwrap().kind, SubjectKind::Alerts);
    let [spec] = h.jobs.started().try_into().unwrap();
    for (ticket, post) in posts {
        assert!(spec.brief.contains(&ticket.to_string()));
        assert!(spec.brief.contains(&format!("P-{post}")));
    }
    assert!(spec.brief.contains("--reply-to <alert post id>"));
    assert!(
        spec.brief
            .contains("yard resolve <alert post id> --by <role>")
    );
    assert!(spec.brief.contains("A reply does not resolve the alert"));
    let preamble = include_str!("../../../briefs/guides.md");
    assert!(preamble.contains("Only `--reply-to <id>` marks delivery"));
    assert!(preamble.contains("resolve role-resolved alerts"));
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn cleared_and_closed_ticket_alerts_start_nothing() {
    let h = harness("");
    let (_, cleared) = alert(&h, "cleared");
    // Its recorded finding has disappeared; the sweep must resolve it itself.
    h.store.alert_record(cleared, "finding", i64::MAX).unwrap();
    let (t, closed) = alert(&h, "closed");
    h.store.close_ticket(t).unwrap();
    boundary(&h);
    assert!(h.tick().is_empty());
    assert!(h.rows().is_empty());
    assert!(!h.store.topic(cleared).unwrap().open);
    assert!(!h.store.topic(closed).unwrap().open);
}

#[test]
fn queued_membership_is_frozen_and_launch_rechecks_each_member() {
    let h = harness("");
    let (_, cleared) = alert(&h, "cleared before launch");
    let (_, kept) = alert(&h, "kept");
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    let [queued] = h.rows().try_into().unwrap();
    let (_, later) = alert(&h, "arrived while queued");
    h.store
        .resolve_topic(cleared, "yardd", Some("cause ended"))
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(id, queued.id);
    let [spec] = h.jobs.started().try_into().unwrap();
    assert!(spec.brief.contains(&format!("### P-{kept} ")));
    assert!(!spec.brief.contains(&format!("### P-{cleared} ")));
    assert!(!spec.brief.contains(&format!("### P-{later} ")));
    assert_eq!(
        h.store
            .alert_batch_members(queued.subject().unwrap().id.unwrap())
            .unwrap(),
        vec![cleared, kept]
    );
}

#[test]
fn launch_with_no_current_members_starts_nothing() {
    let h = harness("");
    let (t, post) = alert(&h, "closed while queued");
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    h.store.close_ticket(t).unwrap();
    assert!(h.tick().is_empty());
    assert!(h.jobs.started().is_empty());
    assert!(!h.store.topic(post).unwrap().open);
    assert_eq!(h.rows()[0].end_reason, Some(EndReason::Settled));
}

#[test]
fn replies_answer_only_the_named_alert_and_do_not_resolve_its_condition() {
    let h = harness("");
    let (_, a) = alert(&h, "answered");
    let (_, b) = alert(&h, "unanswered");
    boundary(&h);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "all", PostKind::Post, None);
    assert!(!h.store.alert_delivery_answered(a).unwrap());
    assert!(!h.store.alert_delivery_answered(b).unwrap());
    h.post(ROLE, "", PostKind::Post, Some(a));
    assert!(h.store.alert_delivery_answered(a).unwrap());
    assert!(h.store.topic(a).unwrap().open);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.rows().len(), 1, "no in-batch retry");
    boundary(&h);
    let [next] = h.tick().try_into().unwrap();
    assert_ne!(h.row(first).session_id, h.row(next).session_id);
    assert!(!h.row(next).resumed);
    let specs = h.jobs.started();
    assert!(!specs.last().unwrap().brief.contains(&format!("### P-{a} ")));
    assert!(specs.last().unwrap().brief.contains(&format!("### P-{b} ")));
}

#[test]
fn another_roles_reply_does_not_answer_the_recipient() {
    let h = harness("");
    let (_, post) = alert(&h, "wrong respondent");
    h.post("surveyor", "", PostKind::Post, Some(post));
    assert!(!h.store.alert_delivery_answered(post).unwrap());
}

#[test]
fn every_end_reason_releases_unanswered_members_only_at_the_next_sweep() {
    for exit in [
        Exit::Job { succeeded: true },
        Exit::Job { succeeded: false },
        Exit::Stopped,
        Exit::Timeout,
        Exit::Interrupted,
        Exit::Compacted,
    ] {
        let h = harness("");
        let (_, post) = alert(&h, "retry");
        boundary(&h);
        h.store.sweep_alerts().unwrap();
        let [row] = h.rows().try_into().unwrap();
        h.store
            .end_activation(row.id, exit, &Ended::default())
            .unwrap();
        h.store.sweep_alerts().unwrap();
        assert_eq!(h.rows().len(), 1, "{exit:?}");
        boundary(&h);
        h.store.sweep_alerts().unwrap();
        let rows = h.rows();
        assert_eq!(rows.len(), 2, "{exit:?}");
        let members = h
            .store
            .alert_batch_members(rows[1].subject().unwrap().id.unwrap())
            .unwrap();
        assert!(members.contains(&post));
        if exit == Exit::Compacted {
            assert_eq!(
                members.len(),
                2,
                "the compaction writes alert joins the next sweep"
            );
        } else {
            assert_eq!(members, vec![post]);
        }
        assert_ne!(rows[0].session_id, rows[1].session_id);
    }
}

#[test]
fn queued_stop_releases_members_for_the_next_boundary() {
    let h = harness("");
    let (_, post) = alert(&h, "queued stop");
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    let [row] = h.rows().try_into().unwrap();
    h.store.stop_activation(row.id).unwrap();
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    let rows = h.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        h.store
            .alert_batch_members(rows[1].subject().unwrap().id.unwrap())
            .unwrap(),
        vec![post]
    );
}

#[test]
fn settled_declaration_requires_delivery_of_each_member() {
    let h = harness("");
    let (_, post) = alert(&h, "unanswered");
    boundary(&h);
    let [id] = h.tick().try_into().unwrap();
    assert!(
        h.store
            .declare_activation_end(id, &crate::store::Declare::Settled, "done")
            .is_err()
    );
    h.post(ROLE, "", PostKind::Post, Some(post));
    assert!(
        h.store
            .declare_activation_end(id, &crate::store::Declare::Settled, "done")
            .is_ok()
    );
}

#[test]
fn yardd_alert_continuations_do_not_start_topic_activations() {
    let h = harness("");
    let (_, post) = alert(&h, "long card");
    h.post("yardd", "", PostKind::Post, Some(post));
    assert!(h.rows().is_empty());
    boundary(&h);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).subject().unwrap().kind, SubjectKind::Alerts);
}

#[test]
fn compacted_batch_posts_writes_without_an_immediate_retry() {
    let h = harness("");
    alert(&h, "compacted");
    boundary(&h);
    let [id] = h.tick().try_into().unwrap();
    let filed = ticket(&h.store, "filed by batch", &[]).id;
    crate::store::testing::execute(
        &h.store,
        "UPDATE tickets SET activation = ?1 WHERE id = ?2",
        [id, filed.0],
    );
    h.store
        .end_activation(id, Exit::Compacted, &Ended::default())
        .unwrap();
    assert!(
        h.role_alerts()
            .iter()
            .any(|body| body.contains(&format!("A-{id} wrote: ticket filed {filed}")))
    );
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn alert_batch_answered_after_startable_read_does_not_launch() {
    let h = harness("");
    let (_, post) = alert(&h, "answered at launch");
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    let [row] = h.store.startable_activations().unwrap().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(post));
    let versions = &mut Default::default();
    let free = |_: &str| unreachable!("the run has its machine");
    let picker = &mut crate::activations::pick_host::Picker::new(&free);
    assert!(!start(&h.store, &h.config, &h.jobs, &row, versions, picker).unwrap());
    assert!(h.jobs.started().is_empty());
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
}

#[test]
fn second_review_reply_and_ticket_post_leave_alert_open_until_approval() {
    for (reminder, action) in [false, true].into_iter().flat_map(|reminder| {
        [
            "reply",
            "post",
            "unparked",
            "job.stopped",
            "findings.settled",
            "close.requested",
        ]
        .into_iter()
        .map(move |action| (reminder, action))
    }) {
        let h = harness("");
        let t = ticket(&h.store, "review", &[]).id;
        let ask = crate::store::second_review::SecondReviewAsk {
            ticket: t,
            title: "Review the head",
            pr: None,
            head: "abc",
            paths: &[],
            check: &[],
            role: ROLE,
        };
        let post = if reminder {
            h.store.second_review_late_alert(&ask)
        } else {
            h.store.second_review_alert(&ask)
        }
        .unwrap()
        .unwrap();
        let [id] = h.tick().try_into().unwrap();
        match action {
            "reply" => {
                h.post(ROLE, "", PostKind::Post, Some(post.id));
            }
            "post" => {
                h.post_on(ROLE, "all", t);
            }
            name => {
                h.store.append_event(t, name, &json!({"by": ROLE})).unwrap();
            }
        }
        assert_eq!(
            h.store.alert_delivery_answered(post.id).unwrap(),
            action == "reply"
        );
        h.store
            .end_activation(id, Exit::Job { succeeded: true }, &Ended::default())
            .unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
        assert!(h.store.topic(post.id).unwrap().open);
        h.store
            .resolve_second_review_of(t, "abc", "approved")
            .unwrap();
        assert!(!h.store.topic(post.id).unwrap().open);
    }
}

#[test]
fn second_review_and_its_reminder_are_immediate_without_sweeping_pending_alerts() {
    let h = harness("");
    let (t, pending) = alert(&h, "pending");
    let ask = crate::store::second_review::SecondReviewAsk {
        ticket: t,
        title: "Review the head",
        pr: None,
        head: "abc",
        paths: &[],
        check: &[],
        role: ROLE,
    };
    let review = h.store.second_review_alert(&ask).unwrap().unwrap();
    let reminder = h.store.second_review_late_alert(&ask).unwrap().unwrap();
    let rows = h.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].subject, format!("post:{}", review.id));
    assert_eq!(rows[1].subject, format!("post:{}", reminder.id));
    assert_eq!(h.tick(), vec![rows[0].id]);
    h.post(ROLE, "", PostKind::Post, Some(review.id));
    assert_eq!(h.tick(), vec![rows[1].id]);
    assert!(!h.store.alert_delivery_answered(pending).unwrap());
    let after = h.rows();
    assert_eq!(after.len(), 3);
    assert_eq!(after[2].retry_of, Some(rows[0].id));
}

#[test]
fn second_review_never_enables_a_role_whose_activations_are_off() {
    let (store, _) = crate::store::testing::store();
    let t = ticket(&store, "disabled role", &[]).id;
    let ask = crate::store::second_review::SecondReviewAsk {
        ticket: t,
        title: "Review the head",
        pr: None,
        head: "abc",
        paths: &[],
        check: &[],
        role: ROLE,
    };
    assert!(store.second_review_alert(&ask).unwrap().is_some());
    assert!(store.second_review_late_alert(&ask).unwrap().is_some());
    assert!(store.activations(None, None).unwrap().is_empty());
}

#[test]
fn sweeps_and_review_exceptions_preserve_the_owner_only_rule_without_a_budget() {
    let h = build("");
    let (t, _) = alert(&h, "no daily budget");
    let ask = crate::store::second_review::SecondReviewAsk {
        ticket: t,
        title: "Review the head",
        pr: None,
        head: "abc",
        paths: &[],
        check: &[],
        role: ROLE,
    };
    h.store.second_review_alert(&ask).unwrap();
    h.store.second_review_late_alert(&ask).unwrap();
    boundary(&h);
    assert!(h.tick().is_empty());
    assert!(h.rows().is_empty());
    h.post("owner", ROLE, PostKind::Post, None);
    assert_eq!(h.tick().len(), 1);
}

#[test]
fn a_batch_ending_after_a_boundary_waits_for_the_following_boundary() {
    let h = harness("");
    alert(&h, "long running");
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    let [row] = h.rows().try_into().unwrap();
    h.clock.advance(Duration::from_secs(11 * 60));
    h.store
        .end_activation(row.id, Exit::Timeout, &Ended::default())
        .unwrap();
    h.store.sweep_alerts().unwrap();
    assert_eq!(h.rows().len(), 1);
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    assert_eq!(h.rows().len(), 2);
}

#[test]
fn an_answer_while_queued_is_omitted_and_a_running_arrival_waits() {
    let h = harness("");
    let (_, answered) = alert(&h, "answered while queued");
    let (_, kept) = alert(&h, "still needed");
    boundary(&h);
    h.store.sweep_alerts().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(answered));
    let [first] = h.tick().try_into().unwrap();
    let specs = h.jobs.started();
    assert!(!specs[0].brief.contains(&format!("### P-{answered} ")));
    assert!(specs[0].brief.contains(&format!("### P-{kept} ")));
    h.clock.advance(Duration::from_secs(60));
    let (_, later) = alert(&h, "arrived while running");
    assert_eq!(
        h.store
            .alert_batch_members(h.row(first).subject().unwrap().id.unwrap())
            .unwrap(),
        vec![answered, kept]
    );
    assert!(h.tick().is_empty());
    boundary(&h);
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(
        h.store
            .alert_batch_members(h.row(next).subject().unwrap().id.unwrap())
            .unwrap(),
        vec![kept, later]
    );
}

#[test]
fn owner_role_and_lane_posts_remain_immediate_without_pulling_alerts_forward() {
    for sender in ["owner", "surveyor", "lane-1"] {
        let h = harness("");
        alert(&h, "pending");
        h.post(sender, ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        assert_ne!(h.row(id).subject().unwrap().kind, SubjectKind::Alerts);
        assert_eq!(h.rows().len(), 1);
    }
}
