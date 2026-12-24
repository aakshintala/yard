//! A deploy whose token has GitHub's shape of today, each host's `fetch` done
//! by the real `deploy/yard-update.py`.

use super::*;

/// The shape of `TODAYS_TOKEN` in `deploy/test_yard_update.py`.
fn todays_token() -> String {
    let parts = ["a".repeat(36), "b".repeat(254), "c-d_".repeat(10) + "eee"];
    format!("ghs_1234567_{}", parts.join("."))
}

#[test]
fn a_token_in_todays_shape_reaches_every_hosts_real_fetch() {
    let mut world = world("deploy-token", None);
    let token = todays_token();
    let shared = &world.yardd.shared;
    let own = shared.helpers.own();
    shared.helpers.set(own, &OLD[..12], &token);
    world.yardd.own.host.lock().unwrap().real_fetch = true;
    let lanes = world.lanes();
    for lane in &lanes {
        lane.fake.host.lock().unwrap().real_fetch = true;
    }
    world.begin(&[]);
    world.drive_to_end();

    assert_eq!(
        world.outcome().as_deref(),
        Some("done"),
        "{:?}",
        world.yardd.told()
    );
    let bearer = vec![format!("Bearer {token}")];
    for host in [
        &world.yardd.own.host,
        &lanes[0].fake.host,
        &lanes[1].fake.host,
    ] {
        assert_eq!(host.lock().unwrap().sent, bearer);
    }
}
