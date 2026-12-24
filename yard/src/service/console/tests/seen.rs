//! A channel's whole unread count and Mark all read (console-api.md, A
//! channel and a role's page, New replies; t-937): `unread` on a channel's
//! and a role's page read, and `POST /api/seen?in=`.

use super::passkey::{enrolled_with, request};
use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, NewWork, PostKind};

pub(super) fn open_work(world: &World, slug: &str) {
    world
        .store
        .open_work(&NewWork {
            slug: slug.to_string(),
            name: slug.to_string(),
            scope: format!("All of {slug}."),
            keeper: None,
            by: "surveyor".to_string(),
        })
        .unwrap();
}

/// A role's post to the owner: placed in `work`, or Direct when `None`.
pub(super) fn post(world: &World, work: Option<&str>, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
            work,
            None,
        )
        .unwrap()
        .id
}

pub(super) fn reply(world: &World, root: i64, body: &str) {
    world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: body.to_string(),
        })
        .unwrap();
}

pub(super) fn seen(
    world: &World,
    session: Option<&str>,
    channel: &str,
    body: &str,
) -> (String, Value) {
    let path = format!("/api/seen?in={channel}");
    let answer = request(world.addr, session, "POST", &path, body, None);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

#[test]
fn a_channel_read_counts_every_unread_thread_and_mark_all_read_clears_them() {
    let (world, phone) = enrolled_with("seen-channel", false);
    open_work(&world, "eval");
    let roots: Vec<i64> = (0..45)
        .map(|n| post(&world, Some("eval"), &format!("Update {n}")))
        .collect();
    // 12 stay unread, the oldest of them on the older page.
    let unread: Vec<i64> = (0..36).step_by(3).map(|n| roots[n]).collect();
    for root in roots.iter().filter(|root| !unread.contains(root)) {
        world.store.mark_read(*root, *root).unwrap();
    }
    let path = "/api/topics?work=eval&order=started&state=any";
    let page = json_of(&world, path);
    assert_eq!(
        page["topics"].as_array().unwrap().len(),
        30,
        "the first page"
    );
    assert!(
        page["topics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|topic| topic["id"] != roots[0]),
        "the oldest unread is not on it"
    );
    assert_eq!(
        page["unread"],
        json!({"count": 12, "oldest": roots[0]}),
        "{}",
        page["unread"]
    );

    // A post arriving, and a thread being read, change the next read's count.
    world.store.subscribe_topic(roots[1], "surveyor").unwrap();
    reply(&world, roots[1], "More");
    assert_eq!(json_of(&world, path)["unread"]["count"], 13);
    world.store.mark_read(roots[0], roots[0]).unwrap();
    let after = json_of(&world, path)["unread"].clone();
    assert_eq!(after, json!({"count": 12, "oldest": roots[1]}), "{after}");

    // Mark all read: with no body, then repeated with an empty object.
    let answer = send_with_no_body(&world, &phone.session, "/api/seen?in=eval");
    assert_eq!(status(&answer), "200", "{answer}");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["marked"], 12, "{value}");
    assert_eq!(
        json_of(&world, path)["unread"],
        json!({"count": 0, "oldest": null})
    );
    let (code, value) = seen(&world, Some(&phone.session), "eval", "{}");
    assert_eq!(
        (code.as_str(), &value["marked"]),
        ("200", &json!(0)),
        "{value}"
    );
    // General's read carries the field too.
    assert_eq!(
        json_of(&world, "/api/topics?general=1")["unread"],
        json!({"count": 0, "oldest": null})
    );
}

/// `POST` with no body and no content type, as the app sends Mark all read.
pub(super) fn send_with_no_body(world: &World, session: &str, path: &str) -> String {
    let text = format!(
        "POST {path} HTTP/1.1\r\nOrigin: {}\r\nCookie: yard_session={session}\r\n\
         Content-Length: 0\r\n\r\n",
        super::passkey::origin(world.addr),
    );
    send(world.addr, text.as_bytes())
}

#[test]
fn a_roles_page_carries_its_unread_and_marks_by_role() {
    let (world, phone) = enrolled_with("seen-role", false);
    let first = post(&world, None, "Direct one");
    post(&world, None, "Direct two");
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["unread"], json!({"count": 2, "oldest": first}));
    let (code, value) = seen(&world, Some(&phone.session), "role:flywheel", "");
    assert_eq!(
        (code.as_str(), &value["marked"]),
        ("200", &json!(2)),
        "{value}"
    );
    assert_eq!(
        json_of(&world, "/api/direct/flywheel")["unread"],
        json!({"count": 0, "oldest": null})
    );
    let (code, _) = seen(&world, Some(&phone.session), "role:nobody", "");
    assert_eq!(code, "404");
    let (code, _) = seen(&world, Some(&phone.session), "nope", "");
    assert_eq!(code, "404");
    let (code, _) = seen(&world, Some(&phone.session), "", "");
    assert_eq!(code, "400");
}

#[test]
fn mark_all_read_refuses_without_a_session_and_marks_nothing() {
    let (world, _phone) = enrolled_with("seen-session", false);
    open_work(&world, "eval");
    post(&world, Some("eval"), "An update");
    let (code, _) = seen(&world, None, "eval", "");
    assert_ne!(code, "200");
    assert_eq!(
        json_of(&world, "/api/topics?work=eval")["unread"]["count"],
        1,
        "nothing was marked"
    );
}

/// A thread in `work` (or General when `None`) that the owner is not
/// subscribed to: a role to another role, no tag for the owner.
pub(super) fn between_roles(world: &World, work: Option<&str>) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Between us".to_string(),
            },
            &[],
            work,
            None,
        )
        .unwrap()
        .id
}

/// An unread Direct thread between the owner and `role`.
fn direct_from(world: &World, role: &str, body: &str) -> i64 {
    world
        .store
        .new_post(&NewPost {
            sender: role.to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap()
        .id
}

/// An unread General thread the owner is subscribed to by a tag: three
/// subscribers, so it is not Direct.
fn general_thread(world: &World, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            },
            &["owner".to_string()],
            None,
            None,
        )
        .unwrap()
        .id
}

/// The owner's own post in `work`, so it is not unread.
pub(super) fn owners_post(world: &World, work: &str, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
            Some(work),
            None,
        )
        .unwrap()
        .id
}

#[test]
fn mark_all_read_moves_the_rows_of_subscribed_threads_that_were_not_unread() {
    let (world, phone) = enrolled_with("seen-behind", false);
    open_work(&world, "eval");
    // Not unread, no `reads` row: the owner's own post.
    let own = owners_post(&world, "eval", "My note");
    // Not unread, row behind: the owner read the root, then wrote a reply.
    let behind = post(&world, Some("eval"), "Question");
    world.store.mark_read(behind, behind).unwrap();
    let answered = world
        .store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(behind),
            body: "My answer".to_string(),
        })
        .unwrap()
        .id;
    // Unread, for contrast.
    let unread = post(&world, Some("eval"), "News");
    let page = json_of(&world, "/api/topics?work=eval&state=any");
    assert_eq!(page["unread"], json!({"count": 1, "oldest": unread}));
    let row = |topic| world.store.read_of(topic).unwrap().map(|(post, _)| post);
    assert!(
        row(own).is_none_or(|post| post < own),
        "own: {:?}",
        row(own)
    );
    assert!(row(behind).unwrap() < answered, "behind: {:?}", row(behind));

    let (code, value) = seen(&world, Some(&phone.session), "eval", "");
    assert_eq!(code, "200");
    assert_eq!(value["marked"], 3, "{value}");
    assert_eq!(row(own), Some(own));
    assert_eq!(row(behind), Some(answered));
    assert_eq!(row(unread), Some(unread));
    let (_, value) = seen(&world, Some(&phone.session), "eval", "");
    assert_eq!(value["marked"], 0, "{value}");
}

#[test]
fn mark_all_read_marks_the_named_page_and_no_other() {
    let (world, phone) = enrolled_with("seen-mixed", false);
    open_work(&world, "eval");
    open_work(&world, "other");
    let eval: Vec<i64> = (0..3)
        .map(|n| post(&world, Some("eval"), &format!("E{n}")))
        .collect();
    let other: Vec<i64> = (0..2)
        .map(|n| post(&world, Some("other"), &format!("O{n}")))
        .collect();
    let direct: Vec<i64> = (0..2)
        .map(|n| post(&world, None, &format!("D{n}")))
        .collect();
    let general: Vec<i64> = (0..2)
        .map(|n| general_thread(&world, &format!("G{n}")))
        .collect();
    // The owner's Direct thread with another role: not flywheel's page.
    let surveyors = [direct_from(&world, "surveyor", "S0")];
    // The owner is not subscribed to these: never marked.
    let silent = [
        between_roles(&world, Some("eval")),
        between_roles(&world, None),
    ];
    assert_eq!(
        json_of(&world, "/api/topics?general=1&state=any")["unread"],
        json!({"count": 2, "oldest": general[0]}),
        "General has its two, not the Direct threads or a work's"
    );
    let row = |topic: &i64| world.store.read_of(*topic).unwrap();
    let untouched = |topics: &[i64]| topics.iter().all(|topic| row(topic).is_none());

    let (_, value) = seen(&world, Some(&phone.session), "general", "");
    assert_eq!(value["marked"], 2, "{value}");
    assert!(general.iter().all(|topic| row(topic).is_some()));
    assert!(
        untouched(&eval)
            && untouched(&other)
            && untouched(&direct)
            && untouched(&silent)
            && untouched(&surveyors)
    );
    let (_, value) = seen(&world, Some(&phone.session), "general", "");
    assert_eq!(value["marked"], 0, "{value}");

    let (_, value) = seen(&world, Some(&phone.session), "eval", "");
    assert_eq!(value["marked"], 3, "{value}");
    assert!(eval.iter().all(|topic| row(topic).is_some()));
    assert!(untouched(&other) && untouched(&direct) && untouched(&silent) && untouched(&surveyors));

    let (_, value) = seen(&world, Some(&phone.session), "role:flywheel", "");
    assert_eq!(value["marked"], 2, "{value}");
    assert!(direct.iter().all(|topic| row(topic).is_some()));
    assert!(untouched(&other) && untouched(&silent) && untouched(&surveyors));
    let (_, value) = seen(&world, Some(&phone.session), "role:surveyor", "");
    assert_eq!(value["marked"], 1, "{value}");
    assert!(surveyors.iter().all(|topic| row(topic).is_some()));
    assert!(untouched(&other) && untouched(&silent));

    // What is left is the other work's, still unread.
    assert_eq!(
        json_of(&world, "/api/topics?work=other&state=any")["unread"],
        json!({"count": 2, "oldest": other[0]})
    );
}

#[test]
fn a_roles_page_counts_and_marks_past_one_page_and_its_standing_topic() {
    let (world, phone) = enrolled_with("seen-role-whole", false);
    let roots: Vec<i64> = (0..32)
        .map(|n| post(&world, None, &format!("Direct {n}")))
        .collect();
    world
        .store
        .open_standing_topics(&world.config.role_names())
        .unwrap();
    let standing = world.store.standing_topic("flywheel").unwrap().unwrap();
    // The role tags a third role into its standing topic: three subscribers.
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(standing),
                body: "Look.".to_string(),
            },
            &["surveyor".to_string()],
            None,
            None,
        )
        .unwrap();
    assert_eq!(world.store.topic(standing).unwrap().subscribers.len(), 3);
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["topics"].as_array().unwrap().len(), 30, "one page");
    assert_eq!(
        direct["unread"],
        json!({"count": 33, "oldest": standing.min(roots[0])}),
        "{}",
        direct["unread"]
    );
    let (_, value) = seen(&world, Some(&phone.session), "role:flywheel", "");
    assert_eq!(value["marked"], 33, "{value}");
    assert_eq!(
        json_of(&world, "/api/direct/flywheel")["unread"],
        json!({"count": 0, "oldest": null})
    );
    let (_, value) = seen(&world, Some(&phone.session), "role:flywheel", "");
    assert_eq!(value["marked"], 0, "{value}");
}

#[test]
fn a_reaction_alone_makes_a_thread_unread_and_mark_all_read_clears_it() {
    let (world, phone) = enrolled_with("seen-reaction", false);
    open_work(&world, "eval");
    // The owner's own thread, seen to its newest post: read.
    let mine = owners_post(&world, "eval", "My question");
    world.store.mark_read(mine, mine).unwrap();
    // A thread that stays unread by a post, for contrast.
    let news = post(&world, Some("eval"), "News");
    let path = "/api/topics?work=eval&state=any";
    assert_eq!(
        json_of(&world, path)["unread"],
        json!({"count": 1, "oldest": news})
    );
    // A role reacts to the owner's post after the owner's last look: no new
    // post, so the row is not behind, yet the thread is unread (D-448-1).
    world.clock.advance(std::time::Duration::from_secs(60));
    world.store.react(mine, "flywheel", "👍").unwrap();
    assert_eq!(
        world.store.read_of(mine).unwrap().map(|(post, _)| post),
        Some(mine),
        "the row is at the newest post"
    );
    let unread = json_of(&world, path)["unread"].clone();
    assert_eq!(unread, json!({"count": 2, "oldest": mine}), "{unread}");

    world.clock.advance(std::time::Duration::from_secs(60));
    let (code, value) = seen(&world, Some(&phone.session), "eval", "");
    assert_eq!(code, "200");
    assert_eq!(value["marked"], 2, "{value}");
    assert_eq!(
        json_of(&world, path)["unread"],
        json!({"count": 0, "oldest": null})
    );
    let (_, value) = seen(&world, Some(&phone.session), "eval", "");
    assert_eq!(value["marked"], 0, "{value}");
}

/// The ids Inbox's Unread lists.
pub(super) fn inbox_unread(world: &World) -> Vec<i64> {
    let mut ids: Vec<i64> = json_of(world, "/api/inbox")["unread"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect();
    ids.sort_unstable();
    ids
}

pub(super) fn mark_inbox(world: &World, session: &str, through: i64) -> (String, Value) {
    let body = json!({ "through": through }).to_string();
    seen(world, Some(session), "inbox", &body)
}

/// A role's message in its standing topic: top-level when it answers the topic's root, else in
/// the thread of the message it answers.
pub(super) fn message(world: &World, to: i64, body: &str) -> i64 {
    world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(to),
            body: body.to_string(),
        })
        .unwrap()
        .id
}

#[test]
fn mark_all_read_in_the_inbox_marks_everything_unread_and_nothing_else() {
    let (world, phone) = enrolled_with("seen-inbox", false);
    open_work(&world, "eval");
    open_work(&world, "quiet");
    let channel = post(&world, Some("eval"), "An update");
    let hidden = post(&world, Some("quiet"), "A quiet update");
    world.store.set_hidden("quiet", true, "owner").unwrap();
    let general = general_thread(&world, "For everyone");
    world
        .store
        .open_standing_topics(&world.config.role_names())
        .unwrap();
    let standing = world.store.standing_topic("flywheel").unwrap().unwrap();
    let top = message(&world, standing, "A message");
    world.store.subscribe_topic(top, "surveyor").unwrap();
    message(&world, top, "In its thread");
    // What Unread does not list: a question, which is Needs you's, and a thread between roles.
    let asked = world
        .store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: None,
            body: "Which one?".to_string(),
        })
        .unwrap()
        .id;
    let silent = between_roles(&world, Some("eval"));
    let mut listed = vec![channel, hidden, general, standing];
    listed.sort_unstable();
    assert_eq!(inbox_unread(&world), listed);
    let needs = json_of(&world, "/api/needs-you")["topics"].clone();
    // The newest post the Inbox read held, then one that arrives after it.
    let through = world.store.last_post_id().unwrap();
    world.store.subscribe_topic(channel, "surveyor").unwrap();
    reply(&world, channel, "Since the read");

    let (code, value) = mark_inbox(&world, &phone.session, through);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["marked"], 4, "{value}");
    assert_eq!(
        inbox_unread(&world),
        [channel],
        "only the later post is left"
    );
    assert_eq!(
        json_of(&world, "/api/direct/flywheel")["unread"]["count"],
        1,
        "the question alone, with the conversation and the thread inside it read"
    );
    let row = |topic| world.store.read_of(topic).unwrap().map(|(post, _)| post);
    assert_eq!(row(channel), Some(channel), "at or before `through`");
    assert!(row(top).is_some_and(|post| post >= top), "{:?}", row(top));
    assert_eq!((row(asked), row(silent)), (None, None));
    assert_eq!(json_of(&world, "/api/needs-you")["topics"], needs);

    let (code, value) = mark_inbox(&world, &phone.session, through);
    assert_eq!((code.as_str(), &value["marked"]), ("200", &json!(0)));
    let (_, value) = mark_inbox(&world, &phone.session, world.store.last_post_id().unwrap());
    assert_eq!(value["marked"], 1, "{value}");
    assert!(inbox_unread(&world).is_empty());
}

#[test]
fn mark_all_read_in_the_inbox_clears_a_reaction_whenever_it_came() {
    let (world, phone) = enrolled_with("seen-inbox-reaction", false);
    open_work(&world, "eval");
    let mine = owners_post(&world, "eval", "My question");
    let both = owners_post(&world, "eval", "My other question");
    world.store.mark_read(mine, mine).unwrap();
    world.store.mark_read(both, both).unwrap();
    let through = world.store.last_post_id().unwrap();
    // Both after the Inbox read: the reactions, and a post in one of them.
    world.clock.advance(std::time::Duration::from_secs(60));
    world.store.react(mine, "flywheel", "👍").unwrap();
    world.store.react(both, "flywheel", "👍").unwrap();
    reply(&world, both, "Since the read");
    let mut listed = vec![mine, both];
    listed.sort_unstable();
    assert_eq!(inbox_unread(&world), listed);

    world.clock.advance(std::time::Duration::from_secs(60));
    let (code, value) = mark_inbox(&world, &phone.session, through);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["marked"], 2, "{value}");
    assert_eq!(inbox_unread(&world), [both], "the post keeps it unread");
    let (_, value) = mark_inbox(&world, &phone.session, through);
    assert_eq!(value["marked"], 0, "{value}");
}

#[test]
fn mark_all_read_in_the_inbox_refuses_a_bad_through_and_a_write_with_no_session() {
    let (world, phone) = enrolled_with("seen-inbox-refused", false);
    let only = post(&world, None, "An update");
    let newest = world.store.last_post_id().unwrap();
    let past = json!({ "through": newest + 1 }).to_string();
    for body in ["", "{}", &past] {
        let (code, value) = seen(&world, Some(&phone.session), "inbox", body);
        assert_eq!(code, "400", "{body:?}: {value}");
    }
    let body = json!({ "through": newest }).to_string();
    let (code, _) = seen(&world, None, "inbox", &body);
    assert_ne!(code, "200");
    assert_eq!(inbox_unread(&world), [only], "nothing was marked");
}

#[test]
fn a_channel_already_named_inbox_keeps_its_own_mark_all_read() {
    let (world, phone) = enrolled_with("seen-inbox-channel", false);
    // `open_work` refuses the slug, so the fixture is a direct insert.
    rusqlite::Connection::open(&world.config.database)
        .unwrap()
        .execute(
            "INSERT INTO works (slug, name, scope, opened_by, keeper, at, last_at)
             VALUES ('inbox', 'Inbox', 'Scope', 'surveyor', NULL, 0, 0)",
            [],
        )
        .unwrap();
    open_work(&world, "eval");
    let held = post(&world, Some("inbox"), "In the channel");
    let other = post(&world, Some("eval"), "Elsewhere");

    // As the app sends a channel's: no body. The channel alone is marked.
    let answer = send_with_no_body(&world, &phone.session, "/api/seen?in=inbox");
    assert_eq!(status(&answer), "200", "{answer}");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["marked"], 1, "{value}");
    assert_eq!(world.store.read_of(held).unwrap().unwrap().0, held);
    assert_eq!(inbox_unread(&world), [other]);
    let (code, value) = seen(&world, Some(&phone.session), "inbox", "{}");
    assert_eq!((code.as_str(), &value["marked"]), ("200", &json!(0)));

    // With `through` it is still the Inbox's.
    let (code, value) = mark_inbox(&world, &phone.session, other);
    assert_eq!((code.as_str(), &value["marked"]), ("200", &json!(1)));
    assert!(inbox_unread(&world).is_empty());
}
