//! A stand-up as the console and its notifications give it to the owner
//! (D-1503-1, D-1512-1), through the engine.

use serde_json::Value;

use super::standup::{OTHER, acting, opened, reply, say, two, yard};
use super::*;
use crate::push::{Why, notice_for};
use crate::service::console::topics::{Query, State, list, one};
use crate::store::Post;

const CHIEF: &str = "chief";
const WAITING: &str = "The roles are reading each other's reports. A summary follows.";
const NO_SUMMARY: &str = "This stand-up ended without a summary.";

/// Two moved roles and a chair that is a session: yardd asks it in the topic.
fn chaired() -> Harness {
    build_chaired(
        &format!(
            "max_tokens_per_day = 100000000\n\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             max_tokens_per_day = 100000000\n\n[roles.{CHIEF}]\nactivations = false\n"
        ),
        CHIEF,
    )
}

fn thread(h: &Harness, root: i64) -> Value {
    one(&h.store, &[ROLE, OTHER], root).unwrap().unwrap()
}

/// The list of every thread.
fn entries(h: &Harness) -> Value {
    let query = Query {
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
    };
    list(&h.store, &[ROLE, OTHER], &query).unwrap()
}

/// The stand-up's entry in it.
fn entry(h: &Harness, root: i64) -> Value {
    let listed = entries(h);
    let topics = listed["topics"].as_array().unwrap();
    let found = topics.iter().find(|topic| topic["id"] == root);
    found
        .unwrap_or_else(|| panic!("no entry: {listed}"))
        .clone()
}

fn why(h: &Harness, post: i64) -> Option<Why> {
    let post: Post = h.store.post(post).unwrap();
    notice_for(&h.store, &post)
        .unwrap()
        .map(|notice| notice.why)
}

fn folded(thread: &Value, post: i64) -> bool {
    let posts = thread["posts"].as_array().unwrap();
    let found = posts.iter().find(|held| held["id"] == post).unwrap();
    found["folded"].as_bool().unwrap()
}

/// `console/fixtures/standup.json`, the read of a stand-up with its summary,
/// is the reply above. Run with `YARD_WRITE_FIXTURES=1` to write it.
fn fixture(reply: &Value) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/console/fixtures/standup.json");
    if crate::testing::opt_in("YARD_WRITE_FIXTURES").is_some() {
        let text = serde_json::to_string_pretty(reply).unwrap();
        std::fs::write(path, text + "\n").unwrap();
    }
    let held: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        *reply, held,
        "standup.json is stale: run this test with YARD_WRITE_FIXTURES=1"
    );
}

#[test]
fn the_chairs_turn_message_is_in_no_console_read_and_yard_read_gives_it() {
    let mut h = chaired();
    let (_, _, root) = opened(&mut h);
    h.jobs.hold(false);
    h.tick();
    h.tick();
    let filter = PostFilter {
        addressee: CHIEF,
        after: root.id,
        kind: None,
        open_questions: false,
    };
    let asked = h.store.read_posts(&filter).unwrap();
    let [ask] = asked.as_slice() else {
        panic!("one post to the chair: {asked:?}")
    };
    assert!(ask.turn);
    let read = yard(&h, &["read", "--id", &ask.id.to_string()]);
    assert!(read.text.contains("your turn as chair"), "{}", read.text);
    let topic = yard(&h, &["read", "--topic", &format!("P-{}", root.id)]);
    assert!(topic.text.contains("your turn as chair"), "{}", topic.text);

    let thread = thread(&h, ask.id);
    assert!(
        !thread.to_string().contains("your turn as chair"),
        "{thread}"
    );
    let entry = entry(&h, root.id);
    assert_eq!(entry["replies"], 0);
    assert_eq!(entry["last_id"], root.id);
    assert_eq!(entry["last_at"], root.at.0);
    assert_eq!(entry["unread"], false);
    // The whole first line; the root holds "chair" alone.
    assert_eq!(found(&h, "your turn as chair"), 0);
    assert_eq!(why(&h, ask.id), None);
}

#[test]
fn only_what_is_for_the_owner_is_unread_and_notifies_and_the_summary_leads() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let report = reply(&h, OTHER, root.id, "A report to the others.").unwrap();
    let unread = |h: &Harness| entry(h, root.id)["unread"].as_bool().unwrap();
    assert!(!unread(&h));
    assert_eq!((why(&h, root.id), why(&h, report)), (None, None));
    let waiting = entry(&h, root.id);
    assert_eq!(waiting["headline"], WAITING);
    assert_eq!(waiting["root_text"], WAITING);
    assert_eq!(waiting["standup"]["folded"], 2);
    assert_eq!(waiting["standup"]["summary"], Value::Null);
    assert_eq!(waiting["standup"]["post"], Value::Null, "a fixed line");
    assert_eq!(waiting["standup"]["post_sender"], Value::Null);
    assert_eq!(waiting["standup"]["post_at"], Value::Null);

    // A post to owner before the summary, and a reply to the owner's post.
    let told = say(&h, OTHER, &["owner"], root.id, "The disk is full.").unwrap();
    assert!(unread(&h));
    assert!(why(&h, told).is_some());
    assert_eq!(entry(&h, root.id)["headline"], "The disk is full.");
    assert_eq!(entry(&h, root.id)["standup"]["post"], told);
    let asked = say(&h, "owner", &[], root.id, "Which disk?").unwrap();
    let answered = say(&h, OTHER, &[], asked, "The box's.").unwrap();
    assert!(why(&h, answered).is_some());
    h.store.mark_read(root.id, answered).unwrap();
    assert!(!unread(&h));

    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    // The owner's reply also started an ordinary run there, which writes no
    // summary: the chair's stand-up turn does.
    let chair = h
        .rows()
        .into_iter()
        .find(|row| {
            row.role == ROLE && row.standup.is_some() && row.subject == format!("topic:{}", root.id)
        })
        .expect("the chair's turn");
    acting(&mut h, Some((chair.id, ROLE)));
    let summary = say(&h, ROLE, &["owner"], root.id, "All is well.").unwrap();
    acting(&mut h, None);
    // The chair closes at once, and the summary stays unread.
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
    assert!(unread(&h));
    assert_eq!(why(&h, summary), Some(Why::NeedsYou));
    let nav = crate::service::console::topics::nav(&h.store, &[ROLE], &[ROLE], false).unwrap();
    let inbox = crate::service::console::topics::inbox::inbox(&h.store, &[ROLE, OTHER]).unwrap();
    assert!(inbox.to_string().contains("All is well."), "{nav} {inbox}");

    let shown = entry(&h, root.id);
    assert_eq!(shown["headline"], "All is well.");
    assert_eq!(shown["root_text"], "All is well.");
    assert_eq!(shown["last_from"], ROLE);
    assert_eq!(shown["standup"]["summary"]["id"], summary);
    assert_eq!(shown["standup"]["post"], summary);
    assert_eq!(shown["standup"]["ended_without_summary"], false);
    let shown = thread(&h, root.id);
    fixture(&shown);
    assert!(folded(&shown, root.id) && folded(&shown, report));
    for post in [told, asked, answered, summary] {
        assert!(!folded(&shown, post), "{post}: {shown}");
    }
    assert_eq!(shown["standup"]["summary"]["unread"], true);
    h.store.mark_read(root.id, summary).unwrap();
    assert_eq!(
        thread(&h, root.id)["standup"]["summary"]["unread"],
        false,
        "read by the thread's read mark"
    );

    // One role to another after the summary, in the same words: the entry's
    // text is still the summary's.
    say(&h, OTHER, &[], summary, "All is well.").unwrap();
    assert_eq!(entry(&h, root.id)["standup"]["post"], summary);
}

#[test]
fn a_close_with_no_summary_tells_nothing_and_a_late_summary_notifies() {
    let mut h = chaired();
    let (_, _, root) = opened(&mut h);
    reply(&h, OTHER, root.id, "A report to the others.").unwrap();
    h.store.resolve_topic(root.id, CHIEF, None).unwrap();
    let closed = entry(&h, root.id);
    assert_eq!(closed["headline"], NO_SUMMARY);
    assert_eq!(closed["standup"]["ended_without_summary"], true);
    // The root and the report: the line that closed it is no post to unfold.
    assert_eq!(closed["standup"]["folded"], 2);
    assert_eq!(closed["unread"], false);
    let topic = h.store.topic(root.id).unwrap();
    for post in topic.replies {
        assert_eq!(why(&h, post.id), None, "{}", post.body);
    }

    let summary = say(&h, CHIEF, &["owner"], root.id, "Late, but all is well.").unwrap();
    let late = entry(&h, root.id);
    assert_eq!(late["headline"], "Late, but all is well.");
    assert_eq!(late["standup"]["ended_without_summary"], false);
    assert_eq!(late["unread"], true);
    assert_eq!(why(&h, summary), Some(Why::NeedsYou));
}

/// Every console read of thread `root` and of the lists it could be in.
fn reads(h: &Harness, root: i64) -> Value {
    let roles = [ROLE, OTHER];
    let nav = crate::service::console::topics::nav(&h.store, &roles, &roles, false).unwrap();
    let inbox = crate::service::console::topics::inbox::inbox(&h.store, &roles).unwrap();
    json!([thread(h, root), entries(h), nav, inbox])
}

/// How many threads a search for the words of `word` finds.
fn found(h: &Harness, word: &str) -> usize {
    let words: Vec<String> = word.split(' ').map(str::to_string).collect();
    let query = crate::store::BoardQuery {
        words: &words,
        topics: true,
        tickets: false,
        from: None,
        place: None,
        before: None,
        limit: 20,
    };
    h.store.search_page(&query).unwrap().len()
}

/// The posts from yardd to `role` after post `after`.
fn told(h: &Harness, role: &str, after: i64) -> Vec<Post> {
    let filter = PostFilter {
        addressee: role,
        after,
        kind: None,
        open_questions: false,
    };
    let mut posts = h.store.read_posts(&filter).unwrap();
    posts.retain(|post| post.sender == "yardd");
    posts
}

/// `post` is in no console read, moves nothing in them, and `yard read`
/// gives it.
fn check_hidden(h: &Harness, post: &Post, word: &str, before: &Value, after: &Value) {
    assert!(post.turn, "{post:?}");
    assert!(post.body.contains(word), "{}", post.body);
    for (was, is) in before
        .as_array()
        .unwrap()
        .iter()
        .zip(after.as_array().unwrap())
    {
        for (name, value) in was.as_object().unwrap() {
            assert_eq!(*value, is[name], "{name}");
        }
    }
    assert!(!after.to_string().contains(word), "{after}");
    assert_eq!(found(h, word), 0);
    assert_eq!(why(h, post.id), None);
    let read = yard(h, &["read", "--id", &post.id.to_string()]);
    assert!(read.text.contains(word), "{}", read.text);
}

/// A thread between the two roles, a minute before now.
fn between(h: &Harness) -> i64 {
    let new = NewPost {
        sender: OTHER.to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Merge is safe".to_string(),
    };
    let root = h.store.new_post(&new).unwrap().id;
    h.clock.advance(Duration::from_secs(60));
    root
}

#[test]
fn a_delivered_reaction_notice_moves_no_console_read_and_yard_read_gives_it() {
    let h = two("");
    let root = between(&h);
    h.store.react(root, ROLE, "+1").unwrap();
    let before = reads(&h, root);
    h.clock.advance(Duration::from_secs(5));
    let items = h.store.send_reactions().unwrap();
    let [item] = items.as_slice() else {
        panic!("one notice: {items:?}")
    };
    check_hidden(&h, item, "reacted", &before, &reads(&h, root));
    // A link to it opens nothing: it is in no thread.
    assert_eq!(one(&h.store, &[ROLE, OTHER], item.id).unwrap(), None);
}

#[test]
fn a_fired_due_promise_moves_no_console_read_and_yard_read_gives_it() {
    let h = two("");
    let root = between(&h);
    h.store
        .add_commitment(OTHER, "at:1970-01-01T00:05Z", "count walnuts", 4000)
        .unwrap();
    let before = reads(&h, root);
    h.clock.advance(Duration::from_secs(5 * 60));
    h.store.fire_due().unwrap();
    let due = told(&h, OTHER, root);
    let [due] = due.as_slice() else {
        panic!("one due promise: {due:?}")
    };
    assert_eq!(due.kind, PostKind::Due);
    check_hidden(&h, due, "walnuts", &before, &reads(&h, root));
    assert_eq!(one(&h.store, &[ROLE, OTHER], due.id).unwrap(), None);
}

/// A role's stand-up turn is an activation, which writes no post: nothing
/// in the thread, and nothing to the role, for the owner to see.
#[test]
fn a_roles_standup_turn_shows_no_post_in_the_console() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let turn = super::standup::turn(&h, OTHER, root.id);
    assert!(turn.standup.is_some());
    assert_eq!(told(&h, OTHER, root.id), Vec::new());
    let entry = entry(&h, root.id);
    assert_eq!(entry["replies"], 0);
    assert_eq!(entry["last_id"], root.id);
    assert_eq!(entry["last_at"], root.at.0);
    assert_eq!(entry["headline"], WAITING);
    let posts = thread(&h, root.id)["posts"].clone();
    assert_eq!(posts.as_array().unwrap().len(), 1, "{posts}");
}

#[test]
fn a_ledger_outcome_to_a_role_is_news_and_stays_visible() {
    let mut h = two("");
    let (_, theirs, root) = opened(&mut h);
    let ledger = h.store.ledger(false, None).unwrap();
    let change = ledger
        .iter()
        .find(|entry| entry.lesson_change == Some(theirs))
        .unwrap()
        .id;
    let of = crate::store::FigureOf::default();
    h.store
        .ledger_measure(change, ROLE, "activations", &of, Some(1))
        .unwrap();
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
    h.clock.advance(DAY);
    h.store
        .ledger_outcome(change, ROLE, crate::store::Outcome::NoChange, "no walnuts")
        .unwrap();
    let put = told(&h, OTHER, root.id);
    let put = put
        .iter()
        .find(|post| post.body.contains("walnuts"))
        .unwrap();
    assert!(!put.turn);
    assert!(thread(&h, put.id).to_string().contains("walnuts"));
    assert_eq!(entry(&h, put.id)["last_id"], put.id);
    assert_eq!(found(&h, "walnuts"), 1);
}

/// t-1863: a stand-up's text in a channel stays the summary's after a later
/// reply for the owner.
#[test]
fn a_later_reply_leaves_the_entrys_text_on_the_summary() {
    let mut h = chaired();
    let (_, _, root) = opened(&mut h);
    let summary = say(&h, CHIEF, &["owner"], root.id, "All is well.").unwrap();
    assert_eq!(entry(&h, root.id)["standup"]["summary"]["id"], summary);
    let asked = say(&h, "owner", &[], root.id, "Which disk?").unwrap();
    say(&h, OTHER, &[], asked, "The box's.").unwrap();
    let shown = entry(&h, root.id);
    assert_eq!(shown["last"], "The box's.");
    assert_eq!(shown["last_from"], OTHER);
    assert_eq!(shown["standup"]["line"], "The box's.");
    assert_eq!(shown["root_text"], "All is well.");
    assert_eq!(shown["root_more"], false);
    assert_eq!(shown["standup"]["post"], summary);
    assert_eq!(shown["standup"]["post_sender"], CHIEF);
    let written = h.store.post(summary).unwrap().at.0;
    assert_eq!(shown["standup"]["post_at"], written);
}
