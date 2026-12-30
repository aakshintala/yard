//! Fake-link proof that lifecycle traffic cannot reach the lane runner.
use super::*;
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixListener;

fn fixture(
    name: &str,
) -> (
    crate::worker::tests::TempDir,
    Worker,
    BufReader<TcpStream>,
    UnixListener,
    RelayRoute,
) {
    let dir = crate::worker::tests::temp_dir(name);
    fs::write(dir.join("worker.token"), "synthetic-worker-token").unwrap();
    let config = WorkerConfig::parse(
        r#"
        yardd = "127.0.0.1:1"
        host = "remote"
        token_file = "worker.token"
        yard = "unused-yard"
        state = "worker-jobs"
        check_tmp = "tmp"
        clones = "worker/clones"
        worktrees = "worker/worktrees"
        bare = "worker/bare"
        path = "/usr/bin:/bin"
    "#,
        &dir,
    )
    .unwrap();
    let worker = Worker::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let yardd = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    yardd
        .set_read_timeout(Some(crate::testing::wait::bound()))
        .unwrap();
    let (writer, _) = listener.accept().unwrap();
    *worker.lock_writer() = Some((1, writer));
    worker.live.store(1, std::sync::atomic::Ordering::SeqCst);
    let socket = dir.join("role.sock");
    let runner = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    let route = RelayRoute {
        role: "alpha".into(),
        activation: 1,
        key: "t-0-activation-1000-1".into(),
        host: "remote".into(),
        generation: 1,
        uid,
        account: "yard-role-alpha".into(),
        runner: socket.to_string_lossy().into_owned(),
        mapping_revision: "mapping-1".into(),
    };
    (dir, worker, BufReader::new(yardd), runner, route)
}

#[test]
fn rejected_generation_does_not_poison_a_restarted_worker() {
    let (_dir, worker, mut replies, runner, route) = fixture("role-refused-fence");
    let fake = std::thread::spawn(move || {
        for generation in [2, 1] {
            let (mut stream, _) = runner.accept().unwrap();
            let Message::RoleCall { id, route, .. } =
                read(&mut BufReader::new(stream.try_clone().unwrap()))
                    .unwrap()
                    .unwrap()
            else {
                panic!("not routed")
            };
            assert_eq!(route.generation, generation);
            let answer = if generation == 2 {
                Message::Error {
                    id,
                    error: CallError::from_port(&failed("stale generation".into())),
                }
            } else {
                Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                }
            };
            stream.write_all(answer.line().as_bytes()).unwrap();
        }
    });
    for generation in [2, 1] {
        let mut requested = route.clone();
        requested.generation = generation;
        worker.role_call_at(
            1,
            generation as u64,
            requested,
            Message::Find {
                id: 0,
                key: route.key.clone(),
            },
            |_| Ok(PathBuf::from(&route.runner)),
        );
        let answer = read(&mut replies).unwrap().unwrap();
        if generation == 2 {
            assert!(matches!(answer, Message::Error { .. }));
        } else {
            assert!(matches!(answer, Message::Reply { ok, .. } if ok.is_null()));
        }
    }
    fake.join().unwrap();
}

#[test]
fn trusted_worker_send_waits_for_the_supervisor_not_the_rpc_deadline() {
    use crate::ports::job_runner::JobRunner;
    use crate::ports::job_runner::live::{LiveJobRunner, Order};
    use std::os::unix::fs::PermissionsExt;
    let (dir, worker, mut replies, runner, route) = fixture("role-live-send");
    let observed = dir.join("observed");
    let program = dir.join("harness.sh");
    fs::write(&program, format!(
        "#!/bin/sh\nIFS= read -r prompt\nprintf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\"}}'\n\
         while IFS= read -r m; do\nprintf '%s\\n' \"$m\" >> {observed:?}\nsleep 2\n\
         printf '%s\\n' \"$m\" | sed 's/^{{/{{\"isReplay\":true,/'\ndone\n"
    )).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut live =
        crate::worker::tests::worker_config(&dir, "127.0.0.1:1", "synthetic-worker-token").live();
    live.lease = None;
    live.sender_uid = Some(route.uid); // Only the trusted service uid, never own-uid fallback.
    live.own_uid_sends = false;
    live.send_dir = Some(PathBuf::from(&route.runner).with_extension("send"));
    let jobs = LiveJobRunner::new(live);
    let order: Order = serde_json::from_value(serde_json::json!({
        "kind": "activation", "worktree": dir.as_ref(), "findings": [],
        "prompt": "start", "model": "m",
        "harness": {"name": "claude", "program": program, "model": "m", "idle_secs": 60, "tool_idle_secs": 60}
    })).unwrap();
    jobs.launch(&route.key, &order).unwrap();
    let socket = PathBuf::from(&route.runner)
        .with_extension("send")
        .join(&route.key);
    crate::testing::wait::wait_until("supervisor send socket", || socket.exists());
    let fake = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = runner.accept().unwrap();
            let Message::RoleCall { id, route, call } =
                read(&mut BufReader::new(stream.try_clone().unwrap()))
                    .unwrap()
                    .unwrap()
            else {
                panic!("not routed")
            };
            // A provisioned role runner cannot send as the trusted service uid.
            assert!(
                matches!(*call, Message::Find { .. }),
                "account runner must only validate, not send"
            );
            stream
                .write_all(
                    Message::Reply {
                        id,
                        ok: serde_json::json!(route.key),
                    }
                    .line()
                    .as_bytes(),
                )
                .unwrap();
        }
    });
    let start = std::time::Instant::now();
    worker.role_call_for(
        1,
        20,
        route.clone(),
        Message::Send {
            id: 0,
            key: route.key.clone(),
            text: "hello".into(),
        },
        |_| Ok(PathBuf::from(&route.runner)),
        Duration::from_secs(1),
    );
    assert!(
        matches!(read(&mut replies).unwrap(), Some(Message::Reply { id: 20, ok }) if ok == "sent")
    );
    assert!(
        start.elapsed() > Duration::from_secs(1),
        "supervisor acknowledgement must outlast control RPC deadline"
    );
    assert!(fs::read_to_string(observed).unwrap().contains("hello"));
    let mut missing = route.clone();
    missing.key = "t-0-activation-1000-2".into();
    worker.role_call_at(
        1,
        21,
        missing.clone(),
        Message::Send {
            id: 0,
            key: missing.key,
            text: "hello".into(),
        },
        |_| Ok(PathBuf::from(&route.runner)),
    );
    assert!(
        matches!(read(&mut replies).unwrap(), Some(Message::Reply { id: 21, ok }) if ok == "ended")
    );
    jobs.stop(&route.key).unwrap();
    fake.join().unwrap();
}

#[test]
fn worker_uses_the_role_socket_and_refuses_wrong_host_uid_and_key() {
    let dir = crate::worker::tests::temp_dir("role-lifecycle-bridge");
    fs::write(dir.join("worker.token"), "synthetic-worker-token").unwrap();
    let config = WorkerConfig::parse(
        r#"
        yardd = "127.0.0.1:1"
        host = "remote"
        token_file = "worker.token"
        yard = "unused-yard"
        state = "worker-jobs"
        check_tmp = "tmp"
        clones = "worker/clones"
        worktrees = "worker/worktrees"
        bare = "worker/bare"
        path = "/usr/bin:/bin"
    "#,
        &dir,
    )
    .unwrap();
    let worker = Worker::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let yardd = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    yardd
        .set_read_timeout(Some(crate::testing::wait::bound()))
        .unwrap();
    let (writer, _) = listener.accept().unwrap();
    *worker.lock_writer() = Some((1, writer));
    worker.live.store(1, std::sync::atomic::Ordering::SeqCst);
    let socket = dir.join("role.sock");
    let runner = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    let route = RelayRoute {
        role: "alpha".into(),
        activation: 1,
        key: "t-0-activation-1000-1".into(),
        host: "remote".into(),
        generation: 1,
        uid,
        account: "yard-role-alpha".into(),
        runner: socket.to_string_lossy().into_owned(),
        mapping_revision: "mapping-1".into(),
    };
    let key = route.key.clone();
    let (started, in_flight) = std::sync::mpsc::channel();
    let fake = std::thread::spawn(move || {
        let (mut stream, _) = runner.accept().unwrap();
        let call = read(&mut BufReader::new(stream.try_clone().unwrap()))
            .unwrap()
            .unwrap();
        assert!(
            matches!(call, Message::RoleCall { id: 7, call, .. } if matches!(*call, Message::Find { key: ref got, .. } if got == &key))
        );
        stream
            .write_all(
                Message::Ended {
                    key: "unrelated".into(),
                    ended: protocol::Ended::lost_check(),
                }
                .line()
                .as_bytes(),
            )
            .unwrap();
        stream
            .write_all(
                Message::Reply {
                    id: 7,
                    ok: serde_json::Value::Null,
                }
                .line()
                .as_bytes(),
            )
            .unwrap();
        // Both a wrong peer uid and a changed saved generation close unread.
        for _ in 0..2 {
            let (mut stream, _) = runner.accept().unwrap();
            // macOS can report EINVAL if the peer closed before timeout setup.
            if let Err(error) = stream.set_read_timeout(Some(crate::testing::wait::bound())) {
                assert_eq!(error.raw_os_error(), Some(libc::EINVAL));
            }
            assert_eq!(std::io::Read::read(&mut stream, &mut [0]).unwrap(), 0);
        }
        let (mut stream, _) = runner.accept().unwrap();
        stream
            .set_read_timeout(Some(crate::testing::wait::bound()))
            .unwrap();
        assert!(matches!(
            read(&mut BufReader::new(stream.try_clone().unwrap())).unwrap(),
            Some(Message::RoleCall { id: 11, .. })
        ));
        started.send(()).unwrap();
        // Dropping the yardd link must close a lifecycle call still in flight.
        assert_eq!(std::io::Read::read(&mut stream, &mut [0]).unwrap(), 0);
    });
    let find = || Message::Find {
        id: 0,
        key: route.key.clone(),
    };
    worker.role_call_at(1, 7, route.clone(), find(), |_| Ok(socket.clone()));
    let mut reader = BufReader::new(yardd);
    assert!(
        matches!(read(&mut reader).unwrap(), Some(Message::Reply { id: 7, ok }) if ok.is_null())
    );
    let mut wrong = route.clone();
    wrong.uid += 1;
    worker.role_call_at(1, 8, wrong, find(), |_| Ok(socket.clone()));
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Error { id: 8, .. })
    ));
    let mut wrong = route.clone();
    wrong.generation = 2;
    worker.role_call_at(1, 12, wrong, find(), |_| Ok(socket.clone()));
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Error { id: 12, .. })
    ));
    let mut wrong = route.clone();
    wrong.host = "other-host".into();
    worker.role_call_at(1, 9, wrong, find(), |_| {
        panic!("must refuse before mapping")
    });
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Error { id: 9, .. })
    ));
    worker.role_call_at(1, 10, route.clone(), Message::Jobs { id: 0 }, |_| {
        panic!("must refuse unscoped call")
    });
    assert!(matches!(
        read(&mut reader).unwrap(),
        Some(Message::Error { id: 10, .. })
    ));
    std::thread::scope(|scope| {
        let watching = &worker;
        scope.spawn(move || {
            in_flight
                .recv_timeout(crate::testing::wait::bound())
                .unwrap();
            watching.live.store(2, std::sync::atomic::Ordering::SeqCst);
        });
        worker.role_call_at(1, 11, route.clone(), find(), |_| Ok(socket.clone()));
    });
    fake.join().unwrap();
}
