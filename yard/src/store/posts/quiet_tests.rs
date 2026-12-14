use std::time::Duration;

use super::*;
use crate::store::ParkRouting;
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
        body: "noted".to_string(),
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

fn quiet(store: &Store, new: &NewPost) -> Result<Post, StoreError> {
    store.write_post(new, &[], &[], None, (None, None), None, true)
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn refused(why: Result<Post, StoreError>, has: &str) {
    assert!(
        matches!(&why, Err(StoreError::Board(text)) if text.contains("--quiet") && text.contains(has)),
        "{why:?} should name --quiet and say {has:?}"
    );
}

/// surveyor and switchyard start activations; flywheel does too, with
/// no daily budget.
fn routing() -> ParkRouting {
    ParkRouting {
        starting: names(&["surveyor", "flywheel", "switchyard"]),
        unbudgeted: names(&["flywheel"]),
        budgeted: names(&["surveyor", "switchyard"]),
        ..Default::default()
    }
}

#[test]
fn a_quiet_reply_goes_to_all_and_changes_no_ones_owing_in_a_topic_of_two_and_of_three() {
    let (store, clock) = store();
    let store = store.with_routing(routing());
    // Two members: surveyor's note leaves switchyard owing; surveyor's
    // quiet line after it leaves that as it was.
    let two = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    assert_eq!(
        store.topic(two).unwrap().owes.as_deref(),
        Some("switchyard")
    );
    let line = quiet(&store, &reply("surveyor", two)).unwrap();
    assert_eq!((line.addressee.as_str(), line.quiet), ("all", true));
    assert!(store.post(line.id).unwrap().quiet);
    assert_eq!(
        store.topic(two).unwrap().owes.as_deref(),
        Some("switchyard")
    );
    assert_eq!(
        store.members(two).unwrap(),
        names(&["surveyor", "switchyard"])
    );
    assert!(store.post_activations(&line).is_empty());
    // `--to all` is the derived addressee, so it is accepted; another is not.
    let to_all = NewPost {
        addressee: Some("all".into()),
        ..reply("surveyor", two)
    };
    quiet(&store, &to_all).unwrap();
    let to_other = NewPost {
        addressee: Some("switchyard".into()),
        ..reply("surveyor", two)
    };
    assert!(quiet(&store, &to_other).is_err());
    // The one owed writes a quiet line: it clears nothing, so it still
    // owes, and the line makes no one else owe.
    quiet(&store, &reply("switchyard", two)).unwrap();
    assert_eq!(
        store.topic(two).unwrap().owes.as_deref(),
        Some("switchyard")
    );
    // A line that is not quiet clears it.
    store.new_post(&reply("switchyard", two)).unwrap();
    assert_eq!(store.topic(two).unwrap().owes.as_deref(), Some("surveyor"));

    // Three members: the owner's note to surveyor, who tags switchyard.
    let three = store.new_post(&note("owner", "surveyor")).unwrap().id;
    clock.advance(Duration::from_millis(1));
    store
        .new_post_tagged(&reply("surveyor", three), &names(&["switchyard"]), &[])
        .unwrap();
    let before = store.topic(three).unwrap().owes;
    assert_eq!(before.as_deref(), Some("switchyard"));
    let line = quiet(&store, &reply("surveyor", three)).unwrap();
    assert_eq!(line.addressee, "all");
    assert_eq!(store.topic(three).unwrap().owes, before);
    assert!(store.post_activations(&line).is_empty());
}

#[test]
fn quiet_is_refused_off_a_reply_with_a_tag_from_a_lane_or_the_owner_and_naming_the_flag() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    refused(
        store.write_post(
            &reply("surveyor", root),
            &names(&["switchyard"]),
            &[],
            None,
            (None, None),
            None,
            true,
        ),
        "--tag",
    );
    refused(
        quiet(&store, &question("surveyor", "switchyard", None)),
        "question",
    );
    refused(
        quiet(&store, &question("surveyor", "switchyard", Some(root))),
        "question",
    );
    // A root is a note or a question, never a reply.
    refused(quiet(&store, &note("surveyor", "switchyard")), "note");
    let lane_topic = store.new_post(&note("surveyor", "all")).unwrap().id;
    refused(quiet(&store, &reply("lane-7", lane_topic)), "lane");
    refused(quiet(&store, &reply("owner", root)), "owner");
    // Nothing was written by a refusal.
    assert!(store.topic(root).unwrap().replies.is_empty());
    assert!(store.topic(lane_topic).unwrap().replies.is_empty());
}

#[test]
fn quiet_is_refused_on_a_question_and_while_a_question_to_the_writer_is_unanswered() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    // A root question: its addressee may not reply to it quietly.
    let asked = store
        .new_post(&question("surveyor", "switchyard", None))
        .unwrap()
        .id;
    refused(quiet(&store, &reply("switchyard", asked)), "question");
    // A question inside a topic, to someone else: no quiet reply to it.
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let inner = store
        .new_post(&question("switchyard", "owner", Some(root)))
        .unwrap()
        .id;
    refused(quiet(&store, &reply("surveyor", inner)), "question");
    // But a quiet line elsewhere in it is fine for surveyor, who owes no answer.
    quiet(&store, &reply("surveyor", root)).unwrap();
    // A question to surveyor in the topic blocks surveyor's quiet line
    // anywhere in it until it is answered.
    let to_surveyor = store
        .new_post(&question("switchyard", "surveyor", Some(root)))
        .unwrap()
        .id;
    refused(quiet(&store, &reply("surveyor", root)), "unanswered");
    store
        .new_post(&NewPost {
            kind: PostKind::Answer,
            body: "A".into(),
            ..reply("surveyor", to_surveyor)
        })
        .unwrap();
    quiet(&store, &reply("surveyor", root)).unwrap();
}

#[test]
fn quiet_without_a_post_to_reply_to_is_refused_naming_the_flag() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let bare = NewPost {
        reply_to: None,
        ..reply("surveyor", 1)
    };
    refused(quiet(&store, &bare), "--reply-to");
}

#[test]
fn a_question_in_a_topic_to_a_new_member_with_no_budget_is_stored_and_starts_nothing() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    assert!(
        !store
            .members(root)
            .unwrap()
            .contains(&"flywheel".to_string())
    );
    let asked = store
        .new_post(&question("surveyor", "flywheel", Some(root)))
        .unwrap();
    assert_eq!(
        store.post_activations(&asked),
        [PostActivation::Unbudgeted("flywheel".into())]
    );
    assert!(
        store
            .members(root)
            .unwrap()
            .contains(&"flywheel".to_string())
    );
    // The same question once flywheel is a member behaves the same.
    let again = store
        .new_post(&question("switchyard", "flywheel", Some(root)))
        .unwrap();
    assert_eq!(
        store.post_activations(&again),
        [PostActivation::Unbudgeted("flywheel".into())]
    );
    assert_eq!(store.unstarted().unwrap()[0].count, 2);
}

#[test]
fn trouble_keeps_the_decision_made_when_the_post_was_written() {
    let (store, _) = store();
    // Written while flywheel had a budget: it started, so it never counts.
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    let store = store.with_routing(budgeted);
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    let store = store.with_routing(routing());
    assert!(store.unstarted().unwrap().is_empty());
    // Written without one: it counts; a budget forgets it, and taking
    // the budget away again does not bring it back.
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    let store = store.with_routing(budgeted);
    assert!(store.unstarted().unwrap().is_empty());
    assert!(
        store
            .with_routing(routing())
            .unstarted()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_roles_post_to_a_role_with_no_budget_starts_none_and_the_owners_starts_it() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let roles = store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(
        store.post_activations(&roles),
        [PostActivation::Unbudgeted("flywheel".into())]
    );
    let owners = NewPost {
        body: "the same".into(),
        ..note("owner", "flywheel")
    };
    let owners = store.new_post(&owners).unwrap();
    assert_eq!(
        store.post_activations(&owners),
        [PostActivation::Starts("flywheel".into())]
    );
    // A role with a budget starts; a long session (no table) is never
    // started by yardd; a post to oneself starts nothing.
    let budgeted = store.new_post(&note("surveyor", "switchyard")).unwrap();
    assert_eq!(
        store.post_activations(&budgeted),
        [PostActivation::Starts("switchyard".into())]
    );
    let long = store.new_post(&note("surveyor", "design")).unwrap();
    assert!(store.post_activations(&long).is_empty());
    // The owner's tag starts each tagged role once; a copy starts none.
    let tagged = store
        .new_post_tagged(
            &reply("owner", owners.id),
            &names(&["flywheel", "switchyard"]),
            &names(&["surveyor"]),
        )
        .unwrap();
    assert_eq!(
        store.post_activations(&tagged),
        [
            PostActivation::Starts("flywheel".into()),
            PostActivation::Starts("switchyard".into())
        ]
    );
}

#[test]
fn unstarted_counts_posts_to_a_role_with_no_budget_until_it_writes_in_their_topic() {
    let (store, clock) = store();
    let store = store.with_routing(routing());
    assert!(store.unstarted().unwrap().is_empty());
    let first = store.new_post(&note("surveyor", "flywheel")).unwrap();
    clock.advance(Duration::from_millis(5));
    let second = store.new_post(&note("switchyard", "flywheel")).unwrap();
    // The owner's post started flywheel, so it does not count.
    store.new_post(&note("owner", "flywheel")).unwrap();
    let unstarted = store.unstarted().unwrap();
    assert_eq!(
        unstarted,
        [Unstarted {
            role: "flywheel".into(),
            count: 2,
            since: first.at,
        }]
    );
    // flywheel writes in the first topic: that post stops counting.
    store.new_post(&reply("flywheel", first.id)).unwrap();
    let unstarted = store.unstarted().unwrap();
    assert_eq!((unstarted[0].count, unstarted[0].since), (1, second.at));
    store.new_post(&reply("flywheel", second.id)).unwrap();
    assert!(store.unstarted().unwrap().is_empty());
    // A budget clears it whatever is stored.
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    assert!(store.with_routing(budgeted).unstarted().unwrap().is_empty());
}

#[test]
fn a_quiet_reply_with_a_copy_is_refused_so_the_owing_of_all_stays() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    // The author alone in a topic for `all`: `all` owes. A copy would
    // make two more members and take that away.
    let root = store.new_post(&note("surveyor", "all")).unwrap().id;
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
    refused(
        store.write_post(
            &reply("surveyor", root),
            &[],
            &names(&["switchyard", "flywheel"]),
            None,
            (None, None),
            None,
            true,
        ),
        "--cc",
    );
    assert_eq!(store.topic(root).unwrap().owes.as_deref(), Some("all"));
    assert_eq!(store.members(root).unwrap(), names(&["surveyor"]));
}

#[test]
fn a_role_with_activations_off_keeps_its_unstarted_posts_until_it_gets_a_budget() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    // flywheel's activations go off: no budget was given, so nothing is
    // forgotten, and it is left out while it does not activate.
    let off = ParkRouting {
        starting: names(&["surveyor", "switchyard"]),
        unbudgeted: Vec::new(),
        ..routing()
    };
    let store = store.with_routing(off);
    assert!(store.unstarted().unwrap().is_empty());
    // Back on with no budget: the post still counts.
    let store = store.with_routing(routing());
    assert_eq!(store.unstarted().unwrap()[0].count, 1);
}

#[test]
fn a_budget_given_while_activations_are_off_forgets_the_history_for_good() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    // flywheel's activations go off and it gets a budget in the same
    // config: the history is forgotten though it does not activate.
    let off_with_budget = ParkRouting {
        starting: names(&["surveyor", "switchyard"]),
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    let store = store.with_routing(off_with_budget);
    assert!(store.unstarted().unwrap().is_empty());
    // The budget goes and activations come back: nothing returns.
    let store = store.with_routing(routing());
    assert!(store.unstarted().unwrap().is_empty());
}

#[test]
fn a_failed_forgetting_is_an_error_not_a_budget_that_forgot() {
    let dir = crate::testing::TempDir::new("forget", "routing");
    let path = dir.join("yard.db");
    let _ = std::fs::remove_file(&path);
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&path, clock.clone())
        .unwrap()
        .with_routing(routing());
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    // Another connection holds the write lock.
    let other = rusqlite::Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    store.conn.busy_timeout(Duration::ZERO).unwrap();
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    assert!(store.try_with_routing(budgeted).is_err());
    other.execute_batch("ROLLBACK").unwrap();
    // The entry is still there for the store that did not forget it.
    let store = Store::open(&path, clock).unwrap().with_routing(routing());
    assert_eq!(store.unstarted().unwrap().len(), 1);
}
