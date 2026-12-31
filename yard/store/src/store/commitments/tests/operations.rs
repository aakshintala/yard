//! Tests of commitment operations and one-shot triggers. Edit for those behaviors.

use super::*;

#[test]
fn closing_an_unmerged_ticket_fires_closed_merged_and_live_and_meets_the_rest() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let add = |trigger: &str| {
        store
            .add_commitment("surveyor", trigger, "x", CAP)
            .unwrap()
            .id
    };
    let fired = [
        format!("ticket:{id}:merged"),
        format!("live:{id}"),
        format!("ticket:{id}:closed"),
    ]
    .map(|trigger| add(&trigger));
    let met = [
        format!("ticket:{id}:parked"),
        format!("ticket:{id}:parked:ci_failed"),
        format!("post:post:{id}"),
    ]
    .map(|trigger| add(&trigger));
    let kept = store
        .add_commitment_even_if_closed("surveyor", &format!("ticket:{id}:parked"), "k", CAP)
        .unwrap();
    store.close_ticket(id).unwrap();

    for commitment in fired.into_iter().chain([kept.id]) {
        assert_eq!(state(&store, commitment), CommitmentState::Fired);
    }
    for commitment in met {
        assert_eq!(state(&store, commitment), CommitmentState::Met);
    }
    let posts = due(&store, "surveyor");
    assert_eq!(posts.len(), 4);
    for post in &posts {
        assert!(post.body.contains("ticket closed before "), "{}", post.body);
    }
    let listed = store.unlisted_met("surveyor").unwrap();
    assert_eq!(listed.iter().map(|c| c.id).collect::<Vec<_>>(), met);
    assert_eq!(
        crate::store::render::met_line(&listed[0]),
        format!(
            "- {} (met, closed by yardd) ticket closed before ticket:{id}:parked: x\n",
            listed[0].name()
        )
    );
}

#[test]
fn finishing_a_ticket_fires_closed_on_its_event_and_the_rest_by_the_close_rule() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let parked_one = store
        .add_commitment("surveyor", &format!("ticket:{id}:parked"), "p", CAP)
        .unwrap();
    let merged = store
        .add_commitment("surveyor", &format!("ticket:{id}:merged"), "m", CAP)
        .unwrap();
    let closed = store
        .add_commitment("surveyor", &format!("ticket:{id}:closed"), "c", CAP)
        .unwrap();
    let lease = Duration::from_secs(60);
    store.claim(id, "lane", lease).unwrap();
    let held = Held {
        ticket: id,
        holder: "lane",
        lease,
    };
    store
        .finish_ticket(held, None, |_| {
            Ok(("after_merge.done".to_string(), json!({"unblocked": []})))
        })
        .unwrap();
    let posts = due(&store, "surveyor");
    assert_eq!(posts.len(), 2);
    assert_eq!(state(&store, parked_one.id), CommitmentState::Met);
    assert!(below(&posts[0]).starts_with(&merged.name()));
    assert!(below(&posts[0]).ends_with("ticket closed before ticket:t-1:merged"));
    assert!(below(&posts[1]).starts_with(&closed.name()));
    assert!(below(&posts[1]).ends_with("event: after_merge.done"));

    // A finish whose event is another leaves no `closed` commitment open.
    let two = ticket(&store, "two", &[]).id;
    store
        .add_commitment("flywheel", &format!("ticket:{two}:closed"), "c", CAP)
        .unwrap();
    store.claim(two, "lane", lease).unwrap();
    let held = Held {
        ticket: two,
        holder: "lane",
        lease,
    };
    store
        .finish_ticket(held, None, |_| Ok(("other.done".to_string(), json!({}))))
        .unwrap();
    let posts = due(&store, "flywheel");
    assert_eq!(posts.len(), 1);
    assert!(below(&posts[0]).ends_with(&format!("ticket closed before ticket:{two}:closed")));
}

/// t-1188: a question withdrawn with its ticket's close fires the asking
/// role's `topic:<id>:closed` commitment (its `due` post is written) but
/// starts no activation for the role; another resolution of a thread
/// with such a commitment does.
#[test]
fn a_withdrawn_question_fires_its_topic_commitment_and_starts_no_activation() {
    use crate::store::{Activating, NewPost};

    let (store, _) = store();
    let mut routing = crate::store::testing::team();
    routing.activating.insert(
        "surveyor".to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let id = ticket(&store, "one", &[]).id;
    let ask = || {
        let body = json!({"topic": "yard", "title": "Check it", "context": [],
            "options": [{"key": "A", "label": "Fine", "recommended": false,
            "for": [], "against": []}], "recommendation": "R"});
        store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(id),
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap()
            .id
    };
    let woken = || -> i64 {
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM activations WHERE role = 'surveyor'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let waits = |question: i64| {
        let trigger = format!("topic:{question}:closed");
        store
            .add_commitment("surveyor", &trigger, "hear it", CAP)
            .unwrap()
    };

    let withdrawn = ask();
    waits(withdrawn);
    store
        .withdraw_questions(id, "Withdrawn: t-1 closed")
        .unwrap();
    assert!(!store.topic(withdrawn).unwrap().open);
    assert_eq!(due(&store, "surveyor").len(), 1, "the commitment fired");
    assert_eq!(woken(), 0, "a withdrawal starts no activation");

    let own = ask();
    waits(own);
    store.withdraw_question(own, "surveyor", "Moot").unwrap();
    assert_eq!(due(&store, "surveyor").len(), 2);
    assert_eq!(woken(), 0, "the role's own withdrawal starts none either");

    let dismissed = ask();
    waits(dismissed);
    store.dismiss_waiting(&[dismissed]).unwrap();
    assert!(!store.topic(dismissed).unwrap().open);
    assert_eq!(due(&store, "surveyor").len(), 3, "the commitment fired");
    assert_eq!(woken(), 0, "the owner's dismiss starts none either");

    // The same commitment on a thread yardd resolves otherwise wakes it.
    let resolved = ask();
    waits(resolved);
    store.resolve_topic(resolved, "yardd", None).unwrap();
    assert_eq!(woken(), 1);
}

/// t-1188: a close withdraws only questions that are thread roots on its
/// ticket. A question stored as a reply inside another ticket's thread
/// (an older shape) leaves that thread alone, and an answered root is not
/// withdrawn because another question in its thread waits.
#[test]
fn a_withdrawal_settles_only_a_root_question_of_its_ticket() {
    use crate::store::{NewPost, Post};

    let (store, _) = store();
    let one = ticket(&store, "one", &[]).id;
    let two = ticket(&store, "two", &[]).id;
    let ask = |on: TicketId| {
        store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(on),
                reply_to: None,
                body: "Keep it?".to_string(),
            })
            .unwrap()
    };
    // An older stored shape: a question to the owner posted as a reply.
    let reply_question = |root: &Post, on: TicketId| {
        store
            .insert_post(Post {
                id: 0,
                at: store.now(),
                sender: "surveyor".to_string(),
                addressee: "owner".to_string(),
                kind: PostKind::Question,
                ticket: Some(on),
                reply_to: Some(root.id),
                body: "And this?".to_string(),
                topic: Some(root.id),
                tags: Vec::new(),
                fyi: Vec::new(),
                decision: None,
                detail: None,
                card: None,
                card_text: None,
                card_answer: None,
                turn: false,
                revision: 1,
                edited: false,
            })
            .unwrap()
    };
    let other = ask(two);
    reply_question(&other, one);
    let own = ask(one);

    let withdrawn = store
        .withdraw_questions(one, "Withdrawn: t-1 closed")
        .unwrap();

    assert_eq!(withdrawn, vec![own.id]);
    assert!(
        store.topic(other.id).unwrap().open,
        "t-2's thread was settled"
    );

    // An answered root with a second question waiting inside it stays.
    let answered = ask(one);
    store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Answer,
            ticket: Some(one),
            reply_to: Some(answered.id),
            body: "Yes".to_string(),
        })
        .unwrap();
    reply_question(&answered, one);
    assert!(
        store
            .withdraw_questions(one, "Withdrawn: t-1 closed")
            .unwrap()
            .is_empty()
    );
    let events = store.topic(answered.id).unwrap().replies;
    assert!(events.iter().all(|post| post.kind != PostKind::Event));

    // A waiting root on t-1 whose thread also holds a waiting question
    // on t-2, or on no ticket, is left whole: one event would settle both.
    let shared = ask(one);
    let inner = reply_question(&shared, two);
    let bare = ask(one);
    let untied = reply_question(&bare, one);
    store
        .conn
        .execute("UPDATE posts SET ticket = NULL WHERE id = ?1", [untied.id])
        .unwrap();
    assert!(
        store
            .withdraw_questions(one, "Withdrawn: t-1 closed")
            .unwrap()
            .is_empty()
    );
    for (root, question) in [(&shared, &inner), (&bare, &untied)] {
        let topic = store.topic(root.id).unwrap();
        assert!(topic.open, "the thread was settled");
        assert!(!topic.resolved);
        assert!(!topic.is_answered(question));
        assert!(topic.needs("owner").is_some(), "it left Needs you");
    }
}

#[test]
fn a_refused_add_writes_nothing() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let closed = ticket(&store, "two", &[]).id;
    store.close_ticket(closed).unwrap();
    let trigger = format!("ticket:{id}:merged");
    for _ in 0..2 {
        store.add_commitment("surveyor", &trigger, "x", 2).unwrap();
    }
    let refusals = [
        store.add_commitment("surveyor", &trigger, "x", 2),
        store.add_commitment("surveyor", &format!("ticket:{closed}:merged"), "x", CAP),
        store.add_commitment("surveyor", "ticket:t-99:merged", "x", CAP),
        store.add_commitment("surveyor", "post:nonsense", "x", CAP),
        store.add_commitment("surveyor", &trigger, &"x".repeat(401), CAP),
        store.add_commitment("surveyor", &trigger, " ", CAP),
        store.add_commitment("all", &trigger, "x", CAP),
    ];
    assert!(matches!(
        &refusals[0],
        Err(StoreError::CommitmentCap { cap: 2, .. })
    ));
    assert!(matches!(&refusals[1], Err(StoreError::Closed(t)) if *t == closed));
    assert!(matches!(&refusals[2], Err(StoreError::NoTicket(_))));
    assert!(matches!(
        &refusals[4],
        Err(StoreError::CommitmentTextTooLong(401))
    ));
    assert!(refusals.iter().all(Result::is_err));
    assert_eq!(count(&store), 2);
    // 400 bytes is allowed, counted in bytes: 200 two-byte characters.
    store
        .add_commitment("flywheel", &trigger, &"é".repeat(200), CAP)
        .unwrap();
    assert!(
        store
            .add_commitment("flywheel", &trigger, &"é".repeat(201), CAP)
            .is_err()
    );
    assert_eq!(count(&store), 3);
}

#[test]
fn done_and_drop_need_an_open_or_fired_commitment() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let add = |text| {
        store
            .add_commitment("surveyor", &format!("ticket:{id}:merged"), text, CAP)
            .unwrap()
    };
    let open = add("a");
    let done = store
        .close_commitment(open.id, CommitmentState::Done, None)
        .unwrap();
    assert_eq!(done.state, CommitmentState::Done);
    assert_eq!(done.closed_by.as_deref(), Some("surveyor"));
    assert!(matches!(
        store.close_commitment(open.id, CommitmentState::Dropped, Some("why")),
        Err(StoreError::CommitmentNotLive { .. })
    ));

    let fired = add("b");
    store
        .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    assert!(matches!(
        store.close_commitment(fired.id, CommitmentState::Dropped, None),
        Err(StoreError::BlankCommitmentText)
    ));
    let dropped = store
        .close_commitment(fired.id, CommitmentState::Dropped, Some("moot"))
        .unwrap();
    assert_eq!(dropped.state, CommitmentState::Dropped);
    assert_eq!(dropped.closed_text.as_deref(), Some("moot"));
    assert!(matches!(
        store.close_commitment(fired.id, CommitmentState::Done, None),
        Err(StoreError::CommitmentNotLive { .. })
    ));
    assert!(matches!(
        store.close_commitment(99, CommitmentState::Done, None),
        Err(StoreError::NoCommitment(99))
    ));
}

#[test]
fn ages_read_as_the_console_prints_them() {
    let minute = 60_000;
    assert_eq!(age_words(0), "1 minute");
    assert_eq!(age_words(59 * minute), "59 minutes");
    assert_eq!(age_words(2 * 60 * minute), "2 hours");
    assert_eq!(age_words(3 * 24 * 60 * minute), "3 days");
}

#[test]
fn a_post_of_kind_due_is_only_yardds() {
    let (store, _) = store();
    let error = store
        .new_post(&crate::store::NewPost {
            sender: "surveyor".into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Due,
            ticket: None,
            reply_to: None,
            body: "x".into(),
        })
        .unwrap_err();
    assert!(matches!(error, StoreError::DueByPost));
}
#[test]
fn post_topic_and_time_triggers_parse_to_their_forms() {
    let t4 = Some(TicketId(4));
    for (written, parsed) in [
        ("post:post", Trigger::Post(PostKind::Post, None)),
        ("post:question:t-4", Trigger::Post(PostKind::Question, t4)),
        ("post:alert:4", Trigger::Post(PostKind::Alert, t4)),
        ("topic:7:closed", Trigger::TopicClosed(7)),
        ("at:1970-01-01T00:01Z", Trigger::At(Timestamp(60_000))),
        (
            "at:2024-02-29T23:59Z",
            Trigger::At(Timestamp(1_709_251_140_000)),
        ),
    ] {
        assert_eq!(Trigger::parse(written).unwrap(), parsed, "{written}");
    }
    for at in [0, 60_000, 1_709_251_140_000, 4_102_444_740_000] {
        let text = format_at(Timestamp(at));
        assert_eq!(parse_at(&text), Some(Timestamp(at)), "{text}");
    }
    assert_eq!(format_at(Timestamp(1_709_251_140_000)), "2024-02-29T23:59Z");
}

#[test]
fn in_is_stored_as_at_rounded_up_to_the_minute() {
    let now = Timestamp(1_709_251_140_000 + 1_500);
    for (written, stored) in [
        ("in:1m", "at:2024-03-01T00:01Z"),
        ("in:2h", "at:2024-03-01T02:00Z"),
        ("in:1d", "at:2024-03-02T00:00Z"),
        ("note", "note"),
    ] {
        assert_eq!(resolve_in(written, now).unwrap(), stored, "{written}");
    }
    for bad in [
        "in:",
        "in:m",
        "in:0m",
        "in:-1m",
        "in:+1m",
        "in:1",
        "in:1s",
        "in:1 m",
        "in:99999999999999999d",
    ] {
        assert!(
            matches!(resolve_in(bad, now), Err(StoreError::BadTrigger(_))),
            "{bad}"
        );
    }

    let (store, clock) = store();
    clock.advance(Duration::from_millis(59_000));
    let added = store.add_commitment("surveyor", "in:2m", "x", CAP).unwrap();
    assert_eq!(added.trigger, "at:1970-01-01T00:03Z");
    assert_eq!(added.fire_at, Some(Timestamp(180_000)));
    assert_eq!(added.ticket, None);
}

/// `done` on a time trigger waits for its fire; `drop` and `done` on a
/// ticket trigger do not (t-1070).
#[test]
fn done_on_an_unfired_time_trigger_is_refused_until_it_fires() {
    let (store, clock) = store();
    let id = ticket(&store, "one", &[]).id;
    let at = store
        .add_commitment("surveyor", "at:1970-01-01T00:10Z", "remind", CAP)
        .unwrap();
    let refused = store
        .close_commitment(at.id, CommitmentState::Done, None)
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "C-{} is due at {} and has not fired; finish it after it \
             fires, or drop it with --why",
            at.id,
            crate::store::shown_at(Timestamp(600_000))
        )
    );
    assert_eq!(
        store.commitment(at.id).unwrap().state,
        CommitmentState::Open
    );

    let every = store
        .add_repeating_commitment("surveyor", "every:1h", "sweep", CAP, BUDGET)
        .unwrap();
    let refused = store
        .close_commitment(every.id, CommitmentState::Done, None)
        .unwrap_err();
    assert!(
        refused.to_string().contains(&format!(
            "C-{} is due at {} and has not fired; finish it after it \
             fires, or drop it with --why",
            every.id,
            crate::store::shown_at(Timestamp(3_600_000))
        )),
        "{refused}"
    );

    clock.advance(Duration::from_secs(600));
    assert_eq!(store.fire_due().unwrap().len(), 1);
    let done = store
        .close_commitment(at.id, CommitmentState::Done, Some("reminded"))
        .unwrap();
    assert_eq!(done.state, CommitmentState::Done);

    let later = store
        .add_commitment("surveyor", "in:10m", "remind again", CAP)
        .unwrap();
    let dropped = store
        .close_commitment(later.id, CommitmentState::Dropped, Some("moot"))
        .unwrap();
    assert_eq!(dropped.state, CommitmentState::Dropped);

    let on_ticket = store
        .add_commitment("surveyor", &format!("ticket:{id}:merged"), "rebase", CAP)
        .unwrap();
    let early = store
        .close_commitment(on_ticket.id, CommitmentState::Done, None)
        .unwrap();
    assert_eq!(early.state, CommitmentState::Done);
}

#[test]
fn a_post_trigger_fires_once_on_the_next_post_of_its_kind_to_the_role_or_all() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let other = ticket(&store, "two", &[]).id;
    let any = store
        .add_commitment("surveyor", "post:post", "a", CAP)
        .unwrap();
    let on = store
        .add_commitment("surveyor", &format!("post:post:{id}"), "b", CAP)
        .unwrap();
    assert_eq!(on.ticket, Some(id));

    // Not to the role, or of another kind: none fire.
    note(&store, "owner", "flywheel", Some(id));
    store
        .new_post(&crate::store::NewPost {
            sender: "owner".into(),
            addressee: Some("surveyor".into()),
            kind: PostKind::Alert,
            ticket: Some(id),
            reply_to: None,
            body: "x".into(),
        })
        .unwrap();
    assert!(due(&store, "surveyor").is_empty());

    // To all on another ticket: only the one with no ticket, and its due
    // post is about the ticket of the post that fired it.
    let first = note(&store, "owner", "all", Some(other));
    let posts = due(&store, "surveyor");
    assert_eq!(posts.len(), 1);
    assert_eq!(
        below(&posts[0]),
        format!("C-{}: a\ntrigger: post:post\npost: {}", any.id, first.id)
    );
    assert_eq!(posts[0].ticket, Some(other));
    assert_eq!(posts[0].at, first.at);
    let fired = store.commitment(any.id).unwrap();
    assert_eq!(fired.state, CommitmentState::Fired);
    assert_eq!(fired.fired_post, Some(posts[0].id));

    // To the role on its ticket: the other fires, and nothing twice.
    let second = note(&store, "owner", "surveyor", Some(id));
    note(&store, "owner", "surveyor", Some(id));
    let posts = due(&store, "surveyor");
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[1].ticket, Some(id));
    assert!(posts[1].body.ends_with(&format!("post: {}", second.id)));
}

#[test]
fn a_post_trigger_on_a_ticket_follows_the_close_rule() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    store
        .add_commitment("surveyor", &format!("post:post:{id}"), "x", CAP)
        .unwrap();
    store.close_ticket(id).unwrap();
    assert!(due(&store, "surveyor").is_empty());
    let met = store.unlisted_met("surveyor").unwrap();
    assert_eq!(
        met[0].trigger,
        format!("post:post:{id}"),
        "a post trigger about a closed ticket is met"
    );
    assert!(matches!(
        store.add_commitment("surveyor", &format!("post:post:{id}"), "x", CAP),
        Err(StoreError::Closed(t)) if t == id
    ));
}

#[test]
fn a_topic_trigger_fires_once_on_the_close_or_answer_of_its_topic() {
    let (store, _) = store();
    let root = note(&store, "flywheel", "owner", None);
    let reply = store
        .new_post(&crate::store::NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root.id),
            body: "ok".into(),
        })
        .unwrap();
    let other = note(&store, "flywheel", "owner", None);
    // Named by a reply in it, the trigger names the root.
    let added = store
        .add_commitment("surveyor", &format!("topic:{}:closed", reply.id), "x", CAP)
        .unwrap();
    assert_eq!(added.trigger, format!("topic:{}:closed", root.id));
    store.resolve_topic(other.id, "yardd", None).unwrap();
    assert!(due(&store, "surveyor").is_empty());

    let closed = store
        .resolve_topic(reply.id, "yardd", Some("done"))
        .unwrap();
    let posts = due(&store, "surveyor");
    assert_eq!(posts.len(), 1);
    assert_eq!(
        below(&posts[0]),
        format!(
            "C-{}: x\ntrigger: topic:{}:closed\npost: {}",
            added.id, root.id, closed.id
        )
    );

    // An answer closes a question's topic, so it fires too.
    let question = store
        .new_post(&crate::store::NewPost {
            kind: PostKind::Question,
            ..crate::store::NewPost {
                sender: "flywheel".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "?".into(),
            }
        })
        .unwrap();
    store
        .add_commitment(
            "surveyor",
            &format!("topic:{}:closed", question.id),
            "y",
            CAP,
        )
        .unwrap();
    store
        .new_post(&crate::store::NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A".into(),
        })
        .unwrap();
    assert_eq!(due(&store, "surveyor").len(), 2);
}

#[test]
fn a_topic_trigger_is_refused_on_a_topic_the_owner_started() {
    let (store, _) = store();
    let root = note(&store, "owner", "flywheel", None);
    let refused = store.add_commitment("flywheel", &format!("topic:{}:closed", root.id), "x", CAP);
    assert!(
        matches!(&refused, Err(StoreError::Board(why)) if why.contains("owner started")),
        "{refused:?}"
    );
}

#[test]
fn an_answer_to_a_question_inside_a_topic_fires_no_topic_trigger() {
    let (store, _) = store();
    let root = note(&store, "flywheel", "surveyor", None);
    store
        .add_commitment("switchyard", &format!("topic:{}:closed", root.id), "x", CAP)
        .unwrap();
    let body = r#"{"topic":"t","keep_list":false,"title":"?","context":[],"options":[],"recommendation":"r"}"#;
    // A question inside a thread, as one written before t-695 stands.
    let question = store
        .insert_old_post(&crate::store::NewPost {
            sender: "flywheel".into(),
            addressee: Some("surveyor".into()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: Some(root.id),
            body: body.into(),
        })
        .unwrap();
    store
        .new_post(&crate::store::NewPost {
            sender: "surveyor".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A".into(),
        })
        .unwrap();
    assert!(store.topic(root.id).unwrap().open);
    assert!(due(&store, "switchyard").is_empty());
}

#[test]
fn a_topic_trigger_on_a_closed_topic_or_a_post_in_none_is_refused() {
    let (store, _) = store();
    let root = note(&store, "owner", "flywheel", None);
    let alert = store
        .new_post(&crate::store::NewPost {
            sender: "owner".into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "x".into(),
        })
        .unwrap();
    store.resolve_topic(root.id, "yardd", None).unwrap();
    let refusals = [
        store.add_commitment("surveyor", &format!("topic:{}:closed", root.id), "x", CAP),
        store.add_commitment("surveyor", &format!("topic:{}:closed", alert.id), "x", CAP),
        store.add_commitment("surveyor", "topic:99:closed", "x", CAP),
    ];
    assert!(matches!(&refusals[0], Err(StoreError::Settled(id)) if *id == root.id));
    assert!(matches!(&refusals[1], Err(StoreError::NotInTopic(_))));
    assert!(matches!(&refusals[2], Err(StoreError::NoPost(99))));
    assert_eq!(count(&store), 0);
}

#[test]
fn a_time_trigger_fires_once_when_its_time_has_come() {
    let (store, clock) = store();
    // The fake clock starts at 1s past the epoch.
    let later = store
        .add_commitment("surveyor", "at:1970-01-01T00:10Z", "b", CAP)
        .unwrap();
    let sooner = store.add_commitment("surveyor", "in:5m", "a", CAP).unwrap();
    assert_eq!(sooner.trigger, "at:1970-01-01T00:06Z");
    assert!(store.fire_due().unwrap().is_empty());

    clock.advance(Duration::from_secs(358));
    assert!(store.fire_due().unwrap().is_empty());
    clock.advance(Duration::from_secs(1));
    let fired = store.fire_due().unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(
        below(&fired[0]),
        format!(
            "C-{}: a\ntrigger: at:{due}\ntime: {due}",
            sooner.id,
            due = crate::store::shown_at(Timestamp(360_000))
        )
    );
    assert!(store.fire_due().unwrap().is_empty());

    clock.advance(Duration::from_secs(3600));
    assert_eq!(store.fire_due().unwrap().len(), 1);
    assert!(store.fire_due().unwrap().is_empty());
    assert_eq!(due(&store, "surveyor").len(), 2);
    assert_eq!(
        store.commitment(later.id).unwrap().state,
        CommitmentState::Fired
    );
}

#[test]
fn a_time_not_after_now_is_refused_and_names_it() {
    let (store, clock) = store();
    clock.advance(Duration::from_secs(119));
    for past in ["at:1970-01-01T00:00Z", "at:1970-01-01T00:02Z"] {
        let error = store
            .add_commitment("surveyor", past, "x", CAP)
            .unwrap_err();
        let shown = crate::store::shown_trigger(past);
        assert!(
            matches!(&error, StoreError::PastTime(t) if *t == shown),
            "{past}"
        );
        assert!(error.to_string().contains(&shown));
    }
    assert!(
        store
            .add_commitment("surveyor", "at:1970-01-01T00:03Z", "x", CAP)
            .is_ok()
    );
    assert_eq!(count(&store), 1);
}
#[test]
fn a_post_to_all_fires_the_senders_own_post_trigger() {
    let (store, _) = store();
    let added = store
        .add_commitment("surveyor", "post:post", "x", CAP)
        .unwrap();
    let own = note(&store, "surveyor", "all", None);
    let posts = due(&store, "surveyor");
    assert_eq!(posts.len(), 1);
    assert!(posts[0].body.ends_with(&format!("post: {}", own.id)));
    assert_eq!(
        store.commitment(added.id).unwrap().state,
        CommitmentState::Fired
    );
}

#[test]
fn printed_reminder_time_can_be_added() {
    let (store, _) = store();
    let printed = crate::store::local_time::shown_trigger("at:2099-01-06T09:00Z");
    let added = store
        .add_commitment("surveyor", &printed, "remind", CAP)
        .unwrap();
    assert_eq!(added.trigger, "at:2099-01-06T09:00Z");
}

#[test]
fn printed_reminder_time_in_a_zone_the_owner_is_not_in_is_refused() {
    let (store, _) = store();
    // The test zone is UTC: a PST reading does not fit it, so it is refused
    // and the error names the accepted forms.
    let error = store
        .add_commitment("surveyor", "at:2099-01-06 9:00 am PST", "remind", CAP)
        .unwrap_err();
    assert!(matches!(error, StoreError::BadTrigger(_)), "{error}");
    assert!(error.to_string().contains("at:"), "{error}");
}

/// Set in the child process that runs the test below with the owner's zone
/// as its `TZ`: a zone is per process, so the test cannot change it itself.
const ZONE_CHILD: &str = "YARD_T3268_ZONE_CHILD";

/// In a zone that is not UTC, a printed PST time and the machine form of the
/// same wall clock name one instant: 9:00 am PST is 17:00 UTC on 2027-01-06
/// (t-3268). A parser that read the wall clock as UTC would store 09:00Z.
#[test]
fn printed_and_local_reminder_times_agree_in_a_zone_that_is_not_utc() {
    // hermetic: the test itself sets it for this child.
    if std::env::var_os(ZONE_CHILD).is_none() {
        let out = crate::store::testing::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::commitments::tests::operations::printed_and_local_reminder_times_agree_in_a_zone_that_is_not_utc",
            ])
            .env("TZ", "America/Los_Angeles")
            .env(ZONE_CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let (store, _) = store();
    let local = store
        .add_commitment("surveyor", "at:2027-01-06T09:00", "remind", CAP)
        .unwrap();
    let printed = store
        .add_commitment("surveyor", "at:2027-01-06 9:00 am PST", "remind", CAP)
        .unwrap();
    assert_eq!(local.trigger, "at:2027-01-06T17:00Z");
    assert_eq!(printed.trigger, local.trigger);
}

#[test]
fn post_due_is_refused_and_a_due_post_fires_no_commitment() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    for refused in [
        store.add_commitment("surveyor", "post:due", "a", CAP),
        store.add_commitment("surveyor", &format!("post:due:{id}"), "a", CAP),
        store.add_repeating_commitment("surveyor", "post:due", "a", CAP, BUDGET),
    ] {
        let error = refused.unwrap_err();
        assert!(error.to_string().contains("post:due is refused"), "{error}");
    }
    // One written before the refusal stays open through a fire.
    store
        .conn
        .execute(
            "INSERT INTO commitments (role, trigger, text, state, created_at, created_by)
             VALUES ('surveyor', 'post:due', 'old', 'open', 0, 'surveyor')",
            [],
        )
        .unwrap();
    let merged = store
        .add_commitment("surveyor", &format!("ticket:{id}:merged"), "m", CAP)
        .unwrap();
    store
        .append_event(id, "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    let [post] = due(&store, "surveyor").try_into().unwrap();
    assert!(below(&post).starts_with(&merged.name()));
    // A due promise is a turn message, in no console read (D-1512-1).
    assert!(post.turn);
    let old = store.commitments(Some("surveyor"), &[CommitmentState::Open]);
    assert_eq!(old.unwrap().len(), 1);
}
