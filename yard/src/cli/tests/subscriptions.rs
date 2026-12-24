//! `yard topic subscribe` and `unsubscribe`, and `read --open-topics` over
//! subscriptions (console-api.md, The board).

use super::*;

fn post(world: &World, args: &[&str]) -> String {
    world.yard(&[&["post"], args].concat()).unwrap().text
}

fn ids(world: &World, args: &[&str]) -> Vec<String> {
    world
        .yard(args)
        .unwrap()
        .text
        .lines()
        .map(|line| line.split('\t').next().unwrap().to_string())
        .collect()
}

#[test]
fn subscribe_and_unsubscribe_decide_who_a_later_post_reaches() {
    let world = World::new("subscribe");
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    );
    let reply = |text: &str| {
        post(
            &world,
            &[
                "--from",
                "surveyor",
                "--kind",
                "post",
                "--reply-to",
                &root,
                "--text",
                text,
            ],
        )
    };
    let reaches =
        |name: &str, id: &str| ids(&world, &["read", "--for", name]).contains(&id.to_string());
    let subscribed = world
        .yard(&["topic", "subscribe", &root, "--by", "switchyard"])
        .unwrap();
    assert_eq!(
        subscribed.text,
        format!("switchyard subscribed to topic {root}")
    );
    let first = reply("one");
    assert!(reaches("switchyard", &first));
    let unsubscribed = world
        .yard(&["topic", "unsubscribe", &root, "--by", "switchyard"])
        .unwrap();
    assert_eq!(
        unsubscribed.text,
        format!("switchyard unsubscribed from topic {root}")
    );
    let second = reply("two");
    assert!(!reaches("switchyard", &second));
    assert!(reaches("flywheel", &second));
    // Neither writes a post.
    let topic = world.store.topic(root.parse().unwrap()).unwrap();
    assert_eq!(topic.replies.len(), 2);
    assert!(!topic.is_subscribed("switchyard"));
}

#[test]
fn open_topics_lists_the_subscribed_threads_with_the_unread_first() {
    let world = World::new("open-topics");
    let note = |to: &str, text: &str| {
        post(
            &world,
            &[
                "--from", "surveyor", "--ask", to, "--kind", "post", "--text", text,
            ],
        )
    };
    let read = note("flywheel", "read one");
    let unread = note("flywheel", "unread one");
    let elsewhere = note("switchyard", "not flywheel's");
    // Flywheel replies in the first, older thread: nothing there is unread.
    post(
        &world,
        &[
            "--from",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            &read,
            "--text",
            "seen",
        ],
    );
    let open = world
        .yard(&["read", "--for", "flywheel", "--open-topics"])
        .unwrap()
        .text;
    let rows: Vec<Vec<&str>> = open
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    let listed: Vec<&str> = rows.iter().map(|row| row[0]).collect();
    assert_eq!(listed, [unread.as_str(), read.as_str()], "{open}");
    assert!(!listed.contains(&elsewhere.as_str()));
    assert_eq!(rows[0][4], "unread");
    assert_eq!(rows[1][4], "-");
}

#[test]
fn open_topics_shows_an_owners_long_first_line_fitted() {
    let world = World::new("open-topics-fit");
    let long = "x".repeat(300);
    let root = post(
        &world,
        &[
            "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", &long,
        ],
    );
    let open = world
        .yard(&["read", "--for", "flywheel", "--open-topics"])
        .unwrap()
        .text;
    let row: Vec<&str> = open.lines().next().unwrap().split('\t').collect();
    assert_eq!(row[0], root);
    assert!(row[5].len() <= 140, "{open}");
    assert!(row[5].ends_with('…'), "{open}");
}
