use super::*;

#[test]
fn a_wait_through_the_socket_returns_a_post_written_after_it_began() {
    let world = World::new("board-wait");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let path = world.config_path.clone();

    let waiter = {
        let path = path.clone();
        std::thread::spawn(move || {
            run_cli(&cli(
                &path,
                &["wait", "--for", "owner", "--after", "0", "--timeout", "30"],
            ))
        })
    };
    wait_until("the wait has begun", || {
        world.shared.waits.load(Ordering::SeqCst) == 1
    });

    let body = world.dir.join("question.md");
    std::fs::write(&body, question("Which tier?")).unwrap();
    let posted = run_cli(&cli(
        &path,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text-file",
            body.to_str().unwrap(),
        ],
    ))
    .unwrap();
    assert_eq!(posted.text, "1");

    let got = waiter.join().unwrap().unwrap();
    assert_eq!(
        got.text,
        format!(
            "1\t1000000\tsurveyor\towner\tquestion\t-\t-\t{}\nseen: 1 1",
            question("Which tier?")
        )
    );
    assert_eq!(got.code, 0);
    wait_until("the wait has ended", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn a_role_asks_another_role_through_the_socket_on_a_new_post_and_on_a_reply() {
    let world = World::new("board-role-ask");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let post = |more: &[&str]| {
        let args = ["post", "--from", "surveyor", "--ask", "flywheel"];
        let rest = ["--kind", "post", "--text", "hi"];
        let args = [&args[..], &rest[..], more].concat();
        run_cli(&cli(&world.config_path, &args)).unwrap().text
    };
    let root = post(&[]);
    let reply = post(&["--reply-to", &root]);
    for id in [root, reply] {
        let stored = world.store.post(id.parse().unwrap()).unwrap();
        assert_eq!(stored.tags, ["flywheel"], "post {id}");
    }
}

#[test]
fn a_card_posted_through_the_socket_goes_as_its_text_and_is_stored() {
    let world = World::new("board-card");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let path = world.config_path.clone();
    let card = world.dir.join("card.json");
    std::fs::write(
        &card,
        r#"{"fields": [{"key": "ok", "type": "check", "label": "Restart the box"}],
            "buttons": [{"id": "go", "label": "Go", "says": "Go ahead"}],
            "values": {"ok": true}}"#,
    )
    .unwrap();
    let posted = run_cli(&cli(
        &path,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text",
            &question("Restart?"),
            "--card",
            card.to_str().unwrap(),
        ],
    ))
    .unwrap();
    let stored = world.store.post(posted.text.parse().unwrap()).unwrap();
    assert_eq!(stored.card.unwrap()["v"], 1);
    assert_eq!(
        stored.card_text.as_deref(),
        Some("Restart the box: yes\n[Go]")
    );
}

#[test]
fn a_wait_with_a_timeout_too_long_to_count_gets_an_error_response_through_the_socket() {
    let world = World::new("board-cap");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    let refused = run_cli(&cli(
        &world.config_path,
        &[
            "wait",
            "--for",
            "owner",
            "--after",
            "0",
            "--timeout",
            "18446744073709551615",
        ],
    ));
    let message = refused.unwrap_err().to_string();
    assert!(message.contains("too long"), "{message}");
    wait_until("the wait has stopped", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn a_waiting_client_that_disconnects_leaves_nothing_running_in_yardd() {
    let world = World::new("board-gone");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    let request = Request {
        command: cli(
            &world.config_path,
            &["wait", "--for", "owner", "--after", "0"],
        )
        .command,
        stdin: String::new(),
        token: None,
    };
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    std::io::Write::write_all(
        &mut client,
        format!("{}\n", serde_json::to_string(&request).unwrap()).as_bytes(),
    )
    .unwrap();
    wait_until("the wait has begun", || {
        world.shared.waits.load(Ordering::SeqCst) == 1
    });
    drop(client);
    wait_until("the wait has stopped", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn the_board_commands_work_direct_and_refuse_what_the_contract_refuses() {
    let world = World::new("board-direct");
    let path = &world.config_path;
    let ticket = world.ticket("one", TicketKind::Task);
    let t = ticket.to_string();

    let made = run_cli(&cli(
        path,
        &[
            "--direct",
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--ticket",
            &t,
            "--text",
            &question("Tier?"),
        ],
    ))
    .unwrap();
    assert_eq!(made.text, "1");
    let answer = run_cli(&cli(
        path,
        &[
            "--direct",
            "post",
            "--from",
            "owner",
            "--to",
            "surveyor",
            "--kind",
            "answer",
            "--reply-to",
            "1",
            "--text",
            "normal",
        ],
    ))
    .unwrap();
    assert_eq!(answer.value["reply_to"], 1);

    // A question is a root to the owner only (t-695).
    let owner = run_cli(&cli(path, &["--direct", "read", "--for", "owner"])).unwrap();
    // `--direct` reads the system clock, so the time is not checked here.
    assert!(
        owner
            .text
            .lines()
            .next()
            .is_some_and(|line| line.ends_with(&format!(
                "\tsurveyor\towner\tquestion\t{t}\t-\t{}",
                question("Tier?")
            ))),
        "{}",
        owner.text
    );
    let open = run_cli(&cli(
        path,
        &["--direct", "read", "--for", "owner", "--open-questions"],
    ))
    .unwrap();
    assert_eq!(open.text, "", "the answer closed question 1");
    let body = run_cli(&cli(path, &["--direct", "read", "--id", "2"])).unwrap();
    assert_eq!(body.text, "normal");

    // clap refuses these before anything is sent.
    for args in [
        vec!["--direct", "read", "--id", "1", "--for", "owner"],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "shout", "--text",
            "x",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "post",
        ],
    ] {
        assert!(
            Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).is_err(),
            "{args:?} parsed"
        );
    }
    // The command refuses these, and writes nothing.
    for args in [
        vec![
            "--direct",
            "read",
            "--for",
            "owner",
            "--open-questions",
            "--kind",
            "post",
        ],
        vec![
            "--direct", "post", "--from", "all", "--to", "owner", "--kind", "post", "--text", "x",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "post", "--text",
            "  ",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "post", "--text",
            "x", "--ticket", "t-99",
        ],
        vec![
            "--direct",
            "post",
            "--from",
            "owner",
            "--to",
            "owner",
            "--kind",
            "answer",
            "--reply-to",
            "2",
            "--text",
            "x",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "answer", "--text",
            "x",
        ],
        vec!["--direct", "read", "--id", "77"],
    ] {
        assert!(run_cli(&cli(path, &args)).is_err(), "{args:?} was accepted");
    }
    // The question and its answer, each read by the one it went to: the
    // refused posts wrote nothing.
    let count = |name: &str| {
        let read = run_cli(&cli(path, &["--direct", "read", "--for", name])).unwrap();
        read.text.lines().count()
    };
    assert_eq!(count("owner") + count("surveyor") + count("all"), 2);
}

#[test]
fn a_topic_is_replied_to_read_listed_and_settled_through_the_cli() {
    let world = World::new("board-topics");
    let path = &world.config_path;
    let t = world.ticket("one", TicketKind::Task).to_string();
    let yard = |args: &[&str]| {
        let mut all = vec!["--direct"];
        all.extend(args);
        run_cli(&cli(path, &all))
    };
    let root = yard(&[
        "post",
        "--from",
        "surveyor",
        "--to",
        "owner",
        "--kind",
        "question",
        "--ticket",
        &t,
        "--text",
        &question("Tier?"),
    ])
    .unwrap();
    assert_eq!(root.text, "1");
    let open = yard(&["read", "--for", "owner", "--open-questions"]).unwrap();
    assert!(
        open.text.starts_with("1\t")
            && open.text.ends_with(&format!(
                "\tsurveyor\towner\tquestion\t{t}\t-\t{}",
                question("Tier?")
            )),
        "--open-questions keeps its eight fields: {}",
        open.text
    );
    let reply = yard(&[
        "post",
        "--from",
        "owner",
        "--kind",
        "post",
        "--reply-to",
        "1",
        "--text",
        "why?",
    ])
    .unwrap();
    // The thread is Direct with surveyor, so the owner's post is stored to it.
    assert_eq!(reply.value["addressee"], "surveyor");
    assert!(
        yard(&[
            "post",
            "--from",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            "1",
            "--text",
            "x",
        ])
        .is_ok(),
        "any role posts in any thread"
    );

    let topic = yard(&["read", "--topic", "2"]).unwrap();
    let lines: Vec<&str> = topic.text.lines().collect();
    // Every poster is subscribed, whoever the thread was first for.
    // They list in the order they subscribed, ties by name, and the clock's
    // tick can fall between two posts, so the test checks the set.
    let head: Vec<&str> = lines[0].split('\t').collect();
    assert_eq!(&head[..3], ["topic", "1", "open"]);
    let mut names: Vec<&str> = head[3].split(',').collect();
    names.sort_unstable();
    assert_eq!(names, ["flywheel", "owner", "surveyor"]);
    assert!(lines[1].starts_with("1\t") && lines[2].starts_with("2\t"));
    assert!(lines[3].starts_with("3\t"));
    assert_eq!(lines[4], "seen: 3");
    assert_eq!(lines.len(), 5);

    let listed = yard(&["read", "--for", "owner", "--open-topics"]).unwrap();
    // A question root lists as its title, the fitted headline (D-996-1).
    let fields: Vec<&str> = listed.text.split('\t').collect();
    assert_eq!(fields.len(), 6);
    assert_eq!(&fields[..3], ["1", "question", t.as_str()]);
    let mut others: Vec<&str> = fields[3].split(',').collect();
    others.sort_unstable();
    assert_eq!(others, ["flywheel", "surveyor"]);
    assert_eq!(&fields[4..], ["unread", "Tier?"]);

    // A thread never closes: the owner's answer settles it, and `read
    // --topic` says `closed` for settled (t-695).
    let answered = yard(&[
        "post",
        "--from",
        "owner",
        "--to",
        "surveyor",
        "--kind",
        "answer",
        "--reply-to",
        "1",
        "--text",
        "normal",
    ])
    .unwrap();
    assert_eq!(answered.text, "4");
    let topic = yard(&["read", "--topic", "1"]).unwrap();
    let head: Vec<&str> = topic.text.lines().next().unwrap().split('\t').collect();
    assert_eq!(head.len(), 4);
    assert_eq!(&head[..3], ["topic", "1", "closed"]);
    let mut names: Vec<&str> = head[3].split(',').collect();
    names.sort_unstable();
    assert_eq!(names, ["flywheel", "owner", "surveyor"]);
    let again = yard(&["resolve", "1", "--by", "surveyor"]).unwrap_err();
    assert!(
        again.to_string().starts_with("thread 1 is settled already"),
        "{again}"
    );
    // A settled thread still takes posts.
    let after = yard(&[
        "post",
        "--from",
        "surveyor",
        "--kind",
        "post",
        "--reply-to",
        "1",
        "--text",
        "thanks",
    ]);
    assert!(after.is_ok(), "{after:?}");
    assert_eq!(
        yard(&["read", "--for", "owner", "--open-topics"])
            .unwrap()
            .text,
        ""
    );

    // clap refuses these before anything is sent.
    for args in [
        vec!["--direct", "read", "--topic", "1", "--for", "owner"],
        vec![
            "--direct",
            "read",
            "--for",
            "owner",
            "--open-topics",
            "--open-questions",
        ],
        // `yard close` is gone (t-695).
        vec!["--direct", "close", "1"],
    ] {
        assert!(
            Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).is_err(),
            "{args:?} parsed"
        );
    }
}

/// t-837, D-837-1: under `enforce = "on"`, `yard post --from <role> --file
/// <png>` with the admin token stores the post with the file.
#[test]
fn an_admin_posts_a_file_as_a_role_through_the_socket_under_enforce_on() {
    let world = enforcing_with("board-role-file-on", "");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let path = world.config_path.clone();

    let png = world.dir.join("shot.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    std::fs::write(&png, &bytes).unwrap();
    let posted = run_cli(&cli(
        &path,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "x",
            "--file",
            png.to_str().unwrap(),
        ],
    ))
    .unwrap_or_else(|error| panic!("{error}"));
    let post = posted.value["id"].as_i64().unwrap().to_string();
    let read = run_cli(&cli(&path, &["read", "--id", &post])).unwrap();
    assert_eq!(
        read.value["files"].as_array().unwrap().len(),
        1,
        "{}",
        read.value
    );
    assert_eq!(read.value["files"][0]["name"], json!("shot.png"));
}
