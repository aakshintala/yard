use std::time::Duration;

use super::*;
use crate::store::NewPost;
use crate::store::testing::store;

fn note(sender: &str, to: &str, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn reply(sender: &str, root: i64, body: &str) -> NewPost {
    NewPost {
        addressee: None,
        kind: PostKind::Post,
        reply_to: Some(root),
        ..note(sender, "all", body)
    }
}

/// A thread from surveyor to flywheel, and its root.
fn thread(store: &Store) -> Post {
    let new = note("surveyor", "flywheel", "Merge is safe\nsecond line");
    store.new_post_headed(&new, &[], "Merge is safe").unwrap()
}

/// An open question of surveyor's to the owner.
fn question(store: &Store) -> Post {
    let new = NewPost {
        kind: PostKind::Question,
        ..note("surveyor", OWNER, "Merge it now?")
    };
    store.new_post_headed(&new, &[], "Merge it now").unwrap()
}

/// A decision of surveyor's to flywheel, `major` or not.
fn decision(store: &Store, major: bool) -> Post {
    let subject = crate::store::testing::ticket(store, "subject", &[]).id;
    let new = NewPost {
        kind: PostKind::Decision,
        ticket: Some(subject),
        ..note("surveyor", "flywheel", "Rule.")
    };
    let reach = crate::store::NewReach {
        major,
        ..Default::default()
    };
    store
        .new_post_with(&new, &[], (None, None), Some(&reach))
        .unwrap()
}

fn chips(store: &Store, post: i64) -> Vec<(String, Vec<String>)> {
    store
        .reactions_on(&[post])
        .unwrap()
        .remove(&post)
        .unwrap_or_default()
        .into_iter()
        .map(|group| (group.emoji, group.by))
        .collect()
}

fn chip(emoji: &str, by: &[&str]) -> (String, Vec<String>) {
    (
        emoji.to_string(),
        by.iter().map(|name| name.to_string()).collect(),
    )
}

fn later(clock: &crate::ports::clock::fake::FakeClock, ms: u64) {
    clock.advance(Duration::from_millis(ms));
}

#[test]
fn one_emoji_or_agreement_is_taken() {
    for emoji in ["+1", "👍", "👍🏽", "👨‍👩‍👧", "🇬🇧", "❤️", "©", "🎉"]
    {
        assert!(check_emoji(emoji).is_ok(), "{emoji:?} should pass");
    }
}

#[test]
fn anything_else_is_refused_in_the_same_words() {
    for emoji in [
        "",
        "ab",
        ":+1:",
        "é",
        "中",
        "👍👍",
        "1\u{fe0f}\u{20e3}",
        "+",
        "a",
        " ",
    ] {
        assert!(
            matches!(check_emoji(emoji), Err(StoreError::Board(ref why)) if why == NOT_ONE_EMOJI),
            "{emoji:?} should be refused"
        );
    }
}

#[test]
fn reactions_are_grouped_by_emoji_in_order_of_first_use() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, 10);
    store.react(root.id, "surveyor", "🎉").unwrap();
    later(&clock, 10);
    store.react(root.id, "surveyor", "+1").unwrap();
    store.react(root.id, "surveyor", "👍").unwrap();
    assert_eq!(
        chips(&store, root.id),
        vec![
            chip("+1", &["flywheel", "surveyor"]),
            chip("🎉", &["surveyor"]),
            chip("👍", &["surveyor"]),
        ]
    );
}

#[test]
fn reacting_twice_or_removing_what_is_not_there_does_nothing() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, 10);
    store.react(root.id, "flywheel", "+1").unwrap();
    assert_eq!(chips(&store, root.id), vec![chip("+1", &["flywheel"])]);
    store.unreact(root.id, "flywheel", "🎉").unwrap();
    store.unreact(root.id, "flywheel", "+1").unwrap();
    store.unreact(root.id, "flywheel", "+1").unwrap();
    assert!(chips(&store, root.id).is_empty());
}

#[test]
fn an_unconfigured_name_is_refused_and_a_reaction_subscribes_no_one() {
    let (store, _) = store();
    let root = thread(&store);
    assert!(matches!(
        store.react(root.id, "stranger", "+1"),
        Err(StoreError::NotAParty { .. })
    ));
    assert!(matches!(
        store.unreact(root.id, "stranger", "+1"),
        Err(StoreError::NotAParty { .. })
    ));
    let subscribers = store.subscribers(root.id).unwrap();
    store.react(root.id, OWNER, "👀").unwrap();
    store.react(root.id, "switchyard", "+1").unwrap();
    assert_eq!(store.subscribers(root.id).unwrap(), subscribers);
}

#[test]
fn a_closed_thread_takes_reactions_and_stays_closed() {
    let (store, _) = store();
    let root = thread(&store);
    store.resolve_topic(root.id, "yardd", Some("done")).unwrap();
    store.react(root.id, "flywheel", "+1").unwrap();
    assert!(!store.topic(root.id).unwrap().open);
    assert_eq!(chips(&store, root.id), vec![chip("+1", &["flywheel"])]);
}

#[test]
fn a_reaction_to_a_reply_is_on_that_reply() {
    let (store, _) = store();
    let root = thread(&store);
    let answer = store.new_post(&reply("flywheel", root.id, "ok")).unwrap();
    store.react(answer.id, "surveyor", "+1").unwrap();
    assert!(chips(&store, root.id).is_empty());
    assert_eq!(chips(&store, answer.id), vec![chip("+1", &["surveyor"])]);
}

#[test]
fn the_author_gets_one_item_five_seconds_after() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, (WINDOW_MS - 1) as u64);
    assert!(store.send_reactions().unwrap().is_empty());
    later(&clock, 1);
    let items = store.send_reactions().unwrap();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.sender, YARDD);
    // The console shows the reaction on the post itself (D-1512-1).
    assert!(item.turn);
    assert_eq!(item.addressee, "surveyor");
    assert_eq!(item.reply_to, Some(root.id));
    assert_eq!(item.topic, None);
    assert_eq!(
        item.body,
        format!(
            "flywheel reacted +1 to your post {}: Merge is safe",
            root.id
        )
    );
    assert!(store.send_reactions().unwrap().is_empty());
}

#[test]
fn several_in_the_window_are_one_item() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, 1_000);
    store.react(root.id, OWNER, "🎉").unwrap();
    later(&clock, 1_000);
    store.react(root.id, "flywheel", "👀").unwrap();
    // The window does not restart: it ends 5 seconds after the first.
    later(&clock, 3_000);
    let items = store.send_reactions().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].body,
        format!(
            "flywheel reacted +1 👀 and {OWNER} reacted 🎉 to your post {}: Merge is safe",
            root.id
        )
    );
}

#[test]
fn three_reactors_are_joined_with_commas_and_a_final_and() {
    let reactors = vec![
        ("a".to_string(), vec!["+1".to_string()]),
        ("b".to_string(), vec!["🎉".to_string()]),
        ("c".to_string(), vec!["👀".to_string(), "❤️".to_string()]),
    ];
    let (store, _) = store();
    let root = thread(&store);
    assert_eq!(
        item_text(&reactors, &root),
        format!(
            "a reacted +1, b reacted 🎉 and c reacted 👀 ❤️ to your post {}: Merge is safe",
            root.id
        )
    );
}

#[test]
fn a_reaction_removed_in_time_sends_none() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, 2_000);
    store.unreact(root.id, "flywheel", "+1").unwrap();
    later(&clock, 3_000);
    assert!(store.send_reactions().unwrap().is_empty());
}

#[test]
fn a_reaction_after_the_item_opens_a_new_window_and_a_removal_sends_nothing() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    assert_eq!(store.send_reactions().unwrap().len(), 1);
    store.unreact(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    assert!(store.send_reactions().unwrap().is_empty());
    store.react(root.id, "flywheel", "🎉").unwrap();
    later(&clock, WINDOW_MS as u64);
    let items = store.send_reactions().unwrap();
    assert_eq!(items.len(), 1);
    assert!(
        items[0].body.starts_with("flywheel reacted 🎉 to"),
        "{}",
        items[0].body
    );
}

#[test]
fn reactions_to_two_posts_are_two_items() {
    let (store, clock) = store();
    let root = thread(&store);
    let second = store.new_post(&reply("surveyor", root.id, "also")).unwrap();
    store.react(root.id, "flywheel", "+1").unwrap();
    store.react(second.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    assert_eq!(store.send_reactions().unwrap().len(), 2);
}

#[test]
fn a_reaction_to_ones_own_post_sends_none() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "surveyor", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    assert!(store.send_reactions().unwrap().is_empty());
}

#[test]
fn a_reaction_to_the_owners_or_yardds_post_is_stored_and_sends_none() {
    let (store, clock) = store();
    let owners = store
        .new_post(&note(OWNER, "surveyor", "please look"))
        .unwrap();
    store.react(owners.id, "surveyor", "+1").unwrap();
    let yardds = store.new_post(&note(YARDD, "flywheel", "merged")).unwrap();
    store.react(yardds.id, "flywheel", "🎉").unwrap();
    later(&clock, WINDOW_MS as u64);
    assert!(store.send_reactions().unwrap().is_empty());
    assert_eq!(chips(&store, owners.id), vec![chip("+1", &["surveyor"])]);
    assert_eq!(chips(&store, yardds.id), vec![chip("🎉", &["flywheel"])]);
}

#[test]
fn a_reaction_to_the_owners_post_dates_the_unread_mark() {
    let (store, clock) = store();
    let owners = store
        .new_post(&note(OWNER, "surveyor", "please look"))
        .unwrap();
    assert_eq!(store.reacted_to_owner_at(owners.id).unwrap(), None);
    store.react(owners.id, OWNER, "👀").unwrap();
    assert_eq!(store.reacted_to_owner_at(owners.id).unwrap(), None);
    later(&clock, 10);
    store.react(owners.id, "surveyor", "+1").unwrap();
    let at = store.now().0;
    assert_eq!(store.reacted_to_owner_at(owners.id).unwrap(), Some(at));
    store.unreact(owners.id, "surveyor", "+1").unwrap();
    assert_eq!(store.reacted_to_owner_at(owners.id).unwrap(), None);
}

/// A store whose surveyor takes activations, waking on `wake_on`.
fn waking(store: Store, wake_on: &[&str]) -> Store {
    let mut routing = crate::store::ParkRouting::default();
    routing.activating.insert(
        "surveyor".to_string(),
        crate::store::Activating {
            wake_on: wake_on.iter().map(|word| word.to_string()).collect(),
            max_parallel: 3,
            max_minutes: 30,
            max_tokens_per_day: Some(1_000_000),
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.with_routing(routing)
}

#[test]
fn the_item_wakes_an_activating_author() {
    let (store, clock) = store();
    let store = waking(store, &[]);
    let root = question(&store);
    let before = store.activations(Some("surveyor"), None).unwrap().len();
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    let item = store.send_reactions().unwrap().remove(0);
    let woken = store.activations(Some("surveyor"), None).unwrap();
    assert_eq!(woken.len(), before + 1);
    assert_eq!(woken.last().unwrap().subject, format!("due:P-{}", item.id));
}

/// F-3424: nothing replies to a reaction, so the wake settles on a clean
/// exit, and a role that posts nothing is neither restarted nor alerted.
#[test]
fn a_woken_author_that_exits_cleanly_without_a_reply_is_settled() {
    let (store, clock) = store();
    let store = waking(store, &[]);
    let root = question(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    store.send_reactions().unwrap();
    let woken = store.activations(Some("surveyor"), None).unwrap();
    let id = woken.last().unwrap().id;
    let ended = store
        .end_activation(
            id,
            crate::store::Exit::Job { succeeded: true },
            &crate::store::Ended::default(),
        )
        .unwrap();
    assert_eq!(ended.end_reason, Some(crate::store::EndReason::Settled));
    let live: Vec<_> = store
        .activations(Some("surveyor"), None)
        .unwrap()
        .into_iter()
        .filter(|row| row.state != crate::store::ActivationState::Ended)
        .collect();
    assert!(live.is_empty(), "{live:?}");
}

/// F-3426: a `wake_on` of `post:post` already wakes for the item; the
/// reaction's own wake is that one, not a second.
#[test]
fn a_wake_on_report_and_the_reaction_wake_are_one_activation() {
    let (store, clock) = store();
    let store = waking(store, &["post:post"]);
    let root = question(&store);
    let before = store.activations(Some("surveyor"), None).unwrap().len();
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    let item = store.send_reactions().unwrap().remove(0);
    let woken = store.activations(Some("surveyor"), None).unwrap();
    assert_eq!(woken.len(), before + 1, "{woken:?}");
    assert_eq!(woken.last().unwrap().subject, format!("due:P-{}", item.id));
}

/// F-3425, F-3428: an author removed during the window gets nothing, and
/// the window does not hold up the items behind it.
#[test]
fn an_author_removed_in_the_window_gets_none_and_blocks_no_one() {
    let (store, clock) = store();
    let root = thread(&store);
    let answer = store.new_post(&reply("flywheel", root.id, "ok")).unwrap();
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, 10);
    store.react(answer.id, "surveyor", "+1").unwrap();
    store
        .record_role_removed("surveyor", OWNER, &[], &[])
        .unwrap();
    let mut routing = crate::store::ParkRouting::default();
    routing.roles.retain(|role| role != "surveyor");
    let store = store.with_routing(routing);
    later(&clock, WINDOW_MS as u64);
    let items = store.send_reactions().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].addressee, "flywheel");
    assert!(store.send_reactions().unwrap().is_empty());
}

/// The bodies of the items yardd has sent, oldest first.
fn items(store: &Store) -> Vec<String> {
    store
        .conn
        .prepare("SELECT body FROM posts WHERE sender = 'yardd' ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// F-3427: a window is settled as it stood at its deadline, not as the
/// next tick finds it.
#[test]
fn a_removal_after_the_deadline_and_before_the_tick_does_not_unsend_the_item() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64 + 100);
    store.unreact(root.id, "flywheel", "+1").unwrap();
    assert_eq!(
        items(&store),
        [format!(
            "flywheel reacted +1 to your post {}: Merge is safe",
            root.id
        )]
    );
    assert!(store.send_reactions().unwrap().is_empty());
    assert!(chips(&store, root.id).is_empty());
}

#[test]
fn a_reaction_after_the_deadline_and_before_the_tick_waits_for_its_own_window() {
    let (store, clock) = store();
    let root = thread(&store);
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64 + 100);
    store.react(root.id, OWNER, "🎉").unwrap();
    assert_eq!(items(&store).len(), 1);
    assert!(items(&store)[0].starts_with("flywheel reacted +1 to"));
    assert!(store.send_reactions().unwrap().is_empty());
    later(&clock, WINDOW_MS as u64);
    let second = store.send_reactions().unwrap();
    assert_eq!(second.len(), 1);
    assert!(
        second[0].body.starts_with("owner reacted 🎉 to"),
        "{}",
        second[0].body
    );
}

/// F-3429: a reaction made in the millisecond a window ends belongs to the
/// next window, whether a write or the tick closes the first, and the
/// first item does not repeat in the second.
#[test]
fn a_reaction_in_the_millisecond_a_window_ends_is_not_sent_twice() {
    for tick_first in [false, true] {
        let (store, clock) = store();
        let root = thread(&store);
        store.react(root.id, "flywheel", "+1").unwrap();
        later(&clock, WINDOW_MS as u64);
        if tick_first {
            assert_eq!(store.send_reactions().unwrap().len(), 1);
        }
        store.react(root.id, OWNER, "🎉").unwrap();
        later(&clock, WINDOW_MS as u64);
        store.send_reactions().unwrap();
        assert_eq!(
            items(&store),
            [
                format!(
                    "flywheel reacted +1 to your post {}: Merge is safe",
                    root.id
                ),
                format!("owner reacted 🎉 to your post {}: Merge is safe", root.id),
            ],
            "tick first: {tick_first}"
        );
    }
}

#[test]
fn a_post_in_no_thread_takes_no_reaction() {
    let (store, _) = store();
    // A press of a button is a post in no thread.
    let press = store.action_post("surveyor", None, "done").unwrap();
    assert!(store.react(press.id, "flywheel", "+1").is_err());
}

#[test]
fn the_item_is_stored_hidden_and_the_threads_place_stays_at_its_last_visible_post() {
    let (store, clock) = store();
    let root = thread(&store);
    later(&clock, 1_000);
    let last = store.new_post(&reply("surveyor", root.id, "also")).unwrap();
    // It is hidden from its first write: no read ever finds it visible.
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER visible_item BEFORE INSERT ON main.posts
             WHEN NEW.sender = 'yardd' AND NEW.turn = 0
             BEGIN SELECT RAISE(ABORT, 'stored visible'); END;",
        )
        .unwrap();
    let place = || {
        let last: (i64, i64) = store
            .conn
            .query_row(
                "SELECT last_at, last_id FROM topic_last WHERE root = ?1",
                [root.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let keys: Vec<i64> = store
            .conn
            .prepare("SELECT last_id FROM topic_page_keys ORDER BY member, place, root")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        (last, keys)
    };
    let before = place();
    assert_eq!(before.0, (last.at.0, last.id));
    assert!(!before.1.is_empty() && before.1.iter().all(|key| *key == last.id));
    store.react(last.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    let items = store.send_reactions().unwrap();
    assert_eq!(items.len(), 1);
    assert!(store.post(items[0].id).unwrap().turn);
    assert_eq!(place(), before);
}

/// t-1794: a plain post asked nothing, so a reaction to it starts no run.
#[test]
fn a_reaction_to_a_post_that_asked_nothing_starts_no_activation() {
    let (store, clock) = store();
    let store = waking(store, &[]);
    let root = thread(&store);
    let before = store.activations(Some("surveyor"), None).unwrap().len();
    store.react(root.id, OWNER, "👍").unwrap();
    later(&clock, WINDOW_MS as u64);
    assert_eq!(store.send_reactions().unwrap().len(), 1);
    let woken = store.activations(Some("surveyor"), None).unwrap();
    assert_eq!(woken.len(), before, "{woken:?}");
}

/// Whether a reaction of `by` to `post` starts surveyor, and, when it does
/// not, that nothing else is left to: no run marked to go again, and the
/// item kept for the next brief.
fn wakes(store: &Store, clock: &crate::ports::clock::fake::FakeClock, post: i64, by: &str) -> bool {
    store.react(post, by, "👍").unwrap();
    later(clock, WINDOW_MS as u64);
    sent_wakes(store)
}

/// [`wakes`], for the one window that has run out.
fn sent_wakes(store: &Store) -> bool {
    let rows = || store.activations(Some("surveyor"), None).unwrap();
    let before = rows();
    let item = store.send_reactions().unwrap().remove(0);
    let after = rows();
    let kept = store
        .unshown_fyi("surveyor", i64::MAX)
        .unwrap()
        .iter()
        .any(|post| post.id == item.id);
    let woken = after.len() > before.len();
    assert_eq!(kept, !woken, "started or kept for the brief, never both");
    if !woken {
        assert_eq!(after, before);
    }
    woken
}

#[test]
fn a_question_wakes_its_author_only_while_it_waits_for_its_answer() {
    let (store, clock) = store();
    let store = waking(store, &["post:post"]);
    for by in [OWNER, "flywheel"] {
        assert!(wakes(&store, &clock, question(&store).id, by), "{by}");
    }
    let answered = question(&store);
    let answer = NewPost {
        kind: PostKind::Answer,
        ..reply(OWNER, answered.id, "yes")
    };
    store.new_post(&answer).unwrap();
    assert!(!wakes(&store, &clock, answered.id, "flywheel"));

    let closed = question(&store);
    store
        .resolve_topic(closed.id, YARDD, Some("no longer matters"))
        .unwrap();
    assert!(!wakes(&store, &clock, closed.id, "flywheel"));

    let dismissed = question(&store);
    assert_eq!(store.dismiss_waiting(&[dismissed.id]).unwrap(), 1);
    assert!(!wakes(&store, &clock, dismissed.id, "flywheel"));

    let withdrawn = question(&store);
    store
        .withdraw_question(withdrawn.id, "surveyor", "settled elsewhere")
        .unwrap();
    assert!(!wakes(&store, &clock, withdrawn.id, "flywheel"));
}

/// D-1794-1: the state counts as the item is sent.
#[test]
fn a_question_answered_inside_the_window_wakes_no_one() {
    let (store, clock) = store();
    let store = waking(store, &[]);
    let root = question(&store);
    store.react(root.id, OWNER, "👍").unwrap();
    let answer = NewPost {
        kind: PostKind::Answer,
        ..reply(OWNER, root.id, "yes")
    };
    store.new_post(&answer).unwrap();
    later(&clock, WINDOW_MS as u64);
    assert!(!sent_wakes(&store));
}

#[test]
fn a_decision_wakes_its_author_only_while_it_waits_to_be_ratified() {
    let (store, clock) = store();
    let store = waking(store, &[]);
    for by in [OWNER, "flywheel"] {
        assert!(wakes(&store, &clock, decision(&store, true).id, by), "{by}");
    }
    assert!(!wakes(&store, &clock, decision(&store, false).id, OWNER));
    for verdict in ["RATIFIED", "OBJECTION"] {
        let judged = decision(&store, true);
        let words = format!("{verdict} {}\nwhy", judged.id);
        store
            .new_post(&reply("flywheel", judged.id, &words))
            .unwrap();
        assert!(!wakes(&store, &clock, judged.id, OWNER), "{verdict}");
    }
}

/// The post that opens the topic of an owner answer still to be confirmed
/// is the record that waits; a reply there asks nothing.
#[test]
fn an_owner_answer_wakes_its_recorder_only_while_it_waits_to_be_confirmed() {
    let (store, clock) = store();
    let store = waking(store, &[]);
    let record = || {
        let said = crate::store::OwnerSaid {
            ticket: None,
            topic: None,
            text: "delete the old backups",
            recorded_by: "surveyor",
            said_at: store.now(),
        };
        let terms = crate::store::Terms {
            title: Some("Old backups"),
            keep_list: Some(crate::store::KeepItem::Deletion),
            for_roles: vec!["flywheel".to_string()],
            ..Default::default()
        };
        store.record_owner_said_with(&said, &terms).unwrap()
    };
    let pending = record();
    let root = pending.topic.unwrap();
    assert!(wakes(&store, &clock, root, OWNER));
    let plain = store
        .new_post_with(
            &reply("surveyor", root, "noted"),
            &[OWNER.to_string()],
            (None, None),
            None,
        )
        .unwrap();
    assert!(!wakes(&store, &clock, plain.id, OWNER));
    store.confirm_decision(&pending.name(), OWNER).unwrap();
    assert!(!wakes(&store, &clock, root, "flywheel"));
    let retracted = record();
    store.retract_decision(&retracted.name(), OWNER).unwrap();
    assert!(!wakes(&store, &clock, retracted.topic.unwrap(), OWNER));
}

/// The author's own `wake_on` and `post:` commitments are not offered the
/// item of a post that asked nothing; the commitment stays open.
#[test]
fn a_plain_posts_item_matches_no_wake_on_and_no_commitment() {
    let (store, clock) = store();
    let store = waking(store, &["post:post"]);
    store
        .add_commitment("surveyor", "post:post", "read posts", 30)
        .unwrap();
    let root = thread(&store);
    for by in ["flywheel", OWNER] {
        assert!(!wakes(&store, &clock, root.id, by), "{by}");
    }
    let open = store
        .commitments(Some("surveyor"), &[crate::store::CommitmentState::Open])
        .unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
}
