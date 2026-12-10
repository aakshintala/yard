use std::time::Duration;

use super::*;
use crate::store::testing::store;

fn note(sender: &str, to: &str, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Note,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn reply(sender: &str, root: i64, body: &str) -> NewPost {
    NewPost {
        addressee: None,
        kind: PostKind::Reply,
        reply_to: Some(root),
        ..note(sender, "all", body)
    }
}

/// A thread from surveyor to flywheel, and its root.
fn thread(store: &Store) -> Post {
    let new = note("surveyor", "flywheel", "Merge is safe\nsecond line");
    store
        .new_post_headed(&new, &[], &[], Some("Merge is safe"))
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
fn a_non_member_is_refused_and_the_owner_is_not_made_one() {
    let (store, _) = store();
    let root = thread(&store);
    assert!(matches!(
        store.react(root.id, "switchyard", "+1"),
        Err(StoreError::NotAParty { .. })
    ));
    assert!(matches!(
        store.unreact(root.id, "switchyard", "+1"),
        Err(StoreError::NotAParty { .. })
    ));
    let members = store.members(root.id).unwrap();
    store.react(root.id, OWNER, "👀").unwrap();
    assert_eq!(store.members(root.id).unwrap(), members);
    assert_eq!(chips(&store, root.id), vec![chip("👀", &[OWNER])]);
}

#[test]
fn a_closed_thread_takes_reactions_and_stays_closed() {
    let (store, _) = store();
    let root = thread(&store);
    store
        .close_topic(root.id, "surveyor", Some("done"))
        .unwrap();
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

#[test]
fn the_item_wakes_an_activating_author() {
    let (store, clock) = store();
    let mut routing = crate::store::ParkRouting::default();
    routing.activating.insert(
        "surveyor".to_string(),
        crate::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_minutes: 30,
            max_tokens_per_day: Some(1_000_000),
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let root = thread(&store);
    let before = store.activations(Some("surveyor"), None).unwrap().len();
    store.react(root.id, "flywheel", "+1").unwrap();
    later(&clock, WINDOW_MS as u64);
    let item = store.send_reactions().unwrap().remove(0);
    let woken = store.activations(Some("surveyor"), None).unwrap();
    assert_eq!(woken.len(), before + 1);
    assert_eq!(woken.last().unwrap().subject, format!("post:{}", item.id));
}

#[test]
fn a_post_in_no_thread_takes_no_reaction() {
    let (store, _) = store();
    let report = store
        .new_post(&NewPost {
            kind: PostKind::Report,
            ..note("surveyor", "flywheel", "done")
        })
        .unwrap();
    assert!(store.react(report.id, "flywheel", "+1").is_err());
}
