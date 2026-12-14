//! Each role's standing topic with the owner (roles.md section 10; ticket
//! R17), through the engine: `flywheel`, and `surveyor` to tag.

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
    let [root] = h
        .store
        .open_standing_topics(&h.config.role_names())
        .unwrap()[..1]
        .try_into()
        .unwrap();
    assert_eq!(h.store.standing_topic(ROLE).unwrap(), Some(root));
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
        kind: PostKind::Note,
        ticket,
        reply_to: None,
        body: "a note".to_string(),
    };
    h.store
        .new_post_placed(&new, tags, &[], work, None)
        .unwrap()
}

#[test]
fn the_standing_topic_starts_nothing_and_a_second_is_refused_and_it_never_closes() {
    let (h, root) = standing();
    assert!(h.rows().is_empty(), "opening it starts no activation");
    let topic = h.store.topic(root).unwrap();
    assert!(topic.open);
    assert_eq!(topic.owes, None);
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
    for by in ["owner", ROLE, "yardd"] {
        let refused = h.store.close_topic(root, by, None).unwrap_err().to_string();
        assert!(refused.contains("never closed"), "{by}: {refused}");
    }
    h.clock.advance(Duration::from_secs(40 * 24 * 3600));
    assert!(h.store.idle_close(30).unwrap().is_empty());
    assert!(h.store.topic(root).unwrap().open);
}

#[test]
fn two_owner_notes_an_hour_apart_are_two_activations_of_one_dm_session() {
    let (h, root) = standing();
    h.jobs.resumable();
    let first_note = note(&h, None, &[], None);
    assert_eq!(
        (
            first_note.kind,
            first_note.topic,
            first_note.addressee.as_str()
        ),
        (PostKind::Reply, Some(root), ROLE)
    );
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).subject, format!("topic:{root}"));
    assert!(
        h.row(first).uncapped,
        "the owner's note is uncapped as before"
    );
    h.post(ROLE, "", PostKind::Reply, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(3600));
    let second_note = note(&h, None, &[], None);
    assert_eq!(second_note.topic, Some(root));
    h.jobs.hold(true);
    let [second] = h.tick().try_into().unwrap();
    let (a, b) = (h.row(first), h.row(second));
    assert!(a.session_id.is_some());
    assert_eq!(a.session_id, b.session_id);
    assert_eq!((b.resumes, b.resumed), (Some(first), true));
    let session = h.store.role_session(b.session_id.unwrap()).unwrap();
    assert_eq!(
        (session.kind.as_str(), session.key),
        ("dm", format!("dm:{ROLE}"))
    );
}

#[test]
fn a_note_with_a_ticket_goes_to_the_tickets_session_not_the_standing_topic() {
    let (h, root) = standing();
    let t1 = ticket(&h.store, "one", &[]).id;
    let post = note(&h, Some(t1), &[], None);
    assert_eq!((post.kind, post.topic), (PostKind::Note, None));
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
    assert_eq!((post.kind, post.topic), (PostKind::Note, None));
    assert_ne!(post.id, root);
    assert_eq!(h.store.topic(root).unwrap().replies.len(), 0);
}

#[test]
fn a_note_to_one_role_with_another_tagged_starts_its_own_topic() {
    let (h, root) = standing();
    let post = note(&h, None, &[OTHER.to_string()], None);
    assert_eq!((post.kind, post.topic), (PostKind::Note, None));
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
    assert_eq!((post.kind, post.topic), (PostKind::Note, None));
}

#[test]
fn restore_of_the_dm_session_ends_asking_for_open_matters_to_be_split_into_topics() {
    let (h, root) = standing();
    note(&h, None, &[], None);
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
    h.post(ROLE, "", PostKind::Reply, Some(root));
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
        kind: PostKind::Note,
        ticket: None,
        reply_to: None,
        body: "a note".to_string(),
    };
    let refused = h
        .store
        .new_post_placed(&new, &[], &[], None, None)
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
    note(&h, None, &[], None);
    let tag = NewPost {
        sender: ROLE.to_string(),
        addressee: None,
        kind: PostKind::Reply,
        ticket: None,
        reply_to: Some(root),
        body: "bring in surveyor".to_string(),
    };
    h.store
        .new_post_placed(&tag, &[OTHER.to_string()], &[], None, None)
        .unwrap();
    assert_eq!(h.store.members(root).unwrap().len(), 3);
    let later = note(&h, None, &[], None);
    assert_eq!((later.topic, later.addressee.as_str()), (Some(root), "all"));
    let owes = h.store.topic(root).unwrap().owes.unwrap_or_default();
    assert!(owes.split(',').any(|name| name == ROLE), "owes: {owes}");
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
    let mut members = topic.members.clone();
    members.sort();
    assert_eq!(members, vec![ROLE.to_string(), "owner".to_string()]);
    // The role's reply goes to the owner, not to `yardd`, and the owner's
    // to the role, not to `yardd`'s reader.
    let reply = h.post(ROLE, "", PostKind::Reply, Some(root));
    assert_eq!(h.store.post(reply).unwrap().addressee, "owner");
    let note = note(&h, None, &[], None);
    assert_eq!((note.topic, note.addressee.as_str()), (Some(root), ROLE));
    let answer = h.post("owner", "", PostKind::Reply, Some(reply));
    assert_eq!(h.store.post(answer).unwrap().addressee, ROLE);
}
