//! `POST /api/topics/{id}/unread` and what the mark it keeps does to the
//! reads (console-api.md, Unread, Writes, New replies; t-1577).

use super::passkey::{Authenticator, enrolled_with, request};
use super::seen::{
    between_roles, inbox_unread, mark_inbox, message, open_work, owners_post, post, reply, seen,
};
use super::tickets::json_of;
use super::*;
use crate::store::cards::Card;
use crate::store::{NewPost, PostKind};

fn send(world: &World, phone: &Authenticator, path: &str, body: &str) -> (String, Value) {
    let answer = request(world.addr, Some(&phone.session), "POST", path, body, None);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

fn unread(world: &World, phone: &Authenticator, id: i64) {
    let (code, value) = send(world, phone, &format!("/api/topics/{id}/unread"), "");
    assert_eq!(code, "200", "{value}");
}

/// A `/seen` of `id` at `seen_post`; `mark` none as an older app sends it.
fn look(world: &World, phone: &Authenticator, id: i64, seen_post: i64, mark: Option<i64>) {
    let mut sent = json!({ "post": seen_post });
    if let Some(mark) = mark {
        sent["mark"] = json!(mark);
    }
    let path = format!("/api/topics/{id}/seen");
    let (code, value) = send(world, phone, &path, &sent.to_string());
    assert_eq!(code, "200", "{value}");
}

fn thread(world: &World, id: i64) -> Value {
    json_of(world, &format!("/api/topics/{id}"))
}

/// The row of `id` in the thread list at `path`.
fn row(world: &World, path: &str, id: i64) -> Value {
    json_of(world, path)["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("{id} is not listed by {path}"))
        .clone()
}

fn channel_unread(world: &World, path: &str) -> u64 {
    json_of(world, path)["unread"]["count"].as_u64().unwrap()
}

/// Nav's unread threads for the work `slug`.
fn nav_work(world: &World, slug: &str) -> u64 {
    json_of(world, "/api/nav")["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["slug"] == slug)
        .unwrap()["unread"]
        .as_u64()
        .unwrap()
}

fn nav_general(world: &World) -> u64 {
    json_of(world, "/api/nav")["general"]["unread"]
        .as_u64()
        .unwrap()
}

fn standing(world: &World) -> i64 {
    world
        .store
        .open_standing_topics(&world.config.role_names())
        .unwrap();
    world.store.standing_topic("flywheel").unwrap().unwrap()
}

const EVAL: &str = "/api/topics?work=eval&state=any";

#[test]
fn a_mark_makes_a_read_thread_unread_in_every_read_and_an_opening_clears_it() {
    let (world, phone) = enrolled_with("unread-reads", false);
    open_work(&world, "eval");
    let root = post(&world, Some("eval"), "An update");
    world.store.mark_read(root, root).unwrap();
    assert_eq!(channel_unread(&world, EVAL), 0);
    assert!(inbox_unread(&world).is_empty());
    assert_eq!(
        (
            &thread(&world, root)["marked"],
            &thread(&world, root)["mark"]
        ),
        (&json!(false), &json!(0))
    );
    let needs = json_of(&world, "/api/nav")["needs_you"].clone();

    unread(&world, &phone, root);
    let read = thread(&world, root);
    assert_eq!(
        (&read["unread"], &read["marked"]),
        (&json!(true), &json!(true)),
        "{read}"
    );
    let mark = read["mark"].as_i64().unwrap();
    assert!(mark > 0);
    let listed = row(&world, EVAL, root);
    assert_eq!(
        (&listed["unread"], &listed["marked"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(channel_unread(&world, EVAL), 1);
    assert_eq!(nav_work(&world, "eval"), 1);
    assert_eq!(inbox_unread(&world), [root]);
    assert_eq!(json_of(&world, "/api/inbox")["mark"], json!(mark));
    assert_eq!(json_of(&world, "/api/nav")["needs_you"], needs);
    // A repeat changes nothing, and does not subscribe or write a post.
    let posts = world.store.last_post_id().unwrap();
    unread(&world, &phone, root);
    assert_eq!(thread(&world, root)["mark"], json!(mark));
    assert_eq!(world.store.last_post_id().unwrap(), posts);

    // Reading on screen, and an opening from before the mark, keep it.
    look(&world, &phone, root, root, Some(0));
    look(&world, &phone, root, root, Some(mark - 1));
    assert_eq!(thread(&world, root)["marked"], json!(true));
    // A new post on it leaves it unread once; reading that post on screen
    // moves the seen post and keeps the mark.
    world.store.subscribe_topic(root, "surveyor").unwrap();
    reply(&world, root, "More");
    assert_eq!(channel_unread(&world, EVAL), 1);
    assert_eq!(inbox_unread(&world), [root]);
    let newest = world.store.last_post_id().unwrap();
    look(&world, &phone, root, newest, Some(0));
    assert_eq!(world.store.read_of(root).unwrap().unwrap().0, newest);
    assert_eq!(channel_unread(&world, EVAL), 1);
    // Opening it clears the mark, the post id unmoved.
    look(&world, &phone, root, newest, Some(mark));
    assert_eq!(thread(&world, root)["marked"], json!(false));
    assert_eq!(channel_unread(&world, EVAL), 0);
    assert!(inbox_unread(&world).is_empty());
    // An older app's read clears it too.
    unread(&world, &phone, root);
    look(&world, &phone, root, newest, None);
    assert_eq!(thread(&world, root)["marked"], json!(false));
}

#[test]
fn a_thread_inside_a_direct_conversation_is_marked_alone() {
    let (world, phone) = enrolled_with("unread-direct", false);
    let standing = standing(&world);
    let top = message(&world, standing, "A message");
    let answer = message(&world, top, "In its thread");
    let lone = message(&world, standing, "No reply");
    let (_, value) = mark_inbox(&world, &phone.session, lone);
    assert_eq!(value["marked"], 1, "{value}");
    let direct = "/api/direct/flywheel";
    assert_eq!(channel_unread(&world, direct), 0);

    // By a reply's id, as `/seen` takes it: the fold with a mark alone.
    unread(&world, &phone, answer);
    let read = json_of(&world, direct);
    assert_eq!(read["marked"], json!([top]), "{read}");
    let fold = |read: &Value| {
        let threads = read["threads"].as_array().unwrap();
        let entry = threads.iter().find(|entry| entry["root"] == top).unwrap();
        (entry["unread"].clone(), entry["marked"].clone())
    };
    assert_eq!(fold(&read), (json!(0), json!(true)), "{read}");
    assert_eq!(channel_unread(&world, direct), 1);
    assert_eq!(inbox_unread(&world), [standing]);
    // With two new replies the fold counts them as before.
    message(&world, top, "New");
    let newest = message(&world, top, "Newer");
    let read = json_of(&world, direct);
    assert_eq!(fold(&read), (json!(2), json!(true)), "{read}");
    assert_eq!(channel_unread(&world, direct), 1);
    look(&world, &phone, top, newest, None);
    assert_eq!(channel_unread(&world, direct), 0);

    // A message with no reply is marked and opened the same way, and
    // reading the conversation on screen keeps the mark.
    unread(&world, &phone, lone);
    let read = json_of(&world, direct);
    assert_eq!(read["marked"], json!([lone]), "{read}");
    assert_eq!(channel_unread(&world, direct), 1);
    look(&world, &phone, standing, newest, Some(0));
    assert_eq!(json_of(&world, direct)["marked"], json!([lone]));
    let mark = thread(&world, lone)["mark"].as_i64().unwrap();
    look(&world, &phone, lone, lone, Some(mark));
    assert_eq!(json_of(&world, direct)["marked"], json!([]));
    assert_eq!(channel_unread(&world, direct), 0);
}

#[test]
fn a_direct_row_is_about_the_newest_marked_thread_unless_a_post_is_unread() {
    let (world, phone) = enrolled_with("unread-direct-row", false);
    let standing = standing(&world);
    let older = message(&world, standing, "Older");
    let in_older = message(&world, older, "Older, answered");
    let newer = message(&world, standing, "Newer");
    let in_newer = message(&world, newer, "Newer, answered");
    let (_, value) = mark_inbox(&world, &phone.session, in_newer);
    assert_eq!(value["marked"], 1, "{value}");
    let entry = || json_of(&world, "/api/inbox")["unread"][0].clone();
    let about = |entry: &Value| {
        (
            entry["last_id"].clone(),
            entry["direct_thread"]["id"].clone(),
        )
    };

    unread(&world, &phone, older);
    assert_eq!(about(&entry()), (json!(in_older), json!(older)));
    unread(&world, &phone, newer);
    assert_eq!(about(&entry()), (json!(in_newer), json!(newer)));
    look(&world, &phone, newer, in_newer, None);
    assert_eq!(about(&entry()), (json!(in_older), json!(older)));
    // A thread with an unread post decides, the marked one beside it.
    let fresh = message(&world, newer, "Unread");
    assert_eq!(about(&entry()), (json!(fresh), json!(newer)));
    assert_eq!(inbox_unread(&world), [standing]);
}

#[test]
fn a_marked_thread_the_owner_does_not_follow_counts_until_mark_all_read() {
    let (world, phone) = enrolled_with("unread-unfollowed", false);
    open_work(&world, "eval");
    let channel = between_roles(&world, Some("eval"));
    let general = between_roles(&world, None);
    let own = owners_post(&world, "eval", "My note");
    assert_eq!(nav_work(&world, "eval"), 0);

    unread(&world, &phone, channel);
    unread(&world, &phone, general);
    unread(&world, &phone, own);
    assert_eq!(channel_unread(&world, EVAL), 2);
    assert_eq!(nav_work(&world, "eval"), 2);
    assert_eq!(row(&world, EVAL, channel)["marked"], json!(true));
    assert_eq!(nav_general(&world), 1);
    let path = "/api/topics?general=1";
    assert_eq!(channel_unread(&world, path), 1);
    assert_eq!(row(&world, path, general)["marked"], json!(true));
    let mut all = vec![channel, general, own];
    all.sort_unstable();
    assert_eq!(inbox_unread(&world), all);
    assert!(
        !world
            .store
            .topic(channel)
            .unwrap()
            .subscribers
            .iter()
            .any(|member| member == "owner"),
        "marking does not subscribe"
    );
    // Scrolled past on screen, a thread with no reply stays marked.
    look(&world, &phone, channel, channel, Some(0));
    assert_eq!(channel_unread(&world, EVAL), 2);

    let (_, value) = seen(&world, Some(&phone.session), "eval", "");
    assert_eq!(value["marked"], 2, "{value}");
    assert_eq!(nav_work(&world, "eval"), 0);
    assert_eq!(channel_unread(&world, EVAL), 0);
    assert_eq!(inbox_unread(&world), [general]);
    let (_, value) = seen(&world, Some(&phone.session), "general", "");
    assert_eq!(value["marked"], 1, "{value}");
    assert_eq!(nav_general(&world), 0);
    assert!(inbox_unread(&world).is_empty());
}

#[test]
fn the_inbox_mark_all_read_leaves_a_mark_made_after_its_read() {
    let (world, phone) = enrolled_with("unread-inbox-all", false);
    open_work(&world, "eval");
    let before = post(&world, Some("eval"), "Before");
    let after = between_roles(&world, Some("eval"));
    world.store.mark_read(before, before).unwrap();
    unread(&world, &phone, before);
    let read = json_of(&world, "/api/inbox");
    let through = world.store.last_post_id().unwrap();
    unread(&world, &phone, after);

    let body = json!({ "through": through, "mark": read["mark"] }).to_string();
    let (code, value) = seen(&world, Some(&phone.session), "inbox", &body);
    assert_eq!((code.as_str(), &value["marked"]), ("200", &json!(1)));
    assert_eq!(inbox_unread(&world), [after]);
    // An older app's carries no mark number, and clears every one.
    let (_, value) = mark_inbox(&world, &phone.session, through);
    assert_eq!(value["marked"], 1, "{value}");
    assert!(inbox_unread(&world).is_empty());
}

#[test]
fn a_dismissal_clears_a_mark_and_a_mark_made_after_it_holds() {
    let (world, phone) = enrolled_with("unread-dismiss", false);
    let card = Card {
        first: "A park has waited 4 hours".to_string(),
        ..Card::default()
    };
    let alert = world
        .store
        .card_once(PostKind::Alert, "owner", None, "stale:1", card)
        .unwrap()
        .unwrap()
        .id;
    unread(&world, &phone, alert);
    let body = json!({ "topics": [alert] }).to_string();
    let (code, value) = send(&world, &phone, "/api/needs-you/dismiss", &body);
    assert_eq!(code, "200", "{value}");
    assert_eq!(thread(&world, alert)["marked"], json!(false));
    assert!(inbox_unread(&world).is_empty());

    let needs = json_of(&world, "/api/needs-you")["topics"].clone();
    unread(&world, &phone, alert);
    assert_eq!(thread(&world, alert)["marked"], json!(true));
    assert_eq!(inbox_unread(&world), [alert]);
    assert_eq!(json_of(&world, "/api/needs-you")["topics"], needs);
}

#[test]
fn a_mark_is_refused_for_no_thread_a_conversation_and_no_session() {
    let (world, phone) = enrolled_with("unread-refused", false);
    let standing = standing(&world);
    let (code, _) = send(&world, &phone, "/api/topics/999999/unread", "");
    assert_eq!(code, "404");
    let path = format!("/api/topics/{standing}/unread");
    let (code, value) = send(&world, &phone, &path, "{}");
    assert_eq!(code, "409", "{value}");
    let root = world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "An update".to_string(),
        })
        .unwrap()
        .id;
    let path = format!("/api/topics/{root}/unread");
    let answer = request(world.addr, None, "POST", &path, "", None);
    assert_ne!(status(&answer), "200", "{answer}");
    assert_eq!(thread(&world, root)["marked"], json!(false));
}

#[test]
fn each_marked_thread_inside_a_direct_conversation_counts() {
    let (world, phone) = enrolled_with("unread-direct-count", false);
    let standing = standing(&world);
    let first = message(&world, standing, "First");
    message(&world, first, "First, answered");
    let second = message(&world, standing, "Second");
    let lone = message(&world, standing, "No reply");
    let (_, value) = mark_inbox(&world, &phone.session, lone);
    assert_eq!(value["marked"], 1, "{value}");
    let role = || {
        json_of(&world, "/api/nav")["direct"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["role"] == "flywheel")
            .unwrap()["unread"]
            .as_u64()
            .unwrap()
    };
    let page = || channel_unread(&world, "/api/direct/flywheel");
    let mark_role = || seen(&world, Some(&phone.session), "role:flywheel", "").1["marked"].clone();
    assert_eq!((role(), page()), (0, 0));

    unread(&world, &phone, first);
    unread(&world, &phone, second);
    assert_eq!((role(), page()), (2, 2));
    assert_eq!(mark_role(), json!(2));
    assert_eq!((role(), page()), (0, 0));
    assert_eq!(mark_role(), json!(0));

    // A new post in a marked thread adds nothing; one outside them adds one.
    unread(&world, &phone, first);
    unread(&world, &phone, second);
    message(&world, first, "New in the marked one");
    assert_eq!((role(), page()), (2, 2));
    message(&world, standing, "New beside them");
    assert_eq!((role(), page()), (3, 3));
    assert_eq!(mark_role(), json!(3));
    assert_eq!((role(), page()), (0, 0));

    // The Inbox's counts each mark it clears, and not one made after its read.
    unread(&world, &phone, first);
    unread(&world, &phone, second);
    let mark = json_of(&world, "/api/inbox")["mark"].clone();
    unread(&world, &phone, lone);
    let through = world.store.last_post_id().unwrap();
    let body = json!({ "through": through, "mark": mark }).to_string();
    let (_, value) = seen(&world, Some(&phone.session), "inbox", &body);
    assert_eq!(value["marked"], 2, "{value}");
    assert_eq!((role(), page()), (1, 1));
}

#[test]
fn a_closed_thread_marked_unread_lights_its_navigation_row() {
    let (world, phone) = enrolled_with("unread-closed", false);
    open_work(&world, "eval");
    let followed = post(&world, Some("eval"), "An update");
    let unfollowed = between_roles(&world, Some("eval"));
    let general = between_roles(&world, None);
    let direct = post(&world, None, "To the owner");
    let role = || {
        let nav = json_of(&world, "/api/nav");
        let rows = nav["direct"].as_array().unwrap();
        let row = rows.iter().find(|row| row["role"] == "flywheel").unwrap();
        row["unread"].as_u64().unwrap()
    };
    let counts = || (nav_work(&world, "eval"), nav_general(&world), role());
    let all = [followed, unfollowed, general, direct];
    for id in all {
        world.store.mark_read(id, id).unwrap();
        world.store.resolve_topic(id, "yardd", None).unwrap();
        assert!(!world.store.topic(id).unwrap().open);
    }
    assert_eq!(counts(), (0, 0, 0));
    let before = json_of(&world, "/api/nav");

    for id in all {
        unread(&world, &phone, id);
    }
    assert_eq!(counts(), (2, 1, 1));
    assert_eq!(channel_unread(&world, EVAL), 2);
    assert_eq!(channel_unread(&world, "/api/topics?general=1"), 1);
    assert_eq!(channel_unread(&world, "/api/direct/flywheel"), 1);
    // Marked, it is still closed and needs nobody.
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["needs_you"], before["needs_you"]);
    assert_eq!(nav["works"][0]["open"], before["works"][0]["open"]);
    assert_eq!(nav["general"]["open"], before["general"]["open"]);

    for (page, marked) in [("eval", 2), ("general", 1), ("role:flywheel", 1)] {
        let (_, value) = seen(&world, Some(&phone.session), page, "");
        assert_eq!(value["marked"], marked, "{page}: {value}");
    }
    assert_eq!(counts(), (0, 0, 0));
}
