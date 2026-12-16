use std::time::Duration;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::testing::store;

fn note(sender: &str, to: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Note,
        ticket: None,
        reply_to: None,
        body: "hello".to_string(),
    }
}

fn reply(sender: &str, reply_to: i64) -> NewPost {
    NewPost {
        addressee: None,
        kind: PostKind::Reply,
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

/// The owner's note to surveyor, which then tags flywheel in.
fn three(store: &Store, clock: &FakeClock) -> (i64, Post) {
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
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
    // On a root its author is subscribed, but the root of no thread takes
    // no tag.
    let report = NewPost {
        kind: PostKind::Report,
        ..note("surveyor", "all")
    };
    board(
        store.new_post_tagged(&report, &names(&["flywheel"])),
        "valid only on a topic root or a reply",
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
        ..Default::default()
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
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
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
fn a_question_inside_a_topic_is_answered_without_closing_it() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    let asked = store
        .new_post(&question("surveyor", "flywheel", Some(root)))
        .unwrap();
    assert_eq!(asked.topic, Some(root));
    // Its addressee or the owner answers it.
    assert!(matches!(
        store.new_post(&answer("surveyor", asked.id)),
        Err(StoreError::Board(_))
    ));
    let answered = store.new_post(&answer("flywheel", asked.id)).unwrap();
    // Addressed to the question's author.
    assert_eq!(answered.addressee, "surveyor");
    assert!(store.topic(root).unwrap().open);
    board(
        store.new_post(&answer("owner", asked.id)),
        "answered already",
    );
    // A question to a role that is not subscribed subscribes it, with no
    // event.
    let events_before = events(&store, root).len();
    store
        .new_post(&question("owner", "switchyard", Some(root)))
        .unwrap();
    assert!(store.is_subscribed(root, "switchyard").unwrap());
    assert_eq!(events(&store, root).len(), events_before);
    board(
        store.new_post(&question("surveyor", "all", Some(root))),
        "names a role or owner",
    );
    // A root question's answer still closes its topic.
    let root_question = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap();
    store.new_post(&answer("owner", root_question.id)).unwrap();
    assert!(!store.topic(root_question.id).unwrap().open);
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
fn closing_follows_the_table() {
    let (store, _) = store();
    // The owner started it: an unsubscribed role may not close it, and its
    // addressee not while the note waits on it.
    let owners = store.new_post(&note("owner", "surveyor")).unwrap().id;
    assert!(matches!(
        store.close_topic(owners, "flywheel", None),
        Err(StoreError::MayNotClose { .. })
    ));
    board(store.close_topic(owners, "surveyor", None), WAITS);
    store.close_topic(owners, "owner", None).unwrap();
    // A role's thread: a subscribed role once nothing waits on it.
    let two = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    store.new_post(&reply("surveyor", two)).unwrap();
    store.close_topic(two, "surveyor", None).unwrap();
    let many = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    store
        .new_post_tagged(&reply("flywheel", many), &names(&["switchyard"]))
        .unwrap();
    board(store.close_topic(many, "surveyor", None), WAITS);
    board(store.close_topic(many, "switchyard", None), WAITS);
    assert!(matches!(
        store.close_topic(many, "reviewer", None),
        Err(StoreError::MayNotClose { .. })
    ));
    store.close_topic(many, "flywheel", None).unwrap();
    let other = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    store.close_topic(other, "owner", None).unwrap();
}

/// Why a subscribed role may not mark a thread done yet.
const WAITS: &str = "a post sent to you in it is not replied to";

#[test]
fn a_subscribed_role_finishes_a_thread_the_owner_started_once_nothing_waits_on_it() {
    let (store, _) = store();
    // The note waits on it: refused.
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    board(store.close_topic(root, "surveyor", None), WAITS);
    // It replied, but its question to the owner is open: refused.
    store.new_post(&reply("surveyor", root)).unwrap();
    let asked = store
        .new_post(&question("surveyor", "owner", Some(root)))
        .unwrap()
        .id;
    board(
        store.close_topic(root, "surveyor", None),
        "a question to the owner is open",
    );
    // Answered, the answer waits on it; once it writes, nothing does and
    // the close is taken, with the event.
    store.new_post(&answer("owner", asked)).unwrap();
    board(store.close_topic(root, "surveyor", None), WAITS);
    store.new_post(&reply("surveyor", root)).unwrap();
    assert!(store.topic(root).unwrap().waiting_on("surveyor").is_none());
    let closed = store.close_topic(root, "surveyor", None).unwrap();
    let topic = store.topic(root).unwrap();
    assert!(!topic.open);
    let last = topic.replies.last().unwrap();
    assert_eq!(last.kind, PostKind::Event);
    assert_eq!(last.reply_to, Some(closed.id));
    assert_eq!(last.body, "Surveyor marked this thread done");
    // The event is no reopen: the owner may still reopen it.
    store.reopen_topic(root, "owner", None).unwrap();
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn a_subscribed_role_may_not_finish_a_thread_whose_ticket_is_open() {
    let (store, _) = store();
    let ticket = crate::store::testing::ticket(&store, "Widget", &[]).id;
    let root = store
        .new_post(&NewPost {
            ticket: Some(ticket),
            ..note("owner", "surveyor")
        })
        .unwrap()
        .id;
    store.new_post(&reply("surveyor", root)).unwrap();
    assert!(store.topic(root).unwrap().waiting_on("surveyor").is_none());
    board(
        store.close_topic(root, "surveyor", None),
        &format!("{ticket} is not merged or closed"),
    );
    assert!(store.topic(root).unwrap().open);
    store.close_ticket(ticket).unwrap();
    store.close_topic(root, "surveyor", None).unwrap();
    assert_eq!(
        events(&store, root).last().map(String::as_str),
        Some("yardd: Surveyor marked this thread done")
    );
}

#[test]
fn a_role_started_thread_closes_by_the_same_conditions() {
    let (store, _) = store();
    // Flywheel started it, to surveyor; the note waits on surveyor.
    let root = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    board(store.close_topic(root, "surveyor", None), WAITS);
    // A reply to everyone waits on no one: the author closes.
    store.new_post(&reply("surveyor", root)).unwrap();
    store.close_topic(root, "flywheel", None).unwrap();
    assert_eq!(
        events(&store, root).last().map(String::as_str),
        Some("yardd: Flywheel marked this thread done")
    );
}

#[test]
fn a_role_that_is_not_subscribed_may_not_finish_the_owners_thread() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store.new_post(&reply("surveyor", root)).unwrap();
    assert!(matches!(
        store.close_topic(root, "flywheel", None),
        Err(StoreError::MayNotClose { name, topic }) if name == "flywheel" && topic == root
    ));
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn an_idle_owner_topic_is_closed_by_yardd_unless_a_question_is_open() {
    let (store, clock) = store();
    let idle = store.new_post(&note("owner", "surveyor")).unwrap().id;
    let roles = store.new_post(&note("surveyor", "flywheel")).unwrap().id;
    let asking = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store
        .new_post(&question("owner", "surveyor", Some(asking)))
        .unwrap();
    clock.advance(Duration::from_secs(13 * 24 * 3600));
    assert!(store.idle_close(14).unwrap().is_empty());
    // An event does not reset the clock.
    let topic = store.topic(idle).unwrap();
    store
        .topic_event(&topic.root, None, "an event".to_string())
        .unwrap();
    clock.advance(Duration::from_secs(15 * 24 * 3600));
    store.new_post_tagged(&reply("owner", roles), &[]).unwrap();
    let fresh = store.new_post(&note("owner", "flywheel")).unwrap().id;
    let closed = store.idle_close(14).unwrap();
    assert_eq!(closed.len(), 1);
    assert_eq!(
        (closed[0].sender.as_str(), closed[0].topic),
        ("yardd", Some(idle))
    );
    for open in [roles, asking, fresh] {
        assert!(store.topic(open).unwrap().open, "{open}");
    }
}

#[test]
fn the_idle_sweep_closes_nothing_at_zero_days() {
    let (store, clock) = store();
    let idle = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_secs(400 * 24 * 3600));
    assert!(store.idle_close(0).unwrap().is_empty());
    assert!(store.topic(idle).unwrap().open);
    assert_eq!(store.idle_close(14).unwrap().len(), 1, "on when set");
}

#[test]
fn a_reopen_written_as_unarchived_still_reopens() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    let close = store.close_topic(root, "owner", None).unwrap();
    let topic = store.topic(root).unwrap();
    store
        .topic_event(&topic.root, Some(close.id), OWNER_UNARCHIVED.to_string())
        .unwrap();
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn a_reopen_opens_the_topic_and_keeps_its_posts_and_subscribers() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store
        .new_post_tagged(&reply("owner", root), &names(&["flywheel"]))
        .unwrap();
    let close = store.close_topic(root, "owner", None).unwrap();
    let event = store.reopen_topic(root, "owner", None).unwrap();
    assert_eq!(event.body, "The owner reopened this thread");
    assert_eq!(
        (event.kind, event.sender.as_str(), event.reply_to),
        (PostKind::Event, "yardd", Some(close.id))
    );
    // It starts no role.
    assert!(store.post_activations(&event).unwrap().is_empty());
    let topic = store.topic(root).unwrap();
    assert!(topic.open);
    // Nothing in it needs anyone.
    assert!(topic.needs("surveyor").is_none() && topic.needs("owner").is_none());
    assert_eq!(
        topic
            .replies
            .iter()
            .map(|post| post.kind)
            .collect::<Vec<_>>(),
        [PostKind::Reply, PostKind::Closed, PostKind::Event]
    );
    assert_eq!(
        store.subscribers(root).unwrap(),
        names(&["flywheel", "owner", "surveyor"])
    );
    assert!(
        store
            .open_topics("surveyor")
            .unwrap()
            .iter()
            .any(|t| t.root.id == root)
    );
    assert!(store.closed_topics("surveyor").unwrap().is_empty());
    // A post after the reopen is folded as usual.
    store
        .new_post_tagged(&reply("owner", root), &names(&["switchyard"]))
        .unwrap();
    assert!(
        store
            .topic(root)
            .unwrap()
            .waiting_on("switchyard")
            .is_some()
    );
    // It closes again, and the newest close is what a reopen answers.
    let again = store.close_topic(root, "owner", None).unwrap();
    assert!(!store.topic(root).unwrap().open);
    let event = store.reopen_topic(root, "owner", None).unwrap();
    assert_eq!(event.reply_to, Some(again.id));
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn a_question_open_at_the_close_needs_its_addressee_again_and_an_answered_one_does_not() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    let answered = store
        .new_post(&question("owner", "surveyor", Some(root)))
        .unwrap()
        .id;
    store.new_post(&answer("surveyor", answered)).unwrap();
    store
        .new_post(&question("surveyor", "owner", Some(root)))
        .unwrap();
    store.close_topic(root, "owner", None).unwrap();
    store.reopen_topic(root, "owner", None).unwrap();
    assert!(store.topic(root).unwrap().needs("owner").is_some());
    // A root question closed unanswered needs the owner again too.
    let asked = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap()
        .id;
    store.close_topic(asked, "owner", None).unwrap();
    store.reopen_topic(asked, "owner", None).unwrap();
    assert!(store.topic(asked).unwrap().needs("owner").is_some());
    // A root question answered stays answered: the topic opens and
    // needs no one.
    let done = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap()
        .id;
    store.new_post(&answer("owner", done)).unwrap();
    store.reopen_topic(done, "owner", None).unwrap();
    let topic = store.topic(done).unwrap();
    assert!(topic.open);
    assert!(topic.needs("owner").is_none());
}

#[test]
fn reopening_an_open_topic_or_unsubscribed_or_without_why_is_refused() {
    let (store, _) = store();
    let root = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    assert!(matches!(
        store.reopen_topic(root, "owner", None),
        Err(StoreError::TopicOpen(id)) if id == root
    ));
    store.close_topic(root, "flywheel", None).unwrap();
    assert!(matches!(
        store.reopen_topic(root, "switchyard", Some("why")),
        Err(StoreError::NotAParty { .. })
    ));
    for why in [None, Some(""), Some("  ")] {
        assert!(matches!(
            store.reopen_topic(root, "surveyor", why),
            Err(StoreError::BlankWhy)
        ));
    }
    board(
        store.reopen_topic(root, "stranger", Some("why")),
        "only a configured role or the owner",
    );
    assert!(!store.topic(root).unwrap().open);
    let event = store
        .reopen_topic(root, "surveyor", Some("the fix did not hold"))
        .unwrap();
    assert_eq!(
        event.body,
        "Surveyor reopened this thread: the fix did not hold"
    );
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn an_answered_root_question_takes_no_second_answer_after_a_reopen() {
    let (store, _) = store();
    let root = store
        .new_post(&question("flywheel", "surveyor", None))
        .unwrap()
        .id;
    let first = store.new_post(&answer("surveyor", root)).unwrap();
    store.reopen_topic(root, "owner", None).unwrap();
    let error = store.new_post(&answer("surveyor", root)).unwrap_err();
    assert!(error.to_string().contains("answered already"), "{error}");
    let topic = store.topic(root).unwrap();
    assert!(topic.open);
    assert!(topic.needs("surveyor").is_none());
    assert_eq!(
        topic
            .replies
            .iter()
            .filter(|post| post.kind == PostKind::Answer)
            .map(|post| post.id)
            .collect::<Vec<_>>(),
        [first.id]
    );
}

#[test]
fn a_question_to_all_open_at_the_close_is_open_again() {
    let (store, _) = store();
    let root = store.new_post(&question("owner", "all", None)).unwrap().id;
    assert!(store.topic(root).unwrap().needs("all").is_some());
    store.close_topic(root, "owner", None).unwrap();
    store.reopen_topic(root, "owner", None).unwrap();
    assert!(store.topic(root).unwrap().needs("all").is_some());
    // A note to all is a hand-off the close settled.
    let note = store.new_post(&note("owner", "all")).unwrap().id;
    store.close_topic(note, "owner", None).unwrap();
    store.reopen_topic(note, "owner", None).unwrap();
    assert!(store.topic(note).unwrap().needs("all").is_none());
}

#[test]
fn a_reopen_restarts_the_idle_clock() {
    let (store, clock) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_secs(15 * 24 * 3600));
    assert_eq!(store.idle_close(14).unwrap().len(), 1);
    clock.advance(Duration::from_secs(30 * 24 * 3600));
    store.reopen_topic(root, "owner", None).unwrap();
    assert!(store.idle_close(14).unwrap().is_empty());
    assert!(store.topic(root).unwrap().open);
    clock.advance(Duration::from_secs(13 * 24 * 3600));
    assert!(store.idle_close(14).unwrap().is_empty());
    clock.advance(Duration::from_secs(2 * 24 * 3600));
    assert_eq!(store.idle_close(14).unwrap().len(), 1);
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
fn a_root_answer_closes_only_for_one_who_may_close() {
    let (store, _) = store();
    // A role may not answer, and so close, a question the owner started.
    let owners = store
        .new_post(&question("owner", "surveyor", None))
        .unwrap();
    assert!(matches!(
        store.new_post(&answer("surveyor", owners.id)),
        Err(StoreError::MayNotClose { .. })
    ));
    assert!(store.topic(owners.id).unwrap().open);
    store.new_post(&answer("owner", owners.id)).unwrap();
    assert!(!store.topic(owners.id).unwrap().open);
    // In a topic of three, only the root's author or the owner may.
    let asked = store
        .new_post(&question("flywheel", "surveyor", None))
        .unwrap();
    store
        .new_post_tagged(&reply("flywheel", asked.id), &names(&["switchyard"]))
        .unwrap();
    for who in ["switchyard", "surveyor"] {
        assert!(
            matches!(
                store.new_post(&answer(who, asked.id)),
                Err(StoreError::MayNotClose { .. })
            ),
            "{who}"
        );
    }
    assert!(store.topic(asked.id).unwrap().open);
    store.new_post(&answer("owner", asked.id)).unwrap();
    assert!(!store.topic(asked.id).unwrap().open);
    // In a topic of two, the recipient still answers and closes.
    let two = store
        .new_post(&question("flywheel", "surveyor", None))
        .unwrap();
    store.new_post(&answer("surveyor", two.id)).unwrap();
    assert!(!store.topic(two.id).unwrap().open);
}

#[test]
fn idle_close_rechecks_inactivity_under_the_write_lock() {
    let (store, clock) = store();
    let id = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_secs(15 * 24 * 3600));
    assert_eq!(store.idle_candidates(14, None).unwrap(), [id]);
    // A reply lands after the candidate was chosen.
    store.new_post(&reply("owner", id)).unwrap();
    assert!(store.close_if_idle(id, 14).unwrap().is_none());
    assert!(store.topic(id).unwrap().open);
    assert!(store.idle_close(14).unwrap().is_empty());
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

#[test]
fn a_question_is_not_run_through_tag_admission() {
    let (store, clock) = store();
    // A lane in a topic for `all` asks a role that is a member.
    let all = store.new_post(&note("surveyor", "all")).unwrap().id;
    store.new_post(&reply("lane-t-1", all)).unwrap();
    let asked = store
        .new_post(&question("lane-t-1", "surveyor", Some(all)))
        .unwrap();
    assert_eq!(asked.topic, Some(all));
    // A name that is no role or owner is still refused.
    board(
        store.new_post(&question("lane-t-1", "lane-t-1", Some(all))),
        "not a configured role",
    );
    // A role asks an activating role with no budget: a question is no
    // tag, and the post starts no activation (ticket 21).
    let routing = crate::store::ParkRouting {
        unbudgeted: names(&["flywheel"]),
        ..Default::default()
    };
    let store = store.with_routing(routing);
    clock.advance(Duration::from_millis(1));
    let other = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store
        .new_post(&question("surveyor", "flywheel", Some(other)))
        .unwrap();
    // A tag of it stays refused.
    board(
        store.new_post_tagged(&reply("surveyor", other), &names(&["flywheel"])),
        "max_tokens_per_day",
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
            kind: PostKind::Report,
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
            decision: None,
            headline: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })
        .unwrap();
    for role in ["flywheel", "switchyard"] {
        assert_eq!(read_for(&store, role), vec![report.id, due.id], "{role}");
    }
}
