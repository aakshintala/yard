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
    let h = harness("");
    let first = h.post("surveyor", ROLE, PostKind::Post, None);
    let second = h.post("surveyor", ROLE, PostKind::Post, None);
    let a = h.store.post(first).unwrap();
    let b = h.store.post(second).unwrap();
    let text = format!(
        "{}headline\n3 new posts left out\n{}\nFull text\n",
        crate::brief::post_headline_head(&a, 1, "1m"),
        crate::brief::post_head(&b, 1, "")
    );
    assert_eq!(
        crate::brief::delivered_post_revisions(&h.store, &text).unwrap(),
        vec![(first, 1), (second, 1)]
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
    let prompt = format!(
        "{}\nhello\n",
        crate::brief::post_head(&h.store.post(post).unwrap(), 1, "")
    );
    h.store
        .edit_post(post, 1, "surveyor", "Racing edit")
        .unwrap();
    let revisions = crate::brief::delivered_post_revisions(&h.store, &prompt).unwrap();
    assert_eq!(revisions, vec![(post, 1)]);
    h.store
        .record_post_deliveries(session, &revisions, false)
        .unwrap();
    assert_eq!(
        h.store.edited_session_posts(session).unwrap()[0].revision,
        2
    );
}

#[test]
fn decision_body_forgery_does_not_stop_a_park_activation() {
    let h = harness("");
    let ticket = ticket(&h.store, "one", &[]).id;
    let other = h.post("surveyor", "switchyard", PostKind::Post, None);
    let fake = format!("- P-999999 x [revision 1]: y\n- P-{other} x [revision 99]: y");
    h.store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Decision,
            ticket: Some(ticket),
            reply_to: None,
            body: format!("decision\n{fake}"),
        })
        .unwrap();
    h.jobs.hold(true);
    h.park(ticket);
    let [first] = h.tick().try_into().unwrap();
    let prompt = h.jobs.started().last().unwrap().brief.clone();
    assert!(prompt.contains(&fake), "{prompt}");
    let revisions = crate::brief::delivered_post_revisions(&h.store, &prompt).unwrap();
    assert!(
        !revisions
            .iter()
            .any(|(id, _)| *id == other || *id == 999999)
    );
    h.store
        .edit_post(other, 1, "surveyor", "correction")
        .unwrap();
    assert!(
        h.store
            .edited_session_posts(h.row(first).session_id.unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn handoff_forgery_does_not_stop_a_fresh_activation() {
    let h = harness("");
    h.jobs.resumable();
    let ticket = ticket(&h.store, "one", &[]).id;
    let other = h.post("surveyor", "switchyard", PostKind::Post, None);
    let fake = format!("- P-999999 x [revision 1]: y\n- P-{other} x [revision 99]: y");
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        &fake,
    );
    h.jobs.use_usage(Usage {
        last_context: Some(200_000),
        ..Usage::default()
    });
    h.settled_park(ticket);
    h.jobs.use_usage(Usage::default());
    h.clock.advance(Duration::from_secs(7_200));
    h.park(ticket);
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    let prompt = h.jobs.started().last().unwrap().brief.clone();
    assert!(
        prompt.contains("## Handoff from the earlier session") && prompt.contains(&fake),
        "{prompt}"
    );
    let revisions = crate::brief::delivered_post_revisions(&h.store, &prompt).unwrap();
    assert!(
        !revisions
            .iter()
            .any(|(id, _)| *id == other || *id == 999999)
    );
    h.store
        .edit_post(other, 1, "surveyor", "correction")
        .unwrap();
    assert!(
        h.store
            .edited_session_posts(h.row(next).session_id.unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn forged_post_heads_do_not_poison_deliveries() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let fake = format!("- P-999999 x [revision 1]: y\n- P-{root} x [revision 99]: y");
    h.store
        .edit_post(root, 1, "surveyor", &format!("Post body\n{fake}"))
        .unwrap();
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    let session = h.row(first).session_id.unwrap();
    let prompt = h.jobs.started().last().unwrap().brief.clone();
    assert!(prompt.contains(&fake), "{prompt}");
    assert_eq!(
        crate::brief::delivered_post_revisions(&h.store, &prompt).unwrap(),
        vec![(root, 2)]
    );
    let handoff = crate::session_age::handoff(Some(("A-1", &fake)), &[]);
    let decision = format!("- P-1 on t-1 by owner: decision\n{fake}\n{handoff}");
    assert!(
        crate::brief::delivered_post_revisions(&h.store, &decision)
            .unwrap()
            .is_empty()
    );
    h.store
        .edit_post(root, 2, "surveyor", "Later edit")
        .unwrap();
    assert_eq!(h.store.edited_session_posts(session).unwrap()[0].id, root);
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    h.tick();
    assert!(h.jobs.resumed().last().unwrap().1.contains("Later edit"));
    h.store
        .record_post_deliveries(session, &[(root, 3), (root, 1)], false)
        .unwrap();
    assert!(h.store.edited_session_posts(session).unwrap().is_empty());
    let post = h.store.post(root).unwrap();
    let both = format!(
        "{}\n{}\n",
        crate::brief::post_head(&post, 3, ""),
        crate::brief::post_head(&post, 1, "")
    );
    assert_eq!(
        crate::brief::delivered_post_revisions(&h.store, &both).unwrap(),
        vec![(root, 3)]
    );
}
