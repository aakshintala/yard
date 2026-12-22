//! Delivered post revisions and corrections at resumed-session boundaries.

use super::*;

#[test]
fn delivered_posts_get_latest_edits_once_at_the_next_boundary_without_waking() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    let session = h.row(first).session_id.unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert!(h.store.edited_session_posts(session).unwrap().is_empty());

    h.store
        .edit_post(root, 1, "surveyor", "First correction")
        .unwrap();
    h.store
        .edit_post(root, 2, "surveyor", "Newest correction")
        .unwrap();
    let pending = h.store.edited_session_posts(session).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].revision, 3);
    assert!(h.tick().is_empty(), "an edit must not wake a role");
    assert!(h.jobs.resumed().is_empty());

    let reply = h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    h.tick();
    let prompt = &h.jobs.resumed().last().unwrap().1.clone();
    let edits = section(prompt, "Edited posts");
    assert!(edits.contains(&format!("### P-{root} ")), "{prompt}");
    assert!(edits.contains("(edited) [revision 3]"), "{prompt}");
    assert!(edits.contains("Newest correction"), "{prompt}");
    assert!(!edits.contains("First correction"), "{prompt}");
    assert!(h.store.edited_session_posts(session).unwrap().is_empty());

    // Another boundary does not repeat revisions already delivered.
    h.post(ROLE, "", PostKind::Post, Some(reply));
    h.jobs.hold(false);
    h.tick();
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    h.tick();
    let next = h.jobs.resumed().last().unwrap().1.clone();
    assert!(!next.contains("## Edited posts"), "{next}");

    // A post first delivered on a resume is tracked too.
    h.store
        .edit_post(reply, 1, "surveyor", "Resume correction")
        .unwrap();
    assert_eq!(h.store.edited_session_posts(session).unwrap()[0].id, reply);
    h.store
        .edit_post(root, 3, "surveyor", "Later correction")
        .unwrap();
    assert_eq!(h.store.edited_session_posts(session).unwrap().len(), 2);
}

#[test]
fn headline_deliveries_are_tracked_but_omitted_posts_are_not() {
    let text = "- P-7 post from surveyor to all, 1m ago [revision 2]: A headline\n\
                3 new posts left out; `yard read --topic 1`\n\
                ### P-8 post from surveyor to flywheel, now [revision 1]\nFull text\n";
    assert_eq!(
        crate::brief::delivered_post_revisions(text),
        vec![(7, 2), (8, 1)]
    );
}

#[test]
fn command_reads_do_not_count_and_fresh_conversations_forget_delivery() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    let first = h.settled_park(t);
    let session = h.row(first).session_id.unwrap();
    let pulled = h.post("surveyor", "switchyard", PostKind::Post, None);
    let post = h.store.post(pulled).unwrap();
    h.store.post_history(pulled).unwrap();
    h.store
        .edit_post(pulled, 1, "surveyor", "Only pulled")
        .unwrap();
    assert!(h.store.edited_session_posts(session).unwrap().is_empty());
    h.store
        .record_post_deliveries(session, &[(post.id, post.revision)], false)
        .unwrap();
    assert_eq!(h.store.edited_session_posts(session).unwrap().len(), 1);
    h.store.record_post_deliveries(session, &[], true).unwrap();
    assert!(h.store.edited_session_posts(session).unwrap().is_empty());
}

#[test]
fn delivery_uses_the_rendered_revision_even_if_an_edit_races_launch() {
    let h = harness("");
    let t = ticket(&h.store, "one", &[]).id;
    let first = h.settled_park(t);
    let session = h.row(first).session_id.unwrap();
    let post = h.post("surveyor", "switchyard", PostKind::Post, None);
    let prompt =
        format!("### P-{post} post from surveyor to switchyard, now [revision 1]\nhello\n");
    h.store
        .edit_post(post, 1, "surveyor", "Racing edit")
        .unwrap();
    let revisions = crate::brief::delivered_post_revisions(&prompt);
    assert_eq!(revisions, vec![(post, 1)]);
    h.store
        .record_post_deliveries(session, &revisions, false)
        .unwrap();
    assert_eq!(
        h.store.edited_session_posts(session).unwrap()[0].revision,
        2
    );
}
