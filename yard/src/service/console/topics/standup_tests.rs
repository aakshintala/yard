//! Hidden turn messages in the console reads (D-1512-1).
//! Edit it for: Tests of what a turn message is left out of.

use serde_json::Value;

use super::search::words_in;
use super::*;
use crate::ports::clock::Clock;
use crate::store::{BoardQuery, NewPost};

const ROLES: [&str; 1] = ["flywheel"];

fn say(store: &Store, sender: &str, to: &str, kind: PostKind, root: Option<i64>) -> i64 {
    let new = NewPost {
        sender: sender.to_string(),
        addressee: root.is_none().then(|| to.to_string()),
        kind,
        ticket: None,
        reply_to: root,
        body: "Walrus news.".to_string(),
    };
    store.new_post(&new).unwrap().id
}

fn everything() -> Query {
    Query {
        state: State::Any,
        role: None,
        ticket: None,
        before: None,
        work: None,
        general: false,
        needs: false,
        all: true,
        started: false,
        between: false,
    }
}

/// The entry of thread `root` anywhere in `value`.
fn entry(value: &Value, root: i64) -> Option<Value> {
    match value {
        Value::Object(fields) if fields.contains_key("headline") && value["id"] == root => {
            Some(value.clone())
        }
        Value::Object(fields) => fields.values().find_map(|held| entry(held, root)),
        Value::Array(held) => held.iter().find_map(|held| entry(held, root)),
        _ => None,
    }
}

#[test]
fn a_thread_of_hidden_posts_only_is_in_no_list_and_reads_as_none() {
    let (store, _) = crate::store::testing::store();
    let hidden = store.turn_message(None, "owner").unwrap().id;
    assert_eq!(one(&store, &ROLES, hidden).unwrap(), None);
    let all = list(&store, &ROLES, &everything()).unwrap();
    assert_eq!(entry(&all, hidden), None);
    let inbox = inbox::inbox(&store, &ROLES).unwrap();
    assert_eq!(entry(&inbox, hidden), None);
    let nav = nav(&store, &ROLES, &ROLES, false).unwrap();
    assert!(nav["general"]["last_at"].is_null(), "{nav}");
    assert_eq!(nav["needs_you"], 0, "{nav}");
    assert_eq!(found(&store, "zebra"), 0);
}

/// How many board hits `word` has.
fn found(store: &Store, word: &str) -> usize {
    let query = BoardQuery {
        words: &words_in(&format!("q={word}")),
        topics: true,
        tickets: false,
        from: None,
        place: None,
        before: None,
        limit: 20,
    };
    store.search_page(&query).unwrap().len()
}

#[test]
fn a_hidden_newest_post_counts_nowhere_and_a_visible_one_does() {
    let (store, clock) = crate::store::testing::store();
    let root = say(&store, "flywheel", "owner", PostKind::Alert, None);
    let told = say(&store, "flywheel", "owner", PostKind::Post, Some(root));
    store.mark_read(root, told).unwrap();
    let before = clock.now().0;
    clock.advance(std::time::Duration::from_secs(60));
    let hidden = store.turn_message(Some(root), "flywheel").unwrap().id;

    let thread = one(&store, &ROLES, hidden).unwrap().unwrap();
    let ids: Vec<i64> = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|post| post["id"].as_i64())
        .collect();
    assert_eq!(ids, [root, told]);
    let listed = entry(&list(&store, &ROLES, &everything()).unwrap(), root).unwrap();
    assert_eq!(listed["replies"], 1);
    assert_eq!(listed["last_id"], told);
    assert_eq!(listed["last_at"], before);
    assert_eq!(listed["unread"], false);
    let nav = nav(&store, &ROLES, &ROLES, false).unwrap();
    assert_eq!(nav["direct"][0]["last_at"], before, "{nav}");
    assert_eq!(nav["direct"][0]["unread"], 0, "{nav}");
    assert_eq!(found(&store, "zebra"), 0);
    assert_eq!(found(&store, "walrus"), 1);
    assert_eq!(
        crate::push::notice_for(&store, &store.post(hidden).unwrap()).unwrap(),
        None
    );
}
