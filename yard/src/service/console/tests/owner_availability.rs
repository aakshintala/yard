//! Owner availability through the console's session gate.

use super::passkey::enrolled_in;
use super::*;

#[test]
fn only_an_owner_session_can_change_availability() {
    let (world, owner) = enrolled_in(world_at(
        "availability",
        Duration::from_secs(5),
        None,
        Some(false),
        "",
    ));
    let call = |method: &str, credential: &str, body: &str| {
        let request = format!(
            "{method} /api/owner-availability HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:{port}\r\nCookie: yard_session={credential}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\n\r\n{body}",
            addr = world.addr,
            port = world.addr.port(),
            len = body.len()
        );
        send(world.addr, request.as_bytes())
    };
    let first = call("GET", &owner.session, "");
    assert_eq!(status(&first), "200");
    assert_eq!(
        serde_json::from_str::<Value>(body(&first)).unwrap(),
        json!({"available":true,"changed_at":null})
    );
    let refused = call("POST", "not-a-session", r#"{"available":false}"#);
    assert_ne!(status(&refused), "200");
    let role_token = "yard_role_availabilitytest";
    let activation = crate::store::testing::running_activation(&world.store, "flywheel");
    world
        .store
        .issue_activation_token(
            activation,
            "flywheel",
            &crate::service::actor::hash(role_token),
            crate::types::Timestamp(i64::MAX),
        )
        .unwrap();
    let payload = r#"{"available":false}"#;
    let request = format!(
        "POST /api/owner-availability HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:{port}\r\nAuthorization: Bearer {role_token}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\n\r\n{payload}",
        addr = world.addr,
        port = world.addr.port(),
        len = payload.len()
    );
    assert_ne!(status(&send(world.addr, request.as_bytes())), "200");
    assert!(world.store.owner_availability().unwrap().available);
    let saved = call("POST", &owner.session, r#"{"available":false}"#);
    assert_eq!(status(&saved), "200", "{saved}");
    let saved: Value = serde_json::from_str(body(&saved)).unwrap();
    assert_eq!(saved["available"], false);
    assert!(saved["changed_at"].is_number());
    let again = call("GET", &owner.session, "");
    let read: Value = serde_json::from_str(body(&again)).unwrap();
    assert_eq!(read["available"], saved["available"]);
    assert_eq!(read["changed_at"], saved["changed_at"]);
}
