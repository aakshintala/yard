//! Lost launch replies must not start a second paid session. Recovery also
//! keeps usage and logs on the original route after configuration changes.
use super::*;
use crate::ports::job_runner::remote::{Connection, Workers};
use crate::ports::job_runner::role::RemoteRole;
use crate::worker::protocol::{Ended, RelayRoute};

fn link(workers: &Workers) -> (Arc<Connection>, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    remote.set_read_timeout(Some(wait::bound())).unwrap();
    let (writer, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("remote", writer));
    workers.insert(connection.clone());
    (connection, remote)
}

#[test]
fn disconnect_after_launch_recovers_one_job_and_its_usage_and_log() {
    let hosts = Hosts::new("role-reconnect");
    let workers = Arc::new(Workers::default());
    let (connection, remote) = link(&workers);
    let route = RelayRoute {
        role: "surveyor".into(),
        activation: 1,
        key: SESSION.into(),
        host: "remote".into(),
        generation: 1,
        uid: own_uid(),
        account: "yard-role-surveyor".into(),
        runner: "configured-role.sock".into(),
        mapping_revision: "mapping-1".into(),
    };
    let mut jobs = hosts.router();
    jobs.workers = Some(workers.clone());
    jobs.remote.insert(
        SESSION.into(),
        RemoteRole {
            route: route.clone(),
            policy_digest: "a".repeat(64),
        },
    );
    let responses = connection.clone();
    let expected = route.clone();
    let launched = std::thread::spawn(move || {
        let mut reader = BufReader::new(remote);
        let Message::RoleCall { id, route, call } = read(&mut reader).unwrap().unwrap() else {
            panic!("expected role inventory")
        };
        assert_eq!(*route, expected);
        assert!(matches!(*call, Message::RoleInventory { .. }));
        responses.receive(Message::Reply {
            id,
            ok: serde_json::Value::Null,
        });
        let Message::RoleCall { route, call, .. } = read(&mut reader).unwrap().unwrap() else {
            panic!("expected launch")
        };
        assert_eq!(*route, expected);
        assert!(matches!(*call, Message::RoleLaunch { .. }));
        // The runner accepted exactly one launch, but its reply was lost.
        responses.close();
    });
    let session = spec(JobKind::Activation, hosts.charter());
    assert!(jobs.start(SESSION, &session).is_err());
    launched.join().unwrap();
    for result in [jobs.find(SESSION).map(drop), jobs.stop(SESSION)] {
        assert!(matches!(result, Err(PortError::HostDown { .. })));
    }

    // A restarted service has no configured remote default. Its durable mark
    // is nevertheless sufficient to recover the original key on reconnect.
    let mut recovered = hosts.router();
    recovered.workers = Some(workers.clone());
    let (connection, remote) = link(&workers);
    let responses = connection.clone();
    let replay = std::thread::spawn(move || {
        let mut reader = BufReader::new(remote);
        let ended = Ended {
            state: JobState::Succeeded,
            exit: "0".into(),
            log: "text".into(),
            tokens: Some(12),
            usage: Default::default(),
            output: crate::ports::job_runner::JobOutput::None,
            cut: false,
            files: vec![crate::worker::protocol::JobFile {
                name: "text".into(),
                bytes: 9,
            }],
            manifest: None,
        };
        for _ in 0..5 {
            let Message::RoleCall {
                id,
                route: got,
                call,
            } = read(&mut reader).unwrap().unwrap()
            else {
                panic!("recovery must not use lane inventory")
            };
            assert_eq!(*got, route);
            let ok = match *call {
                Message::RoleInventory { .. } => {
                    serde_json::json!({"key": SESSION, "state": "ended"})
                }
                Message::Tokens { .. } => serde_json::json!(12),
                Message::Result { .. } => serde_json::to_value(&ended).unwrap(),
                Message::Fetch { file, offset, .. } => {
                    assert_eq!(file.as_deref(), Some("text"));
                    assert_eq!(offset, 0);
                    serde_json::json!({"data": "cmVjb3ZlcmVk", "eof": true})
                }
                other => panic!("recovery must not relaunch: {other:?}"),
            };
            responses.receive(Message::Reply { id, ok });
        }
    });
    let handle = recovered.start(SESSION, &session).unwrap();
    assert_eq!(handle.0, SESSION);
    assert_eq!(recovered.reported_tokens(&handle).unwrap(), Some(12));
    assert_eq!(
        recovered.wait_for(&handle, Duration::ZERO).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = recovered.result(&handle).unwrap();
    assert_eq!(result.tokens, Some(12));
    assert_eq!(fs::read_to_string(result.log).unwrap(), "recovered");
    replay.join().unwrap();
    connection.close();
}
