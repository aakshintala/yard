//! The owner's Direct notes to a role through the engine: each its own
//! thread and session (roles.md section 10; t-1928), and what an old `dm`
//! session is told. `flywheel`, and `surveyor` to tag.

use super::*;

const OTHER: &str = "surveyor";

/// A harness where `flywheel` and `surveyor` both activate.
fn direct() -> Harness {
    harness(&format!(
        "\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n"
    ))
}

fn note(
    h: &Harness,
    ticket: Option<TicketId>,
    tags: &[String],
    work: Option<&str>,
) -> crate::store::Post {
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket,
        reply_to: None,
        body: "a note".to_string(),
    };
    h.store.new_post_placed(&new, tags, work, None).unwrap()
}

/// The owner's reply with no `to` in the thread of root `root`.
fn reply(h: &Harness, root: i64, tags: &[String], body: &str) -> crate::store::Post {
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: body.to_string(),
    };
    h.store.new_post_placed(&new, tags, None, None).unwrap()
}

/// t-1928, rules 1 and 2: each note is its own thread with its own
/// session, neither waits for the other, and a reply in one resumes its own.
#[test]
fn two_owner_notes_are_two_threads_whose_sessions_do_not_wait_for_each_other() {
    let h = direct();
    h.jobs.resumable();
    h.jobs.hold(true);
    let one = note(&h, None, &[], None);
    let two = note(&h, None, &[], None);
    for post in [&one, &two] {
        assert_eq!((post.topic, post.addressee.as_str()), (None, ROLE));
    }
    let [first, second] = h.tick().try_into().unwrap();
    let key = |id: i64| {
        let row = h.row(id);
        assert_eq!(row.state, ActivationState::Running);
        assert!(row.uncapped, "the owner's note is uncapped");
        let session = h.store.role_session(row.session_id.unwrap()).unwrap();
        (session.kind, session.id)
    };
    let (a, b) = (key(first), key(second));
    // As in a channel, a thread's first run is on its root post, and the
    // runs on its replies take that session up.
    assert_eq!((a.0.as_str(), b.0.as_str()), ("post", "post"));
    assert_ne!(a.1, b.1);

    h.post(ROLE, "", PostKind::Post, Some(one.id));
    h.post(ROLE, "", PostKind::Post, Some(two.id));
    h.jobs.hold(false);
    h.tick();
    h.clock.advance(Duration::from_secs(3600));
    h.post("owner", "", PostKind::Post, Some(one.id));
    h.jobs.hold(true);
    let [third] = h.tick().try_into().unwrap();
    assert_eq!(h.row(third).subject, format!("topic:{}", one.id));
    assert_eq!(h.row(third).session_id, Some(a.1));
}

/// t-1928, rule 7: placing a Direct thread in a channel is a plain
/// placement, and the next run on it takes up the same session.
#[test]
fn a_direct_thread_placed_in_a_channel_keeps_its_session() {
    let h = direct();
    h.jobs.resumable();
    h.jobs.hold(true);
    let post = note(&h, None, &[], None);
    let [first] = h.tick().try_into().unwrap();
    let session = |id: i64| {
        let id = h.row(id).session_id.unwrap();
        let session = h.store.role_session(id).unwrap();
        (session.id, session.key)
    };
    let before = session(first);
    h.post(ROLE, "", PostKind::Post, Some(post.id));
    h.jobs.hold(false);
    h.tick();
    h.store
        .open_work(&crate::store::NewWork {
            slug: "fuel".to_string(),
            name: "Fuel".to_string(),
            scope: "Fuel".to_string(),
            keeper: None,
            by: "owner".to_string(),
        })
        .unwrap();
    h.store.place_topic(post.id, Some("fuel"), "owner").unwrap();
    assert_eq!(h.store.split_direct_role(post.id).unwrap(), None);

    h.clock.advance(Duration::from_secs(3600));
    h.post("owner", "", PostKind::Post, Some(post.id));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.row(next).subject, format!("topic:{}", post.id));
    assert_eq!(session(next), before);
}

#[test]
fn a_note_with_a_ticket_goes_to_the_tickets_session() {
    let h = direct();
    let t1 = ticket(&h.store, "one", &[]).id;
    let post = note(&h, Some(t1), &[], None);
    assert_eq!((post.kind, post.topic), (PostKind::Post, None));
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("post:{}", post.id));
    h.jobs.hold(true);
    h.tick();
    let session = h
        .store
        .role_session(h.row(row.id).session_id.unwrap())
        .unwrap();
    assert!(session.key.starts_with("ticket:"), "{}", session.key);
    assert_ne!(session.kind, "dm");
}

#[test]
fn restore_of_a_dm_session_ends_asking_for_open_matters_to_be_split_into_topics() {
    let h = direct();
    h.jobs.hold(true);
    let post = note(&h, None, &[], None);
    let [id] = h.tick().try_into().unwrap();
    assert!(
        !h.restore(id, "m1")
            .contains(crate::store::STANDING_RESTORE_LINE)
    );
    // A session as an older yard opened it for the conversation.
    h.store.make_dm_session(h.row(id).session_id.unwrap());
    let restored = h.restore(id, "m2");
    assert!(
        restored.ends_with(&format!("{}\n", crate::store::STANDING_RESTORE_LINE)),
        "{restored}"
    );
    assert_eq!(post.topic, None);
}

#[test]
fn a_note_to_a_removed_role_is_refused() {
    let mut h = direct();
    h.store
        .record_role_removed(ROLE, "owner", &[], &[])
        .unwrap();
    let mut routing = h.config.park_routing();
    routing.roles.retain(|name| name != ROLE);
    h.store.set_routing(routing).unwrap();
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "a note".to_string(),
    };
    let refused = h
        .store
        .new_post_placed(&new, &[], None, None)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("was removed as a role"), "{refused}");
}

#[test]
fn an_owner_note_after_a_third_member_joined_still_owes_the_role() {
    let h = direct();
    h.jobs.resumable();
    let root = note(&h, None, &[], None).id;
    let tag = NewPost {
        sender: ROLE.to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "bring in surveyor".to_string(),
    };
    h.store
        .new_post_placed(&tag, &[OTHER.to_string()], None, None)
        .unwrap();
    assert_eq!(h.store.subscribers(root).unwrap().len(), 3);
    let later = reply(&h, root, &[], "a note");
    assert_eq!((later.topic, later.addressee.as_str()), (Some(root), ROLE));
    assert!(h.store.topic(root).unwrap().unread_by(ROLE));
}

#[test]
fn a_notice_nobody_can_reply_to_settles_on_the_roles_clean_exit() {
    let h = harness("");
    let notice = h
        .store
        .yardd_notice(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "repairs: a, b".to_string(),
        })
        .unwrap();
    let [run] = h.tick().try_into().unwrap();
    assert_eq!(h.row(run).subject, format!("post:{}", notice.id));
    // The role does the work and exits cleanly, with no reply possible.
    assert!(h.tick().is_empty(), "no retry");
    assert_eq!(h.row(run).end_reason, Some(EndReason::Settled));
    assert!(h.alerts().is_empty(), "no activation-failed alert");
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn an_owner_reply_with_no_to_in_a_direct_thread_is_stored_to_its_role() {
    let h = direct();
    let root = note(&h, None, &[], None).id;
    let reply = reply(&h, root, &[], "a reply");
    assert_eq!(reply.topic, Some(root));
    assert_eq!(reply.addressee, ROLE);
}

#[test]
fn a_role_tagged_into_a_direct_thread_is_subscribed_and_woken() {
    let h = direct();
    let root = note(&h, None, &[], None).id;
    let post = reply(&h, root, &[OTHER.to_string()], "surveyor, see this");
    assert!(
        h.store
            .subscribers(post.topic.unwrap())
            .unwrap()
            .contains(&OTHER.to_string())
    );
    assert!(h.rows().iter().any(|row| row.role == OTHER));
}
