//! Fake-link proof that lifecycle traffic cannot reach the lane runner.
use super::*;
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixListener;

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
            stream
                .set_read_timeout(Some(crate::testing::wait::bound()))
                .unwrap();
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
