//! `yard post --to`, repeatable: the one flag that names a post's
//! recipients, and `--tag`, its deprecated older name (console-api.md,
//! Tags).

use super::*;

fn post(world: &World, args: &[&str]) -> Result<Output, CliError> {
    world.yard(&[&["post"], args].concat())
}

fn subscribers(world: &World, root: &str) -> Vec<String> {
    world.store.subscribers(root.parse().unwrap()).unwrap()
}

#[test]
fn a_root_to_two_names_opens_one_thread_both_are_subscribed_to() {
    let world = World::new("two-names");
    let root = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--to",
            "flywheel",
            "--to",
            "switchyard",
            "--kind",
            "note",
            "--text",
            "hi",
        ],
    )
    .unwrap();
    assert!(root.notes.is_empty(), "{:?}", root.notes);
    let stored = world.store.post(root.text.parse().unwrap()).unwrap();
    // The first name for older readers; every name a tag.
    assert_eq!(stored.addressee, "flywheel");
    assert_eq!(stored.tags, ["flywheel", "switchyard"]);
    let mut names = subscribers(&world, &root.text);
    names.sort();
    assert_eq!(names, ["flywheel", "surveyor", "switchyard"]);
    // A name given twice is named once.
    let twice = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--to",
            "flywheel",
            "--to",
            "switchyard",
            "--to",
            "flywheel",
            "--kind",
            "note",
            "--text",
            "again",
        ],
    )
    .unwrap();
    let stored = world.store.post(twice.text.parse().unwrap()).unwrap();
    assert_eq!(stored.tags, ["flywheel", "switchyard"]);
    // One name is the addressee alone, as before.
    let one = post(
        &world,
        &[
            "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "one",
        ],
    )
    .unwrap();
    let stored = world.store.post(one.text.parse().unwrap()).unwrap();
    assert_eq!(
        (stored.addressee.as_str(), stored.tags.len()),
        ("flywheel", 0)
    );
}

#[test]
fn all_stands_alone_and_a_post_in_no_thread_takes_one_name() {
    let world = World::new("all-alone");
    let refused = post(
        &world,
        &[
            "--from", "surveyor", "--to", "all", "--to", "flywheel", "--kind", "alert", "--text",
            "look",
        ],
    )
    .unwrap_err();
    assert!(
        refused.to_string().contains("--to all stands alone"),
        "{refused}"
    );
    let all = post(
        &world,
        &[
            "--from", "surveyor", "--to", "all", "--kind", "alert", "--text", "look",
        ],
    )
    .unwrap();
    assert_eq!(
        world
            .store
            .post(all.text.parse().unwrap())
            .unwrap()
            .addressee,
        "all"
    );
    // A report belongs to no thread: a second name is refused, writing nothing.
    let report = post(
        &world,
        &[
            "--from", "surveyor", "--to", "owner", "--to", "flywheel", "--kind", "report",
            "--text", "done",
        ],
    )
    .unwrap_err();
    assert!(
        report.to_string().contains("valid only on a topic root"),
        "{report}"
    );
}

#[test]
fn to_on_a_reply_brings_a_name_in_and_one_subscribed_changes_nothing() {
    let world = World::new("reply-to");
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "hi",
        ],
    )
    .unwrap()
    .text;
    let reply = |to: &[&str]| {
        let mut args = vec!["--from", "surveyor", "--kind", "reply", "--reply-to", &root];
        for name in to {
            args.extend(["--to", name]);
        }
        args.extend(["--text", "more"]);
        post(&world, &args)
    };
    let brought = reply(&["owner"]).unwrap();
    let stored = world.store.post(brought.text.parse().unwrap()).unwrap();
    assert_eq!(stored.tags, ["owner"]);
    assert!(subscribers(&world, &root).contains(&"owner".to_string()));
    // Naming one already subscribed is allowed.
    let before = subscribers(&world, &root);
    reply(&["flywheel", "owner"]).unwrap();
    assert_eq!(subscribers(&world, &root), before);
    // A lane names no one.
    let lane = post(
        &world,
        &[
            "--from",
            "lane-t-1",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--to",
            "switchyard",
            "--text",
            "x",
        ],
    );
    assert!(lane.is_err());
}

#[test]
fn an_answer_takes_its_questions_writer_or_none() {
    let world = World::new("answer-to");
    let body = r#"{"topic": "t", "keep_list": false, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = post(
        &world,
        &[
            "--from", "surveyor", "--to", "flywheel", "--kind", "question", "--text", body,
        ],
    )
    .unwrap()
    .text;
    let answer = |to: &[&str]| {
        let mut args = vec![
            "--from",
            "flywheel",
            "--kind",
            "answer",
            "--reply-to",
            &question,
        ];
        for name in to {
            args.extend(["--to", name]);
        }
        args.extend(["--text", "A. Yes"]);
        post(&world, &args)
    };
    let two = answer(&["surveyor", "switchyard"]).unwrap_err();
    assert!(two.to_string().contains("one --to or none"), "{two}");
    assert!(answer(&["switchyard"]).is_err());
    let answered = answer(&["surveyor"]).unwrap();
    assert_eq!(
        world
            .store
            .post(answered.text.parse().unwrap())
            .unwrap()
            .addressee,
        "surveyor"
    );
}

#[test]
fn a_roles_to_of_a_role_with_no_budget_is_refused_and_the_owners_is_not() {
    let mut world = World::new("to-budget");
    world
        .config
        .roles
        .get_or_insert_default()
        .insert("flywheel".to_string(), crate::config::Role::default());
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let root = |from: &str| {
        post(
            &world,
            &[
                "--from",
                from,
                "--to",
                "switchyard",
                "--to",
                "flywheel",
                "--kind",
                "note",
                "--text",
                "hi",
            ],
        )
    };
    let refused = root("surveyor").unwrap_err().to_string();
    assert!(refused.contains("max_tokens_per_day"), "{refused}");
    assert!(world.store.posts_after(0).unwrap().is_empty());
    let owners = root("owner").unwrap();
    let stored = world.store.post(owners.text.parse().unwrap()).unwrap();
    assert_eq!(stored.tags, ["switchyard", "flywheel"]);
    // On a reply too.
    let reply = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--kind",
            "reply",
            "--reply-to",
            &owners.text,
            "--to",
            "flywheel",
            "--text",
            "more",
        ],
    )
    .unwrap_err();
    assert!(reply.to_string().contains("max_tokens_per_day"), "{reply}");
}

#[test]
fn tag_is_taken_as_to_with_a_deprecation_line() {
    let world = World::new("tag-deprecated");
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "hi",
        ],
    )
    .unwrap()
    .text;
    let tagged = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--tag",
            "owner",
            "--text",
            "more",
        ],
    )
    .unwrap();
    assert!(
        tagged
            .notes
            .iter()
            .any(|note| note.contains("--tag is deprecated")),
        "{:?}",
        tagged.notes
    );
    assert_eq!(
        world.store.post(tagged.text.parse().unwrap()).unwrap().tags,
        ["owner"]
    );
    assert!(subscribers(&world, &root).contains(&"owner".to_string()));
}

#[test]
fn an_older_clients_single_to_still_reads() {
    let args: PostArgs = serde_json::from_value(serde_json::json!({
        "from": "surveyor", "to": "flywheel", "kind": "note", "ticket": null,
        "reply_to": null, "text": "hi", "text_file": null, "reach": null, "repo": null,
        "doc": null, "doc_ticket": null, "replaces": null, "major": false, "tags": [],
        "work": null, "key": null, "headline": null, "seen": null,
    }))
    .unwrap();
    assert_eq!(args.to, ["flywheel"]);
    let none: PostArgs = serde_json::from_value(serde_json::json!({
        "from": "surveyor", "to": null, "kind": "reply", "ticket": null,
        "reply_to": 1, "text": "hi", "text_file": null, "reach": null, "repo": null,
        "doc": null, "doc_ticket": null, "replaces": null, "major": false, "tags": [],
        "work": null, "key": null, "headline": null, "seen": null,
    }))
    .unwrap();
    assert!(none.to.is_empty());
}
