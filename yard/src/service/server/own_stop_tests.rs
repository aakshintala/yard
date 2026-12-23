//! A role's own `yard job stop` or `yard lane stop` starts no run of it
//! (`docs/design/parks.md`, section 2).

use std::time::Duration;

use super::*;
use crate::conductor::ParkReason;
use crate::dispatcher::park_here;
use crate::ports::job_runner::JobKind;

/// Whether the park one stop of a ticket makes starts a run of `surveyor`,
/// which takes a stopped park. `by` stops it with `yard <what> stop`.
fn starts_a_run(what: &str, by: &str) -> bool {
    let mut world = deploy_tests::world(&format!("own-stop-{what}-{by}"));
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let mut config = (*world.server.config.get()).clone();
    let role: crate::config::Role = toml::from_str(
        "parks = [\"stopped\"]\ncharter = \"charter.md\"\n\
         model = { model = \"model-a\", family = \"family-a\" }\n",
    )
    .unwrap();
    config
        .roles
        .get_or_insert_default()
        .insert("surveyor".to_string(), role);
    world.server.config = config.into();

    let store = &world.store;
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    let run = store.start_run(ticket, "test-host").unwrap();
    store.new_job(run, ticket, JobKind::Build).unwrap();
    store
        .claim(ticket, "lane", Duration::from_secs(60))
        .unwrap();
    let id = ticket.to_string();
    // On the socket the owner stops as admin; the console's press is the
    // store test's `owner` case.
    let caller = match by {
        "admin" => actor::Actor::Admin,
        role => actor::Actor::Identity(format!("role:{role}")),
    };
    world
        .send_as(caller, &[what, "stop", &id, "--why", "enough"])
        .unwrap();
    let routed =
        Store::open_configured(&world.server.config.get(), world.server.clock.clone()).unwrap();
    // `yard job stop` leaves the park to the ticket's pass.
    if what == "job" {
        park_here(&routed, ticket, ParkReason::Stopped, "stopped".to_string()).unwrap();
    }
    let parked = routed.events(ticket).unwrap().pop().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["for"], "surveyor");
    assert_eq!(parked.payload["stopped_by"], by);
    let runs = routed.activations(Some("surveyor"), None).unwrap();
    runs.iter().any(|run| run.ticket == Some(ticket))
}

#[test]
fn a_takers_own_stop_starts_no_run_by_either_command() {
    for what in ["job", "lane"] {
        assert!(!starts_a_run(what, "surveyor"), "{what} stop");
    }
}

#[test]
fn another_roles_stop_and_the_owners_start_the_taker_by_either_command() {
    for what in ["job", "lane"] {
        for by in ["flywheel", "admin"] {
            assert!(starts_a_run(what, by), "{what} stop by {by}");
        }
    }
}
