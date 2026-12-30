//! The relay preserves a caller's framed request and response without
//! exposing its token to protocol debug logs or accepting another uid.
use super::*;

#[test]
fn cli_frames_cross_only_the_installed_account_relay() {
    let dir = crate::testing::TempDir::new("relay", "frames");
    let mut config = crate::worker::tests::worker_config(&dir, "unused", "worker-secret");
    fs::create_dir_all(&config.state).unwrap();
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    config.role = Some(RoleRunner {
        uid: uid + 1,
        store: dir.join("store"),
        app_keys: vec![],
        worker_tokens: vec![],
        target: Some(role::TargetAccount {
            name: "flywheel".into(),
            account: "yard-role-flywheel".into(),
            home: dir.to_path_buf(),
            policy: dir.join("policy"),
            protected: vec![],
        }),
    });
    let runner = Arc::new(Runner::new(config));
    let (ours, theirs) = UnixStream::pair().unwrap();
    let peer = Arc::new(Peer {
        fd: ours.as_raw_fd(),
        writer: Mutex::new(ours),
        open: AtomicBool::new(true),
        relay: Pending::default(),
    });
    let route = RelayRoute {
        role: "flywheel".into(),
        activation: 7,
        key: "t-0-activation-1000-7".into(),
        host: "role-host".into(),
        generation: 2,
        uid,
        account: "yard-role-flywheel".into(),
        runner: runner.config.runner.to_string_lossy().into_owned(),
        mapping_revision: "mapping-1".into(),
    };
    let mut wrong = route.clone();
    wrong.uid += 1;
    assert!(runner.open_role_relay(&peer, wrong).is_err());
    let Answer::Value(value) = runner.open_role_relay(&peer, route.clone()).unwrap() else {
        panic!("relay URL")
    };
    let socket = PathBuf::from(
        value["url"]
            .as_str()
            .unwrap()
            .strip_prefix("unix://")
            .unwrap(),
    );
    let replying = peer.clone();
    let worker = std::thread::spawn(move || {
        let Message::RoleCommand { id, command } =
            read(&mut BufReader::new(theirs)).unwrap().unwrap()
        else {
            panic!("CLI frame")
        };
        assert_eq!(command.route, route);
        assert_eq!(command.peer_uid, uid);
        let request: crate::service::server::Request =
            serde_json::from_str(&command.request).unwrap();
        assert_eq!(request.token.as_deref(), Some("role-secret"));
        assert_eq!(request.stdin, "file upload bytes");
        assert!(!format!("{command:?}").contains("role-secret"));
        replying.relay.reply(
            id,
            "{\"ok\":{\"value\":42,\"text\":\"accepted\",\"code\":0,\"raw\":false}}\n".into(),
        );
    });
    let request = crate::service::server::Request {
        command: crate::cli::Command::Ticket {
            command: crate::cli::TicketCommand::Ready,
        },
        stdin: "file upload bytes".into(),
        token: Some("role-secret".into()),
    };
    let answer = crate::service::server::ask(&socket, &request).unwrap();
    assert_eq!(answer.text, "accepted");
    assert_eq!(answer.value, serde_json::json!(42));
    worker.join().unwrap();
    peer.open.store(false, Ordering::SeqCst);
    // The socket is closed when the authenticated route connection ends.
    let end = Instant::now() + Duration::from_secs(5);
    while socket.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!socket.exists());
}

#[test]
fn cli_relay_waits_for_a_request_on_an_inherited_nonblocking_stream() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs
        .set_read_timeout(Some(crate::testing::wait::bound()))
        .unwrap();
    let peer = Arc::new(Peer {
        fd: ours.as_raw_fd(),
        writer: Mutex::new(ours),
        open: AtomicBool::new(true),
        relay: Pending::default(),
    });
    let route = RelayRoute {
        role: "role".into(),
        activation: 1,
        key: "activation".into(),
        host: "role-host".into(),
        generation: 1,
        uid: 0,
        account: "role-account".into(),
        runner: "runner".into(),
        mapping_revision: "mapping".into(),
    };
    let (mut caller, accepted) = UnixStream::pair().unwrap();
    accepted.set_nonblocking(true).unwrap();
    // A clone shares the accepted socket's file status flags.
    let observed = accepted.try_clone().unwrap();
    caller
        .set_read_timeout(Some(crate::testing::wait::bound()))
        .unwrap();
    let serving = peer.clone();
    let handler = std::thread::spawn(move || serve_cli(&serving, accepted, route));
    let is_blocking = || {
        // SAFETY: observed owns a valid socket descriptor for this entire wait.
        let flags = unsafe { libc::fcntl(observed.as_raw_fd(), libc::F_GETFL) };
        assert_ne!(flags, -1, "cannot read socket flags");
        flags & libc::O_NONBLOCK == 0
    };
    crate::testing::wait::wait_until("the relay to enable blocking or close", || {
        is_blocking() || handler.is_finished()
    });
    assert!(is_blocking(), "the relay closed without enabling blocking");
    drop(observed);
    caller.write_all(b"request\n").unwrap();
    let Message::RoleCommand { id, command } =
        read(&mut BufReader::new(&mut theirs)).unwrap().unwrap()
    else {
        panic!("CLI frame")
    };
    assert_eq!(command.request, "request\n");
    peer.relay.reply(id, "answer\n".into());
    let mut answer = String::new();
    BufReader::new(caller).read_line(&mut answer).unwrap();
    assert_eq!(answer, "answer\n");
    handler.join().unwrap();
}
