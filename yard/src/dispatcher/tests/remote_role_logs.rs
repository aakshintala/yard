//! A remote role log must survive a worker disconnect without losing its tail.
use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::worker::protocol::{Message, RelayRoute};
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};

#[test]
fn remote_log_resumes_after_worker_disconnect() {
    let (config, _dir) = config("remote-role-log");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    let route = RelayRoute {
        role: "surveyor".into(),
        activation: 1,
        key: key.into(),
        host: "remote".into(),
        generation: 1,
        uid: 1000,
        account: "role".into(),
        runner: "runner.sock".into(),
        mapping_revision: "mapping-1".into(),
    };
    std::fs::write(
        local.join("runner"),
        serde_json::json!({
            "account": "role", "socket": "runner.sock",
            "remote": {"route": route, "policy_digest": "a".repeat(64)}
        })
        .to_string(),
    )
    .unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared.clone()).unwrap();

    let connect = || {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (writer, _) = listener.accept().unwrap();
        let connection = Arc::new(Connection::new("remote", writer));
        assert!(shared.workers.insert(connection.clone()));
        (connection, peer)
    };
    let (connection, peer) = connect();
    let respond = connection.clone();
    let expected_route = route.clone();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(peer);
        for expected in ["result", "events"] {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let Message::RoleCall { id, route, call } = serde_json::from_str(&line).unwrap() else {
                panic!("expected role call")
            };
            assert_eq!(*route, expected_route);
            let ok = match *call {
                Message::Result { .. } if expected == "result" => serde_json::Value::Null,
                Message::Events { from: 0, .. } if expected == "events" => {
                    serde_json::json!({"lines":[{"kind":"said","at":1000,"text":"first"}],"eof":true})
                }
                other => panic!("unexpected call {other:?}"),
            };
            respond.receive(Message::Reply { id, ok });
        }
    });
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    server.join().unwrap();
    assert_eq!(store.session_run(key).unwrap().unwrap().events, 1);
    assert!(!store.session_log_whole(key).unwrap());
    assert!(shared.workers.remove(&connection));
    connection.close();
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    assert!(!store.session_log_whole(key).unwrap());
    assert_eq!(store.session_run(key).unwrap().unwrap().events, 1);

    let (connection, peer) = connect();
    let respond = connection.clone();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(peer);
        for expected in ["result", "events"] {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let Message::RoleCall {
                id,
                route: got,
                call,
            } = serde_json::from_str(&line).unwrap()
            else {
                panic!("expected role call")
            };
            assert_eq!(*got, route);
            let ok = match *call {
                Message::Result { .. } if expected == "result" => {
                    serde_json::to_value(crate::worker::protocol::Ended::lost_check()).unwrap()
                }
                Message::Events { from: 1, .. } if expected == "events" => {
                    serde_json::json!({"lines":[{"kind":"said","at":1001,"text":"last"}],"eof":true})
                }
                other => panic!("unexpected call {other:?}"),
            };
            respond.receive(Message::Reply { id, ok });
        }
    });
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    server.join().unwrap();
    assert!(store.session_log_whole(key).unwrap());
    let run = store.session_run(key).unwrap().unwrap();
    let texts: Vec<_> = store
        .session_events(run.id)
        .unwrap()
        .into_iter()
        .map(|event| event.text)
        .collect();
    assert_eq!(texts, ["first", "last"]);
    connection.close();
}
