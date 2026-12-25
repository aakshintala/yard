//! The owner's Direct notes to a role through the engine: each its own
//! thread and session (roles.md section 10; t-1928), and what still holds
//! for an old standing topic. `flywheel`, and `surveyor` to tag.

use super::*;

const OTHER: &str = "surveyor";

/// A harness where `flywheel` and `surveyor` both activate, and
/// `flywheel` has its standing topic, whose root is returned.
fn standing() -> (Harness, i64) {
    let h = harness(&format!(
        "\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n"
    ));
    let opened = h
        .store
        .open_standing_topics(&h.config.role_names())
        .unwrap();
    let root = h.store.standing_topic(ROLE).unwrap().unwrap();
    assert!(opened.contains(&root), "{opened:?}");
    (h, root)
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

/// The owner's note in `flywheel`'s old standing topic, as before t-1928.
fn old_note(h: &Harness, root: i64) -> crate::store::Post {
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "a note".to_string(),
    };
    h.store.new_post_placed(&new, &[], None, None).unwrap()
}

#[test]
fn the_standing_topic_starts_nothing_and_a_second_is_refused_and_it_never_closes() {
    let (h, root) = standing();
    assert!(h.rows().is_empty(), "opening it starts no activation");
    let topic = h.store.topic(root).unwrap();
    assert!(topic.open);
    // Opening again opens nothing; opening a second by hand is refused.
    assert!(
        h.store
            .open_standing_topics(&h.config.role_names())
            .unwrap()
            .is_empty()
    );
    let refused = h.store.open_standing_topic(ROLE).unwrap_err().to_string();
    assert!(
        refused.contains("standing topic with the owner already"),
        "{refused}"
    );
    for by in ["owner", ROLE] {
        let refused = h
            .store
            .resolve_topic(root, by, None)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("a thread never closes"), "{by}: {refused}");
    }
    assert!(h.store.topic(root).unwrap().open);
}

/// t-1928, rules 1 and 2: each note is its own thread with its own
/// session, neither waits for the other, and a reply in one resumes its own.
#[test]
fn two_owner_notes_are_two_threads_whose_sessions_do_not_wait_for_each_other() {
    let (h, root) = standing();
    h.jobs.resumable();
    h.jobs.hold(true);
    let one = note(&h, None, &[], None);
    let two = note(&h, None, &[], None);
    for post in [&one, &two] {
        assert_eq!((post.topic, post.addressee.as_str()), (None, ROLE));
    }
    assert_eq!(h.store.topic(root).unwrap().replies.len(), 0);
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
    let (h, _) = standing();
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
fn a_note_with_a_ticket_goes_to_the_tickets_session_not_the_standing_topic() {
    let (h, root) = standing();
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
    assert_eq!(h.store.topic(root).unwrap().replies.len(), 0);
}

#[test]
fn a_note_with_a_piece_of_work_starts_its_own_topic() {
    let (h, root) = standing();
    h.store
        .open_work(&crate::store::NewWork {
            slug: "docs".into(),
            name: "The docs".into(),
            scope: "What the docs say".into(),
            keeper: None,
            by: "owner".into(),
        })
        .unwrap();
    let post = note(&h, None, &[], Some("docs"));
    assert_eq!((post.kind, post.topic), (PostKind::Post, None));
    assert_ne!(post.id, root);
    assert_eq!(h.store.topic(root).unwrap().replies.len(), 0);
}

#[test]
fn a_note_to_one_role_with_another_tagged_starts_its_own_topic() {
    let (h, root) = standing();
    let post = note(&h, None, &[OTHER.to_string()], None);
    assert_eq!((post.kind, post.topic), (PostKind::Post, None));
    for role in [ROLE, OTHER] {
        let standing = h.store.standing_topic(role).unwrap().unwrap();
        assert_eq!(h.store.topic(standing).unwrap().replies.len(), 0, "{role}");
    }
    assert_ne!(post.id, root);
}

#[test]
fn a_triage_note_keeps_out_of_the_standing_topic() {
    let (h, _) = standing();
    let post = h.store.outside_standing(|| note(&h, None, &[], None));
    assert_eq!((post.kind, post.topic), (PostKind::Post, None));
}

#[test]
fn restore_of_the_dm_session_ends_asking_for_open_matters_to_be_split_into_topics() {
    let (h, root) = standing();
    old_note(&h, root);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let restored = h.restore(id, "m1");
    assert!(
        restored.ends_with(&format!("{}\n", crate::store::STANDING_RESTORE_LINE)),
        "{restored}"
    );
    assert!(
        restored.contains(&format!("yard read --topic {root}")),
        "{restored}"
    );
    // Another topic's session does not get the line.
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    let t1 = ticket(&h.store, "one", &[]).id;
    let other = note(&h, Some(t1), &[], None);
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.row(next).subject, format!("post:{}", other.id));
    let restored = h.restore(next, "m2");
    assert!(
        !restored.contains(crate::store::STANDING_RESTORE_LINE),
        "{restored}"
    );
}

#[test]
fn a_note_to_a_removed_role_is_refused_though_its_standing_topic_stays() {
    let (mut h, root) = standing();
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
    assert_eq!(h.store.topic(root).unwrap().replies.len(), 0);
}

#[test]
fn an_owner_note_after_a_third_member_joined_still_owes_the_role() {
    let (h, root) = standing();
    // The role tags another role into its standing topic.
    h.jobs.resumable();
    old_note(&h, root);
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
    let later = old_note(&h, root);
    assert_eq!((later.topic, later.addressee.as_str()), (Some(root), ROLE));
    assert!(h.store.topic(root).unwrap().unread_by(ROLE));
}

#[test]
fn the_standing_topic_opens_with_a_post_from_yardd() {
    let (h, root) = standing();
    let post = h.store.topic(root).unwrap().root;
    assert_eq!(
        post.sender, "yardd",
        "the opening post is yardd's, not the owner's"
    );
    assert_eq!(post.addressee, ROLE);
}

#[test]
fn the_standing_topic_is_between_the_owner_and_the_role_though_yardd_opened_it() {
    let (h, root) = standing();
    let topic = h.store.topic(root).unwrap();
    let mut members = topic.subscribers.clone();
    members.sort();
    assert_eq!(members, vec![ROLE.to_string(), "owner".to_string()]);
    // Every reply goes to the thread's subscribers, stored to the other side
    // (t-1147); the owner's line tags the role, not a `yardd` reader: the
    // topic is the owner's and the role's.
    let reply = h.post(ROLE, "", PostKind::Post, Some(root));
    assert_eq!(h.store.post(reply).unwrap().addressee, "owner");
    let note = old_note(&h, root);
    assert_eq!(
        (note.topic, note.addressee.as_str(), &note.tags[..]),
        (Some(root), ROLE, &[ROLE.to_string()][..])
    );
    let answer = h.post("owner", "", PostKind::Post, Some(reply));
    assert_eq!(h.store.post(answer).unwrap().tags, [ROLE]);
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
fn an_owner_reply_with_no_to_in_a_standing_topic_is_stored_to_its_role() {
    let (h, root) = standing();
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "a reply".to_string(),
    };
    let reply = h.store.new_post_placed(&new, &[], None, None).unwrap();
    assert_eq!(reply.topic, Some(root));
    assert_eq!(
        reply.addressee, ROLE,
        "stored as addressed to the topic's role"
    );
}

/// t-1147: a post in a standing topic reaches no other role. `surveyor`
/// wakes on every `post` to it or to all; the owner's reply with no `to`,
/// one whose client named `surveyor`, and the role's own answer are each
/// stored to the other side of the conversation, so `surveyor` never wakes.
#[test]
fn a_post_in_a_standing_topic_wakes_no_other_role_whatever_its_to_says() {
    let (h, root) = standing();
    h.store
        .add_repeating_commitment(OTHER, "post:post", "read posts", 30, Some(1))
        .unwrap();
    let post = |sender: &str, to: Option<&str>, reply_to: i64| {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: to.map(str::to_string),
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(reply_to),
            body: "a line".to_string(),
        };
        h.store.new_post_placed(&new, &[], None, None).unwrap()
    };
    let bare = post("owner", None, root);
    let widened = post("owner", Some(OTHER), bare.id);
    let answer = post(ROLE, None, bare.id);
    assert_eq!(
        [&bare, &widened, &answer].map(|p| p.addressee.as_str()),
        [ROLE, ROLE, "owner"]
    );
    assert!(
        h.rows().iter().all(|row| row.role == ROLE),
        "only the topic's role activates: {:?}",
        h.rows()
    );
    assert!(
        !h.store
            .subscribers(root)
            .unwrap()
            .contains(&OTHER.to_string())
    );
}

/// t-1147: a reply in a standing topic whose `to` is no valid role name is
/// stored to the topic's role, not refused.
#[test]
fn a_reply_in_a_standing_topic_with_an_invalid_to_is_stored_to_its_role() {
    let (h, root) = standing();
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some("No Such Role!".to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "a reply".to_string(),
    };
    let reply = h.store.new_post_placed(&new, &[], None, None).unwrap();
    assert_eq!(reply.addressee, ROLE);
}

/// t-1147: a role tagged into a standing topic is still subscribed and sent
/// the post, though it is stored to the topic's role.
#[test]
fn a_role_tagged_into_a_standing_topic_is_still_subscribed() {
    let (h, root) = standing();
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "surveyor, see this".to_string(),
    };
    let post = h
        .store
        .new_post_placed(&new, &[OTHER.to_string()], None, None)
        .unwrap();
    assert_eq!(post.addressee, ROLE);
    assert!(
        h.store
            .subscribers(root)
            .unwrap()
            .contains(&OTHER.to_string())
    );
    assert!(h.rows().iter().any(|row| row.role == OTHER));
}
