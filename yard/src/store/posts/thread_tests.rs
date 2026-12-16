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
        .new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]), &[])
        .unwrap();
    (root, tagged)
}

#[test]
fn a_root_starts_with_its_author_and_addressee_and_no_event() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    assert_eq!(store.members(root).unwrap(), names(&["owner", "surveyor"]));
    assert!(events(&store, root).is_empty());
    let all = store.new_post(&note("surveyor", "all")).unwrap().id;
    assert_eq!(store.members(all).unwrap(), names(&["surveyor"]));
    // A topic for `all` takes a reply from anyone, a lane included, who
    // joins by writing and with no event.
    store.new_post(&reply("lane-t-1", all)).unwrap();
    assert_eq!(
        store.members(all).unwrap(),
        names(&["lane-t-1", "surveyor"])
    );
    assert!(events(&store, all).is_empty());
}

#[test]
fn a_tag_and_a_copy_add_members_are_stored_and_write_an_event() {
    let (store, clock) = store();
    let (root, tagged) = three(&store, &clock);
    assert_eq!(tagged.tags, names(&["flywheel"]));
    assert_eq!(store.post(tagged.id).unwrap().tags, names(&["flywheel"]));
    clock.advance(Duration::from_millis(1));
    let copied = store
        .new_post_tagged(&reply("owner", root), &[], &names(&["switchyard"]))
        .unwrap();
    assert_eq!(store.post(copied.id).unwrap().cc, names(&["switchyard"]));
    assert_eq!(
        store.members(root).unwrap(),
        names(&["owner", "surveyor", "flywheel", "switchyard"])
    );
    assert_eq!(
        events(&store, root),
        [
            "yardd: flywheel added by surveyor",
            "yardd: switchyard added by owner"
        ]
    );
    // Tagging a member again adds no event.
    store
        .new_post_tagged(&reply("owner", root), &names(&["flywheel"]), &[])
        .unwrap();
    assert_eq!(events(&store, root).len(), 2);
}

#[test]
fn a_tag_or_copy_from_a_lane_a_non_member_or_of_an_unknown_name_is_refused_with_the_post() {
    let (store, _) = store();
    let all = store.new_post(&note("surveyor", "all")).unwrap().id;
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    let before = store.topic(root).unwrap().replies.len();
    board(
        store.new_post_tagged(&reply("lane-t-1", all), &names(&["flywheel"]), &[]),
        "only a role or the owner",
    );
    board(
        store.new_post_tagged(&reply("lane-t-1", all), &[], &names(&["flywheel"])),
        "only a role or the owner",
    );
    assert!(matches!(
        store.new_post_tagged(&reply("flywheel", root), &[], &names(&["switchyard"])),
        Err(StoreError::NotAParty { .. })
    ));
    board(
        store.new_post_tagged(&reply("surveyor", root), &names(&["nobody"]), &[]),
        "not a configured role or owner",
    );
    // On a root its author is a member, but the root of no topic takes
    // neither.
    let report = NewPost {
        kind: PostKind::Report,
        ..note("surveyor", "all")
    };
    board(
        store.new_post_tagged(&report, &names(&["flywheel"]), &[]),
        "valid only on a topic root or a reply",
    );
    assert_eq!(store.topic(root).unwrap().replies.len(), before);
    assert_eq!(store.topic(all).unwrap().replies.len(), 0);
    assert_eq!(store.members(root).unwrap(), names(&["owner", "surveyor"]));
    // `@name` in a body does nothing.
    let at = NewPost {
        body: "@flywheel see this".to_string(),
        ..reply("surveyor", root)
    };
    assert!(store.new_post(&at).unwrap().tags.is_empty());
    assert_eq!(store.members(root).unwrap(), names(&["owner", "surveyor"]));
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
    let refused = store.new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]), &[]);
    board(refused, "role flywheel");
    let again = store.new_post_tagged(&reply("surveyor", root), &names(&["flywheel"]), &[]);
    board(again, "max_tokens_per_day");
    // A copy starts nothing, so it is not refused.
    store
        .new_post_tagged(&reply("surveyor", root), &[], &names(&["flywheel"]))
        .unwrap();
    let other = store.new_post(&note("owner", "switchyard")).unwrap().id;
    let owners = store
        .new_post_tagged(&reply("owner", other), &names(&["flywheel"]), &[])
        .unwrap();
    assert_eq!(store.post(owners.id).unwrap().tags, names(&["flywheel"]));
}

#[test]
fn owes_is_a_set_and_an_unanswered_question_is_owed_through_later_replies() {
    let (store, _) = store();
    let asked = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap()
        .id;
    let owes = |store: &Store| store.topic(asked).unwrap().owes;
    assert_eq!(owes(&store).as_deref(), Some("owner"));
    store.new_post(&reply("owner", asked)).unwrap();
    // Ties in join order break by name.
    assert_eq!(owes(&store).as_deref(), Some("owner,surveyor"));
    store.new_post(&reply("owner", asked)).unwrap();
    assert_eq!(owes(&store).as_deref(), Some("owner,surveyor"));
    store.new_post(&reply("surveyor", asked)).unwrap();
    assert_eq!(owes(&store).as_deref(), Some("owner"));
}

#[test]
fn with_three_members_a_reply_goes_to_all_and_a_copy_changes_no_owing() {
    let (store, clock) = store();
    let (root, tagged) = three(&store, &clock);
    // The tag brings in a third member, so the line that carries it goes
    // to `all` and only the tagged role owes (console-api.md ticket 16).
    assert_eq!(tagged.addressee, "all");
    let topic = store.topic(root).unwrap();
    // The tagged reply goes to `all`; only the tagged role owes.
    assert_eq!(topic.owes.as_deref(), Some("flywheel"));
    let from_flywheel = store
        .new_post_tagged(&reply("flywheel", root), &names(&["owner"]), &[])
        .unwrap();
    assert_eq!(from_flywheel.addressee, "all");
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("owner"));
    store
        .new_post_tagged(&reply("surveyor", root), &[], &names(&["switchyard"]))
        .unwrap();
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("owner"));
    store.new_post(&reply("owner", root)).unwrap();
    // A reply to `all` in a topic of three or more makes no one owe.
    assert_eq!(store.topic(root).unwrap().owes, None);
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn a_copy_in_a_two_member_thread_does_not_make_the_reply_go_to_all_and_a_tag_does() {
    let (store, clock) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_millis(1));
    // A copy joins flywheel but is not a name the reply is addressed to:
    // the reply stays addressed to the owner, and nobody owes.
    let copied = store
        .new_post_tagged(&reply("surveyor", root), &[], &names(&["flywheel"]))
        .unwrap();
    assert_eq!(copied.addressee, "owner");
    let topic = store.topic(root).unwrap();
    assert_eq!(topic.owes, None);
    assert!(
        store
            .members(root)
            .unwrap()
            .contains(&"flywheel".to_string())
    );

    // The same reply with a tag instead goes to all, and the tagged role owes.
    let other = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_millis(1));
    let tagged = store
        .new_post_tagged(&reply("surveyor", other), &names(&["flywheel"]), &[])
        .unwrap();
    assert_eq!(tagged.addressee, "all");
    let topic = store.topic(other).unwrap();
    assert_eq!(topic.owes.as_deref(), Some("flywheel"));
}

#[test]
fn a_question_inside_a_topic_is_answered_without_closing_it() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    let asked = store
        .new_post(&question("surveyor", "flywheel", Some(root)))
        .unwrap();
    assert_eq!(asked.topic, Some(root));
    assert!(store.topic(root).unwrap().owed_by("flywheel"));
    // Its addressee or the owner answers it.
    assert!(matches!(
        store.new_post(&answer("surveyor", asked.id)),
        Err(StoreError::Board(_))
    ));
    let answered = store.new_post(&answer("flywheel", asked.id)).unwrap();
    // Addressed to the question's author, who then owes.
    assert_eq!(answered.addressee, "surveyor");
    let topic = store.topic(root).unwrap();
    assert!(topic.open);
    assert!(topic.owed_by("surveyor") && !topic.owed_by("flywheel"));
    board(
        store.new_post(&answer("owner", asked.id)),
        "answered already",
    );
    // A question to a role that is no member brings it in, with an event.
    store
        .new_post(&question("owner", "switchyard", Some(root)))
        .unwrap();
    assert!(
        store
            .members(root)
            .unwrap()
            .contains(&"switchyard".to_string())
    );
    assert_eq!(
        events(&store, root).last().unwrap(),
        "yardd: switchyard added by owner"
    );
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
fn the_owner_joins_any_topic_by_replying_and_a_role_may_not() {
    let (store, clock) = store();
    let between = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    assert!(matches!(
        store.new_post(&reply("switchyard", between)),
        Err(StoreError::NotAParty { .. })
    ));
    // The owner's first reply may tag, and writes no event of its own.
    clock.advance(Duration::from_millis(1));
    store
        .new_post_tagged(&reply("owner", between), &names(&["switchyard"]), &[])
        .unwrap();
    assert_eq!(
        store.members(between).unwrap(),
        names(&["flywheel", "surveyor", "owner", "switchyard"])
    );
    assert_eq!(
        events(&store, between),
        ["yardd: switchyard added by owner"]
    );
}

#[test]
fn closing_follows_the_table() {
    let (store, _) = store();
    // The owner started it: a role not in it may not close it, and its
    // recipient not while it owes a reply.
    let owners = store.new_post(&note("owner", "surveyor")).unwrap().id;
    assert!(matches!(
        store.close_topic(owners, "flywheel", None),
        Err(StoreError::MayNotClose { .. })
    ));
    board(
        store.close_topic(owners, "surveyor", None),
        "you owe a reply in it",
    );
    store.close_topic(owners, "owner", None).unwrap();
    // Two names: the author or the recipient.
    let two = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    store.new_post(&reply("surveyor", two)).unwrap();
    store.close_topic(two, "surveyor", None).unwrap();
    // Three or more: the author, or the owner, or a member owing nothing.
    let many = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    store
        .new_post_tagged(&reply("flywheel", many), &names(&["switchyard"]), &[])
        .unwrap();
    board(
        store.close_topic(many, "surveyor", None),
        "you owe a reply in it",
    );
    assert!(matches!(
        store.close_topic(many, "reviewer", None),
        Err(StoreError::MayNotClose { .. })
    ));
    store.close_topic(many, "flywheel", None).unwrap();
    let other = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    store.close_topic(other, "owner", None).unwrap();
}

#[test]
fn a_member_role_finishes_a_thread_the_owner_started_once_nothing_is_owed() {
    let (store, _) = store();
    // It owes a reply: refused.
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    board(
        store.close_topic(root, "surveyor", None),
        "you owe a reply in it",
    );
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
    // Answered, it owes a word back; once it writes, it owes nothing
    // and the close is taken, with the event.
    store.new_post(&answer("owner", asked)).unwrap();
    board(
        store.close_topic(root, "surveyor", None),
        "you owe a reply in it",
    );
    store.new_post(&reply("surveyor", root)).unwrap();
    assert!(!store.topic(root).unwrap().owed_by("surveyor"));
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
fn a_member_role_may_not_finish_a_thread_whose_ticket_is_open() {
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
    assert_eq!(store.topic(root).unwrap().owes, None);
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
    // Flywheel started it, to surveyor; surveyor owes a reply.
    let root = store.new_post(&note("flywheel", "surveyor")).unwrap().id;
    board(
        store.close_topic(root, "surveyor", None),
        "you owe a reply in it",
    );
    store.new_post(&reply("surveyor", root)).unwrap();
    // The author owes the reply now.
    board(
        store.close_topic(root, "flywheel", None),
        "you owe a reply in it",
    );
    store.new_post(&reply("flywheel", root)).unwrap();
    store.new_post(&reply("surveyor", root)).unwrap();
    store.new_post(&reply("flywheel", root)).unwrap();
    store.close_topic(root, "flywheel", None).unwrap();
    assert_eq!(
        events(&store, root).last().map(String::as_str),
        Some("yardd: Flywheel marked this thread done")
    );
}

#[test]
fn a_role_that_is_not_a_member_may_not_finish_the_owners_thread() {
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
    store
        .new_post_tagged(&reply("owner", idle), &[], &names(&["flywheel"]))
        .unwrap();
    clock.advance(Duration::from_secs(15 * 24 * 3600));
    store
        .new_post_tagged(&reply("owner", roles), &[], &[])
        .unwrap();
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
fn a_reopen_opens_the_topic_keeps_its_posts_and_adds_nothing_owed() {
    let (store, _) = store();
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store
        .new_post_tagged(&reply("owner", root), &names(&["flywheel"]), &[])
        .unwrap();
    store.set_muted(root, "owner", true).unwrap();
    let close = store.close_topic(root, "owner", None).unwrap();
    let event = store.reopen_topic(root, "owner", None).unwrap();
    assert_eq!(event.body, "The owner reopened this thread");
    assert_eq!(
        (event.kind, event.sender.as_str(), event.reply_to),
        (PostKind::Event, "yardd", Some(close.id))
    );
    // It starts no role.
    assert!(store.post_activations(&event).is_empty());
    let topic = store.topic(root).unwrap();
    assert!(topic.open);
    // The note to surveyor and the tag of flywheel were settled by the
    // close: nobody owes.
    assert_eq!(topic.owes, None);
    assert_eq!(
        topic
            .replies
            .iter()
            .map(|post| post.kind)
            .collect::<Vec<_>>(),
        [
            PostKind::Reply,
            PostKind::Event,
            PostKind::Closed,
            PostKind::Event
        ]
    );
    assert_eq!(
        store.members(root).unwrap(),
        names(&["flywheel", "owner", "surveyor"])
    );
    assert!(store.muted(root, "owner").unwrap());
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
        .new_post_tagged(&reply("owner", root), &names(&["switchyard"]), &[])
        .unwrap();
    assert_eq!(
        store.topic(root).unwrap().owes.as_deref(),
        Some("switchyard")
    );
    // It closes again, and the newest close is what a reopen answers.
    let again = store.close_topic(root, "owner", None).unwrap();
    assert!(!store.topic(root).unwrap().open);
    let event = store.reopen_topic(root, "owner", None).unwrap();
    assert_eq!(event.reply_to, Some(again.id));
    assert!(store.topic(root).unwrap().open);
}

#[test]
fn a_question_open_at_the_close_is_owed_again_and_an_answered_one_is_not() {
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
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("owner"));
    // A root question closed unanswered is owed again too.
    let asked = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap()
        .id;
    store.close_topic(asked, "owner", None).unwrap();
    store.reopen_topic(asked, "owner", None).unwrap();
    assert_eq!(store.topic(asked).unwrap().owes.as_deref(), Some("owner"));
    // A root question answered stays answered: the topic opens and
    // nobody owes.
    let done = store
        .new_post(&question("surveyor", "owner", None))
        .unwrap()
        .id;
    store.new_post(&answer("owner", done)).unwrap();
    store.reopen_topic(done, "owner", None).unwrap();
    let topic = store.topic(done).unwrap();
    assert!(topic.open);
    assert_eq!(topic.owes, None);
}

#[test]
fn reopening_an_open_topic_or_as_a_non_member_or_without_why_is_refused() {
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
fn a_member_added_to_an_answer_is_not_a_reopen() {
    let (store, _) = store();
    // A root question answered with a copy to a new member: the topic is
    // closed, and stays closed for lists, writes and the sweep.
    let root = store
        .new_post(&question("flywheel", "surveyor", None))
        .unwrap()
        .id;
    store
        .new_post_tagged(&answer("surveyor", root), &[], &names(&["switchyard"]))
        .unwrap();
    assert_eq!(
        store.members(root).unwrap(),
        names(&["flywheel", "surveyor", "switchyard"])
    );
    assert!(!store.topic(root).unwrap().open);
    assert!(matches!(
        store.refuse_closed(root),
        Err(StoreError::TopicClosed(_))
    ));
    assert!(store.open_topics("surveyor").unwrap().is_empty());
    // A tag added to the answer to an inner question does not clear an
    // earlier obligation in an open thread.
    let note = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store
        .new_post_tagged(&reply("owner", note), &names(&["flywheel"]), &[])
        .unwrap();
    let inner = store
        .new_post(&question("surveyor", "owner", Some(note)))
        .unwrap()
        .id;
    store
        .new_post_tagged(&answer("owner", inner), &[], &names(&["switchyard"]))
        .unwrap();
    let topic = store.topic(note).unwrap();
    assert!(topic.open);
    assert!(topic.owed_by("flywheel"), "{:?}", topic.owes);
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
    assert_eq!(topic.owes, None);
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
fn a_question_to_all_open_at_the_close_is_owed_again() {
    let (store, _) = store();
    let root = store.new_post(&question("owner", "all", None)).unwrap().id;
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
    store.close_topic(root, "owner", None).unwrap();
    store.reopen_topic(root, "owner", None).unwrap();
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
    // A note to all is a hand-off the close settled.
    let note = store.new_post(&note("owner", "all")).unwrap().id;
    store.close_topic(note, "owner", None).unwrap();
    store.reopen_topic(note, "owner", None).unwrap();
    assert_eq!(store.topic(note).unwrap().owes, None);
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
        .new_post_tagged(&reply("flywheel", asked.id), &[], &names(&["switchyard"]))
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
fn an_all_topic_lists_its_writers_not_the_names_copied_in() {
    let (store, clock) = store();
    let root = store
        .new_post_tagged(&note("surveyor", "all"), &[], &names(&["owner"]))
        .unwrap()
        .id;
    let topic = store.topic(root).unwrap();
    assert_eq!(topic.others("surveyor"), "all");
    assert_eq!(topic.others("owner"), "all");
    clock.advance(Duration::from_millis(1));
    store.new_post(&reply("lane-t-1", root)).unwrap();
    assert_eq!(store.topic(root).unwrap().others("surveyor"), "lane-t-1");
    clock.advance(Duration::from_millis(1));
    store.new_post(&reply("owner", root)).unwrap();
    assert_eq!(
        store.topic(root).unwrap().others("surveyor"),
        "owner,lane-t-1"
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
    // A role asks an activating role with no budget who is a member.
    let routing = crate::store::ParkRouting {
        unbudgeted: names(&["flywheel"]),
        ..Default::default()
    };
    let store = store.with_routing(routing);
    let root = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_millis(1));
    store
        .new_post_tagged(&reply("owner", root), &[], &names(&["flywheel"]))
        .unwrap();
    store
        .new_post(&question("surveyor", "flywheel", Some(root)))
        .unwrap();
    // The same role who is no member is stored too: a question is no
    // tag, and the post starts no activation (ticket 21).
    let other = store.new_post(&note("owner", "surveyor")).unwrap().id;
    store
        .new_post(&question("surveyor", "flywheel", Some(other)))
        .unwrap();
    // A tag of it stays refused.
    board(
        store.new_post_tagged(&reply("surveyor", other), &names(&["flywheel"]), &[]),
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
fn a_reply_to_all_in_a_topic_reaches_only_its_members() {
    let (store, clock) = store();
    // owner, surveyor and flywheel: the tagging reply goes to `all`.
    let (root, tagged) = three(&store, &clock);
    assert_eq!(tagged.addressee, "all");
    clock.advance(Duration::from_millis(1));
    let later = store.new_post(&reply("flywheel", root)).unwrap();
    assert_eq!(later.addressee, "all");
    // switchyard is no member: neither reply reaches it, nor any event,
    // and nothing is picked up for it.
    assert!(read_for(&store, "switchyard").is_empty());
    assert!(picked_up(&store, "switchyard").is_empty());
    // Each member gets both.
    for member in ["owner", "surveyor", "flywheel"] {
        let ids = read_for(&store, member);
        assert!(ids.contains(&tagged.id), "{member}: {ids:?}");
        assert!(ids.contains(&later.id), "{member}: {ids:?}");
    }
    // A pick-up is a role's, of a post it did not write.
    assert!(picked_up(&store, "surveyor").contains(&later.id));
    assert!(picked_up(&store, "flywheel").contains(&tagged.id));
    // `--for all` is unchanged: it lists every post to `all`.
    let all = read_for(&store, "all");
    assert!(all.contains(&tagged.id) && all.contains(&later.id));
    // A reply that tags switchyard reaches it from then on.
    clock.advance(Duration::from_millis(1));
    let tagging = store
        .new_post_tagged(&reply("owner", root), &names(&["switchyard"]), &[])
        .unwrap();
    assert_eq!(tagging.addressee, "all");
    let ids = read_for(&store, "switchyard");
    assert!(ids.contains(&tagging.id), "{ids:?}");
    // switchyard is a role that picks up: its earlier none was the filter.
    assert!(picked_up(&store, "switchyard").contains(&tagging.id));
}

#[test]
fn a_tagged_or_copied_name_gets_the_post_to_all_that_names_it() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    clock.advance(Duration::from_millis(1));
    let copied = store
        .new_post_tagged(&reply("owner", root), &[], &names(&["switchyard"]))
        .unwrap();
    assert_eq!(copied.addressee, "all");
    assert!(read_for(&store, "switchyard").contains(&copied.id));
    // Even were it no member, the post that tags it is for it.
    store
        .conn
        .execute(
            "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
            [root],
        )
        .unwrap();
    // As does the event that says it was added, written once it was in.
    assert_eq!(
        read_for(&store, "switchyard"),
        vec![copied.id, added(&store, root)]
    );
}

/// The id of the event saying switchyard was added to topic `root`.
fn added(store: &Store, root: i64) -> i64 {
    store
        .topic(root)
        .unwrap()
        .replies
        .iter()
        .find(|post| post.kind == PostKind::Event && post.body.starts_with("switchyard added"))
        .unwrap()
        .id
}

#[test]
fn a_tagged_non_member_gets_the_post_independently_of_membership_and_cc() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    clock.advance(Duration::from_millis(1));
    let tagged = store
        .new_post_tagged(&reply("owner", root), &names(&["switchyard"]), &[])
        .unwrap();
    assert_eq!(tagged.addressee, "all");
    store
        .conn
        .execute(
            "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
            [root],
        )
        .unwrap();
    let event = added(&store, root);
    assert_eq!(read_for(&store, "switchyard"), vec![tagged.id, event]);
    assert_eq!(picked_up(&store, "switchyard"), vec![tagged.id, event]);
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
            cc: Vec::new(),
            decision: None,
            headline: None,
            quiet: false,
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

#[test]
fn a_muted_member_still_gets_a_reply_to_all() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    store.set_muted(root, "flywheel", true).unwrap();
    store.set_muted(root, "owner", true).unwrap();
    clock.advance(Duration::from_millis(1));
    let later = store.new_post(&reply("surveyor", root)).unwrap();
    assert_eq!(later.addressee, "all");
    for member in ["flywheel", "owner"] {
        assert!(read_for(&store, member).contains(&later.id), "{member}");
    }
}

#[test]
fn a_post_to_all_stays_for_a_member_who_left_after_it() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    // switchyard subscribes: a member when the post is written.
    store.set_muted(root, "switchyard", false).unwrap();
    clock.advance(Duration::from_millis(1));
    let post = store.new_post(&reply("owner", root)).unwrap();
    assert!(read_for(&store, "switchyard").contains(&post.id));
    store
        .conn
        .execute(
            "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
            [root],
        )
        .unwrap();
    assert!(read_for(&store, "switchyard").contains(&post.id));
}

#[test]
fn a_member_who_joins_after_a_post_to_all_does_not_get_it() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    clock.advance(Duration::from_millis(1));
    let before = store.new_post(&reply("owner", root)).unwrap();
    assert_eq!(before.addressee, "all");
    clock.advance(Duration::from_millis(1));
    store.set_muted(root, "switchyard", false).unwrap();
    assert!(store.is_member(root, "switchyard").unwrap());
    assert!(!read_for(&store, "switchyard").contains(&before.id));
    // A post written once it is a member reaches it.
    clock.advance(Duration::from_millis(1));
    let after = store.new_post(&reply("surveyor", root)).unwrap();
    assert!(read_for(&store, "switchyard").contains(&after.id));
}

#[test]
fn a_post_that_brings_a_name_in_reaches_it_though_it_left_since() {
    let (store, clock) = store();
    let (root, _) = three(&store, &clock);
    clock.advance(Duration::from_millis(1));
    // A question brings its addressee in: it is no tag nor copy.
    let asked = store
        .new_post(&question("owner", "switchyard", Some(root)))
        .unwrap();
    let event = added(&store, root);
    store
        .conn
        .execute(
            "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
            [root],
        )
        .unwrap();
    let ids = read_for(&store, "switchyard");
    assert!(ids.contains(&asked.id) && ids.contains(&event), "{ids:?}");
}

#[test]
fn a_role_configured_after_a_post_to_all_gets_no_backlog_of_it() {
    let (store, clock) = store();
    let report = store
        .new_post(&NewPost {
            kind: PostKind::Report,
            ..note("surveyor", "all")
        })
        .unwrap();
    let mut routing = crate::store::ParkRouting::default();
    routing.roles.push("scout".to_string());
    let store = store.with_routing(routing);
    assert!(!read_for(&store, "scout").contains(&report.id));
    // The roles configured then, the owner and a lane still get it.
    for name in ["flywheel", "owner", "lane-t-1"] {
        assert!(read_for(&store, name).contains(&report.id), "{name}");
    }
    clock.advance(Duration::from_millis(1));
    let later = store
        .new_post(&NewPost {
            kind: PostKind::Report,
            ..note("surveyor", "all")
        })
        .unwrap();
    assert!(read_for(&store, "scout").contains(&later.id));
}

#[test]
fn a_post_to_all_from_before_recipients_were_recorded_is_for_every_name() {
    let (store, _) = store();
    let report = store
        .new_post(&NewPost {
            kind: PostKind::Report,
            ..note("surveyor", "all")
        })
        .unwrap();
    store
        .conn
        .execute("DELETE FROM post_recipients WHERE post = ?1", [report.id])
        .unwrap();
    let mut routing = crate::store::ParkRouting::default();
    routing.roles.push("scout".to_string());
    let store = store.with_routing(routing);
    assert!(read_for(&store, "scout").contains(&report.id));
}

#[test]
fn the_migration_records_a_topic_post_for_its_members_and_the_names_it_tags() {
    let (store, clock) = store();
    let (root, tagged) = three(&store, &clock);
    clock.advance(Duration::from_millis(1));
    let copied = store
        .new_post_tagged(&reply("owner", root), &[], &names(&["switchyard"]))
        .unwrap();
    let report = store
        .new_post(&NewPost {
            kind: PostKind::Report,
            ..note("surveyor", "all")
        })
        .unwrap();
    // A copied name that left since still gets the post that copies it.
    store
        .conn
        .execute(
            "DELETE FROM topic_members WHERE topic = ?1 AND name = 'switchyard'",
            [root],
        )
        .unwrap();
    store
        .conn
        .execute_batch("DROP TABLE post_recipients")
        .unwrap();
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612161200_post_recipients")
        .unwrap();
    store.conn.execute_batch(sql).unwrap();
    let recipients = |post: i64| -> Vec<String> {
        let mut statement = store
            .conn
            .prepare("SELECT name FROM post_recipients WHERE post = ?1 ORDER BY name")
            .unwrap();
        statement
            .query_map([post], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        recipients(tagged.id),
        names(&["flywheel", "owner", "surveyor"])
    );
    assert_eq!(
        recipients(copied.id),
        names(&["flywheel", "owner", "surveyor", "switchyard"])
    );
    // A post to `all` in no topic records nothing, and stays for every name.
    assert!(recipients(report.id).is_empty());
    assert!(read_for(&store, "scout").contains(&report.id));
}
