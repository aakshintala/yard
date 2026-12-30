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
