//! A fake account runner and yardd socket exercise worker setup, framing,
//! notification interleaving and overload without machine accounts or root.
use super::*;
use crate::worker::protocol::Ended;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::time::Duration;

fn worker(dir: &std::path::Path) -> Arc<Worker> {
    fs::write(dir.join("worker.token"), "synthetic-worker-token").unwrap();
    // This bridge launches no process: do not use worker_config(), which
    // builds a CLI executable for tests that actually supervise jobs.
    let config = WorkerConfig::parse(
        r#"
        yardd = "127.0.0.1:1"
        host = "lane-host"
        token_file = "worker.token"
        yard = "unused-yard"
        state = "worker-jobs"
        check_tmp = "tmp"
        clones = "worker/clones"
        worktrees = "worker/worktrees"
        bare = "worker/bare"
        path = "/usr/bin:/bin"
    "#,
        dir,
    )
    .unwrap();
    Arc::new(Worker::new(config).unwrap())
}

fn route(path: &std::path::Path) -> RelayRoute {
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    RelayRoute {
        role: "alpha".into(),
        activation: 1,
        key: "role-1".into(),
        host: "lane-host".into(),
        generation: 1,
        uid,
        account: "yard-role-alpha".into(),
        runner: path.to_string_lossy().into_owned(),
        mapping_revision: "mapping-1".into(),
    }
}

fn mapping(path: &std::path::Path, route: &RelayRoute) {
    // Same JSON fields and 0640 permissions as provision-role.py. Its test
    // checks root ownership/service group without modifying OS accounts.
    // SAFETY: geteuid cannot fail.
    let service_uid = unsafe { libc::geteuid() };
    fs::write(
        path,
        serde_json::to_vec(&serde_json::json!({
            "role": route.role, "account": route.account, "uid": route.uid,
            "gid": 903, "home": "/var/lib/yard-role-alpha", "policy": "/etc/yard/policy",
            "socket": route.runner, "service_uid": service_uid, "protected": []
        }))
        .unwrap(),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o640)).unwrap();
}

#[test]
fn provisioner_mapping_selects_only_its_account_uid_runner_and_service() {
    let dir = crate::worker::tests::temp_dir("relay-mapping");
    let mut route = route(&dir.join("runner.sock"));
    route.uid += 1; // The role account is distinct from the service peer.
    let file = dir.join("mapping.json");
    mapping(&file, &route);
    assert_eq!(
        read_mapping(&route, &file).unwrap(),
        PathBuf::from(&route.runner)
    );
    for field in ["role", "account", "uid", "socket", "service_uid"] {
        mapping(&file, &route);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        value[field] = if matches!(field, "uid" | "service_uid") {
            serde_json::json!(route.uid + 1)
        } else {
            serde_json::json!("other")
        };
        fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(read_mapping(&route, &file).is_err(), "{field}");
    }
    let mut invalid = route;
    invalid.role = "../alpha".into();
    assert!(mapped(&invalid).is_err());
}

fn bridge(full: bool) {
    let dir = crate::worker::tests::temp_dir("relay-bridge");
    let worker = worker(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let yardd = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    yardd
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (writer, _) = listener.accept().unwrap();
    *worker.lock_writer() = Some((1, writer));
    worker.live.store(1, std::sync::atomic::Ordering::SeqCst);
    let socket = dir.join("relay-runner.sock");
    let runner = UnixListener::bind(&socket).unwrap();
    let route = route(&socket);
    let file = dir.join("mapping.json");
    mapping(&file, &route);
    if full {
        let mut pending = worker.relay.calls.lock().unwrap();
        for id in 0..crate::service::server::MAX_CONNECTIONS {
            pending.insert(id as u64, mpsc::channel().0);
        }
    }
    let command = RelayCommand {
        route: route.clone(),
        peer_uid: route.uid,
        request: "{\"token\":\"synthetic\",\"stdin\":\"upload bytes\"}\n".into(),
    };
    let expected = command.clone();
    let fake = std::thread::spawn(move || {
        let (mut stream, _) = runner.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        assert!(matches!(
            read(&mut reader).unwrap(),
            Some(Message::OpenRoleRelay { id: 7, .. })
        ));
        // A job may finish before or after the asynchronous setup response.
        let ended = Message::Ended {
            key: "other-role-job".into(),
            ended: Ended::lost_check(),
        }
        .line();
        stream.write_all(ended.as_bytes()).unwrap();
        stream
            .write_all(
                Message::Reply {
                    id: 7,
                    ok: serde_json::json!({"url":"unix:///relay.sock"}),
                }
                .line()
                .as_bytes(),
            )
            .unwrap();
        stream.write_all(ended.as_bytes()).unwrap();
        stream
            .write_all(
                Message::RoleCommand {
                    id: 13,
                    command: Box::new(command),
                }
                .line()
                .as_bytes(),
            )
            .unwrap();
        match read(&mut reader).unwrap().unwrap() {
            Message::RoleCommandReply { id: 13, response } => {
                let response: serde_json::Value = serde_json::from_str(&response).unwrap();
                if full {
                    assert!(response["error"].as_str().unwrap().contains("busy"));
                } else {
                    assert_eq!(response, serde_json::json!({"ok":"forwarded"}));
                }
            }
            message => panic!("unexpected reply: {message:?}"),
        }
    });
    let behind = worker.clone();
    let bridge = std::thread::spawn(move || {
        behind.relay_from_mapping(1, 7, route, |route| read_mapping(route, &file))
    });
    let mut reader = BufReader::new(yardd);
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Reply { id: 7, .. })
    ));
    if !full {
        match read(&mut reader).unwrap().unwrap() {
            Message::RoleCommand { id, command } => {
                assert_eq!(*command, expected);
                worker.relay.reply(id, "{\"ok\":\"forwarded\"}\n".into());
            }
            message => panic!("unexpected forwarded message: {message:?}"),
        }
    }
    fake.join().unwrap();
    bridge.join().unwrap();
}

#[test]
fn worker_forwards_frames_and_ignores_ended_during_setup_and_commands() {
    bridge(false);
}

#[test]
fn a_full_worker_replies_busy_instead_of_stranding_the_cli() {
    bridge(true);
}

#[test]
fn worker_refuses_wrong_host_and_runner_refuses_wrong_peer_assertion() {
    let dir = crate::worker::tests::temp_dir("relay-refusals");
    let worker = worker(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let yardd = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    yardd
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (writer, _) = listener.accept().unwrap();
    *worker.lock_writer() = Some((1, writer));
    worker.live.store(1, std::sync::atomic::Ordering::SeqCst);
    let mut reader = BufReader::new(yardd);
    let mut wrong = route(&dir.join("runner.sock"));
    wrong.host = "other-host".into();
    worker.relay_from_mapping(1, 8, wrong, |_| {
        panic!("wrong host must not open a mapping")
    });
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Error { id: 8, .. })
    ));
    // The socket's owner is not the uid the route names.
    let socket = dir.join("other-uid.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    let mut other = route(&socket);
    other.uid += 1;
    worker.relay_from_mapping(1, 10, other, |_| Ok(socket.clone()));
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Error { id: 10, error })
            if error.message == "role runner peer uid differs from the mapping"
    ));
    // Correct runner peer, but a mismatched route or uid assertion must not
    // be forwarded to yardd. EOF on its runner connection proves refusal.
    for wrong_uid in [false, true] {
        let socket = dir.join(if wrong_uid { "uid.sock" } else { "route.sock" });
        let listener = UnixListener::bind(&socket).unwrap();
        let route = route(&socket);
        let installed = route.clone();
        let fake = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reading = BufReader::new(stream.try_clone().unwrap());
            let _ = read(&mut reading).unwrap();
            stream
                .write_all(
                    Message::Reply {
                        id: 9,
                        ok: serde_json::json!({}),
                    }
                    .line()
                    .as_bytes(),
                )
                .unwrap();
            let mut command = RelayCommand {
                peer_uid: installed.uid,
                route: installed,
                request: "{}\n".into(),
            };
            if wrong_uid {
                command.peer_uid += 1;
            } else {
                command.route.generation += 1;
            }
            stream
                .write_all(
                    Message::RoleCommand {
                        id: 2,
                        command: Box::new(command),
                    }
                    .line()
                    .as_bytes(),
                )
                .unwrap();
            assert!(read(&mut reading).unwrap().is_none());
        });
        let behind = worker.clone();
        let bridge =
            std::thread::spawn(move || behind.relay_from_mapping(1, 9, route, |_| Ok(socket)));
        assert!(matches!(
            read(&mut reader).unwrap(),
            Some(Message::Reply { id: 9, .. })
        ));
        fake.join().unwrap();
        bridge.join().unwrap();
    }
}

/// The account's runner restarts while the worker and its link to yardd stay:
/// yardd's next ask opens the relay again rather than repeating the old answer.
#[test]
fn a_restarted_account_runner_gets_the_relay_again_on_the_same_link() {
    let dir = crate::worker::tests::temp_dir("relay-runner-restart");
    let worker = worker(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let yardd = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    yardd
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (writer, _) = listener.accept().unwrap();
    *worker.lock_writer() = Some((1, writer));
    worker.live.store(1, std::sync::atomic::Ordering::SeqCst);
    let mut reader = BufReader::new(yardd);

    let mut config = crate::worker::tests::worker_config(&dir, "unused", "worker-secret");
    let mut route = route(&config.runner);
    route.key = "t-0-activation-1000-1".into();
    config.role = Some(runner::RoleRunner {
        uid: route.uid,
        store: dir.join("no-store"),
        app_keys: vec![],
        worker_tokens: vec![],
        target: Some(runner::TargetAccount {
            name: route.role.clone(),
            account: route.account.clone(),
            home: dir.to_path_buf(),
            policy: dir.join("policy"),
            protected: vec![],
            activation_check: Vec::new(),
            policy_owner: None,
        }),
    });
    fs::create_dir_all(&config.state).unwrap();
    crate::worker::tests::runner_for(&config);

    // yardd asks on each tick; the answer names the job's socket.
    let mut id = 0;
    let mut bridges = Vec::new();
    let mut open = |reader: &mut BufReader<TcpStream>| {
        id += 1;
        let (behind, route) = (worker.clone(), route.clone());
        bridges.push(std::thread::spawn(move || {
            behind.relay_from_mapping(1, id, route, |route| Ok(PathBuf::from(&route.runner)))
        }));
        match read(reader).unwrap().unwrap() {
            Message::Reply { id: got, ok } if got == id => {
                PathBuf::from(ok["url"].as_str().unwrap().trim_start_matches("unix://"))
            }
            message => panic!("the relay did not open: {message:?}"),
        }
    };
    let command = |reader: &mut BufReader<TcpStream>, socket: PathBuf| {
        let cli = std::thread::spawn(move || {
            let request = crate::service::server::Request {
                command: crate::cli::Command::Ticket {
                    command: crate::cli::TicketCommand::Ready,
                },
                stdin: String::new(),
                token: Some("role-secret".into()),
            };
            crate::service::server::ask(&socket, &request)
        });
        let Message::RoleCommand { id, .. } = read(reader).unwrap().unwrap() else {
            panic!("the CLI's command")
        };
        let answer = "{\"ok\":{\"value\":42,\"text\":\"accepted\",\"code\":0,\"raw\":false}}\n";
        worker.relay.reply(id, answer.into());
        assert_eq!(cli.join().unwrap().unwrap().text, "accepted");
    };
    let socket = open(&mut reader);
    command(&mut reader, socket);

    crate::worker::tests::restart_runner(&config);
    crate::testing::wait::wait_until("the relay to open on the new runner", || {
        open(&mut reader).exists()
    });
    let socket = open(&mut reader);
    command(&mut reader, socket);

    worker.live.store(0, std::sync::atomic::Ordering::SeqCst);
    for bridge in bridges {
        bridge.join().unwrap();
    }
}
