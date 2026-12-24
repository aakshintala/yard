//! Pre-change navigation, kept only as a differential test oracle.

use super::*;

#[test]
fn metadata_fold_matches_the_payload_reader_through_board_changes() {
    use crate::store::testing::store;
    use crate::store::{NewPost, NewWork};
    let (store, clock) = store();
    let roles = ["flywheel", "switchyard"];
    let same = || {
        assert_eq!(
            nav(&store, &roles, &roles, false).unwrap(),
            legacy_nav(&store, &roles, &roles, false).unwrap()
        )
    };
    let post = |sender: &str, to: &str, kind: PostKind, reply_to, body: &str| {
        store
            .insert_old_post(&NewPost {
                sender: sender.into(),
                addressee: Some(to.into()),
                kind,
                ticket: None,
                reply_to,
                body: body.into(),
            })
            .unwrap()
            .id
    };
    same();
    store
        .open_work(&NewWork {
            slug: "changes".into(),
            name: "Changes".into(),
            scope: "Pending changes".into(),
            keeper: None,
            by: OWNER.into(),
        })
        .unwrap();
    let root = post(OWNER, "flywheel", PostKind::Post, None, "Check this.");
    same();
    let reply = post("flywheel", "all", PostKind::Post, Some(root), "Checked.");
    same();
    store.mark_read(root, reply).unwrap();
    same();
    clock.advance(std::time::Duration::from_secs(1));
    store.react(root, "flywheel", "+1").unwrap();
    same();
    store.place_topic(root, Some("changes"), OWNER).unwrap();
    same();
    let question = post(
        "flywheel",
        OWNER,
        PostKind::Question,
        None,
        "Which approach?",
    );
    same();
    let embedded = post(
        "flywheel",
        OWNER,
        PostKind::Question,
        Some(root),
        "An embedded question?",
    );
    same();
    post(
        OWNER,
        "flywheel",
        PostKind::Answer,
        Some(embedded),
        "The first.",
    );
    same();
    post(
        OWNER,
        "flywheel",
        PostKind::Answer,
        Some(question),
        "The second.",
    );
    same();
    let alert = post("yardd", OWNER, PostKind::Alert, None, "Check the service.");
    same();
    store.dismiss_waiting(&[alert]).unwrap();
    same();
    store.resolve_topic(root, "yardd", None).unwrap();
    same();
    post(
        "flywheel",
        "all",
        PostKind::Post,
        Some(root),
        "After settling.",
    );
    same();
    let standing = store.open_standing_topic("switchyard").unwrap();
    let top = post(
        OWNER,
        "switchyard",
        PostKind::Post,
        Some(standing),
        "A message.",
    );
    let nested = post(
        "switchyard",
        "all",
        PostKind::Post,
        Some(top),
        "In its thread.",
    );
    let deep = post("switchyard", "all", PostKind::Post, Some(nested), "Deeper.");
    same();
    store.mark_read(standing, deep).unwrap();
    same();
    store.mark_read(top, deep).unwrap();
    same();
    post(
        "switchyard",
        "all",
        PostKind::Post,
        Some(top),
        "Another unread reply.",
    );
    same();
    // Marks inside it: beside an unread post, on that post's thread, on a message with no reply.
    let unread = || nav(&store, &roles, &roles, false).unwrap()["direct"][1]["unread"].clone();
    let lone = post(
        "switchyard",
        "all",
        PostKind::Post,
        Some(standing),
        "No reply.",
    );
    assert_eq!(unread(), 1);
    store.mark_unread(top, Some(standing)).unwrap();
    same();
    assert_eq!(unread(), 2, "the marked thread, and the message beside it");
    store.mark_unread(lone, Some(standing)).unwrap();
    same();
    assert_eq!(unread(), 2, "each unread post is in a marked thread");
    store.see(top, lone, Some(0)).unwrap();
    store.see(standing, lone, Some(0)).unwrap();
    same();
    assert_eq!(unread(), 2, "the marks alone");
    store.mark_read(top, lone).unwrap();
    same();
    assert_eq!(unread(), 1);
    // A marked thread outside a conversation counts once with a new post.
    store.mark_unread(root, None).unwrap();
    same();
    post("flywheel", "all", PostKind::Post, Some(root), "Once more.");
    same();
    // Closed, it counts for its mark alone, in its channel and in General.
    let work = || nav(&store, &roles, &roles, false).unwrap()["works"][0]["unread"].clone();
    assert!(!store.topic(root).unwrap().open);
    assert_eq!(work(), 1);
    store.place_topic(root, None, OWNER).unwrap();
    same();
    store.place_topic(root, Some("changes"), OWNER).unwrap();
    store.see(root, root, None).unwrap();
    same();
    assert_eq!(work(), 0);
}

#[test]
fn standing_topic_with_another_subscriber_stays_in_direct() {
    use crate::store::{NewPost, testing};
    let (store, _) = testing::store();
    let store = store.with_routing(testing::routing());
    let roles = ["flywheel", "switchyard"];
    let standing = store.open_standing_topic("flywheel").unwrap();
    store.subscribe_topic(standing, "switchyard").unwrap();
    store
        .insert_old_post(&NewPost {
            sender: "flywheel".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: Some(standing),
            body: "What next?".into(),
        })
        .unwrap();
    let found = nav(&store, &roles, &roles, false).unwrap();
    assert_eq!(found, legacy_nav(&store, &roles, &roles, false).unwrap());
    assert_eq!(found["general"]["open"], 0);
    assert_eq!(found["direct"][0]["needs_you"], 1);
    assert_eq!(found["direct"][0]["unread"], 1);
    assert!(found["direct"][0]["last_at"].is_number());
    assert_eq!(found["direct"][1]["unread"], 0);
}

#[test]
fn a_job_on_an_old_park_is_working() {
    use crate::store::{NewPost, Started, testing};
    let (store, _) = testing::store();
    let mut routing = testing::routing();
    routing.activating.insert(
        "flywheel".into(),
        crate::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_minutes: 60,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let ticket = testing::ticket(&store, "An old park", &[]).id;
    let event = store
        .append_event(
            ticket,
            "parked",
            &json!({"step": "build", "reason": "round_limit", "seen": "", "logs": []}),
        )
        .unwrap();
    let root = store.old_park_root(ticket).unwrap();
    store
        .insert_old_post(&NewPost {
            sender: OWNER.into(),
            addressee: Some("all".into()),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: Some(root),
            body: "Please take this.".into(),
        })
        .unwrap();
    let job = store
        .startable_activations()
        .unwrap()
        .into_iter()
        .find(|job| job.role == "flywheel" && job.subject == format!("park:{}", event.seq))
        .unwrap();
    store
        .mark_running(
            job.id,
            &Started {
                key: "legacy-park".into(),
                ..Started::default()
            },
        )
        .unwrap();
    let current = nav(&store, &["flywheel"], &["flywheel"], false).unwrap();
    assert_eq!(
        current,
        legacy_nav(&store, &["flywheel"], &["flywheel"], false).unwrap()
    );
    assert_eq!(current["direct"][0]["state"], "working");
}

/// The old whole-board read, only for differential tests of navigation.
#[cfg(test)]
fn threads(store: &Store) -> Result<Vec<Thread>, StoreError> {
    store
        .all_topics()?
        .into_iter()
        .map(|topic| Thread::read(store, topic))
        .collect()
}

/// Whether `work` is the channel of `thread`.
#[cfg(test)]
fn in_work(thread: &Thread, work: &Work) -> bool {
    thread.work.as_ref().is_some_and(|its| its.id == work.id)
}

/// `GET /api/nav`. `paused` is whether launching is paused.
#[cfg(test)]
fn legacy_nav(
    store: &Store,
    roles: &[&str],
    jobs: &[&str],
    paused: bool,
) -> Result<Value, StoreError> {
    let all = threads(store)?;
    let open: Vec<&Thread> = all.iter().filter(|thread| thread.topic.open).collect();
    // A closed thread counts as unread for the owner's marks alone.
    let unread_in = |on: &dyn Fn(&Thread) -> bool| -> usize {
        all.iter()
            .filter(|thread| on(thread))
            .map(|thread| match thread.topic.open {
                true => thread.unread_count(),
                false => thread.marks.len(),
            })
            .sum()
    };
    // A record of the owner's words that waits to be confirmed needs the
    // owner too (identities.md section 4a).
    let pending_answers = store.pending_answers()?.len();
    let needs_you = open.iter().filter(|thread| thread.owed()).count()
        + owner_parks(store)?.len()
        + pending_answers;
    let today = super::super::tickets::start_of_day(store);
    let merged_today = store
        .events_since(today)?
        .iter()
        .filter(|row| row.name == "merge.done")
        .count();
    let works: Vec<Value> = store
        .works()?
        .iter()
        .map(|work| {
            let held: Vec<&&Thread> = open.iter().filter(|thread| in_work(thread, work)).collect();
            // Waiting: it holds open threads and no role is sent a post in
            // any of them that it has not written after.
            let waiting = !held.is_empty()
                && held.iter().all(|thread| {
                    thread
                        .topic
                        .subscribers
                        .iter()
                        .all(|name| name == OWNER || thread.topic.waiting_on(name).is_none())
                });
            let unread = unread_in(&|thread| in_work(thread, work));
            let last_at = all
                .iter()
                .filter(|thread| in_work(thread, work))
                .map(|thread| thread.last().at.0)
                .max();
            json!({
                "slug": work.slug,
                "name": work.name,
                // Not in the contract: the app still sorts its channels by it
                // until t-786. A channel with a keeper reads `stream`.
                "kind": if work.keeper.is_some() { "stream" } else { "work" },
                "scope": work.scope,
                "keeper": work.keeper,
                "open": held.len(),
                "needs_you": held.iter().filter(|thread| thread.owed()).count(),
                "waiting": waiting,
                // A hidden channel's row is here, with no unread, for "Hidden channels", the box's
                // # panel and a slug to resolve against (Amendment 2026-12-06 (10)).
                "unread": if work.hidden { 0 } else { unread },
                "hidden": work.hidden,
                "last_at": last_at,
            })
        })
        .collect();
    let is_general = |thread: &Thread| thread.mine() && thread.general(roles);
    let general: Vec<&&Thread> = open.iter().filter(|thread| is_general(thread)).collect();
    let general_last = all
        .iter()
        .filter(|thread| is_general(thread))
        .map(|thread| thread.last().at.0)
        .max();
    let marks = store.marks(roles)?;
    let direct: Vec<Value> = roles
        .iter()
        .map(|role| {
            let owed = open
                .iter()
                .filter(|thread| thread.direct_with(role) && thread.owed())
                .count();
            let unread = unread_in(&|thread| thread.direct_with(role));
            // The newest post in any Direct thread with the role, open or
            // closed: none, and the role has no thread with the owner.
            let last_at = all
                .iter()
                .filter(|thread| thread.direct_with(role))
                .map(|thread| thread.last().at.0)
                .max();
            // Until live sessions are recorded, nobody reads.
            Ok(json!({
                "role": role,
                "needs_you": owed,
                "last_at": last_at,
                "reading": false,
                "unread": unread,
                "mark": marks[*role].mark,
                "state": jobs.contains(role).then(|| store.role_state(role)).transpose()?,
            }))
        })
        .collect::<Result<Vec<Value>, StoreError>>()?;
    let pictures = store.picture_hashes()?;
    let names = store.role_names()?;
    let role_marks: serde_json::Map<String, Value> = marks
        .iter()
        .map(|(role, mark)| {
            (
                role.clone(),
                json!({ "mark": mark.mark, "name": names.get(role), "picture": pictures.get(role) }),
            )
        })
        .collect();
    let alert = open.iter().any(|thread| {
        thread.topic.root.kind == PostKind::Alert && thread.topic.root.sender == "yardd"
    });
    let state = if alert || !store.open_conditions()?.is_empty() {
        "trouble"
    } else if paused {
        "paused"
    } else {
        "running"
    };
    Ok(json!({
        "needs_you": needs_you,
        "pending_answers": pending_answers,
        "merged_today": merged_today,
        "open_tickets": store.open_ticket_count()?,
        "works": works,
        "general": {
            "open": general.len(),
            "needs_you": general.iter().filter(|thread| thread.owed()).count(),
            "unread": unread_in(&|thread| thread.general(roles)),
            "last_at": general_last,
        },
        "direct": direct,
        "roles": role_marks,
        // None of these boards holds a retired role.
        "retired": {},
        "owner": { "picture": pictures.get(OWNER) },
        "system": { "state": state },
    }))
}
