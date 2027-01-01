//! `yard post --ask` and `--fyi` (t-1466): how a configured role says
//! whether a role it names must act or only needs to know.

use super::*;

#[test]
fn masked_post_tells_the_sender() {
    let mut world = World::new("masked-post-notice");
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing())
        .with_redactor(crate::ports::github::redact::Known::new(
            vec![],
            None,
            vec!["lane-host".to_string()],
        ));
    let result = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "lane-host",
        ])
        .unwrap();
    assert_eq!(
        world.store.post(result.text.parse().unwrap()).unwrap().body,
        "[host]"
    );
    assert!(
        result
            .notes
            .iter()
            .any(|note| note.contains("masked") && note.contains("[host] x1")),
        "notes: {:?}",
        result.notes
    );
}

/// A world whose store masks the host name `lane-host` in every post.
fn masking(name: &str) -> World {
    let mut world = World::new(name);
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing())
        .with_redactor(crate::ports::github::redact::Known::new(
            vec![],
            None,
            vec!["lane-host".to_string()],
        ));
    world
}

#[test]
fn a_question_option_masked_tells_the_sender_and_a_typed_mask_does_not() {
    let world = masking("masked-question-notice");
    let question = r#"{"topic": "t", "keep_list": false, "title": "Open it?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "body": ["Allow lane-host on port 22."]}], "recommendation": "A."}"#;
    let asked = world
        .yard(&[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "question", "--text", question,
        ])
        .unwrap();
    assert!(
        asked
            .notes
            .iter()
            .any(|note| note.contains("masked") && note.contains("[host] x1")),
        "notes: {:?}",
        asked.notes
    );
    let typed = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "[host] and nothing else",
        ])
        .unwrap();
    assert!(
        !typed.notes.iter().any(|note| note.contains("masked")),
        "notes: {:?}",
        typed.notes
    );
    let plain = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "nothing to hide",
        ])
        .unwrap();
    assert!(
        !plain.notes.iter().any(|note| note.contains("masked")),
        "notes: {:?}",
        plain.notes
    );
}

#[test]
fn a_post_counts_each_kind_it_masks_and_never_prints_the_value() {
    let world = masking("masked-counts-notice");
    let text = "rule for lane-host and lane-host, from /home/someone/repo";
    let result = world
        .yard(&[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", text,
        ])
        .unwrap();
    let stored = world.store.post(result.text.parse().unwrap()).unwrap();
    assert_eq!(stored.body, "rule for [host] and [host], from ~/repo");
    let notice = result
        .notes
        .iter()
        .find(|note| note.starts_with("masked in the stored post"))
        .unwrap_or_else(|| panic!("notes: {:?}", result.notes));
    assert!(notice.contains("[host] x2, ~ x1"), "{notice}");
    assert!(
        !notice.contains("lane-host") && !notice.contains("someone"),
        "{notice}"
    );
}

fn post(world: &World, args: &[&str]) -> Result<Output, CliError> {
    world.yard(&[&["post", "--text", "hi"], args].concat())
}

/// A plain post from `surveyor`.
fn says(world: &World, args: &[&str]) -> Result<Output, CliError> {
    post(
        world,
        &[&["--from", "surveyor", "--kind", "post"], args].concat(),
    )
}

/// A world where `flywheel` has activations, so a post can start it.
fn activating(name: &str) -> World {
    let mut world = World::new(name);
    world.activate_flywheel();
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    world
}

fn queued(world: &World) -> usize {
    let rows = world.store.activations(Some("flywheel"), None);
    rows.unwrap().len()
}

#[test]
fn a_roles_plain_to_of_a_role_is_refused_on_a_root_and_on_a_reply() {
    let world = World::new("ask-to-refused");
    let root = says(&world, &["--ask", "flywheel"]).unwrap().text;
    let written = world.store.posts_after(0).unwrap().len();
    for args in [
        &["--to", "flywheel"][..],
        &["--tag", "flywheel"],
        &["--to", "owner", "--to", "flywheel"],
        &["--ask", "switchyard", "--to", "flywheel"],
        &["--reply-to", &root, "--to", "flywheel"],
    ] {
        let refused = says(&world, args).unwrap_err().to_string();
        assert!(
            refused.contains("--ask flywheel") && refused.contains("--fyi flywheel"),
            "{args:?}: {refused}"
        );
    }
    assert_eq!(world.store.posts_after(0).unwrap().len(), written);
}

#[test]
fn ask_starts_the_role_and_a_root_with_fyi_alone_starts_nothing() {
    let world = activating("ask-starts");
    let told = says(&world, &["--fyi", "flywheel"]).unwrap();
    assert_eq!(told.notes, ["starts: none; reads later: flywheel"]);
    assert_eq!(queued(&world), 0);
    let stored = world.store.post(told.text.parse().unwrap()).unwrap();
    assert_eq!((stored.addressee.as_str(), &stored.tags[..]), ("", &[][..]));
    assert_eq!(stored.fyi, ["flywheel"]);
    let mut names = world.store.subscribers(stored.id).unwrap();
    names.sort();
    assert_eq!(names, ["flywheel", "surveyor"]);
    assert_eq!(stored.addressee_shown(), "-");

    let neither = says(&world, &[]).unwrap_err().to_string();
    assert!(neither.contains("--ask or --fyi"), "{neither}");

    let asked = says(&world, &["--ask", "flywheel"]).unwrap();
    assert_eq!(asked.notes, ["starts: flywheel; reads later: none"]);
    assert_eq!(queued(&world), 1);
    let stored = world.store.post(asked.text.parse().unwrap()).unwrap();
    assert_eq!(stored.addressee, "flywheel");
    assert_eq!(stored.tags, ["flywheel"]);
}

#[test]
fn one_post_asks_one_role_and_tells_another_but_not_the_same_one() {
    let world = activating("ask-and-fyi");
    let root = says(&world, &["--ask", "flywheel", "--fyi", "switchyard"]).unwrap();
    assert_eq!(root.notes, ["starts: flywheel; reads later: switchyard"]);
    let stored = world.store.post(root.text.parse().unwrap()).unwrap();
    assert_eq!(stored.addressee, "flywheel");
    assert_eq!(stored.fyi, ["switchyard"]);
    assert_eq!(queued(&world), 1);
    let written = world.store.posts_after(0).unwrap().len();
    for args in [
        &["--ask", "flywheel", "--fyi", "flywheel"][..],
        &[
            "--reply-to",
            &root.text,
            "--ask",
            "flywheel",
            "--fyi",
            "flywheel",
        ],
    ] {
        let both = says(&world, args).unwrap_err().to_string();
        assert!(both.contains("both --ask"), "{both}");
    }
    assert_eq!(world.store.posts_after(0).unwrap().len(), written);
}

#[test]
fn a_reply_naming_nobody_is_refused_only_when_nobody_would_read_it() {
    let world = World::new("ask-nobody");
    let reply = |root: &str| says(&world, &["--reply-to", root]);
    // In a Direct thread the owner is there: the reply is to them.
    let direct = says(&world, &["--to", "owner"]).unwrap().text;
    let told = reply(&direct).unwrap().text;
    let told = world.store.post(told.parse().unwrap()).unwrap();
    assert_eq!(told.addressee, "owner");
    // A thread a role opened to nobody, where the owner has not posted.
    let alone = says(&world, &["--to", "all"]).unwrap().text;
    let refused = reply(&alone).unwrap_err().to_string();
    assert!(refused.contains("reach nobody"), "{refused}");
    // Naming someone is taken.
    says(&world, &["--reply-to", &alone, "--to", "owner"]).unwrap();
    says(&world, &["--reply-to", &alone, "--fyi", "flywheel"]).unwrap();
    // Once another role is in it, or the owner has posted, so is naming nobody.
    reply(&alone).unwrap();
    let answered = says(&world, &["--to", "all"]).unwrap().text;
    post(
        &world,
        &["--from", "owner", "--kind", "post", "--reply-to", &answered],
    )
    .unwrap();
    reply(&answered).unwrap();
}

#[test]
fn what_is_not_a_roles_plain_post_to_a_role_keeps_to() {
    let world = activating("ask-unchanged");
    says(&world, &["--to", "owner"]).unwrap();
    let decision = [
        "--from", "surveyor", "--to", "flywheel", "--kind", "decision",
    ];
    post(&world, &decision).unwrap();
    assert_eq!(queued(&world), 1);
    let question = r#"{"topic": "t", "keep_list": false, "title": "Schedule it?", "context": ["Updates wait."], "options": [], "recommendation": "Thursday."}"#;
    let asked = ["post", "--from", "surveyor", "--to", "owner"];
    let kind = ["--kind", "question", "--text", question];
    world.yard(&[&asked[..], &kind[..]].concat()).unwrap();
    let owners = ["--from", "owner", "--to", "flywheel", "--kind", "post"];
    let owners = post(&world, &owners).unwrap().text;
    let stored = world.store.post(owners.parse().unwrap()).unwrap();
    assert_eq!(stored.addressee, "flywheel");
    assert_eq!(queued(&world), 2);
    says(&world, &["--to", "all"]).unwrap();
    let alert = ["--from", "yardd", "--to", "flywheel", "--kind", "alert"];
    post(&world, &alert).unwrap();
}

#[test]
fn an_answer_to_a_post_that_asked_nothing_is_stored_as_a_plain_reply() {
    let world = World::new("answer-plain-reply");
    let root = says(&world, &["--to", "owner"]).unwrap().text;
    let answer = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--kind",
            "answer",
            "--reply-to",
            &root,
            "--to",
            "owner",
        ],
    )
    .unwrap();
    let stored = world.store.post(answer.text.parse().unwrap()).unwrap();
    assert_eq!(stored.kind, PostKind::Post);
    assert_eq!(stored.reply_to, Some(root.parse().unwrap()));
    assert!(
        answer
            .notes
            .iter()
            .any(|note| note.contains("is not a question") && note.contains("plain reply")),
        "{:?}",
        answer.notes
    );
}

/// An answer to a post in no topic is stored as a plain reply to it, to the
/// one `--to` an answer names (t-3268). A role may name another role there,
/// which a role's plain post may not.
#[test]
fn an_answer_to_a_post_in_no_topic_is_a_plain_reply_to_the_name_it_gives() {
    let world = World::new("answer-no-topic");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let note = world
        .store
        .action_post("flywheel", Some(t.id), "the plan for the fix")
        .unwrap();
    let answer = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--kind",
            "answer",
            "--reply-to",
            &note.id.to_string(),
            "--to",
            "flywheel",
        ],
    )
    .unwrap();
    let stored = world.store.post(answer.text.parse().unwrap()).unwrap();
    assert_eq!(stored.kind, PostKind::Post);
    assert_eq!(stored.reply_to, Some(note.id));
    assert_eq!(stored.addressee, "flywheel");
    assert!(
        answer
            .notes
            .iter()
            .any(|note| note.contains("is not a question") && note.contains("plain reply")),
        "{:?}",
        answer.notes
    );
    // An answer names one recipient or none, converted or not.
    let err = post(
        &world,
        &[
            "--from",
            "surveyor",
            "--kind",
            "answer",
            "--reply-to",
            &note.id.to_string(),
            "--to",
            "owner",
            "--to",
            "flywheel",
        ],
    )
    .unwrap_err();
    assert!(err.to_string().contains("give one --to or none"), "{err}");
}

#[test]
fn a_reply_to_yardds_own_post_needs_no_fyi_to_yardd_and_another_name_is_still_refused() {
    // t-3448: yardd reads a reply to its own post without `--fyi yardd`, and
    // says so; any other name that is not a configured role is refused.
    let world = World::new("ask-yardd");
    let alert = world
        .store
        .new_post(&NewPost {
            sender: crate::store::YARDD.into(),
            addressee: Some("surveyor".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "alert".into(),
        })
        .unwrap();
    let told = says(
        &world,
        &["--reply-to", &alert.id.to_string(), "--fyi", "yardd"],
    )
    .unwrap();
    assert_eq!(
        told.notes[0],
        "yardd needs no --fyi: it reads a reply to its own post"
    );
    let stored = world.store.post(told.text.parse().unwrap()).unwrap();
    assert!(stored.fyi.is_empty(), "{:?}", stored.fyi);

    let other = says(&world, &["--to", "all"]).unwrap().text;
    let refused = says(&world, &["--reply-to", &other, "--fyi", "yardd"])
        .unwrap_err()
        .to_string();
    assert!(refused.contains("yardd"), "{refused}");
    let nobody = says(
        &world,
        &["--reply-to", &alert.id.to_string(), "--fyi", "nobody"],
    )
    .unwrap_err()
    .to_string();
    assert!(nobody.contains("nobody"), "{nobody}");
}
