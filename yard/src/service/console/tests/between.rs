//! The threads between roles (console-api.md, Read endpoints,
//! `GET /api/topics`, `between=roles`; ticket 52) through a socket and
//! through `yard topic list --between roles`, which page one store query.

use std::time::Duration;

use super::tickets::json_of;
use super::*;
use crate::store::{NewPost, PostKind};

fn post(world: &World, sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>) -> i64 {
    world
        .store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: reply_to.is_none().then(|| to.to_string()),
            kind,
            ticket: None,
            reply_to,
            body: format!("From {sender} to {to}."),
        })
        .unwrap()
        .id
}

/// A thread from one role to another that the owner is not subscribed to.
fn between(world: &World, sender: &str, to: &str) -> i64 {
    let root = post(world, sender, to, PostKind::Post, None);
    world.store.unsubscribe_topic(root, "owner").unwrap();
    root
}

fn page(world: &World, query: &str) -> Value {
    json_of(world, &format!("/api/topics?between=roles{query}"))
}

fn ids(page: &Value) -> Vec<i64> {
    page["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| topic["id"].as_i64().unwrap())
        .collect()
}

/// `yard topic list --between roles` with `more` flags, run on the world's
/// store: the command's value.
fn listed(world: &World, more: &[&str]) -> Value {
    let mut args = vec!["yard", "--config", "unused.toml", "--json", "topic", "list"];
    args.extend(["--between", "roles"]);
    args.extend(more);
    let cli = crate::cli::Cli::try_parse_from(args).unwrap();
    crate::cli::execute_store(
        &cli.command,
        &world.store,
        &world.config,
        &mut std::io::empty(),
    )
    .unwrap()
    .value
}

fn listed_ids(value: &Value) -> Vec<i64> {
    value["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|thread| thread["root"].as_i64().unwrap())
        .collect()
}

#[test]
fn a_thread_between_roles_the_owner_is_not_subscribed_to_is_listed() {
    let world = world("between-listed", Duration::from_secs(5));
    let thread = between(&world, "surveyor", "flywheel");
    assert_eq!(ids(&page(&world, "")), vec![thread]);
}

#[test]
fn a_thread_the_owner_is_subscribed_to_is_left_out() {
    let world = world("between-subscribed", Duration::from_secs(5));
    let mine = post(&world, "surveyor", "flywheel", PostKind::Post, None);
    world.store.subscribe_topic(mine, "owner").unwrap();
    let theirs = between(&world, "flywheel", "switchyard");
    assert_eq!(ids(&page(&world, "")), vec![theirs]);
}

#[test]
fn an_alert_no_role_wrote_in_is_left_out_and_one_a_role_answered_is_listed() {
    let world = world("between-alerts", Duration::from_secs(5));
    let silent = post(&world, "yardd", "owner", PostKind::Alert, None);
    world.store.unsubscribe_topic(silent, "owner").unwrap();
    let answered = post(&world, "yardd", "owner", PostKind::Alert, None);
    world.store.unsubscribe_topic(answered, "owner").unwrap();
    post(
        &world,
        "flywheel",
        "surveyor",
        PostKind::Post,
        Some(answered),
    );
    assert_eq!(ids(&page(&world, "")), vec![answered]);
}

#[test]
fn an_event_is_no_roles_post_and_moves_no_thread() {
    let world = world("between-events", Duration::from_secs(5));
    let older = between(&world, "surveyor", "flywheel");
    let newer = between(&world, "flywheel", "surveyor");
    // A rename appends an event: the renamed thread keeps its place.
    world
        .store
        .rename_topic(older, "owner", "Renamed, still older")
        .unwrap();
    assert_eq!(ids(&page(&world, "")), vec![newer, older]);
    // A thread only an event names a role in is not between roles.
    let alert = post(&world, "yardd", "owner", PostKind::Alert, None);
    world.store.unsubscribe_topic(alert, "owner").unwrap();
    world
        .store
        .rename_topic(alert, "owner", "Named by the owner")
        .unwrap();
    assert_eq!(ids(&page(&world, "")), vec![newer, older]);
}

#[test]
fn threads_are_ordered_by_their_latest_post() {
    let world = world("between-order", Duration::from_secs(5));
    let first = between(&world, "surveyor", "flywheel");
    let second = between(&world, "flywheel", "switchyard");
    let third = between(&world, "switchyard", "surveyor");
    post(&world, "flywheel", "surveyor", PostKind::Post, Some(first));
    assert_eq!(ids(&page(&world, "")), vec![first, third, second]);
}

#[test]
fn a_hundred_and_twenty_threads_come_in_three_pages_none_twice() {
    let world = world("between-pages", Duration::from_secs(10));
    let threads: Vec<i64> = (0..120)
        .map(|_| between(&world, "surveyor", "flywheel"))
        .collect();
    let one = page(&world, "");
    assert_eq!(ids(&one).len(), 50);
    let mut seen = ids(&one);
    // A thread on the first page gets a post before the second is read.
    post(
        &world,
        "flywheel",
        "surveyor",
        PostKind::Post,
        Some(seen[10]),
    );
    let before = one["next_before"].as_i64().unwrap();
    let two = page(&world, &format!("&before={before}"));
    assert_eq!(ids(&two).len(), 50);
    seen.extend(ids(&two));
    let before = two["next_before"].as_i64().unwrap();
    let three = page(&world, &format!("&before={before}"));
    assert_eq!(ids(&three).len(), 20);
    assert_eq!(three["next_before"], Value::Null);
    seen.extend(ids(&three));
    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), 120, "a thread was given twice");
    let mut expected = threads.clone();
    expected.sort();
    assert_eq!(sorted, expected);
}

#[test]
fn between_takes_only_roles() {
    let world = world("between-bad", Duration::from_secs(5));
    let answer = owner_get(&world, "/api/topics?between=owner");
    assert_eq!(status(&answer), "400", "{answer}");
}

#[test]
fn search_finds_a_thread_between_roles_by_its_title_and_by_a_post() {
    let world = world("between-search", Duration::from_secs(5));
    let titled = between(&world, "surveyor", "flywheel");
    world
        .store
        .rename_topic(titled, "surveyor", "Marmoset ledger")
        .unwrap();
    let replied = between(&world, "flywheel", "switchyard");
    world
        .store
        .new_post(&NewPost {
            sender: "switchyard".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(replied),
            body: "The pangolin gauge reads low.".to_string(),
        })
        .unwrap();
    let found = |query: &str| -> Vec<Value> {
        json_of(&world, &format!("/api/search?q={query}"))["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|result| result["id"].clone())
            .collect()
    };
    assert_eq!(found("marmoset"), vec![Value::from(titled)]);
    assert_eq!(found("pangolin"), vec![Value::from(replied)]);
}

#[test]
fn the_command_and_the_endpoint_give_the_same_threads_and_pages() {
    let world = world("between-command", Duration::from_secs(10));
    for n in 0..60 {
        let roles = ["surveyor", "flywheel", "switchyard"];
        between(&world, roles[n % 3], roles[(n + 1) % 3]);
    }
    let alert = post(&world, "yardd", "owner", PostKind::Alert, None);
    world.store.unsubscribe_topic(alert, "owner").unwrap();
    let one = page(&world, "");
    let listed_one = listed(&world, &[]);
    assert_eq!(listed_ids(&listed_one), ids(&one));
    assert_eq!(listed_one["next_before"], one["next_before"]);
    let before = one["next_before"].as_i64().unwrap().to_string();
    let two = page(&world, &format!("&before={before}"));
    let listed_two = listed(&world, &["--before", &before]);
    assert_eq!(listed_ids(&listed_two), ids(&two));
    assert_eq!(ids(&two).len(), 10);
    assert_eq!(listed_two["next_before"], Value::Null);
}

#[test]
fn the_command_prints_a_line_per_thread_and_next_before() {
    let world = world("between-text", Duration::from_secs(5));
    let thread = between(&world, "surveyor", "flywheel");
    let reply = post(&world, "flywheel", "surveyor", PostKind::Post, Some(thread));
    let cli = crate::cli::Cli::try_parse_from([
        "yard",
        "--config",
        "unused.toml",
        "topic",
        "list",
        "--between",
        "roles",
    ])
    .unwrap();
    let output = crate::cli::execute_store(
        &cli.command,
        &world.store,
        &world.config,
        &mut std::io::empty(),
    )
    .unwrap();
    let title = world.store.topic(thread).unwrap().title();
    assert_eq!(
        output.text,
        format!("{thread} {reply} surveyor,flywheel {title}\nnext_before: -")
    );
    assert!(
        crate::cli::Cli::try_parse_from([
            "yard",
            "--config",
            "x.toml",
            "topic",
            "list",
            "--between",
            "owner",
        ])
        .is_err()
    );
}

#[test]
fn the_other_filters_combine_with_between_before_the_page_is_cut() {
    let world = world("between-filters", Duration::from_secs(5));
    let first = between(&world, "surveyor", "flywheel");
    let second = between(&world, "switchyard", "surveyor");
    assert_eq!(ids(&page(&world, "&role=flywheel")), vec![first]);
    assert_eq!(ids(&page(&world, "&role=nobody")), Vec::<i64>::new());
    assert_eq!(ids(&page(&world, "&work=no-such-work")), Vec::<i64>::new());
    assert_eq!(ids(&page(&world, "&ticket=t-9999")), Vec::<i64>::new());
    assert_eq!(ids(&page(&world, "&general=1")), vec![second, first]);
}

#[test]
fn matching_work_ticket_general_and_needs_filters_return_their_threads() {
    let world = world("between-matching-filters", Duration::from_secs(10));
    world
        .store
        .open_work(&crate::store::NewWork {
            slug: "matching-work".into(),
            name: "Matching work".into(),
            scope: "Between-role filters".into(),
            keeper: None,
            by: "owner".into(),
        })
        .unwrap();
    let work = between(&world, "surveyor", "flywheel");
    world
        .store
        .place_topic(work, Some("matching-work"), "owner")
        .unwrap();
    let ticket_id = super::tickets::ticket(&world, "yard", "Matching ticket", "", None);
    let ticket = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Post,
            ticket: Some(ticket_id),
            reply_to: None,
            body: "A thread about the matching ticket.".into(),
        })
        .unwrap()
        .id;
    world.store.unsubscribe_topic(ticket, "owner").unwrap();
    let needs = post(&world, "yardd", "owner", PostKind::Alert, None);
    world.store.unsubscribe_topic(needs, "owner").unwrap();
    post(&world, "flywheel", "", PostKind::Post, Some(needs));
    let general = between(&world, "surveyor", "flywheel");

    // More than a page of newer work threads must not hide the older matches.
    let mut work_threads = Vec::new();
    for _ in 0..51 {
        let root = between(&world, "surveyor", "flywheel");
        world
            .store
            .place_topic(root, Some("matching-work"), "owner")
            .unwrap();
        work_threads.push(root);
    }
    work_threads.reverse();
    work_threads.push(work);
    let first = page(&world, "&work=matching-work");
    assert_eq!(ids(&first), work_threads[..50]);
    let before = first["next_before"].as_i64().unwrap();
    let second = page(&world, &format!("&work=matching-work&before={before}"));
    assert_eq!(ids(&second), work_threads[50..]);
    assert_eq!(second["next_before"], Value::Null);
    assert_eq!(
        ids(&page(&world, &format!("&ticket={ticket_id}"))),
        vec![ticket]
    );
    assert_eq!(ids(&page(&world, "&needs=1")), vec![needs]);
    assert_eq!(
        ids(&page(&world, "&general=1")),
        vec![general, needs, ticket]
    );
    assert_eq!(ids(&page(&world, "&general=1&needs=1")), vec![needs]);
    assert!(ids(&page(&world, "&work=matching-work&general=1")).is_empty());
}
