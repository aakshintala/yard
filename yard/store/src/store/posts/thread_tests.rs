use std::time::Duration;

use super::*;
use crate::store::testing::store;
use crate::values::clock::fake::FakeClock;

fn note(sender: &str, to: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "hello".to_string(),
    }
}

fn reply(sender: &str, reply_to: i64) -> NewPost {
    NewPost {
        addressee: None,
        kind: PostKind::Post,
        reply_to: Some(reply_to),
        body: "more".to_string(),
        ..note(sender, "all")
    }
}

fn question(sender: &str, to: &str, reply_to: Option<i64>) -> NewPost {
    NewPost {
        kind: PostKind::Question,
        reply_to,
        body: r#"{"topic":"t","keep_list":false,"title":"?","context":[],"options":[],"recommendation":"r"}"#
            .to_string(),
        ..note(sender, to)
    }
}

fn answer(sender: &str, reply_to: i64) -> NewPost {
    NewPost {
        kind: PostKind::Answer,
        body: "A".to_string(),
        ..reply(sender, reply_to)
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn board(why: Result<Post, StoreError>, has: &str) {
    assert!(
        matches!(&why, Err(StoreError::Board(text)) if text.contains(has)),
        "{why:?} should say {has:?}"
    );
}

fn events(store: &Store, root: i64) -> Vec<String> {
    let topic = store.topic(root).unwrap();
    topic
        .replies
        .iter()
        .filter(|post| post.kind == PostKind::Event)
        .map(|post| format!("{}: {}", post.sender, post.body))
        .collect()
}

/// The owner's note to surveyor outside Direct, which then tags flywheel in.
fn three(store: &Store, clock: &FakeClock) -> (i64, Post) {
    let root = store
        .outside_standing(|| store.new_post(&note("owner", "surveyor")))
        .unwrap()
        .id;
    clock.advance(Duration::from_millis(1));
    let tagged = store
        .new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]))
        .unwrap();
    (root, tagged)
}

#[test]
fn a_root_subscribes_its_author_and_addressee_and_writes_no_event() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    assert_eq!(
        store.subscribers(root).unwrap(),
        names(&["owner", "surveyor"])
    );
    assert!(events(&store, root).is_empty());
    let all = store.new_post(&note("surveyor", "all")).unwrap().id;
    assert_eq!(store.subscribers(all).unwrap(), names(&["surveyor"]));
    // Anyone posts in it, and is subscribed by writing, with no event.
    store.new_post(&reply("flywheel", all)).unwrap();
    assert_eq!(
        store.subscribers(all).unwrap(),
        names(&["flywheel", "surveyor"])
    );
    assert!(events(&store, all).is_empty());
}

#[test]
fn a_tag_subscribes_its_name_is_stored_and_writes_no_event() {
    let (store, clock) = store();
    let (root, tagged) = three(&store, &clock);
    assert_eq!(tagged.tags, names(&["flywheel"]));
    assert_eq!(store.post(tagged.id).unwrap().tags, names(&["flywheel"]));
    assert_eq!(
        store.subscribers(root).unwrap(),
        names(&["owner", "surveyor", "flywheel"])
    );
    assert!(events(&store, root).is_empty());
    // Tagging a subscriber again changes nothing.
    store
        .new_post_tagged(&reply("owner", root), &names(&["flywheel"]))
        .unwrap();
    assert_eq!(store.subscribers(root).unwrap().len(), 3);
}

#[test]
fn a_tag_from_a_lane_or_of_an_unknown_name_is_refused_with_the_post() {
    let (store, _) = store();
    let all = store.new_post(&note("surveyor", "all")).unwrap().id;
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    let before = store.topic(root).unwrap().replies.len();
    board(
        store.new_post_tagged(&reply("lane-t-1", all), &names(&["flywheel"])),
        "only a role or the owner",
    );
    board(
        store.new_post_tagged(&reply("surveyor", root), &names(&["nobody"])),
        "not a configured role or owner",
    );
    assert_eq!(store.topic(root).unwrap().replies.len(), before);
    assert_eq!(store.topic(all).unwrap().replies.len(), 0);
    assert_eq!(
        store.subscribers(root).unwrap(),
        names(&["owner", "surveyor"])
    );
    // `@name` in a body does nothing.
    let at = NewPost {
        body: "@flywheel see this".to_string(),
        ..reply("surveyor", root)
    };
    assert!(store.new_post(&at).unwrap().tags.is_empty());
    assert_eq!(
        store.subscribers(root).unwrap(),
        names(&["owner", "surveyor"])
    );
}

#[test]
fn a_roles_tag_of_an_unbudgeted_role_is_refused_and_the_owners_is_not() {
    let (store, _) = store();
    let routing = crate::store::ParkRouting {
        unbudgeted: names(&["flywheel"]),
        ..crate::store::testing::team()
    };
    let store = store.with_routing(routing);
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    let refused = store.new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]));
    board(refused, "role flywheel");
    let again = store.new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]));
    board(again, "max_tokens_per_day");
    let other = store.new_post(&note("owner", "switchyard")).unwrap().id;
    let owners = store
        .new_post_tagged(&reply("owner", other), &names(&["flywheel"]))
        .unwrap();
    assert_eq!(store.post(owners.id).unwrap().tags, names(&["flywheel"]));
}

#[test]
fn a_reply_goes_to_all_whoever_is_subscribed() {
    let (store, clock) = store();
    let root = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    clock.advance(Duration::from_millis(1));
    // Two subscribers: the reply still goes to all, not to the other one.
    assert_eq!(
        store.new_post(&reply("surveyor", root)).unwrap().addressee,
        "all"
    );
    let (other, tagged) = three(&store, &clock);
    assert_eq!(tagged.addressee, "all");
    assert_eq!(
        store.new_post(&reply("owner", other)).unwrap().addressee,
        "all"
    );
}

#[test]
fn two_questions_in_a_thread_are_answered_apart_and_leave_it_open() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    let before = store.topic(root).unwrap().replies.len();
    board(
        store.new_post(&question("surveyor", "flywheel", Some(root))),
        "to the owner only",
    );
    board(
        store.new_post(&question("yardd", "owner", Some(root))),
        "a root of its own",
    );
    assert_eq!(store.topic(root).unwrap().replies.len(), before);
    let one = store
        .new_post(&question("surveyor", "owner", Some(root)))
        .unwrap();
    let two = store
        .new_post(&question("flywheel", "owner", Some(one.id)))
        .unwrap();
    assert_eq!((one.topic, two.topic), (Some(root), Some(root)));
    let owed = || {
        let topic = store.topic(root).unwrap();
        assert!(topic.open && !topic.resolved);
        topic.owed("owner").map(|post| post.id).collect::<Vec<_>>()
    };
    assert_eq!(owed(), [one.id, two.id]);
    store.new_post(&answer("owner", one.id)).unwrap();
    assert_eq!(owed(), [two.id]);
    board(store.new_post(&answer("owner", one.id)), "answered already");
    store.new_post(&answer("owner", two.id)).unwrap();
    assert!(owed().is_empty());
    // A root question's answer settles its topic.
    let root_question = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap();
    store.new_post(&answer("owner", root_question.id)).unwrap();
    assert!(!store.topic(root_question.id).unwrap().open);
    board(
        store.new_post(&answer("owner", root_question.id)),
        "answered already",
    );
}

/// Settled by its answer or by a resolution, with the owner gone from it:
/// either way the question is the owner's to answer in an open thread.
#[test]
fn a_question_in_a_settled_thread_reopens_it_and_brings_the_owner_back() {
    let (store, _) = store();
    let answered = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap()
        .id;
    store.new_post(&answer("owner", answered)).unwrap();
    let resolved = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store.resolve_topic(resolved, "yardd", None).unwrap();
    // A refused `--seen` writes nothing, the reopening included.
    let stale = store.write_post_seen(
        &question("surveyor", "owner", Some(answered)),
        &[],
        (None, None),
        None,
        Some(answered),
        &[],
    );
    assert!(stale.is_err(), "{stale:?}");
    for root in [answered, resolved] {
        store.unsubscribe_topic(root, "owner").unwrap();
        assert!(!store.topic(root).unwrap().open);
        let asked = store
            .new_post(&question("surveyor", "owner", Some(root)))
            .unwrap();
        let topic = store.topic(root).unwrap();
        assert!(topic.open);
        assert_eq!(
            topic.owed("owner").map(|post| post.id).collect::<Vec<_>>(),
            [asked.id]
        );
        assert!(
            store
                .subscribers(root)
                .unwrap()
                .contains(&"owner".to_string())
        );
    }
}

/// The question that reopens a thread does not reopen its root.
#[test]
fn a_root_that_ended_without_an_answer_takes_none_in_its_reopened_thread() {
    let (store, _) = store();
    let ask = |reply_to| {
        let asked = store.new_post(&question("surveyor", "owner", reply_to));
        asked.unwrap().id
    };
    let [gone, noted, moot] = [0; 3].map(|_| ask(None));
    store.dismiss_waiting(&[gone]).unwrap();
    store.close_with_note(noted, "Neither.", &[]).unwrap();
    store.withdraw_question(moot, "surveyor", "Moot").unwrap();
    for root in [gone, noted, moot] {
        let inside = ask(Some(root));
        assert!(store.topic(root).unwrap().open);
        let late = store.new_post(&answer("owner", root));
        assert!(
            matches!(late, Err(StoreError::Settled(id)) if id == root),
            "{late:?}"
        );
        store.new_post(&answer("owner", inside)).unwrap();
    }
}

#[test]
fn any_role_and_the_owner_post_in_any_thread_and_are_subscribed() {
    let (store, clock) = store();
    let between = store.new_post(&note("flywheel", "all")).unwrap().id;
    clock.advance(Duration::from_millis(1));
    store.new_post(&reply("surveyor", between)).unwrap();
    clock.advance(Duration::from_millis(1));
    store
        .new_post_tagged(&reply("owner", between), &names(&["switchyard"]))
        .unwrap();
    // By since, then name.
    assert_eq!(
        store.subscribers(between).unwrap(),
        names(&["flywheel", "surveyor", "owner", "switchyard"])
    );
    assert!(events(&store, between).is_empty());
}

#[test]
fn an_alert_to_the_owner_is_a_root_and_an_event_is_refused_from_everyone() {
    let (store, _) = store();
    let alert = |to: &str| NewPost {
        kind: PostKind::Alert,
        ..note("flywheel", to)
    };
    let root = store.new_post(&alert("owner")).unwrap().id;
    assert_eq!(
        store.new_post(&reply("owner", root)).unwrap().topic,
        Some(root)
    );
    let to_all = store.new_post(&alert("all")).unwrap().id;
    assert!(matches!(
        store.new_post(&reply("owner", to_all)),
        Err(StoreError::NotInTopic(_))
    ));
    for sender in ["owner", "yardd", "surveyor", "lane-t-1"] {
        let event = NewPost {
            kind: PostKind::Event,
            ..reply(sender, root)
        };
        board(store.new_post(&event), "only yardd");
    }
}

#[test]
fn a_green_main_closes_its_red_main_thread() {
    let (store, _) = store();
    let seeded = NewPost {
        kind: PostKind::Alert,
        body: format!(
            "{}\nSince the last push.",
            red_main_title("example/widgets")
        ),
        ..note("yardd", "owner")
    };
    let root = store.new_post(&seeded).unwrap().id;
    let other = NewPost {
        body: red_main_title("example/other"),
        ..seeded.clone()
    };
    let other = store.new_post(&other).unwrap().id;
    let closed = store.close_red_main("example/widgets", 2).unwrap().unwrap();
    assert_eq!(closed.topic, Some(root));
    let topic = store.topic(root).unwrap();
    assert!(!topic.open);
    assert_eq!(
        topic.replies[0].body,
        "Main is green again; 2 merges were held"
    );
    assert!(
        store
            .close_red_main("example/widgets", 0)
            .unwrap()
            .is_none()
    );
    assert!(store.topic(other).unwrap().open);
}

#[test]
fn a_root_question_is_answered_by_the_owner_or_its_writer_only() {
    let (store, _) = store();
    let asked = store
        .new_post(&question("flywheel", "owner", None))
        .unwrap();
    store
        .new_post_tagged(&reply("flywheel", asked.id), &names(&["switchyard"]))
        .unwrap();
    for who in ["switchyard", "surveyor"] {
        board(store.new_post(&answer(who, asked.id)), "may not answer");
    }
    assert!(store.topic(asked.id).unwrap().open);
    store.new_post(&answer("owner", asked.id)).unwrap();
    assert!(!store.topic(asked.id).unwrap().open);
}

#[test]
fn an_all_topic_lists_its_subscribers() {
    let (store, clock) = store();
    let root = store.new_post(&note("surveyor", "all")).unwrap().id;
    assert_eq!(store.topic(root).unwrap().others("surveyor"), "-");
    clock.advance(Duration::from_millis(1));
    store.new_post(&reply("lane-t-1", root)).unwrap();
    assert_eq!(store.topic(root).unwrap().others("surveyor"), "lane-t-1");
    clock.advance(Duration::from_millis(1));
    store.new_post(&reply("owner", root)).unwrap();
    assert_eq!(
        store.topic(root).unwrap().others("surveyor"),
        "lane-t-1,owner"
    );
}

/// The ids `read_posts` gives `name`, as `yard read --for` and
/// `yard wait --for` read them, recording the pick-ups those commands do.
fn read_for(store: &Store, name: &str) -> Vec<i64> {
    let ids: Vec<i64> = store
        .read_posts(&PostFilter {
            addressee: name,
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .iter()
        .map(|post| post.id)
        .collect();
    store.pick_up_for(name, &ids).unwrap();
    ids
}

fn picked_up(store: &Store, name: &str) -> Vec<i64> {
    store
        .pickups_by(name)
        .unwrap()
        .into_iter()
        .map(|(post, _)| post)
        .collect()
}

#[test]
fn a_reply_in_a_topic_reaches_only_its_subscribers() {
    let (store, clock) = store();
    // owner, surveyor and flywheel: the tagging reply goes to `all`.
    let (root, tagged) = three(&store, &clock);
    assert_eq!(tagged.addressee, "all");
    clock.advance(Duration::from_millis(1));
    let later = store.new_post(&reply("flywheel", root)).unwrap();
    assert_eq!(later.addressee, "all");
    // switchyard is not subscribed: neither reply reaches it, nor any
    // event, and nothing is picked up for it.
    assert!(read_for(&store, "switchyard").is_empty());
    assert!(picked_up(&store, "switchyard").is_empty());
    // Each subscriber gets each it did not write.
    let ids = read_for(&store, "owner");
    assert!(
        ids.contains(&tagged.id) && ids.contains(&later.id),
        "{ids:?}"
    );
    let ids = read_for(&store, "surveyor");
    assert!(
        !ids.contains(&tagged.id) && ids.contains(&later.id),
        "{ids:?}"
    );
    let ids = read_for(&store, "flywheel");
    assert!(
        ids.contains(&tagged.id) && !ids.contains(&later.id),
        "{ids:?}"
    );
    // A pick-up is a role's, of a post it did not write.
    assert!(picked_up(&store, "surveyor").contains(&later.id));
    assert!(picked_up(&store, "flywheel").contains(&tagged.id));
    // A reply that tags switchyard reaches it from then on.
    clock.advance(Duration::from_millis(1));
    let tagging = store
        .new_post_tagged(&reply("owner", root), &names(&["switchyard"]))
        .unwrap();
    assert_eq!(tagging.addressee, "all");
    let ids = read_for(&store, "switchyard");
    assert!(ids.contains(&tagging.id), "{ids:?}");
    // switchyard is a role that picks up: its earlier none was the filter.
    assert!(picked_up(&store, "switchyard").contains(&tagging.id));
}

#[test]
fn a_root_to_all_reaches_every_role() {
    let (store, _) = store();
    let root = store.new_post(&note("surveyor", "all")).unwrap();
    for role in ["owner", "flywheel", "switchyard", "lane-t-1"] {
        assert_eq!(read_for(&store, role), vec![root.id], "{role}");
    }
}

#[test]
fn a_post_to_all_in_no_topic_reaches_every_role() {
    let (store, _) = store();
    let report = store
        .new_post(&NewPost {
            kind: PostKind::Post,
            ..note("surveyor", "all")
        })
        .unwrap();
    assert_eq!(report.topic, None);
    let due = store
        .insert_post(Post {
            id: 0,
            at: store.now(),
            sender: "yardd".to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Due,
            ticket: None,
            reply_to: None,
            body: "C-1: look\ntrigger: t".to_string(),
            topic: None,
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
        .unwrap();
    for role in ["flywheel", "switchyard"] {
        assert_eq!(read_for(&store, role), vec![report.id, due.id], "{role}");
    }
}

/// `yardd`'s notice to a role, like a stop's (t-697): it opens no thread,
/// adds to no open topic, and wakes the role on it.
#[test]
fn a_yardd_notice_opens_no_thread_and_wakes_its_role() {
    let mut routing = crate::store::testing::team();
    routing.activating.insert(
        "coordinator".to_string(),
        crate::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store().0.with_routing(routing);
    let notice = store.yardd_notice(&note("yardd", "coordinator")).unwrap();
    assert_eq!(notice.topic, None);
    assert!(matches!(
        store.topic(notice.id),
        Err(StoreError::NotInTopic(_))
    ));
    assert!(store.open_topics("coordinator").unwrap().is_empty());
    let woken = store.startable_activations().unwrap();
    assert_eq!(woken.len(), 1, "{woken:?}");
    assert_eq!(woken[0].role, "coordinator");
    assert_eq!(woken[0].subject, format!("post:{}", notice.id));
}

/// A notice to a name with no activations wakes nobody, and one to no
/// name is refused.
#[test]
fn a_yardd_notice_to_the_owner_wakes_nobody() {
    let (store, _) = store();
    store.yardd_notice(&note("yardd", "owner")).unwrap();
    assert!(store.startable_activations().unwrap().is_empty());
    let nobody = NewPost {
        addressee: None,
        ..note("yardd", "owner")
    };
    assert!(store.yardd_notice(&nobody).is_err());
}

/// A notice about a ticket is a line on the ticket's Activity too: the
/// event names its taker and its headline (console-api.md, Notices live on
/// the ticket).
#[test]
fn a_yardd_notice_about_a_ticket_records_an_activity_event() {
    let (store, _) = store();
    let ticket = crate::store::testing::ticket(&store, "t", &[]);
    let notice = store
        .yardd_notice(&NewPost {
            ticket: Some(ticket.id),
            body: "Repeated conflicts\n\nthe files".to_string(),
            ..note("yardd", "coordinator")
        })
        .unwrap();
    let rows = store.events(ticket.id).unwrap();
    let row = rows.iter().find(|r| r.name == "notice.sent").unwrap();
    assert_eq!(row.payload["to"], "coordinator");
    assert_eq!(row.payload["headline"], "Repeated conflicts");
    assert_eq!(row.payload["post"], notice.id);
    assert_eq!(row.payload["body"], "Repeated conflicts\n\nthe files");
}
