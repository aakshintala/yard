use super::*;

#[test]
fn yard_topic_rename_titles_a_thread_its_role_is_subscribed_to() {
    let world = World::new("rename");
    let root = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--ask",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "hi\nthere",
        ])
        .unwrap()
        .text;
    let rename = |by: &str, title: &str| {
        world
            .yard(&["topic", "rename", &root, "--title", title, "--by", by])
            .map(|out| out.text)
    };
    assert_eq!(
        rename("flywheel", "Greeting").unwrap(),
        "Flywheel renamed this thread from hi"
    );
    let open = world
        .yard(&["read", "--for", "flywheel", "--open-topics"])
        .unwrap()
        .text;
    assert!(open.ends_with("\tGreeting"), "{open}");
    // Not subscribed, and a title over the bound: refused, nothing written.
    assert!(rename("switchyard", "Mine").is_err());
    assert!(rename("flywheel", &"x".repeat(121)).is_err());
    let topic = world.store.topic(root.parse().unwrap()).unwrap();
    assert_eq!(topic.title(), "Greeting");
    assert_eq!(topic.replies.len(), 1);
    // A settled thread is renamed too: a thread never closes.
    let id = root.parse().unwrap();
    world.store.resolve_topic(id, "yardd", None).unwrap();
    rename("flywheel", "Again").unwrap();
    assert_eq!(world.store.topic(id).unwrap().title(), "Again");
}

#[test]
fn a_tag_subscribes_and_reads_print_subscribers_comma_separated_and_unread() {
    let world = World::new("tags");
    let post = |args: &[&str]| world.yard(&[&["post"], args].concat()).map(|out| out.text);
    let root = post(&[
        "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
    ])
    .unwrap();
    post(&[
        "--from",
        "surveyor",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--ask",
        "switchyard",
        "--text",
        "@owner look",
    ])
    .unwrap();
    let open = world
        .yard(&["read", "--for", "flywheel", "--open-topics"])
        .unwrap()
        .text;
    assert_eq!(
        open,
        format!("{root}\tpost\t-\tsurveyor,switchyard\tunread\thi")
    );
    let topic = world.yard(&["read", "--topic", &root]).unwrap().text;
    assert_eq!(
        topic.lines().next().unwrap(),
        format!("topic\t{root}\topen\tflywheel,surveyor,switchyard")
    );
    // An unknown name is refused, and so is a lane's tag.
    for (from, tag) in [("surveyor", "nobody"), ("lane-t-1", "flywheel")] {
        let refused = post(&[
            "--from",
            from,
            "--kind",
            "post",
            "--reply-to",
            &root,
            "--to",
            tag,
            "--text",
            "x",
        ]);
        assert!(refused.is_err(), "{from} {tag}");
    }
    // `@owner` in a body tagged no one.
    assert!(
        !world
            .store
            .subscribers(root.parse().unwrap())
            .unwrap()
            .contains(&"owner".to_string())
    );
}

#[test]
fn a_commitment_is_added_listed_fired_to_a_waiter_and_closed() {
    let mut world = World::new("commitments");
    world.config.roles.get_or_insert_default().insert(
        "flywheel".to_string(),
        crate::config::Role {
            commitments_cap: 1,
            ..crate::config::Role::default()
        },
    );
    world.new_ticket("one", &[]);
    let add = |world: &World, role: &str, when: &str| {
        world.yard(&[
            "commitment",
            "add",
            "--role",
            role,
            "--when",
            when,
            "--then",
            "rebase t-2",
        ])
    };
    let added = add(&world, "surveyor", "ticket:1:merged").unwrap();
    assert_eq!(
        added.text,
        "C-1\tsurveyor\topen\tticket:1:merged\trebase t-2"
    );
    // The cap is the role's own: flywheel's is 1, surveyor's the default.
    add(&world, "flywheel", "ticket:t-1:parked").unwrap();
    let capped = add(&world, "flywheel", "ticket:t-1:closed").unwrap_err();
    assert!(capped.to_string().contains("cap"), "{capped}");
    add(&world, "surveyor", "ticket:t-1:closed").unwrap();
    let bad = add(&world, "surveyor", "ticket:t-1:opened").unwrap_err();
    assert!(bad.to_string().contains(crate::store::TRIGGER_FORMS));

    world
        .store
        .append_event(TicketId(1), "merge.done", &json!({"pr": 1, "commit": "c"}))
        .unwrap();
    let waited = world.yard(&[
        "wait",
        "--for",
        "surveyor",
        "--after",
        "0",
        "--timeout",
        "0",
    ]);
    let waited = waited.unwrap();
    let posts = waited.value["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["kind"], "due");
    assert_eq!(posts[0]["sender"], "yardd");
    assert_eq!(posts[0]["addressee"], "surveyor");
    assert!(
        posts[0]["body"]
            .as_str()
            .unwrap()
            .starts_with("surveyor has owed a reply here for 1 minute\n\nC-1: rebase t-2\ntrigger: ticket:1:merged\n"),
        "{}",
        posts[0]["body"]
    );

    let listed = world
        .yard(&["commitment", "list", "--role", "surveyor"])
        .unwrap();
    assert_eq!(
        listed.text,
        "C-1\tsurveyor\tfired\tticket:1:merged\trebase t-2\n\
             C-3\tsurveyor\topen\tticket:t-1:closed\trebase t-2"
    );
    let fired = world
        .yard(&["commitment", "list", "--state", "fired"])
        .unwrap();
    assert_eq!(fired.value.as_array().unwrap().len(), 1);

    world.yard(&["commitment", "done", "C-1"]).unwrap();
    world
        .yard(&["commitment", "drop", "3", "--why", "moot"])
        .unwrap();
    let again = world.yard(&["commitment", "done", "C-3"]).unwrap_err();
    assert!(again.to_string().contains("dropped"), "{again}");
    let all = world
        .yard(&["commitment", "list", "--state", "all"])
        .unwrap();
    assert_eq!(all.value.as_array().unwrap().len(), 3);
    let live = world.yard(&["commitment", "list"]).unwrap();
    assert_eq!(live.value.as_array().unwrap().len(), 1);

    // --ticket is for a timed reminder, and refuses storing nothing.
    let about = |when: &str, ticket: &str| {
        let mut args = vec![
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            when,
            "--then",
            "look",
            "--ticket",
            ticket,
        ];
        if when.starts_with("in:") {
            args.extend(["--no-event", "a reply"]);
        }
        world.yard(&args)
    };
    let open = |world: &World| {
        let open = [crate::store::CommitmentState::Open];
        world.store.commitments(None, &open).unwrap()
    };
    let held = open(&world).len();
    let event = about("ticket:1:merged", "t-1").unwrap_err();
    assert!(
        event
            .to_string()
            .contains("--ticket is for a timed reminder")
    );
    assert!(about("in:5m", "t-99").is_err());
    assert_eq!(open(&world).len(), held);
    about("in:5m", "t-1").unwrap();
    let added = open(&world).pop().unwrap();
    assert_eq!(added.about_ticket, Some(TicketId(1)));
}

#[test]
fn a_commitment_is_marked_for_the_normal_model_and_listed_so() {
    let world = World::new("normal-model");
    let add = |extra: &[&str]| {
        let mut args = vec![
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            "in:5m",
            "--then",
            "look",
            "--no-event",
            "a reply",
        ];
        args.extend(extra);
        world.yard(&args).unwrap().text
    };
    assert!(add(&["--normal-model"]).contains("open, normal model"));
    assert!(!add(&[]).contains("normal model"));
    let marked = world
        .yard(&["commitment", "mark", "C-2", "--normal-model"])
        .unwrap();
    assert!(
        marked.text.contains("open, normal model"),
        "{}",
        marked.text
    );
    let cleared = world.yard(&["commitment", "mark", "1", "--clear"]).unwrap();
    assert!(!cleared.text.contains("normal model"), "{}", cleared.text);
    let listed = world.yard(&["commitment", "list"]).unwrap().text;
    let lines: Vec<&str> = listed.lines().collect();
    assert!(!lines[0].contains("normal model"), "{listed}");
    assert!(lines[1].contains("normal model"), "{listed}");
    world
        .yard(&["commitment", "drop", "C-2", "--why", "answered"])
        .unwrap();
    let closed = world.yard(&["commitment", "mark", "C-2", "--clear"]);
    assert!(closed.is_err());
}

#[test]
fn add_repeat_reads_the_roles_budget_and_list_shows_its_fires() {
    let mut world = World::new("repeat");
    world.config.roles.get_or_insert_default().insert(
        "flywheel".to_string(),
        crate::config::Role {
            max_tokens_per_day: Some(1_000_000),
            ..crate::config::Role::default()
        },
    );
    let add = |role: &str| {
        world.yard(&[
            "commitment",
            "add",
            "--role",
            role,
            "--when",
            "ticket:*:new",
            "--then",
            "triage it",
            "--repeat",
        ])
    };
    let refused = add("surveyor").unwrap_err();
    assert!(
        refused.to_string().contains("no max_tokens_per_day"),
        "{refused}"
    );
    add("flywheel").unwrap();
    world.new_ticket("one", &[]);
    let listed = world.yard(&["commitment", "list"]).unwrap();
    assert_eq!(
        listed.text,
        "C-1\tflywheel\topen, repeats, fired 1\tticket:*:new\ttriage it"
    );
    let done = world.yard(&["commitment", "done", "C-1"]).unwrap_err();
    assert!(done.to_string().contains("commitment drop"), "{done}");
}

#[test]
fn lessons_are_added_listed_by_subject_rescoped_and_retired() {
    let mut world = World::new("lessons");
    world.config.roles.get_or_insert_default().insert(
        "flywheel".to_string(),
        crate::config::Role {
            lessons_always_max_bytes: 40,
            lessons_matched_max_bytes: 150,
            ..crate::config::Role::default()
        },
    );
    world.new_ticket("one", &[]);
    let note = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--to",
            "flywheel",
            "--kind",
            "post",
            "--ticket",
            "t-1",
            "--text",
            "use gh here",
        ])
        .unwrap();
    let post = format!("P-{}", note.value["id"]);
    let add = |kind: &str, scopes: &[&str], text: &str| {
        let mut args = vec!["lesson", "add", "--role", "flywheel", "--kind", kind];
        for scope in scopes {
            args.extend(["--scope", scope]);
        }
        args.extend(["--evidence", &post, "--text", text]);
        world.yard(&args)
    };
    let added = add("quirk", &["tool:gh"], "gh pages at 30").unwrap();
    assert_eq!(
        added.text,
        "L-1\tflywheel\tquirk\ttool:gh\tP-1\t-\tlive\tgh pages at 30"
    );
    let slow = format!("t-1 is slow to build, wait it out {}", "w".repeat(100));
    add("fact", &["ticket:1"], &slow).unwrap();
    add("fact", &["kind:park"], "parks are not this subject").unwrap();
    for (kind, scopes, text, refusal) in [
        ("fact", &["file:x"][..], "x", "not a scope"),
        (
            "fact",
            &["always", "tool:gh"][..],
            "x",
            "always cannot be combined",
        ),
        ("command", &["tool:gh"][..], "no span", "code span"),
        (
            "fact",
            &["always"][..],
            "far too long for forty bytes of budget",
            "lessons_always_max_bytes is 40",
        ),
    ] {
        let error = add(kind, scopes, text).unwrap_err().to_string();
        assert!(error.contains(refusal), "{error}");
    }
    let missing = world
        .yard(&[
            "lesson",
            "add",
            "--role",
            "flywheel",
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            "E-99",
            "--text",
            "x",
        ])
        .unwrap_err();
    assert!(missing.to_string().contains("E-99 does not exist"));
    // --kind, --scope and --evidence are required.
    for drop in ["--kind", "--scope", "--evidence"] {
        let mut args = vec![
            "yard",
            "--config",
            "x",
            "lesson",
            "add",
            "--role",
            "flywheel",
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            "P-1",
            "--text",
            "x",
        ];
        let at = args.iter().position(|arg| *arg == drop).unwrap();
        args.drain(at..at + 2);
        assert!(Cli::try_parse_from(args).is_err(), "{drop}");
    }

    // The subject is the note: tool and ticket match, kind:park does not.
    // Both were added at one time, so they go by id, and the budget of
    // 150 bytes for the part, as the brief cuts it, keeps the first.
    let subject = format!("post:{}", note.value["id"]);
    let matched = world
        .yard(&[
            "lesson",
            "list",
            "--role",
            "flywheel",
            "--subject",
            &subject,
        ])
        .unwrap();
    let lines: Vec<&str> = matched.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", matched.text);
    assert!(lines[0].starts_with("L-1\t"), "{}", matched.text);
    assert!(
        lines[1].starts_with("cut at ")
            && lines[1].contains(" of 150 bytes: 1 matched lessons left out"),
        "{}",
        matched.text
    );
    assert!(lines[2].starts_with("L-2\t"), "{}", matched.text);
    assert_eq!(matched.value["left_out"].as_array().unwrap().len(), 1);

    let rescoped = world
        .yard(&[
            "lesson",
            "rescope",
            "L-1",
            "--scope",
            "repo:example/widgets",
            "--evidence",
            &post,
        ])
        .unwrap();
    assert!(
        rescoped
            .text
            .starts_with("L-4\tflywheel\tquirk\trepo:example/widgets")
    );
    assert_eq!(rescoped.value["replaces"], 1);
    world
        .yard(&[
            "lesson",
            "retire",
            "L-3",
            "--why",
            "wrong",
            "--evidence",
            &post,
        ])
        .unwrap();
    let live = world
        .yard(&["lesson", "list", "--role", "flywheel"])
        .unwrap();
    let ids: Vec<&str> = live
        .text
        .lines()
        .map(|line| line.split('\t').next().unwrap())
        .collect();
    assert_eq!(ids, ["L-2", "L-4"]);
    let history = world.yard(&["lesson", "list", "--history"]).unwrap();
    assert_eq!(history.value.as_array().unwrap().len(), 4);
    assert!(
        history
            .text
            .contains("L-1\tflywheel\tquirk\ttool:gh\tP-1\t-\tretired")
    );
}

/// `yard post --seen` (t-364): a reply written against a stale read of
/// its thread is refused with exit 3, the newer posts and nothing
/// stored; one written against the newest post is stored, and newer
/// events and the writer's own posts do not refuse it.
#[test]
fn a_reply_with_a_stale_seen_is_refused_with_the_newer_posts() {
    let world = World::new("seen-stale");
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
    let root = post(&[
        "--from", "owner", "--to", "all", "--kind", "post", "--text", "which?",
    ])
    .unwrap()
    .text;
    let surveyor = post(&[
        "--from",
        "surveyor",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--text",
        "A",
    ])
    .unwrap()
    .text;
    let reply = |seen: &str| {
        post(&[
            "--from",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            &root,
            "--text",
            "B",
            "--seen",
            seen,
        ])
    };
    let count = |world: &World| {
        world
            .store
            .topic(root.parse().unwrap())
            .unwrap()
            .replies
            .len()
    };
    let before = count(&world);
    let stale = reply(&root).unwrap();
    assert_eq!(stale.code, 3);
    let lines: Vec<&str> = stale.text.lines().collect();
    assert_eq!(lines.len(), 2, "{}", stale.text);
    assert!(
        lines[0].starts_with(&format!("{surveyor}\t")),
        "{}",
        stale.text
    );
    assert_eq!(
        lines[1],
        format!("newer posts since {root}; read them and post again with --seen {surveyor}")
    );
    assert_eq!(stale.value["error"], "stale");
    assert_eq!(stale.value["seen"], json!(surveyor.parse::<i64>().unwrap()));
    assert_eq!(stale.value["newer"][0]["body"], "A");
    assert_eq!(count(&world), before, "a stale reply stores nothing");

    let stored = reply(&surveyor).unwrap();
    assert_eq!(stored.code, 0);
    // The writer's own newer post does not refuse it.
    let own = reply(&surveyor).unwrap();
    assert_eq!(own.code, 0, "{}", own.text);
    // Nor does a newer event.
    let event = world
        .store
        .rename_topic(root.parse().unwrap(), OWNER, "Which one")
        .unwrap();
    assert_eq!(event.kind, PostKind::Event);
    let past_event = reply(&own.text).unwrap();
    assert_eq!(past_event.code, 0, "{}", past_event.text);
    // Without --seen it is stored as today.
    let unchecked = post(&[
        "--from",
        "surveyor",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--text",
        "C",
    ])
    .unwrap();
    assert_eq!(unchecked.code, 0);
}

/// A `--seen` that names no post, a post of another topic, or that is
/// given on a root post is a usage error, never exit 3, and stores
/// nothing.
#[test]
fn a_bad_seen_is_refused_and_stores_nothing() {
    let world = World::new("seen-bad");
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
    let note = ["--to", "all", "--kind", "post", "--text", "n"];
    let root = post(&[&["--from", "owner"][..], &note].concat())
        .unwrap()
        .text;
    let other = post(&[&["--from", "owner"][..], &note].concat())
        .unwrap()
        .text;
    let before = post_ids(&world);
    let reply = |seen: &str| {
        post(&[
            "--from",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            &root,
            "--text",
            "B",
            "--seen",
            seen,
        ])
    };
    for seen in ["999", other.as_str()] {
        let refused = reply(seen).unwrap_err();
        assert!(
            matches!(refused, CliError::Store(StoreError::BadSeen(_))),
            "{seen}: {refused}"
        );
        assert!(
            refused.to_string().contains(&format!("--seen {seen}")),
            "{refused}"
        );
    }
    let on_root =
        post(&[&["--from", "flywheel", "--seen", &root][..], &note].concat()).unwrap_err();
    assert!(
        matches!(on_root, CliError::Store(StoreError::BadSeen(_))),
        "{on_root}"
    );
    assert_eq!(post_ids(&world), before);
}

/// t-606: a refused `--seen` stores no file row and no bytes.
#[test]
fn a_stale_seen_with_a_file_stores_no_file() {
    let mut world = World::new("seen-file-none");
    for host in world.config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: world.dir.to_path_buf(),
            min_free_gb: 0,
        });
    }
    let page = world.dir.join("page.html");
    std::fs::write(&page, "<p>hi</p>").unwrap();
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
    let note = ["--to", "all", "--kind", "post", "--text", "n"];
    let root = post(&[&["--from", "owner"][..], &note].concat())
        .unwrap()
        .text;
    let refused = post(&[
        "--from",
        "flywheel",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--text",
        "B",
        "--seen",
        "999",
        "--file",
        page.to_str().unwrap(),
    ])
    .unwrap_err();
    assert!(
        matches!(refused, CliError::Store(StoreError::BadSeen(_))),
        "{refused}"
    );
    assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes stored");
    assert!(world.store.file(1).unwrap().is_none(), "file row stored");
}

/// t-606: a valid but stale `--seen` is refused with its newer post and
/// stores no file row and no bytes, with `--file` and with an upload
/// yardd was sent (`--file-id`).
#[test]
fn a_stale_seen_with_a_file_or_an_upload_stores_no_file() {
    let mut world = World::new("seen-stale-file");
    for host in world.config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: world.dir.to_path_buf(),
            min_free_gb: 0,
        });
    }
    let page = world.dir.join("page.html");
    std::fs::write(&page, "<p>hi</p>").unwrap();
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
    let note = ["--to", "all", "--kind", "post", "--text", "n"];
    let root = post(&[&["--from", "owner"][..], &note].concat())
        .unwrap()
        .text;
    let reply = |who: &str, extra: &[&str]| {
        post(
            &[
                &["--from", who, "--kind", "post", "--reply-to", &root][..],
                &["--text", "B"],
                extra,
            ]
            .concat(),
        )
    };
    // The surveyor answers after the root: a later --seen root is stale.
    assert_eq!(reply("surveyor", &[]).unwrap().code, 0);
    let direct = reply(
        "flywheel",
        &["--seen", &root, "--file", page.to_str().unwrap()],
    )
    .unwrap();
    assert_eq!(direct.code, 3, "{}", direct.text);
    assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes stored");
    assert!(world.store.file(1).unwrap().is_none(), "file row stored");
    // Through yardd the upload is stored before the post is sent.
    let upload = world
        .store
        .add_file(
            "page.html",
            b"<p>hi</p>",
            "flywheel",
            &crate::settings::file_limits(&world.config, &world.store),
        )
        .unwrap();
    let id = upload.id.to_string();
    let sent = reply("flywheel", &["--seen", &root, "--file-id", &id]).unwrap();
    assert_eq!(sent.code, 3, "{}", sent.text);
    assert!(world.store.file(upload.id).unwrap().is_none(), "row kept");
    assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes kept");
}

/// A bad `--seen` on a resolved thread is the usage error (D-364-1, 4); a
/// good one is taken, since a settled thread still takes posts.
#[test]
fn a_bad_seen_on_a_resolved_thread_is_a_usage_error_and_a_good_one_is_taken() {
    let world = World::new("seen-bad-closed");
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
    let root = post(&[
        "--from", "owner", "--to", "all", "--kind", "post", "--text", "n",
    ])
    .unwrap()
    .text;
    world
        .store
        .resolve_topic(root.parse().unwrap(), "yardd", None)
        .unwrap();
    let reply = |seen: &str| {
        post(&[
            "--from",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            &root,
            "--text",
            "B",
            "--seen",
            seen,
        ])
    };
    let bad = reply("999").unwrap_err();
    assert!(
        matches!(bad, CliError::Store(StoreError::BadSeen(_))),
        "{bad}"
    );
    reply(&root).unwrap();
}

/// A thread whose root the session was never shown and that has no
/// reply yet: the root is unread, so the activation's reply is refused
/// and shows it.
#[test]
fn an_activations_reply_to_an_unshown_root_is_refused() {
    let mut world = World::new("seen-unshown-root");
    world.activate_flywheel();
    let id = world.activation();
    let activation = world.store.activation(id).unwrap();
    let shown = world.store.write_seq().unwrap();
    world
        .store
        .record_prompt(activation.session_id.unwrap(), shown, Some(0), 0, "h", "j")
        .unwrap();
    let root = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--to",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "a new thread",
        ])
        .unwrap()
        .text;
    let reply = |more: &[&str]| {
        world.yard_in(
            id,
            "flywheel",
            &[
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "post",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                ][..],
                more,
            ]
            .concat(),
        )
    };
    let before = post_ids(&world);
    let stale = reply(&[]).unwrap();
    assert_eq!(stale.code, 3, "{}", stale.text);
    assert!(stale.text.contains("a new thread"), "{}", stale.text);
    assert!(
        stale.text.ends_with(&format!("again with --seen {root}")),
        "{}",
        stale.text
    );
    assert_eq!(post_ids(&world), before);
    assert_eq!(reply(&["--seen", &root]).unwrap().code, 0);
}

/// An activation's reply with no `--seen` is checked against what its
/// session was shown, `shown_seq`; its root posts never are.
#[test]
fn an_activations_reply_is_checked_against_its_sessions_shown_seq() {
    let mut world = World::new("seen-activation");
    world.activate_flywheel();
    let id = world.activation();
    let activation = world.store.activation(id).unwrap();
    let root = activation
        .subject
        .strip_prefix("post:")
        .unwrap()
        .to_string();
    let shown = world.store.write_seq().unwrap();
    world
        .store
        .record_prompt(activation.session_id.unwrap(), shown, Some(0), 0, "h", "j")
        .unwrap();
    // The owner writes after the prompt was built.
    let later = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--kind",
            "post",
            "--reply-to",
            &root,
            "--text",
            "also this",
        ])
        .unwrap()
        .text;
    let reply = |more: &[&str]| {
        world.yard_in(
            id,
            "flywheel",
            &[
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "post",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                ][..],
                more,
            ]
            .concat(),
        )
    };
    let stale = reply(&[]).unwrap();
    assert_eq!(stale.code, 3, "{}", stale.text);
    assert!(
        stale.text.ends_with(&format!("again with --seen {later}")),
        "{}",
        stale.text
    );
    assert_eq!(reply(&["--seen", &later]).unwrap().code, 0);
    // A root post is never refused, whatever was shown.
    let report = world
        .yard_in(
            id,
            "flywheel",
            &[
                "post", "--from", "flywheel", "--to", "owner", "--kind", "post", "--text",
                "all done",
            ],
        )
        .unwrap();
    assert_eq!(report.code, 0);
}

/// A topic written after the session's prompt has no post the session
/// was shown, and an activation's reply in it is still checked: the
/// root is the floor, so another role's reply there is unread.
#[test]
fn an_activations_reply_in_a_thread_it_was_never_shown_is_checked() {
    let mut world = World::new("seen-unshown");
    let (id, root, later) = unshown_thread(&mut world, None);
    let before = post_ids(&world);
    let reply = |more: &[&str]| {
        world.yard_in(
            id,
            "flywheel",
            &[
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "post",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                ][..],
                more,
            ]
            .concat(),
        )
    };
    let stale = reply(&[]).unwrap();
    assert_eq!(stale.code, 3, "{}", stale.text);
    assert!(stale.text.contains("also"), "{}", stale.text);
    assert_eq!(post_ids(&world), before);
    assert_eq!(reply(&["--seen", &later]).unwrap().code, 0);
}

/// A post that was delivered to the activation's session counts as
/// read, whatever `shown_seq` says; one delivered to another job does
/// not (D-364-1, 2).
#[test]
fn a_post_delivered_to_the_session_counts_as_seen() {
    let mut world = World::new("seen-delivered");
    let (id, root, later) = unshown_thread(&mut world, None);
    let ticket: crate::types::TicketId =
        serde_json::from_value(world.new_ticket("anything", &[])["id"].clone()).unwrap();
    let deliver = |job: String| {
        world
            .store
            .append_event(
                ticket,
                "message.delivered",
                &json!({ "job": job, "post": later.parse::<i64>().unwrap(), "how": "mid_run" }),
            )
            .unwrap();
    };
    let reply = || {
        world.yard_in(
            id,
            "flywheel",
            &[
                "post",
                "--from",
                "flywheel",
                "--kind",
                "post",
                "--reply-to",
                &root,
                "--text",
                "done",
            ],
        )
    };
    deliver("t-0-activation-1-999".into());
    assert_eq!(reply().unwrap().code, 3);
    deliver(world.store.activation(id).unwrap().job_key());
    assert_eq!(reply().unwrap().code, 0);
}

/// A ticketless activation send answered `ended` was never delivered: the
/// post stays unread (D-364-1, 2).
#[test]
fn a_ticketless_delivery_counts_as_seen_only_when_sent_or_held() {
    use harness::Sent;
    for (name, answer, code) in [
        ("seen-sent-ended", Sent::Ended, 3),
        ("seen-sent", Sent::Sent, 0),
        ("seen-held", Sent::Held, 0),
    ] {
        let mut world = World::new(name);
        let (id, root, later) = unshown_thread(&mut world, None);
        assert!(world.store.activation(id).unwrap().ticket.is_none());
        let job = world.store.activation(id).unwrap().job_key();
        let send = world
            .store
            .queue_send(&job, None, Some(id), &format!("P-{later}"), "post", "also")
            .unwrap()
            .unwrap();
        let reply = || {
            let args = [
                "post",
                "--from",
                "flywheel",
                "--kind",
                "post",
                "--reply-to",
                &root,
                "--text",
                "done",
            ];
            world.yard_in(id, "flywheel", &args).unwrap().code
        };
        // Queued, not yet answered: unread.
        assert_eq!(reply(), 3, "{name}");
        world.store.answer_send(send, answer).unwrap();
        assert_eq!(reply(), code, "{name}");
    }
}

/// The stale refusal carries the newer posts' files, as `read --topic`
/// does: in `newer[].files` and as `file` lines under the post.
#[test]
fn a_stale_refusal_carries_the_files_of_the_newer_posts() {
    let mut world = World::new("seen-files");
    for host in world.config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: world.dir.to_path_buf(),
            min_free_gb: 0,
        });
    }
    let page = world.dir.join("page.html");
    std::fs::write(&page, "<p>hi</p>").unwrap();
    let (id, root, _) = unshown_thread(&mut world, Some(&page));
    let stale = world
        .yard_in(
            id,
            "flywheel",
            &[
                "post",
                "--from",
                "flywheel",
                "--kind",
                "post",
                "--reply-to",
                &root,
                "--text",
                "done",
            ],
        )
        .unwrap();
    assert_eq!(stale.code, 3, "{}", stale.text);
    // The unshown root comes first; the file is on the reply after it.
    assert_eq!(
        stale.value["newer"][0]["id"],
        json!(root.parse::<i64>().unwrap())
    );
    assert_eq!(
        stale.value["newer"][1]["files"][0]["name"],
        json!("page.html")
    );
    assert!(
        stale
            .text
            .lines()
            .any(|line| line.starts_with("file\t") && line.ends_with("\thtml\t9\tpage.html")),
        "{}",
        stale.text
    );
}

/// `yard read --topic` ends with `seen: <id>`, and `yard wait` with one
/// `seen: <topic> <id>` line per topic it printed posts from; `--json`
/// carries the same as `seen`.
#[test]
fn read_topic_and_wait_end_with_the_seen_ids() {
    let world = World::new("seen-lines");
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat()).unwrap().text;
    let first = post(&[
        "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "a",
    ]);
    let second = post(&[
        "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "b",
    ]);
    let reply = post(&[
        "--from",
        "owner",
        "--kind",
        "post",
        "--reply-to",
        &first,
        "--text",
        "more",
    ]);
    let read = world.yard(&["read", "--topic", &first]).unwrap();
    assert_eq!(read.text.lines().last().unwrap(), format!("seen: {reply}"));
    assert_eq!(read.value["seen"], json!(reply.parse::<i64>().unwrap()));
    let waited = world
        .yard(&[
            "wait",
            "--for",
            "flywheel",
            "--after",
            "0",
            "--timeout",
            "0",
        ])
        .unwrap();
    let tail: Vec<&str> = waited.text.lines().rev().take(2).collect();
    assert_eq!(
        tail,
        [
            format!("seen: {second} {second}"),
            format!("seen: {first} {reply}")
        ]
    );
    assert_eq!(
        waited.value["seen"][&first],
        json!(reply.parse::<i64>().unwrap())
    );
    assert_eq!(waited.value["posts"].as_array().unwrap().len(), 3);
    // At the timeout with nothing new it prints nothing.
    let none = world
        .yard(&[
            "wait",
            "--for",
            "flywheel",
            "--after",
            &reply,
            "--timeout",
            "0",
        ])
        .unwrap();
    assert_eq!(none.text, "");
}

#[test]
fn a_post_laid_out_as_plain_text_is_stored_with_one_warning() {
    let world = World::new("layout");
    for (n, body, warns) in [
        (1, "Plan:\n  build   ->   merge", true),
        (2, "name   state", true),
        (3, "Plan:\n```\n  build   ->   merge\n```", false),
        (4, "- one\n  - two", false),
        (5, "Plain.", false),
    ] {
        let posted = world
            .yard(&[
                "post",
                "--from",
                "owner",
                "--to",
                "surveyor",
                "--kind",
                "post",
                &format!("--text={body}"),
            ])
            .unwrap();
        assert_eq!(posted.text, n.to_string());
        assert_eq!(world.store.post(n).unwrap().body, body);
        let layout: Vec<_> = posted
            .notes
            .iter()
            .filter(|note| note.contains("plain text"))
            .collect();
        assert_eq!(
            layout.len(),
            usize::from(warns),
            "{body}: {:?}",
            posted.notes
        );
    }
}

#[test]
fn a_question_post_is_scanned_for_plain_text_layout_too() {
    let world = World::new("layout_question");
    let body = serde_json::to_string_pretty(&json!({
        "topic": "yard", "keep_list": true, "title": "Pay for disk?",
        "context": ["Builds fail"],
        "options": [
            {"key": "A", "label": "Yes", "recommended": true, "body": ["name   state"]},
            {"key": "B", "label": "No", "recommended": false, "body": ["No spend."]}
        ],
        "recommendation": "A: failures cost more"
    }))
    .unwrap();
    let posted = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            &format!("--text={body}"),
        ])
        .unwrap();
    assert_eq!(world.store.post(1).unwrap().body, body);
    assert!(
        posted.notes.iter().any(|note| note.contains("plain text")),
        "{:?}",
        posted.notes
    );
}

#[test]
fn a_roles_post_to_a_role_with_no_budget_is_refused_and_the_owners_succeeds() {
    let mut world = World::new("unbudgeted");
    world
        .config
        .roles
        .get_or_insert_default()
        .insert("flywheel".to_string(), crate::config::Role::default());
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    world.store = Store::open(&world.config.database, clock)
        .unwrap()
        .with_routing(world.config.park_routing());
    let note = ["--kind", "post", "--text", "look"];
    let roles = world
        .yard(
            &[
                &["post", "--from", "surveyor", "--ask", "flywheel"][..],
                &note,
            ]
            .concat(),
        )
        .unwrap_err()
        .to_string();
    assert!(roles.contains("max_tokens_per_day"), "{roles}");
    let owners = world
        .yard(&[&["post", "--from", "owner", "--to", "flywheel"][..], &note].concat())
        .unwrap();
    assert!(owners.notes.is_empty());
    // `--quiet` and `--cc` are gone: refused as unknown flags.
    for gone in [&["--quiet"][..], &["--cc", "switchyard"]] {
        let args = [
            &["yard", "post", "--from", "surveyor", "--ask", "flywheel"][..],
            gone,
            &note,
        ]
        .concat();
        let refused = Cli::try_parse_from(args).err().unwrap();
        assert!(refused.to_string().contains(gone[0]), "{refused}");
    }
}

#[test]
fn react_stores_and_removes_a_reaction_and_refuses_an_unconfigured_name_and_a_non_emoji() {
    let world = World::new("react");
    world
        .yard(&[
            "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "x",
        ])
        .unwrap();
    let reacted = world
        .yard(&["react", "1", "+1", "--from", "flywheel"])
        .unwrap();
    assert_eq!(reacted.code, 0);
    assert_eq!(reacted.text, "reacted +1 on 1");
    world
        .yard(&["react", "1", "+1", "--from", "flywheel"])
        .unwrap();
    let on = |world: &World| world.store.reactions_on(&[1]).unwrap().remove(&1);
    assert_eq!(on(&world).unwrap().len(), 1);
    let stranger = world
        .yard(&["react", "1", "+1", "--from", "stranger"])
        .unwrap_err();
    assert!(
        matches!(stranger, CliError::Store(StoreError::NotAParty { .. })),
        "{stranger}"
    );
    for emoji in ["ab", ":+1:", "é", "中", "👍👍", "1\u{fe0f}\u{20e3}"] {
        let refused = world
            .yard(&["react", "1", emoji, "--from", "flywheel"])
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            "a reaction is one emoji, or +1",
            "{emoji}"
        );
    }
    let removed = world
        .yard(&["react", "1", "+1", "--from", "flywheel", "--remove"])
        .unwrap();
    assert_eq!(removed.text, "removed +1 on 1");
    world
        .yard(&["react", "1", "+1", "--from", "flywheel", "--remove"])
        .unwrap();
    assert_eq!(on(&world), None);
}

#[test]
fn post_quote_stores_an_earlier_post_of_the_thread_and_refuses_one_elsewhere() {
    let world = World::new("quote");
    // `args` is split on spaces, after the sender, body and headline.
    let post = |args: &str| -> Result<i64, CliError> {
        let base = ["post", "--from", "surveyor", "--text", "x"];
        let args: Vec<&str> = base.into_iter().chain(args.split(' ')).collect();
        Ok(world.yard(&args)?.text.parse().unwrap())
    };
    let note = "--ask flywheel --kind post";
    let (here, there) = (post(note).unwrap(), post(note).unwrap());
    let reply = |root: i64| format!("--kind post --reply-to {root}");
    let first = post(&reply(here)).unwrap();
    let elsewhere = post(&reply(there)).unwrap();
    let quoted = post(&format!("{} --quote {first}", reply(here))).unwrap();
    let unquoted = post(&reply(here)).unwrap();
    let quotes = world.store.quotes_in(here).unwrap();
    assert_eq!(quotes, [(quoted, first)].into());
    assert!(!quotes.contains_key(&unquoted));

    let count = || world.store.topic(here).unwrap().replies.len();
    let before = count();
    for bad in [elsewhere, 9999] {
        let refused = post(&format!("{} --quote {bad}", reply(here))).unwrap_err();
        assert!(refused.to_string().contains("--quote"), "{refused}");
    }
    assert_eq!(count(), before, "a refused quote leaves no post behind");
    // A post that opens a thread quotes nothing.
    let refused = post(&format!("{note} --quote {here}")).unwrap_err();
    assert!(refused.to_string().contains("--quote"), "{refused}");
}

#[test]
fn a_miss_marks_a_post_and_a_session_day_is_recorded_once() {
    let world = World::new("misses");
    world
        .yard(&[
            "post", "--from", "flywheel", "--to", "owner", "--kind", "post", "--text", "x",
        ])
        .unwrap();
    let miss = world
        .yard(&[
            "miss",
            "P-1",
            "--kind",
            "context",
            "--why",
            "no context",
            "--by",
            "owner",
        ])
        .unwrap();
    assert_eq!(miss.text, "M-1\tP-1\tcontext\towner\tno context");
    assert!(
        world
            .yard(&[
                "miss", "2", "--kind", "context", "--why", "x", "--by", "owner"
            ])
            .is_err()
    );
    let record = |turns: &str| {
        world.yard(&[
            "session",
            "record",
            "--role",
            "coordinator",
            "--day",
            "2026-12-01",
            "--in",
            "1",
            "--cache-read",
            "2",
            "--cache-write",
            "3",
            "--out",
            "4",
            "--wall-ms",
            "5",
            "--turns",
            turns,
            "--by",
            "admin",
        ])
    };
    // The command of section 6 parses with no --by: yardd fills it with
    // the caller. Run directly, it needs one.
    let args = [
        "yard",
        "--config",
        "c",
        "session",
        "record",
        "--role",
        "coordinator",
        "--day",
        "2026-12-01",
        "--in",
        "1",
        "--cache-read",
        "2",
        "--cache-write",
        "3",
        "--out",
        "4",
        "--wall-ms",
        "5",
        "--turns",
        "10",
    ];
    let mut command = Cli::try_parse_from(args).unwrap().command;
    let env = Env {
        store: &world.store,
        config: &world.config,
        code_host: &world.code_host,
        jobs: &world.jobs,
        git: &world.git,
    };
    let no_by = execute(&command, &env, &mut "".as_bytes()).unwrap_err();
    assert!(no_by.to_string().contains("--by"), "{no_by}");
    set_by(&mut command, "admin", false);
    let first = execute(&command, &env, &mut "".as_bytes()).unwrap();
    assert_eq!(first.value["recorded_by"], "admin");
    let again = record("11").unwrap();
    assert_eq!(again.value["turns"], 11);
    assert_eq!(
        world
            .store
            .session_day("coordinator", "2026-12-01")
            .unwrap()
            .unwrap()
            .turns,
        11
    );
}

/// The command roles.md section 6 documents records a day's cost with
/// `--cost`.
#[test]
fn a_session_day_records_its_cost_with_the_documented_cost_flag() {
    let world = World::new("session-cost");
    let rec = world
        .yard(&[
            "session",
            "record",
            "--role",
            "coordinator",
            "--day",
            "2026-12-01",
            "--in",
            "1",
            "--cache-read",
            "2",
            "--cache-write",
            "3",
            "--out",
            "4",
            "--wall-ms",
            "5",
            "--turns",
            "6",
            "--cost",
            "1.25",
            "--by",
            "admin",
        ])
        .unwrap();
    assert_eq!(rec.value["cost_usd"], 1.25);
}

#[test]
fn a_wait_returns_a_reply_and_a_resolve_addressed_to_the_waiter() {
    let (store, clock) = crate::store::testing::store();
    let pace = Pace {
        clock: clock.as_ref(),
        sleep: &|_| {},
    };
    let wait = |after| {
        wait_for_posts(
            &store,
            &pace,
            "owner",
            after,
            Some(Duration::ZERO),
            &mut || false,
        )
        .unwrap()
    };
    // A role's post to the owner opens a thread the owner is in.
    let root = store
        .new_post(&board_post("surveyor", "owner", "look"))
        .unwrap();
    assert!(wait(root.id).is_empty());
    let looked = NewPost {
        addressee: None,
        kind: PostKind::Post,
        reply_to: Some(root.id),
        ..board_post("surveyor", "all", "looked")
    };
    let reply = store
        .new_post_tagged(&looked, &["owner".to_string()])
        .unwrap();
    assert_eq!(wait(root.id), vec![reply.clone()]);
    let resolved = store.resolve_topic(root.id, "yardd", None).unwrap();
    // The resolve is one event in the thread, and the wait returns it.
    assert_eq!(wait(reply.id), vec![resolved]);
}

#[test]
fn a_read_of_questions_with_another_kind_is_a_usage_error_before_the_config_is_read() {
    let cli = Cli::try_parse_from([
        "yard",
        "--config",
        "/nonexistent/yard.toml",
        "--direct",
        "read",
        "--for",
        "owner",
        "--open-questions",
        "--kind",
        "post",
    ])
    .unwrap();
    assert!(matches!(run(&cli), Err(CliError::Usage(_))));
}

#[test]
fn read_for_and_wait_for_give_a_reply_to_all_only_to_its_topics_subscribers() {
    let world = World::new("board-members");
    // Not Direct, where the role's own post is stored to the owner.
    let root = world.store.outside_standing(|| {
        world
            .store
            .new_post(&board_post("owner", "surveyor", "look"))
            .unwrap()
    });
    let reply = world
        .store
        .new_post_tagged(
            &NewPost {
                addressee: None,
                kind: PostKind::Post,
                reply_to: Some(root.id),
                ..board_post("surveyor", "all", "flywheel, see this")
            },
            &["flywheel".to_string()],
        )
        .unwrap();
    assert_eq!(reply.addressee, "all");
    let ids = |args: &[&str]| -> Vec<String> {
        world
            .yard(args)
            .unwrap()
            .text
            .lines()
            .map(|line| line.split('\t').next().unwrap().to_string())
            .collect()
    };
    let reply_id = reply.id.to_string();
    for name in ["switchyard", "flywheel"] {
        let read = ids(&["read", "--for", name]);
        let wait = ids(&["wait", "--for", name, "--after", "0", "--timeout", "0"]);
        let subscribed = name == "flywheel";
        assert_eq!(
            read.contains(&reply_id),
            subscribed,
            "read {name}: {read:?}"
        );
        assert_eq!(
            wait.contains(&reply_id),
            subscribed,
            "wait {name}: {wait:?}"
        );
    }
    assert!(world.store.pickups_by("switchyard").unwrap().is_empty());
    assert_eq!(world.store.pickups_by("flywheel").unwrap().len(), 2);
}

#[test]
fn a_timeout_too_long_to_count_from_now_is_a_usage_error_not_a_panic() {
    let world = World::new("board-timeout");
    for secs in ["18446744073709551615", "9223372036854775"] {
        let refused = world.yard(&["wait", "--for", "owner", "--after", "0", "--timeout", secs]);
        assert!(matches!(refused, Err(CliError::Usage(_))), "{secs}");
    }
}

#[test]
fn a_wait_with_a_timeout_returns_a_post_written_before_the_deadline_during_the_last_sleep() {
    let (store, clock) = crate::store::testing::store();
    let written = Cell::new(false);
    let sleep = |by: Duration| {
        if clock.now() == Timestamp(1_500) && !written.replace(true) {
            // The post is written at 1990, inside the last sleep before
            // the deadline at 2000, and the read after that sleep sees it.
            clock.advance(Duration::from_millis(490));
            store
                .new_post(&board_post("surveyor", "owner", "early"))
                .unwrap();
            clock.advance(Duration::from_millis(10));
        } else {
            clock.advance(by);
        }
    };
    let got = board_wait(&store, &clock, &sleep, Some(Duration::from_millis(1_000))).unwrap();
    assert_eq!(
        got.iter().map(|p| p.body.as_str()).collect::<Vec<_>>(),
        ["early"]
    );
}

#[test]
fn a_post_written_after_the_deadline_is_not_returned_even_when_a_read_comes_after_it() {
    let (store, clock) = crate::store::testing::store();
    let written = Cell::new(false);
    let sleep = |by: Duration| {
        clock.advance(by);
        if clock.now() >= Timestamp(2_000) && !written.replace(true) {
            clock.advance(Duration::from_millis(1));
            store
                .new_post(&board_post("surveyor", "owner", "late"))
                .unwrap();
        }
    };
    let got = board_wait(&store, &clock, &sleep, Some(Duration::from_millis(1_000))).unwrap();
    assert!(
        got.is_empty(),
        "a post written after the deadline was returned"
    );
    assert_eq!(
        store
            .read_posts(&PostFilter {
                addressee: "owner",
                after: 0,
                kind: None,
                open_questions: false
            })
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_wait_returns_at_once_with_posts_already_there_and_at_a_timeout_with_none() {
    let (store, clock) = crate::store::testing::store();
    let idle = |_: Duration| {};
    assert!(
        board_wait(&store, &clock, &idle, Some(Duration::ZERO))
            .unwrap()
            .is_empty()
    );
    let made = store
        .new_post(&board_post("surveyor", "all", "hi"))
        .unwrap();
    assert_eq!(
        board_wait(&store, &clock, &idle, None).unwrap(),
        vec![made.clone()]
    );
    assert_eq!(
        board_wait(&store, &clock, &idle, Some(Duration::ZERO)).unwrap(),
        vec![made]
    );
}

#[test]
fn a_wait_asks_again_after_1_s_doubling_to_30_s_and_says_so_once_per_retry() {
    let secs = Duration::from_secs;
    let mut answers: Vec<fn() -> Result<Output, CliError>> = vec![down; 8];
    answers.push(up);
    let got = retried(None, Duration::ZERO, &answers);
    assert!(got.result.is_ok());
    assert_eq!(
        got.slept,
        [1, 2, 4, 8, 16, 30, 30, 30].map(secs),
        "1 s doubling to a 30 s cap"
    );
    assert_eq!(got.lines.len(), 8, "one line per retry: {:?}", got.lines);
    assert!(got.lines[0].contains("no answer; asking again in 1s"));
    assert_eq!(got.asked.len(), 9);
    assert!(
        got.asked
            .iter()
            .all(|(timeout, within, _)| timeout.is_none() && within.is_none())
    );
}

#[test]
fn a_wait_that_answers_the_first_time_writes_no_line() {
    let got = retried(Some(5), Duration::ZERO, &[up]);
    assert!(got.result.is_ok());
    assert!(got.lines.is_empty());
    assert!(got.slept.is_empty());
}

#[test]
fn the_first_ask_carries_the_timeout_as_given_and_a_retry_what_is_left_rounded_down() {
    let secs = Duration::from_secs;
    // The first ask takes 0.4 s before it fails.
    let got = retried(Some(10), Duration::from_millis(400), &[down, up]);
    assert!(got.result.is_ok());
    assert_eq!(
        got.asked[0].0,
        Some(10),
        "no second is lost on the first ask"
    );
    assert_eq!(got.asked[0].1, Some(secs(10)), "no time past the deadline");
    // 0.4 s for the first ask and 1 s of pause have gone.
    assert_eq!(got.asked[1].0, Some(8), "8.6 s left rounds down to 8");
    assert_eq!(got.asked[1].1, Some(Duration::from_millis(8_600)));
}

#[test]
fn a_wait_asks_no_more_once_its_timeout_has_run_out_and_ends_unreachable() {
    let secs = Duration::from_secs;
    // Asks at 0, 1 and 3 s fail; the last pause, 1 s, ends at the deadline.
    let got = retried(Some(4), Duration::ZERO, &[down]);
    assert_eq!(got.slept, [1, 2, 1].map(secs));
    assert_eq!(
        got.asked.len(),
        3,
        "no ask is made at the deadline, though one would answer: {:?}",
        got.asked
    );
    let error = got.result.unwrap_err();
    assert_eq!(error.code(), EXIT_UNREACHABLE);
    assert!(
        error.to_string().contains("yardd was unreachable for 4s"),
        "{error}"
    );
    assert_eq!(got.lines.len(), 3);
}

#[test]
fn a_wait_with_no_time_asks_once_and_ends_unreachable_without_a_pause() {
    let got = retried(Some(0), Duration::ZERO, &[down, up]);
    assert_eq!(got.asked.len(), 1);
    assert!(got.slept.is_empty());
    assert!(got.lines.is_empty());
    assert_eq!(got.result.unwrap_err().code(), EXIT_UNREACHABLE);
}

#[test]
fn an_ask_cut_off_at_the_deadline_ends_the_wait_empty_with_no_more_asks() {
    let secs = Duration::from_secs;
    // The first ask fails to connect; the retry, at 1 s, is given the 4 s
    // left and is cut off at the deadline by the transport.
    let got = retried(Some(5), Duration::ZERO, &[down, cut_off, up]);
    assert_eq!(got.asked.len(), 2, "{:?}", got.asked);
    assert_eq!(got.asked[1].1, Some(secs(4)));
    let output = got.result.unwrap();
    assert_eq!(output.code, 0);
    assert!(output.text.is_empty());
    assert_eq!(output.value, serde_json::json!({"posts": [], "seen": {}}));
}

#[test]
fn a_wait_with_no_time_is_given_a_second_for_its_one_ask() {
    let got = retried(Some(0), Duration::ZERO, &[up]);
    assert_eq!(got.asked[0].1, Some(Duration::from_secs(1)));
}

#[test]
fn a_connect_that_fails_at_the_deadline_ends_unreachable_and_never_asks_again() {
    let secs = Duration::from_secs;
    // The ask itself takes up the whole time and fails to connect; the
    // listener that would answer a next ask is never asked.
    let got = retried(Some(5), secs(5), &[down, up]);
    assert_eq!(got.asked.len(), 1, "{:?}", got.asked);
    assert_eq!(got.result.unwrap_err().code(), EXIT_UNREACHABLE);
}

#[test]
fn a_real_error_ends_the_wait_at_once() {
    fn refused() -> Result<Output, CliError> {
        Err(CliError::Service("unknown role".to_string()))
    }
    let got = retried(Some(30), Duration::ZERO, &[refused, up]);
    assert_eq!(got.asked.len(), 1);
    assert!(got.lines.is_empty());
    let error = got.result.unwrap_err();
    assert_eq!(error.code(), 1);
}

#[test]
fn a_waiter_that_has_gone_returns_without_waiting_for_a_post() {
    let (store, clock) = crate::store::testing::store();
    let idle = |_: Duration| {};
    let pace = Pace {
        clock: &*clock,
        sleep: &idle,
    };
    let mut gone = || true;
    assert!(
        wait_for_posts(&store, &pace, "owner", 0, None, &mut gone)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_wait_records_the_waiters_first_pick_up_and_a_second_changes_nothing() {
    let (store, clock) = crate::store::testing::store();
    let pace = Pace {
        clock: clock.as_ref(),
        sleep: &|_| {},
    };
    let note = store
        .new_post(&board_post("owner", "flywheel", "look"))
        .unwrap();
    let wait = || wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
    wait();
    clock.advance(Duration::from_secs(60));
    wait();
    let pickups = store.pickups_in(note.id).unwrap();
    assert_eq!(
        pickups[&note.id],
        [crate::store::Pickup {
            role: "flywheel".to_string(),
            at: Timestamp(1_000)
        }]
    );
}

#[test]
fn a_wait_for_a_role_records_its_pick_up_by_the_role_or_admin_and_not_by_another() {
    let (store, clock) = crate::store::testing::store();
    let pace = Pace {
        clock: clock.as_ref(),
        sleep: &|_| {},
    };
    let note = store
        .new_post(&board_post("owner", "flywheel", "look"))
        .unwrap();
    let mut store = store;
    // Another role's wait, or a lane's, records nothing.
    for caller in ["switchyard", "lane:t-1", "owner"] {
        store.set_caller(Some(caller));
        wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
        assert!(store.pickups_in(note.id).unwrap().is_empty(), "{caller}");
    }
    // The role's own wait records it.
    store.set_caller(Some("flywheel"));
    wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
    assert_eq!(
        store.pickups_in(note.id).unwrap()[&note.id][0].role,
        "flywheel"
    );
    // So does admin's, as a role's session calls as admin.
    let second = store
        .new_post(&board_post("owner", "flywheel", "again"))
        .unwrap();
    store.set_caller(Some("admin"));
    wait_output(&store, &pace, "flywheel", note.id, Some(0), &mut || false).unwrap();
    let picked = store.pickups_in(second.id).unwrap();
    assert_eq!(picked[&second.id].len(), 1);
    assert_eq!(picked[&second.id][0].role, "flywheel");
}

#[test]
fn a_refused_bare_number_names_each_number_it_refuses_and_writes_nothing() {
    let world = World::new("bare-number-refused");
    let root = world
        .yard(&[
            "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
        ])
        .unwrap()
        .text;
    // A PR's number is no bare number; the one after no kind is.
    let text = "PR #11780 and then #11781";
    let Err(CliError::Usage(message)) = world.yard(&[
        "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", text,
    ]) else {
        panic!("a post naming no post was not refused");
    };
    assert!(message.contains("#11781"), "{message}");
    assert!(!message.contains("#11780"), "{message}");
    assert!(message.contains("<owner>/<repo>#<n>"), "{message}");
    assert!(message.contains("owner/repo#11781"), "{message}");
    assert!(world.store.post(2).is_err(), "a refused post was stored");
    // An edit of the root names the same number and changes nothing.
    let Err(CliError::Usage(message)) = world.yard(&[
        "edit",
        &root,
        "--at",
        "1",
        "--by",
        "surveyor",
        "--text",
        "see #11780 and #11781",
    ]) else {
        panic!("an edit naming no post was not refused");
    };
    assert!(
        message.contains("#11780") && message.contains("#11781"),
        "{message}"
    );
    assert_eq!(world.store.post(root.parse().unwrap()).unwrap().revision, 1);
}

/// A refused role post discards the uploads yardd staged for it, as a stale
/// refusal does: a refusal stores no file.
#[test]
fn a_refused_roles_post_discards_the_upload_staged_for_it() {
    let mut world = World::new("bare-number-upload");
    for host in world.config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: world.dir.to_path_buf(),
            min_free_gb: 0,
        });
    }
    world
        .yard(&[
            "post", "--from", "owner", "--to", "all", "--kind", "post", "--text", "n",
        ])
        .unwrap();
    let upload = world
        .store
        .add_file(
            "page.html",
            b"<p>hi</p>",
            "surveyor",
            &crate::settings::file_limits(&world.config, &world.store),
        )
        .unwrap();
    let id = upload.id.to_string();
    let refused = world.yard(&[
        "post",
        "--from",
        "surveyor",
        "--to",
        "all",
        "--kind",
        "post",
        "--text",
        "see #11780",
        "--file-id",
        &id,
    ]);
    assert!(refused.is_err(), "the post was kept: {refused:?}");
    assert!(world.store.file(upload.id).unwrap().is_none(), "row kept");
    assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes kept");
}

/// A role's bare number is refused where the app reads it as a post link
/// (app.md, Links in a post), and kept where the app does not.
#[test]
fn a_roles_bare_number_is_refused_or_kept_by_the_apps_link_rules() {
    let world = World::new("bare-number-rules");
    let post = |text: &str| {
        world.yard(&[
            "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", text,
        ])
    };
    let refused = [
        "see #11780.",
        "(#11780)",
        "x_#11780",
        "*#11780*",
        "x_PR #11780",
        "PR  #11780",
        "a line\n#11780\nend",
        "https://example.com is not one, #11780",
        "> quoted #11780",
        "[x](https://example.com/a) #11780",
        "#18446744073709551615",
    ];
    for text in refused {
        assert!(post(text).is_err(), "{text:?} was kept");
    }
    let kept = [
        "#11780draft",
        "#11780a",
        "#11780_",
        "#99999999999999999999",
        "PR #11780a",
        "pull request #11780",
        "Pull Request #11780",
        "issue #11780",
        "owner/repo#11780",
        "owner/repo_#11780",
        "www.example.com/?x=#11780",
        "see www.example.com/#11780",
        "https://example.com/a#11780",
        "[x](https://example.com/a_(b)#11780)",
        "[x](https://example.com/(a)#11780)",
        "[#11780]\n\n[#11780]: https://example.com/x",
        "[see #11780][r]\n\n[r]: https://example.com/x",
        "[a]: #11780\n\n[see][a]",
        "`example\n#11780\nend`",
        "> ```\n> #11780\n> ```",
        "a list:\n- ```\n  #11780\n  ```",
        "a code span `#11780` and `code`",
        "PR #11780",
        "```\n#11780\n```",
        "~~~\n#11780\n~~~",
        "    #11780",
        "[see #11780](https://example.com/x)",
        "[the one](#11780)",
        "see #1",
    ];
    let mut root = None;
    for text in kept {
        let posted = post(text);
        assert!(posted.is_ok(), "{text:?} was refused: {posted:?}");
        // An edit keeps what a post keeps.
        let root = root.get_or_insert_with(|| posted.unwrap().text);
        let id = root.parse().unwrap();
        let revision = world.store.post(id).unwrap().revision.to_string();
        let edited = world.yard(&[
            "edit",
            root,
            "--at",
            &revision,
            "--by",
            "surveyor",
            "--text",
            &format!("edited\n\n{text}"),
        ]);
        assert!(
            edited.is_ok(),
            "{text:?} was refused as an edit: {edited:?}"
        );
    }
}

/// The owner's post and edit and yardd's post are not refused, though
/// they name no post with a bare number.
#[test]
fn the_owner_and_yardd_may_write_a_bare_number_naming_no_post() {
    let world = World::new("bare-number-exempt");
    let root = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--to",
            "all",
            "--kind",
            "post",
            "--text",
            "about #11780",
        ])
        .expect("the owner's post was refused")
        .text;
    let revision = world.store.post(root.parse().unwrap()).unwrap().revision;
    let edited = world.yard(&[
        "edit",
        &root,
        "--at",
        &revision.to_string(),
        "--by",
        "owner",
        "--text",
        "see #11780",
    ]);
    assert!(edited.is_ok(), "the owner's edit was refused: {edited:?}");
    let posted = world.yard(&[
        "post",
        "--from",
        "yardd",
        "--to",
        "all",
        "--kind",
        "post",
        "--text",
        "see #11780",
    ]);
    assert!(posted.is_ok(), "yardd's post was refused: {posted:?}");
}

/// `read --topic --after <n>` prints only the posts above `n`, the root
/// left out unless it is above, `seen:` still the newest post, and `--json`
/// gives `root` as null and `replies` as the posts above.
#[test]
fn read_topic_after_shows_only_the_posts_above_it() {
    let world = World::new("topic-after");
    let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat()).unwrap().text;
    // Another thread first: its id is below the root's, so it is only a
    // number to compare with.
    let other = post(&[
        "--from",
        "owner",
        "--to",
        "flywheel",
        "--kind",
        "post",
        "--text",
        "elsewhere",
    ]);
    let root = post(&[
        "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "a",
    ]);
    let first = post(&[
        "--from",
        "owner",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--text",
        "b",
    ]);
    let second = post(&[
        "--from",
        "owner",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--text",
        "c",
    ]);
    let id = |text: &str| text.parse::<i64>().unwrap();
    let seen = id(&second);
    let lines = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
    let plain = world.yard(&["read", "--topic", &root]).unwrap();
    let plain_lines = lines(&plain.text);
    let topic_line = plain_lines[0].clone();
    let second_line = plain_lines[3].clone();

    // Some newer: the root and the first reply are left out.
    let some = world
        .yard(&["read", "--topic", &root, "--after", &first])
        .unwrap();
    assert_eq!(
        lines(&some.text),
        [topic_line.clone(), second_line, format!("seen: {seen}")],
        "{}",
        some.text
    );
    assert_eq!(some.value["root"], Value::Null);
    assert_eq!(some.value["replies"].as_array().unwrap().len(), 1);
    assert_eq!(some.value["replies"][0]["id"], json!(id(&second)));
    assert_eq!(some.value["seen"], json!(seen));
    assert_eq!(some.value["open"], json!(true));

    // None newer: the topic line and `seen:` only, and `--json` has no replies.
    let none = world
        .yard(&["read", "--topic", &root, "--after", &second])
        .unwrap();
    assert_eq!(
        lines(&none.text),
        [topic_line.clone(), format!("seen: {seen}")]
    );
    assert_eq!(none.value["root"], Value::Null);
    assert_eq!(none.value["replies"], json!([]));
    assert_eq!(none.value["seen"], json!(seen));

    // `--after 0` is the whole thread, as without it.
    let all = world
        .yard(&["read", "--topic", &root, "--after", "0"])
        .unwrap();
    assert_eq!(all.text, plain.text);
    assert_eq!(all.value, plain.value);
    assert_eq!(all.value["root"]["id"], json!(id(&root)));
    assert_eq!(all.value["replies"].as_array().unwrap().len(), 2);

    // A post of another thread is only a number: a smaller one leaves
    // the whole thread, the root included.
    let other_cut = world
        .yard(&["read", "--topic", &root, "--after", &other])
        .unwrap();
    assert_eq!(other_cut.text, plain.text);
    assert_eq!(other_cut.value, plain.value);
    // A number that names no post is the same.
    let missing = world
        .yard(&["read", "--topic", &root, "--after", "P-999999"])
        .unwrap();
    assert_eq!(missing.text, format!("{topic_line}\nseen: {seen}"));

    // Settling after earlier replies must remain visible even when the cursor
    // hides the settling event itself; it is also the latest seen post.
    world.store.resolve_topic(id(&root), "yardd", None).unwrap();
    let full = world.yard(&["read", "--topic", &root]).unwrap();
    let latest = full.value["seen"].as_i64().unwrap().to_string();
    let caught_up = world
        .yard(&["read", "--topic", &root, "--after", &latest])
        .unwrap();
    assert_eq!(caught_up.value["open"], json!(false));
    assert_eq!(caught_up.value["seen"], full.value["seen"]);
    assert_eq!(caught_up.value["replies"], json!([]));
}

#[test]
fn read_topic_after_latest_has_bounded_history_work() {
    fn measure(count: i64) -> usize {
        let mut world = World::new("topic-after-history-cost");
        let root = world
            .yard(&[
                "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "root",
            ])
            .unwrap()
            .text;
        let root_id: i64 = root.parse().unwrap();
        crate::store::testing::execute(
            &world.store,
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < ?1)
             INSERT INTO posts (at, sender, addressee, kind, reply_to, topic, body)
             SELECT 1000, 'flywheel', 'all', 'post', ?2, ?2, 'ordinary reply' FROM n",
            rusqlite::params![count, root_id],
        );
        let latest = world
            .store
            .topic(root_id)
            .unwrap()
            .replies
            .last()
            .unwrap()
            .id
            .to_string();
        let work = crate::store::testing::count_operation(&mut world.store);
        let result = world
            .yard(&["read", "--topic", &root, "--after", &latest])
            .unwrap();
        assert_eq!(result.value["replies"], json!([]));
        assert_eq!(result.value["seen"], json!(latest.parse::<i64>().unwrap()));
        work.taken().steps
    }
    let small = measure(1000);
    let large = measure(10000);
    assert!(
        large <= small * 12 / 10,
        "SQL steps: 1x={small}, 10x={large}"
    );
}

/// `--after` with `--topic` and `--decisions` is refused, both through the
/// command line and in dispatch, where the socket's copy of the command
/// skips clap's conflicts.
#[test]
fn read_topic_after_with_decisions_is_refused() {
    let world = World::new("topic-after-decisions");
    let root = world
        .yard(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "a",
        ])
        .unwrap()
        .text;
    let bad = [
        "yard",
        "--config",
        "unused.toml",
        "read",
        "--topic",
        &root,
        "--decisions",
        "--after",
        "0",
    ];
    let message = Cli::try_parse_from(bad).err().unwrap().to_string();
    assert!(message.contains("--after"), "{message}");

    let args = [
        "yard",
        "--config",
        "unused.toml",
        "read",
        "--topic",
        &root,
        "--decisions",
    ];
    let mut cli = Cli::try_parse_from(args).unwrap();
    let Command::Read(ReadArgs { after, .. }) = &mut cli.command else {
        panic!("not a read");
    };
    *after = Some(0);
    let env = Env {
        store: &world.store,
        config: &world.config,
        code_host: &world.code_host,
        jobs: &world.jobs,
        git: &world.git,
    };
    let refused = execute(&cli.command, &env, &mut "".as_bytes());
    assert!(matches!(refused, Err(CliError::Usage(_))), "{refused:?}");
}

/// `read --topic <post>` for a post in no topic prints that post and says it
/// has no topic. A post that does not exist is still refused.
#[test]
fn read_topic_of_a_post_in_no_topic_prints_it_and_says_so() {
    let world = World::new("read-topic-no-topic");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    // A `post` on a ticket that no thread holds: it is in no topic.
    let note = world
        .store
        .action_post("flywheel", Some(t.id), "the plan for the fix")
        .unwrap();

    let read = world
        .yard(&["read", "--topic", &note.id.to_string()])
        .unwrap();
    assert!(read.text.contains("the plan for the fix"), "{}", read.text);
    assert!(read.text.contains("has no topic"), "{}", read.text);
    // `--json` prints the value, so the value says it too.
    assert!(read.value["topic"].is_null(), "{}", read.value);
    assert!(
        read.value["note"]
            .as_str()
            .is_some_and(|note| note.contains("has no topic")),
        "{}",
        read.value
    );
    assert_eq!(read.value["post"]["body"], "the plan for the fix");
    assert!(world.yard(&["read", "--topic", "9999"]).is_err());
}

/// `post --reply-to` a post in no topic is still refused, and names
/// `yard note <ticket>` when that post is on a ticket.
#[test]
fn reply_to_a_post_in_no_topic_is_refused_and_names_yard_note() {
    let world = World::new("reply-to-no-topic");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let note = world
        .store
        .action_post("flywheel", Some(t.id), "the plan for the fix")
        .unwrap();

    let error = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--kind",
            "post",
            "--reply-to",
            &note.id.to_string(),
            "--text",
            "x",
        ])
        .err()
        .unwrap();
    let text = error.to_string();
    assert!(text.contains(&format!("yard note {}", t.id)), "{text}");
}

#[test]
fn yard_post_takes_skills_and_refuses_one_it_cannot_give() {
    let mut world = World::new("post-skills");
    let post = |world: &World, name: &str| {
        world.yard(&[
            "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hi",
            "--skill", name,
        ])
    };
    let refused = post(&world, "method").unwrap_err();
    assert!(refused.to_string().contains("[skills]"), "{refused}");
    let posted = world.yard(&["read", "--for", "flywheel", "--open-topics"]);
    assert_eq!(posted.unwrap().text, "");

    world.config.skills = Some(crate::config::Skills {
        repo: "example/pack".into(),
    });
    let dir = world.config.jobs.state.join("skills/example/pack");
    std::fs::create_dir_all(&dir).unwrap();
    let file = serde_json::json!({"path": "SKILL.md", "mode": "100644", "size": 1, "blob": "0123456789012345678901234567890123456789"});
    let skill =
        serde_json::json!({"name": "method", "description": "d", "size": 1, "files": [file]});
    let index = serde_json::json!({"version": "abc123", "skills": [skill], "problems": []});
    let pack = serde_json::json!({"index": index, "read_at": 1, "failing": null});
    std::fs::write(dir.join("pack.json"), pack.to_string()).unwrap();
    let root = post(&world, "method").unwrap().text;
    let read = world.yard(&["read", "--topic", &root]).unwrap().text;
    assert!(read.contains("skills: method"), "{read}");
}

#[test]
fn a_commitment_its_role_read_is_closed_already_and_a_dropped_one_is_still_refused() {
    // t-3448: yardd closes a commitment "its role read it" when the role reads
    // the helper job; `done` on it says so and changes nothing.
    let mut world = World::new("read-commitments");
    world.activate_flywheel();
    let (_store, read) = super::parks::read_commitment(&world);
    let add = |when: &str| {
        world
            .yard(&[
                "commitment",
                "add",
                "--role",
                "surveyor",
                "--when",
                when,
                "--then",
                "rebase t-2",
            ])
            .unwrap()
            .text
            .split('\t')
            .next()
            .unwrap()
            .to_string()
    };
    let dropped = add("ticket:t-1:closed");
    let id = |name: &str| name.trim_start_matches("C-").parse::<i64>().unwrap();
    world
        .yard(&[
            "commitment",
            "drop",
            &id(&dropped).to_string(),
            "--why",
            "moot",
        ])
        .unwrap();

    let again = world.yard(&["commitment", "done", &read]).unwrap();
    assert_eq!(
        again.text,
        format!("{read} was closed already: its role read the helper job")
    );
    let kept = world.store.commitment(id(&read)).unwrap();
    assert_eq!(kept.state, crate::store::CommitmentState::Done);
    assert_eq!(
        kept.closed_text.as_deref(),
        Some(crate::store::CLOSED_BY_READ)
    );

    let refused = world.yard(&["commitment", "done", &dropped]).unwrap_err();
    assert!(refused.to_string().contains("dropped"), "{refused}");
}

#[test]
fn a_commitment_closed_by_hand_with_the_read_text_is_refused_and_stays_open() {
    // t-3448: the read text is yardd's own; a hand-typed `--text` with it
    // must not make the commitment look closed by a read.
    let world = World::new("read-text-by-hand");
    world.new_ticket("one", &[]);
    let added = world
        .yard(&[
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            "ticket:t-1:merged",
            "--then",
            "rebase t-2",
        ])
        .unwrap()
        .text;
    let name = added.split('\t').next().unwrap().to_string();
    let refused = world
        .yard(&[
            "commitment",
            "done",
            &name,
            "--text",
            crate::store::CLOSED_BY_READ,
        ])
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("say how this one was finished"),
        "{refused}"
    );
    let open = world
        .store
        .commitment(name.trim_start_matches("C-").parse().unwrap())
        .unwrap();
    assert_eq!(open.state, crate::store::CommitmentState::Open);
}
