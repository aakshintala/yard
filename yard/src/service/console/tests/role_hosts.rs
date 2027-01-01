//! The owner places and moves a role through a socket (console-api.md, Write
//! endpoints): `POST /api/roles/{id}/host` and `/move`, both signed.

use super::passkey::{Authenticator, enrolled, request, sign};
use super::*;
use crate::store::PostKind;
use crate::values::authority::Actor;

fn signed(world: &World, phone: &Authenticator, path: &str, body: &Value) -> (String, Value) {
    let body = body.to_string();
    let assertion = sign(world.addr, phone, path, &body);
    let answer = request(
        world.addr,
        Some(&phone.session),
        "POST",
        path,
        &body,
        Some(&assertion),
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

#[test]
fn placement_is_signed_and_refuses_an_unknown_machine() {
    let (world, phone) = enrolled("w-role-host");
    let path = "/api/roles/flywheel/host";
    let here = json!({"host": world.config.service.host});
    let unsigned = request(
        world.addr,
        Some(&phone.session),
        "POST",
        path,
        &here.to_string(),
        None,
    );
    assert_eq!(status(&unsigned), "401", "{unsigned}");
    let (code, value) = signed(&world, &phone, path, &here);
    assert_eq!(code, "200", "{value}");
    let (code, value) = signed(&world, &phone, path, &json!({"host": "far"}));
    assert_eq!(code, "409", "{value}");
    assert!(value.to_string().contains("names no configured host"));
}

#[test]
fn a_move_asks_to_confirm_then_answers_stop_pending() {
    let (world, phone) = enrolled("w-role-move");
    let here = world.config.service.host.clone();
    let root = super::writes::root(&world, "owner", "owner", PostKind::Post, "hello");
    let subject = format!("topic:{root}");
    // Placed when this service ran under another name.
    let (mut routing, old) = (world.config.park_routing(), "old-box");
    routing.role_host = old.to_string();
    let was = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(routing);
    let parsed = crate::store::Subject::parse(&subject).unwrap();
    was.set_role_subject_host(&Actor::Owner, "flywheel", parsed, old)
        .unwrap();

    let path = "/api/roles/flywheel/move";
    let mut body = json!({"subject": subject, "host": here});
    let (code, value) = signed(&world, &phone, path, &body);
    assert_eq!((code.as_str(), &value["error"]), ("409", &json!("confirm")));
    assert!(world.store.pending_role_moves().unwrap().is_empty());
    body["confirm"] = json!(true);
    let (code, value) = signed(&world, &phone, path, &body);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["move"]["state"], "pending");
    assert!(value["text"].as_str().unwrap().contains("stop pending"));
}
