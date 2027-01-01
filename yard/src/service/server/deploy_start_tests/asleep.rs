//! Rented hosts in a deploy: those that sleep are left out without anyone
//! naming them, and none is woken (machines.md section 3, "When it wakes").

use super::*;
use crate::store::machine_asks::{ASLEEP, UP};
use crate::store::machines::RentedMachine;

/// [`World`] with its worker host connected and one rented host for each of
/// `machines`, a name and what is wanted of its machine.
fn renting(name: &str, machines: &[(&str, &str)]) -> World {
    let mut world = world(name);
    let mut config = (*world.server.config.get()).clone();
    for (host, wanted) in machines {
        let mut rented = config.hosts["lane-b"].clone();
        rented.rented = Some(crate::config::rentals::RentedHost {
            rental: "boat".into(),
            size: "default".into(),
            idle_minutes: 20,
            monthly_limit_usd: crate::config::Fraction(100.0),
            toolchain: None,
        });
        config.hosts.insert(host.to_string(), rented);
        world.store.set_caps(host, CAPS).unwrap();
        world.store.set_job_cap(host, 3).unwrap();
        let machine = RentedMachine {
            id: 0,
            host: host.to_string(),
            service: "boat".into(),
            service_id: Some(format!("m-{host}")),
            label: format!("yard-{host}"),
            wanted: wanted.to_string(),
            why: "idle".into(),
            setup_step: None,
            leaving_step: None,
            question: "none".into(),
            size: "default".into(),
            hourly_price: 0.036,
            storage_price: 0.0,
            plan: "$20 a month".into(),
            monthly_limit: 40.0,
            gone: false,
        };
        world.store.create_rented_machine(&machine).unwrap();
    }
    world.server.config = config.into();
    world
}

fn wanted(world: &World, host: &str) -> String {
    let machine = world.store.live_rented_machine(host).unwrap();
    machine.unwrap().wanted
}

/// A sleeping machine that is waited for holds the deploy up for good, and
/// one that is woken costs money for nothing.
#[test]
fn a_deploy_leaves_out_hosts_asleep_or_falling_asleep_and_waits_for_one_waking() {
    let hosts = [("dozing", ASLEEP), ("sleeper", ASLEEP), ("waker", UP)];
    let mut world = renting("asleep", &hosts);
    // Its worker still answers while its machine is on the way down.
    world.connect("dozing");
    let started = world.deploy(&["start"]).unwrap();
    let left = ["dozing".to_string(), "sleeper".to_string()];
    let deploy = world.store.deploy().unwrap().unwrap();
    assert_eq!(
        (&deploy.asleep[..], &deploy.without[..]),
        (&left[..], &left[..])
    );
    assert_eq!(started.value["asleep"], serde_json::json!(left));
    let status = world.deploy(&["status"]).unwrap();
    let asleep = "left out asleep: dozing, sleeper";
    assert!(status.text.contains(asleep), "{}", status.text);
    let waits = status.value["waits_on"].to_string();
    assert!(
        waits.contains("waker") && waits.contains("lane-b"),
        "{waits}"
    );
    assert!(
        !waits.contains("dozing") && !waits.contains("sleeper"),
        "{waits}"
    );

    // One put to sleep while the deploy runs is no longer waited for.
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let run = world.store.start_run(ticket, "lane-b").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.store.set_job_handle(job.id, "1").unwrap();
    let caps = [("lane-b".to_string(), CAPS), ("waker".to_string(), CAPS)];
    assert!(world.store.begin_drain(deploy.id, &caps).unwrap());
    let mut machine = world.store.live_rented_machine("waker").unwrap().unwrap();
    machine.wanted = ASLEEP.into();
    world.store.update_rented_machine(&machine).unwrap();
    let shared = world.server.shared.clone();
    let path = world.dir.path().join("config.toml");
    let config = crate::config::Live::from((*world.server.config.get()).clone());
    crate::service::deploy::Engine::new(config, path, world.clock.clone(), shared)
        .turn(&world.store)
        .unwrap();
    let (deploy, _) = world.store.newest_deploy().unwrap().unwrap();
    assert_eq!(deploy.asleep, ["dozing", "sleeper", "waker"]);
    for (host, _) in hosts {
        assert_eq!(wanted(&world, host), ASLEEP, "{host} was woken");
    }
}

#[test]
fn status_identifies_a_left_out_sleeping_host() {
    let world = renting("sleeping-status", &[("sleeper", ASLEEP)]);
    world.deploy(&["start"]).unwrap();
    let status = world.deploy(&["status"]).unwrap();
    assert!(
        status
            .text
            .contains("sleeper: asleep, updated when it wakes"),
        "{}",
        status.text
    );
}

#[test]
fn status_says_not_connected_for_a_left_out_host_that_woke_and_lost_its_worker() {
    let world = renting("status-woke", &[("sleeper", ASLEEP)]);
    world.deploy(&["start"]).unwrap();
    let mut machine = world.store.live_rented_machine("sleeper").unwrap().unwrap();
    machine.wanted = UP.into();
    world.store.update_rented_machine(&machine).unwrap();
    let status = world.deploy(&["status"]).unwrap();
    assert!(
        status.text.contains("sleeper: build not connected"),
        "{}",
        status.text
    );
    assert!(
        !status.text.contains("asleep, updated when it wakes"),
        "{}",
        status.text
    );
}

/// A host with a display name is shown by it in the start message and in
/// status, and its JSON keeps the key.
#[test]
fn a_sleeping_host_with_a_display_name_is_shown_by_it() {
    let key = "named-sleeper";
    let world = renting("named-sleeping", &[(key, ASLEEP)]);
    crate::values::host_names::publish([(key.to_string(), Some("Rented 1".to_string()))]);
    let started = world.deploy(&["start"]).unwrap();
    assert!(
        started.text.contains("Asleep, so left out: Rented 1."),
        "{}",
        started.text
    );
    assert_eq!(started.value["asleep"], serde_json::json!([key]));
    let status = world.deploy(&["status"]).unwrap();
    assert!(
        status.text.contains("left out asleep: Rented 1"),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains("Rented 1: asleep, updated when it wakes"),
        "{}",
        status.text
    );
    assert_eq!(status.value["hosts"][key], "asleep, updated when it wakes");
    crate::values::host_names::publish([(key.to_string(), None)]);
}

#[test]
fn status_still_says_not_connected_for_a_disconnected_host_not_asleep() {
    let world = renting(
        "status-disconnected",
        &[("sleeper", ASLEEP), ("broken", UP)],
    );
    world.deploy(&["start", "--without", "broken"]).unwrap();
    let status = world.deploy(&["status"]).unwrap();
    assert!(
        status.text.contains("broken: build not connected"),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains("sleeper: asleep, updated when it wakes"),
        "{}",
        status.text
    );
}

/// A machine that is down with nobody having asked is a fault, as any host
/// that is not connected is.
#[test]
fn a_rented_host_that_is_down_unasked_is_refused_until_left_out() {
    let world = renting("down-unasked", &[("broken", UP)]);
    let machine = world.store.live_rented_machine("broken").unwrap().unwrap();
    let mut watch = world.store.machine_watch(machine.id).unwrap();
    watch.down_since = Some(1);
    world.store.put_machine_watch(machine.id, &watch).unwrap();
    world.refuses(&["start"], &["broken", "not connected"]);
    world.deploy(&["start", "--without", "broken"]).unwrap();
    let deploy = world.store.deploy().unwrap().unwrap();
    assert_eq!(deploy.without, ["broken"]);
    assert!(deploy.asleep.is_empty());
}
