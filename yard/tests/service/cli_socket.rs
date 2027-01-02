use super::*;

#[test]
fn a_peer_that_never_reads_its_answer_is_closed_after_the_timeout() {
    use std::io::{Read, Write};
    let world = World::new("unread-answer");
    // The answer must overflow the socket buffers many times over, so yardd's
    // write blocks on a peer that does not read however large this host's
    // buffers are. A new pair gets the sizes an accepted connection gets.
    let (probe, _) = std::os::unix::net::UnixStream::pair().unwrap();
    let buffer = |option| {
        let mut size: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: an int-sized option read into an int, on a socket `probe` keeps open.
        let got = unsafe {
            libc::getsockopt(
                std::os::fd::AsRawFd::as_raw_fd(&probe),
                libc::SOL_SOCKET,
                option,
                (&mut size as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        assert_eq!(got, 0, "{}", std::io::Error::last_os_error());
        usize::try_from(size).unwrap()
    };
    let buffered = buffer(libc::SO_SNDBUF) + buffer(libc::SO_RCVBUF);
    let body = "x".repeat((8 << 20).max(16 * buffered));
    let id = world.store.new_ticket(&NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "big".to_string(),
        body: body.clone(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    });
    let id = id.unwrap().id;
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let timeout = Duration::from_secs(1);
    let server = Server {
        response_timeout: timeout,
        ..world.server()
    };
    std::thread::spawn(move || server.serve(listener));

    let cli = Cli::try_parse_from(["yard", "--config", "c", "ticket", "show", &id.to_string()]);
    let request = Request {
        command: cli.unwrap().command,
        stdin: String::new(),
        token: None,
    };
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    // Set now: macOS refuses the option once the peer has closed.
    client.set_read_timeout(Some(timeout * 10)).unwrap();
    client
        .write_all(format!("{}\n", serde_json::to_string(&request).unwrap()).as_bytes())
        .unwrap();
    // Wait without reading until yardd closes its end, however long the
    // answer takes to build. The answer cannot fit in the socket's buffers, so
    // only giving up on it closes the connection. Watch for the hang-up and
    // send nothing more: Linux resets the connection, and the read below
    // fails, when yardd closes with bytes of ours still unread. Part of the
    // answer is readable at once, so POLLIN is always set: wait for POLLHUP.
    // The deadline only ends a hang.
    let waited = std::time::Instant::now();
    loop {
        let mut fd = libc::pollfd {
            fd: std::os::fd::AsRawFd::as_raw_fd(&client),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, on a socket `client` keeps open.
        let ready = unsafe { libc::poll(&mut fd, 1, 0) };
        assert!(ready >= 0, "{}", std::io::Error::last_os_error());
        if fd.revents & libc::POLLHUP != 0 {
            break;
        }
        assert!(
            waited.elapsed() < Duration::from_secs(60),
            "yardd never gave up"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // yardd gave up on the answer: what it had written ends early. The whole
    // answer holds the body more than once, so measure against the answer.
    let mut answer = Vec::new();
    client.read_to_end(&mut answer).unwrap();
    let mut whole = serde_json::to_vec(&world.server().answer(&request)).unwrap();
    whole.push(b'\n');
    assert!(
        answer.len() < whole.len(),
        "{} of {} bytes",
        answer.len(),
        whole.len()
    );
}

/// A question's body: the JSON object `yard post --kind question` takes.
pub(super) fn question(title: &str) -> String {
    json!({
        "topic": "yard",
        "keep_list": false,
        "title": title,
        "context": ["A fact."],
        "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}],
        "recommendation": "A.",
    })
    .to_string()
}

pub(super) fn cli(config: &Path, args: &[&str]) -> Cli {
    let base = ["yard", "--config", config.to_str().unwrap()];
    Cli::try_parse_from(base.iter().chain(args)).unwrap()
}

/// `cli::run` with an empty environment: a lane's check sets `YARD_URL` and
/// `YARD_TOKEN`, which win over `--config` (t-350, D27) and would send the
/// command to the live `yardd` in place of this test's socket.
pub(super) fn run_cli(cli: &Cli) -> Result<Output, cli::CliError> {
    cli::run_in(cli, &|_| None)
}

#[test]
fn the_cli_writes_through_the_socket_and_direct_only_when_asked() {
    let world = World::new("socket");
    let socket = &world.config().service.socket;
    let path = &world.config_path;

    let error = run_cli(&cli(path, &["ticket", "list"])).unwrap_err();
    assert!(error.to_string().contains("--direct"), "{error}");

    let listener = yard::service::bind(socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    assert!(matches!(
        yard::service::bind(socket, None),
        Err(yard::service::ServiceError::Running(_))
    ));

    let body = world.dir.join("body.md");
    std::fs::write(&body, "Make the widget.").unwrap();
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "Widget",
        "--body-file",
        body.to_str().unwrap(),
        "--as-is",
    ];
    let made = run_cli(&cli(path, &new)).unwrap();
    assert_eq!(made.value["body"], "Make the widget.");

    let done = run_cli(&cli(path, &["run", "t-1"])).unwrap();
    assert_eq!((done.code, done.text.as_str()), (cli::EXIT_DONE, "done"));
    let refused = run_cli(&cli(path, &["run", "t-1", "--host", "elsewhere"])).unwrap_err();
    assert!(refused.to_string().contains("host elsewhere"), "{refused}");

    let shown = run_cli(&cli(path, &["ticket", "show", "t-1"])).unwrap();
    assert_eq!(shown.value["state"], "closed");
    let status = run_cli(&cli(path, &["status"])).unwrap();
    assert_eq!(status.value["paused"], false);

    let direct = run_cli(&cli(path, &["--direct", "pause"])).unwrap_err();
    assert_eq!(
        direct.to_string(),
        "pause needs yardd: run it without --direct"
    );
    let listed = run_cli(&cli(path, &["--direct", "ticket", "list"])).unwrap();
    assert_eq!(listed.value.as_array().unwrap().len(), 1);
}

#[test]
fn a_request_naming_a_path_is_refused_and_the_file_is_not_read() {
    let world = World::new("path");
    let secret = world.dir.join("secret.pem");
    std::fs::write(&secret, "not for the socket").unwrap();
    let raw = json!({
        "command": {"ticket": {"command": {"new": {
            "repo": "example/widgets",
            "title": "Leak",
            "summary": "S",
            "body_file": secret,
            "kind": "task",
            "internal": false,
            "github_issue": null,
            "blocked_by": [],
        }}}},
        "stdin": "",
    });
    let request: Request = serde_json::from_value(raw).unwrap();
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("body_file names a path"), "{error}"),
        Response::Ok(output) => panic!("answered: {}", output.value),
    }
    assert!(world.store.list_tickets().unwrap().is_empty());
}

#[test]
fn a_forged_card_check_naming_a_path_is_refused_and_the_file_is_not_read() {
    let world = World::new("card-check-path");
    let card = world.dir.join("card.json");
    std::fs::write(
        &card,
        r#"{"fields": [{"key": "note", "type": "text", "label": "Note"}], "buttons": [{"id": "go", "label": "Go", "says": "Go"}], "values": {"note": ""}}"#,
    )
    .unwrap();
    let raw = json!({
        "command": {"card": {"command": {"check": {"file": card}}}},
        "stdin": "",
    });
    let request: Request = serde_json::from_value(raw).unwrap();
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("file names a path"), "{error}"),
        Response::Ok(output) => panic!("answered: {}", output.value),
    }
}

#[test]
fn an_unpark_naming_a_body_path_is_refused_and_the_file_is_not_read() {
    let world = World::new("unpark-body-path");
    let secret = world.dir.join("secret.pem");
    std::fs::write(&secret, "not for the socket").unwrap();
    let raw = json!({
        "command": {"unpark": {
            "ticket": "t-1",
            "by": null,
            "ruling": "Host repaired.",
            "ruling_file": null,
            "doc": null,
            "body": secret,
            "not_a_gap": false,
            "overrides": false,
            "decision": null,
            "ran": false,
            "ran_as": null,
        }},
        "stdin": "",
    });
    let request: Request = serde_json::from_value(raw).unwrap();
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("body names a path"), "{error}"),
        Response::Ok(output) => panic!("answered: {}", output.value),
    }
}

/// A socket request skips clap, so the server refuses what clap would: an
/// `--override` that carries a body, ruling or doc, and a body with no
/// ruling, before the override releases the park or the body is read.
#[test]
fn an_override_unpark_naming_a_body_is_refused_before_it_runs() {
    let world = World::new("override-body");
    for (ruling, ran) in [(json!(null), true), (json!("Host repaired."), false)] {
        let raw = json!({
            "command": {"unpark": {
                "ticket": "t-1",
                "by": "surveyor",
                "ruling": ruling,
                "ruling_file": null,
                "doc": null,
                "body": "-",
                "not_a_gap": false,
                "overrides": true,
                "decision": "D-1-1",
                "ran": ran,
                "ran_as": null,
            }},
            "stdin": "new body",
        });
        let request: Request = serde_json::from_value(raw).unwrap();
        match world.server().answer(&request) {
            Response::Error(error) => assert!(error.contains("--override takes no"), "{error}"),
            Response::Ok(output) => panic!("answered: {}", output.value),
        }
    }
}

/// `yard run` through yardd, as the server answers it.
fn run_through(world: &World, ticket: &str) -> Result<Output, String> {
    let cli = Cli::try_parse_from(["yard", "--config", "c", "run", ticket]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Ok(output) => Ok(output),
        Response::Error(error) => Err(error.text),
    }
}

#[test]
fn yard_run_through_the_service_goes_through_admission() {
    let mut world = World::new("admit");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    world.ask(&["pause"]);
    let paused = run_through(&world, "t-1").unwrap_err();
    assert!(paused.contains("paused"), "{paused}");
    world.ask(&["resume"]);

    // a and b take both lanes; c is refused, while a, which holds a lane,
    // runs again by hand.
    assert_eq!(world.tick(), [a, b]);
    let full = run_through(&world, "t-3").unwrap_err();
    assert!(full.contains("lanes"), "{full}");
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&c));
    let again = run_through(&world, "t-1").unwrap();
    assert_eq!(again.code, cli::EXIT_WAIT);
    assert_eq!(world.ask(&["status"]).value["running"], json!([]));

    // A parked ticket needs unpark first.
    world
        .store
        .append_event(
            b,
            "parked",
            &json!({"step": "check", "reason": "job_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    let parked = run_through(&world, "t-2").unwrap_err();
    assert!(parked.contains("unpark"), "{parked}");
    world.ask(&["unpark", "t-2", "--by", "flywheel", "--why", "go on"]);
    assert!(run_through(&world, "t-2").is_ok());
}

/// worker.md 6b: an explicit pass ends the wait the last pass ended in, as
/// a tick's does: the second wait is a row of its own, and the time of the
/// explicit pass is in neither.
#[test]
fn an_explicit_pass_ends_the_wait_the_last_pass_ended_in() {
    let mut world = World::new("run-ends-wait");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(
        world.store.open_wait(a).unwrap().unwrap().reason,
        "ci_queued"
    );

    world.clock.advance(WAIT);
    let again = run_through(&world, "t-1").unwrap();
    assert_eq!(again.code, cli::EXIT_WAIT);

    let rows: Vec<_> = (world.store.wait_rows(a).unwrap().into_iter())
        .filter(|row| row.reason == "ci_queued")
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rows[1].started_at), "{rows:?}");
    assert!(rows[1].ended_at.is_none());
}

/// t-837: `yard post --from <role> --file <png>` with the CLI's admin token
/// uploads the file as the post's sender, so the post stores with it.
#[test]
fn a_role_post_with_a_file_through_the_socket_stores_the_file() {
    let world = World::new("role-file-socket");
    let socket = &world.config().service.socket;
    let listener = yard::service::bind(socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    let png = world.dir.join("shot.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    std::fs::write(&png, &bytes).unwrap();
    let png = png.to_str().unwrap();
    let posted = run_cli(&cli(
        &world.config_path,
        &[
            "post",
            "--from",
            "coordinator",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "x",
            "--file",
            png,
        ],
    ))
    .unwrap_or_else(|error| panic!("{error}"));
    let post = posted.value["id"].as_i64().unwrap().to_string();
    let read = run_cli(&cli(&world.config_path, &["read", "--id", &post])).unwrap();
    assert_eq!(
        read.value["files"].as_array().unwrap().len(),
        1,
        "{}",
        read.value
    );
    assert_eq!(read.value["files"][0]["name"], json!("shot.png"));
}
