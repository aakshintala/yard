//! The relay preserves a caller's framed request and response without
//! exposing its token to protocol debug logs or accepting another uid.
use super::*;

/// An account runner in `dir`, not serving, and a route of the job `key` to it.
fn runner_and_route(dir: &Path, key: &str) -> (Arc<Runner>, RelayRoute) {
    let mut config = crate::worker::tests::worker_config(dir, "unused", "worker-secret");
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
            activation_check: Vec::new(),
            policy_owner: None,
        }),
    });
    let runner = Arc::new(Runner::new(config));
    let route = RelayRoute {
        role: "flywheel".into(),
        activation: 7,
        key: key.into(),
        host: "role-host".into(),
        generation: 2,
        uid,
        account: "yard-role-flywheel".into(),
        runner: runner.config.runner.to_string_lossy().into_owned(),
        mapping_revision: "mapping-1".into(),
    };
    (runner, route)
}

/// The runner's side of a new connection from the worker, and the worker's.
fn connect() -> (Arc<Peer>, UnixStream) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let peer = Arc::new(Peer {
        fd: ours.as_raw_fd(),
        writer: Mutex::new(ours),
        open: AtomicBool::new(true),
        relay: Pending::default(),
    });
    (peer, theirs)
}

#[test]
fn cli_frames_cross_only_the_installed_account_relay() {
    let dir = crate::testing::TempDir::new("relay", "frames");
    let (runner, route) = runner_and_route(&dir, "t-0-activation-1000-7");
    let uid = route.uid;
    let (peer, theirs) = connect();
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
    let reopened = route.clone();
    let replying = peer.clone();
    let worker = std::thread::spawn(move || {
        // Held until the join: once it drops, the relay sees its link closed
        // and hangs up on the CLI without the reply.
        let mut link = BufReader::new(theirs);
        let Message::RoleCommand { id, command } = read(&mut link).unwrap().unwrap() else {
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
        link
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
    let link = worker.join().unwrap();

    // Opened again on a new link before the runner sees the old one gone:
    // the session's `YARD_URL` still answers after the old relay ends.
    let (newer, _theirs) = connect();
    let Answer::Value(again) = runner.open_role_relay(&newer, reopened).unwrap() else {
        panic!("relay URL")
    };
    assert_eq!(again, value);
    peer.open.store(false, Ordering::SeqCst);
    // The old relay hangs up its own connection once it has cleaned up.
    let mut link = link;
    assert!(read(&mut link).unwrap().is_none());
    assert!(UnixStream::connect(&socket).is_ok());
    newer.open.store(false, Ordering::SeqCst);
    // The socket is closed when the authenticated route connection ends.
    let end = Instant::now() + Duration::from_secs(5);
    while socket.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!socket.exists());
}

/// A start can fail after its relay is opened, and no exit record ever comes.
#[test]
fn a_relay_whose_job_never_launched_closes_and_a_running_jobs_stays() {
    let dir = crate::testing::TempDir::new("relay", "unlaunched");
    let (runner, unlaunched) = runner_and_route(&dir, "unlaunched");
    let mut running = unlaunched.clone();
    running.key = "running".into();
    let job = runner.config.state.join("running");
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("lock"), "supervisor").unwrap();

    let [(kept, _kept_link), (closed, closed_link)] = [running, unlaunched].map(|route| {
        let (peer, link) = connect();
        let socket = runner.relay_path(&route.key);
        runner.open_role_relay(&peer, route).unwrap();
        // Opened eleven minutes ago.
        let then = std::time::SystemTime::now() - Duration::from_secs(660);
        let secs = then.duration_since(std::time::UNIX_EPOCH).unwrap();
        let at = libc::timespec {
            tv_sec: secs.as_secs() as libc::time_t,
            tv_nsec: 0,
        };
        let path = std::ffi::CString::new(socket.to_str().unwrap()).unwrap();
        // SAFETY: the path ends in a nul and both times are initialized.
        let set = unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), [at, at].as_ptr(), 0) };
        assert_eq!(set, 0);
        ((socket, peer), link)
    });
    // The worker's connection closes with it, so the worker forgets it too.
    closed_link
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    assert!(read(&mut BufReader::new(closed_link)).unwrap().is_none());
    assert!(!closed.0.exists());
    assert!(UnixStream::connect(&kept.0).is_ok());
    kept.1.open.store(false, Ordering::SeqCst);
}
