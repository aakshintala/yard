//! `GET /api/system`'s `hosts[].serves_none` (D-820-1): what the host's open
//! `host:<name>:serves_none` condition names, and null once it closes.

use super::*;
use crate::store::serves_none_condition;

fn hosts(world: &World) -> Vec<Value> {
    let value: Value = serde_json::from_str(body(&owner_get(world, "/api/system"))).unwrap();
    value["hosts"].as_array().unwrap().clone()
}

#[test]
fn api_system_carries_the_open_serves_none_condition_of_its_host() {
    let world = world("system-serves-none", Duration::from_secs(5));
    let name = world.config.service.host.clone();
    assert!(hosts(&world).iter().all(|h| h["serves_none"].is_null()));

    let detail = "Serves none of example/widgets (no clone)";
    world.store.serves_none_open(&name, detail).unwrap();
    let open = hosts(&world);
    let mine = open.iter().find(|h| h["name"] == name.as_str()).unwrap();
    assert_eq!(mine["serves_none"], detail);
    assert!(
        open.iter()
            .filter(|h| h["name"] != name.as_str())
            .all(|h| h["serves_none"].is_null())
    );

    world
        .store
        .condition_close(&serves_none_condition(&name))
        .unwrap();
    let closed = hosts(&world);
    let mine = closed.iter().find(|h| h["name"] == name.as_str()).unwrap();
    assert!(mine["serves_none"].is_null());
}
