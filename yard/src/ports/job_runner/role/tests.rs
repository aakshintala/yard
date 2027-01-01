//! A role runner's answer must survive its connection closing, without
//! letting a silent runner stop log collection indefinitely.
use super::*;

fn account() -> RoleAccount {
    RoleAccount {
        account: "role".into(),
        socket: "runner.sock".into(),
    }
}

#[test]
fn remote_mark_waits_for_disconnected_worker() {
    let dir = crate::testing::TempDir::new("role", "remote-log-disconnected");
    let key = "t-0-activation-1000-1";
    let mark = Mark {
        to: account(),
        policy: None,
        remote: Some(RemoteRole {
            route: RelayRoute {
                role: "surveyor".into(),
                activation: 1,
                key: key.into(),
                host: "remote".into(),
                generation: 1,
                uid: 1000,
                account: "role".into(),
                runner: "runner.sock".into(),
                mapping_revision: "mapping-1".into(),
            },
            policy_digest: "a".repeat(64),
        }),
    };
    fs::write(dir.join(MARK), serde_json::to_vec(&mark).unwrap()).unwrap();
    let (unreachable, error) = RoleAccount::marked_events(&dir, key, 0, None).unwrap_err();
    assert!(
        unreachable,
        "a disconnected worker should wait, not report: {error}"
    );
}

#[test]
fn answer_sent_before_peer_closes_is_read() {
    let (client, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"{\"type\":\"reply\",\"id\":1,\"ok\":\"saved log\"}\n")
        .unwrap();
    drop(peer);

    let answer = account()
        .read_answer(client, Instant::now() + Duration::from_secs(5), 1)
        .unwrap();
    assert_eq!(
        answer,
        Message::Reply {
            id: 1,
            ok: serde_json::json!("saved log"),
        }
    );
}

#[test]
fn silent_or_unanswered_runner_is_reported() {
    let (client, _peer) = UnixStream::pair().unwrap();
    let (_, error) = account()
        .read_answer(client, Instant::now() + Duration::from_millis(50), 1)
        .unwrap_err();
    assert!(error.to_string().contains("no answer within"));

    let (client, peer) = UnixStream::pair().unwrap();
    drop(peer);
    let (_, error) = account()
        .read_answer(client, Instant::now() + Duration::from_secs(5), 1)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("closed the connection unanswered")
    );
}
