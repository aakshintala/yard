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
            "--ask",
            "flywheel",
            "--ask",
            "switchyard",
            "--kind",
            "post",
            "--text",
            "hi",
        ],
    )
    .unwrap();
    assert_eq!(
        root.notes,
        ["starts: none; reads later: flywheel, switchyard"]
    );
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
            "--ask",
            "flywheel",
            "--ask",
            "switchyard",
            "--ask",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "again",
        ],
    )
    .unwrap();
    let stored = world.store.post(twice.text.parse().unwrap()).unwrap();
    assert_eq!(stored.tags, ["flywheel", "switchyard"]);
    // One name is the addressee and a tag too.
    let one = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "one",
        ],
    )
    .unwrap();
    let stored = world.store.post(one.text.parse().unwrap()).unwrap();
    assert_eq!(stored.addressee, "flywheel");
    assert_eq!(stored.tags, ["flywheel"]);
}

#[test]
fn tag_alone_and_mixed_with_to_on_a_root_act_as_to() {
    let world = World::new("tag-root");
    let alone = post(
        &world,
        &[
            "--from", "owner", "--tag", "flywheel", "--kind", "post", "--text", "hi",
        ],
    )
    .unwrap();
    let stored = world.store.post(alone.text.parse().unwrap()).unwrap();
    assert_eq!(
        (stored.addressee.as_str(), &stored.tags[..]),
        ("flywheel", &["flywheel".to_string()][..])
    );
    let mixed = post(
        &world,
        &[
            "--from",
            "owner",
            "--to",
            "flywheel",
            "--tag",
            "switchyard",
            "--kind",
            "post",
            "--text",
            "hi",
        ],
    )
    .unwrap();
    let stored = world.store.post(mixed.text.parse().unwrap()).unwrap();
    assert_eq!(stored.tags, ["flywheel", "switchyard"]);
}

#[test]
fn a_single_to_of_an_unbudgeted_role_on_a_root_is_refused() {
    let mut world = World::new("single-budget");
    world
        .config
        .roles
        .get_or_insert_default()
        .insert("flywheel".to_string(), crate::config::Role::default());
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let refused = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    )
    .unwrap_err()
    .to_string();
    assert!(refused.contains("max_tokens_per_day"), "{refused}");
}

/// An answer to a plain post in a thread is stored as a plain thread post
/// (t-3268, P-22946): its names are tags, and it has no addressee.
#[test]
fn tag_on_an_answer_to_a_plain_post_is_a_thread_tag() {
    let world = World::new("tag-answer");
    let q = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "why?",
        ],
    )
    .unwrap()
    .text;
    let tagged = post(
        &world,
        &[
            "--from",
            "flywheel",
            "--kind",
            "answer",
            "--reply-to",
            &q,
            "--tag",
            "owner",
            "--text",
            "because",
        ],
    )
    .unwrap();
    let stored = world.store.post(tagged.text.parse().unwrap()).unwrap();
    assert_eq!(stored.kind, PostKind::Post);
    // A thread post goes to all its subscribers.
    assert_eq!(stored.addressee, "all");
    assert_eq!(stored.tags, ["owner"]);
    assert!(
        tagged
            .notes
            .iter()
            .any(|note| note.contains("is not a question")),
        "{:?}",
        tagged.notes
    );
}

/// The same answer named with `--to` in a thread: the name is a tag too.
#[test]
fn to_on_an_answer_to_a_plain_post_is_a_thread_tag() {
    let world = World::new("to-answer");
    let q = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "why?",
        ],
    )
    .unwrap()
    .text;
    let to = post(
        &world,
        &[
            "--from",
            "flywheel",
            "--kind",
            "answer",
            "--reply-to",
            &q,
            "--to",
            "owner",
            "--text",
            "because",
        ],
    )
    .unwrap();
    let stored = world.store.post(to.text.parse().unwrap()).unwrap();
    assert_eq!(stored.kind, PostKind::Post);
    // A thread post goes to all its subscribers.
    assert_eq!(stored.addressee, "all");
    assert_eq!(stored.tags, ["owner"]);
}

#[test]
fn all_stands_alone() {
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
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    )
    .unwrap()
    .text;
    let reply_refused = post(
        &world,
        &[
            "--from",
            "owner",
            "--to",
            "all",
            "--to",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            root.as_str(),
            "--text",
            "look",
        ],
    )
    .unwrap_err();
    assert!(
        reply_refused.to_string().contains("--to all stands alone"),
        "{reply_refused}"
    );
}

#[test]
fn ask_and_fyi_all_are_refused_with_how_to_name_everyone() {
    let world = World::new("ask-all");
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    )
    .unwrap()
    .text;
    for flag in ["--ask", "--fyi"] {
        for reply in [None, Some(root.as_str())] {
            let mut args = vec![
                "--from", "surveyor", "--kind", "post", flag, "all", "--text", "look",
            ];
            if let Some(id) = reply {
                args.extend(["--reply-to", id]);
            }
            let refused = post(&world, &args).unwrap_err().to_string();
            assert!(
                refused.contains(&format!("{flag} all is refused")),
                "{refused}"
            );
            assert!(
                refused.contains("leave the flag out on a reply, or use --to all on a root"),
                "{refused}"
            );
        }
    }
}

#[test]
fn reply_to_all_matches_an_unnamed_reply() {
    let world = World::new("reply-all");
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    )
    .unwrap()
    .text;
    let reply = |to: &[&str]| {
        let mut args = vec!["--from", "surveyor", "--kind", "post", "--reply-to", &root];
        args.extend_from_slice(to);
        args.extend(["--text", "more"]);
        post(&world, &args).unwrap()
    };
    let unnamed = reply(&[]);
    let all = reply(&["--to", "all"]);
    let unnamed = world.store.post(unnamed.text.parse().unwrap()).unwrap();
    let all = world.store.post(all.text.parse().unwrap()).unwrap();
    assert_eq!((all.addressee, all.tags), (unnamed.addressee, unnamed.tags));
}

#[test]
fn to_on_a_reply_brings_a_name_in_and_one_subscribed_changes_nothing() {
    let world = World::new("reply-to");
    let root = post(
        &world,
        &[
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ],
    )
    .unwrap()
    .text;
    let reply = |to: &[&str]| {
        let mut args = vec!["--from", "surveyor", "--kind", "post", "--reply-to", &root];
        for name in to {
            let flag = if *name == "owner" { "--to" } else { "--ask" };
            args.extend([flag, name]);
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
            "post",
            "--reply-to",
            &root,
            "--ask",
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
            "--from", "surveyor", "--to", "owner", "--kind", "question", "--text", body,
        ],
    )
    .unwrap()
    .text;
    let answer = |to: &[&str]| {
        let mut args = vec![
            "--from",
            "owner",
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
        let flag = if from == "owner" { "--to" } else { "--ask" };
        post(
            &world,
            &[
                "--from",
                from,
                flag,
                "switchyard",
                flag,
                "flywheel",
                "--kind",
                "post",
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
            "post",
            "--reply-to",
            &owners.text,
            "--ask",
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
            "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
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
            "post",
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
        "from": "surveyor", "to": "flywheel", "kind": "post", "ticket": null,
        "reply_to": null, "text": "hi", "text_file": null, "reach": null, "repo": null,
        "doc": null, "doc_ticket": null, "replaces": null, "major": false, "tags": [],
        "work": null, "key": null, "headline": null, "seen": null,
    }))
    .unwrap();
    assert_eq!(args.to, ["flywheel"]);
    let none: PostArgs = serde_json::from_value(serde_json::json!({
        "from": "surveyor", "to": null, "kind": "post", "ticket": null,
        "reply_to": 1, "text": "hi", "text_file": null, "reach": null, "repo": null,
        "doc": null, "doc_ticket": null, "replaces": null, "major": false, "tags": [],
        "work": null, "key": null, "headline": null, "seen": null,
    }))
    .unwrap();
    assert!(none.to.is_empty());
}

#[test]
fn an_alert_with_no_recipient_is_refused_not_a_panic() {
    let world = World::new("alert-nobody");
    let refused = post(
        &world,
        &["--from", "owner", "--kind", "alert", "--text", "hi"],
    );
    assert!(refused.is_err());
}

#[test]
fn fyi_subscribes_without_tagging_and_read_prints_it() {
    let world = World::new("fyi");
    let root = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--ask",
            "switchyard",
            "--fyi",
            "flywheel",
            "--fyi",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "hi",
        ],
    )
    .unwrap()
    .text;
    let stored = world.store.post(root.parse().unwrap()).unwrap();
    assert_eq!(stored.fyi, ["flywheel"]);
    assert_eq!(stored.tags, ["switchyard"]);
    assert!(subscribers(&world, &root).contains(&"flywheel".to_string()));
    let shown = world.yard(&["read", "--id", &root]).unwrap().text;
    assert!(shown.contains("fyi: flywheel"), "{shown}");
    let value = world.yard(&["read", "--id", &root]).unwrap().value;
    assert_eq!(value["fyi"], serde_json::json!(["flywheel"]), "{value}");
    let delivered = world.yard(&["read", "--for", "flywheel"]).unwrap().text;
    assert!(delivered.starts_with(&root), "{delivered}");
}

#[test]
fn fyi_takes_a_role_with_activations_and_no_budget_that_to_refuses() {
    let mut world = World::new("fyi-budget");
    world.activate_flywheel();
    let roles = world.config.roles.as_mut().unwrap();
    roles.get_mut("flywheel").unwrap().max_tokens_per_day = None;
    let routing = world.config.park_routing();
    assert!(routing.activating.contains_key("flywheel"));
    assert_eq!(routing.unbudgeted, ["flywheel"]);
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let root = |names: &[&str]| {
        let base: &[&str] = &["--from", "surveyor", "--kind", "post", "--text", "hi"];
        post(&world, &[base, names].concat())
    };
    let refused = root(&["--ask", "flywheel"]).unwrap_err().to_string();
    assert!(refused.contains("max_tokens_per_day"), "{refused}");
    let informed = root(&["--ask", "switchyard", "--fyi", "flywheel"])
        .unwrap()
        .text;
    assert!(subscribers(&world, &informed).contains(&"flywheel".to_string()));
    let delivered = world.yard(&["read", "--for", "flywheel"]).unwrap().text;
    assert!(delivered.starts_with(&informed), "{delivered}");
    let queued = || world.store.activations(Some("flywheel"), None).unwrap();
    assert!(queued().is_empty(), "{:?}", queued());
    // The owner's post does start it: the role can be started.
    let base = ["--from", "owner", "--to", "flywheel", "--kind", "post"];
    post(&world, &[&base[..], &["--text", "go"]].concat()).unwrap();
    assert_eq!(queued().len(), 1, "{:?}", queued());
}

#[test]
fn role_post_fyi_owner_is_accepted() {
    let world = World::new("fyi-owner-accepted");
    post(
        &world,
        &[
            "--from", "surveyor", "--kind", "post", "--text", "hi", "--fyi", "owner",
        ],
    )
    .unwrap();
}

/// `--fyi owner` on a role's plain post is `--to owner`: the same stored
/// post, and naming the owner both ways is naming it once.
#[test]
fn role_post_fyi_owner_stores_what_to_owner_stores() {
    let world = World::new("fyi-owner-is-to");
    let stored = |out: &Output| world.store.post(out.text.parse().unwrap()).unwrap();
    let to_owner = stored(
        &post(
            &world,
            &[
                "--from", "surveyor", "--kind", "post", "--text", "hi", "--to", "owner",
            ],
        )
        .unwrap(),
    );
    let by_fyi = stored(
        &post(
            &world,
            &[
                "--from", "surveyor", "--kind", "post", "--text", "hi", "--fyi", "owner",
            ],
        )
        .unwrap(),
    );
    let both = stored(
        &post(
            &world,
            &[
                "--from", "surveyor", "--kind", "post", "--text", "hi", "--to", "owner", "--fyi",
                "owner",
            ],
        )
        .unwrap(),
    );
    assert_eq!(to_owner.addressee, "owner");
    for same in [&by_fyi, &both] {
        assert_eq!(same.addressee, to_owner.addressee);
        assert_eq!(same.tags, to_owner.tags);
        assert!(same.fyi.is_empty(), "{:?}", same.fyi);
    }
    // Beside another asked role, `--fyi owner` is `--to owner` again.
    let asked_to_owner = stored(
        &post(
            &world,
            &[
                "--from", "surveyor", "--kind", "post", "--text", "hi", "--ask", "flywheel",
                "--to", "owner",
            ],
        )
        .unwrap(),
    );
    let asked_by_fyi = stored(
        &post(
            &world,
            &[
                "--from", "surveyor", "--kind", "post", "--text", "hi", "--ask", "flywheel",
                "--fyi", "owner",
            ],
        )
        .unwrap(),
    );
    assert_eq!(asked_by_fyi.addressee, asked_to_owner.addressee);
    assert_eq!(asked_by_fyi.tags, asked_to_owner.tags);
    assert!(asked_by_fyi.fyi.is_empty(), "{:?}", asked_by_fyi.fyi);
}

#[test]
fn fyi_is_refused_for_a_name_in_to_the_owner_and_outside_a_thread() {
    let world = World::new("fyi-refused");
    let refused = |args: &[&str]| {
        let base: &[&str] = &["--from", "surveyor", "--text", "hi"];
        post(&world, &[base, args].concat())
            .unwrap_err()
            .to_string()
    };
    let both = refused(&["--kind", "post", "--ask", "flywheel", "--fyi", "flywheel"]);
    assert!(both.contains("both --ask (or --to) and --fyi"), "{both}");
    let unknown = refused(&["--kind", "post", "--ask", "flywheel", "--fyi", "nobody"]);
    assert!(unknown.contains("not a configured role"), "{unknown}");
    assert!(
        world
            .yard(&["read", "--for", "flywheel"])
            .unwrap()
            .text
            .is_empty()
    );
}

/// A major decision with no `--to` goes to its default ratifier, here
/// flywheel for surveyor: a mark on that role would leave the decision
/// waiting for a role nothing starts.
#[test]
fn fyi_is_refused_for_the_default_ratifier_of_a_major_decision() {
    let mut world = World::new("fyi-ratifier");
    world.activate_flywheel();
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let decide = |names: &[&str]| {
        let text = "A rule\nRead at: none.\n\nIt holds.";
        let base: &[&str] = &["--from", "surveyor", "--kind", "decision", "--major"];
        post(&world, &[base, &["--text", text], names].concat())
    };
    let queued = || world.store.activations(Some("flywheel"), None).unwrap();
    let refused = decide(&["--fyi", "flywheel"]).unwrap_err().to_string();
    assert!(
        refused.contains("flywheel ratifies this decision"),
        "{refused}"
    );
    let unread = world.yard(&["read", "--for", "flywheel"]).unwrap().text;
    assert!(unread.is_empty(), "{unread}");
    assert!(queued().is_empty(), "{:?}", queued());
    // A mark on another role leaves the default ratifier started.
    let id = decide(&["--fyi", "switchyard"]).unwrap().text;
    let stored = world.store.post(id.parse().unwrap()).unwrap();
    assert_eq!(stored.addressee, "flywheel");
    assert_eq!(stored.fyi, ["switchyard"]);
    assert_eq!(queued().len(), 1, "{:?}", queued());
}

#[test]
fn a_roles_post_prints_whom_it_starts_and_who_reads_it_later() {
    let mut world = World::new("starts-reads-later");
    world.activate_flywheel();
    let post = |world: &World, args: &[&str]| {
        let args = ["post"].iter().chain(args).copied().collect::<Vec<_>>();
        world.yard_as("surveyor", &args)
    };
    let root = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--ask",
            "flywheel",
            "--ask",
            "switchyard",
            "--kind",
            "post",
            "--text",
            "hi",
        ],
    )
    .unwrap();
    let named = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--reply-to",
            &root.text,
            "--ask",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "yours",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(named.notes, ["starts: flywheel; reads later: switchyard"]);
    assert_eq!(named.value["starts"], serde_json::json!(["flywheel"]));
    assert_eq!(
        named.value["reads_later"],
        serde_json::json!(["switchyard"])
    );
    let nobody = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--reply-to",
            &root.text,
            "--kind",
            "post",
            "--text",
            "ok",
        ],
    )
    .unwrap();
    assert_eq!(
        nobody.notes,
        ["starts: none; reads later: flywheel, switchyard"]
    );
    // The owner's post is not told either.
    let owners = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--reply-to",
            &root.text,
            "--kind",
            "post",
            "--text",
            "go",
        ])
        .unwrap();
    assert!(owners.notes.is_empty(), "{:?}", owners.notes);
}
