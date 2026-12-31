//! Status machine members are words for people, not JSON blobs.
use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::{RoleMapping, Started, Subject};
use crate::types::Timestamp;

#[test]
fn status_names_role_activation_and_helper_state_without_json() {
    let dir = crate::testing::TempDir::new("status", "machine-words");
    let config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1000)));
    let mut store = Store::open_configured(&config, clock.clone()).unwrap();
    let mut routing = crate::store::ParkRouting {
        role_host: config.service.host.clone(),
        roles: vec!["flywheel".into()],
        set_up: vec!["flywheel".into()],
        starting: vec!["flywheel".into()],
        role_hosts: [("flywheel".into(), config.service.host.clone())].into(),
        ..Default::default()
    };
    routing.activating.insert(
        "flywheel".into(),
        crate::store::Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.set_routing(routing).unwrap();
    let shared = Shared::new(1);
    let (_, empty) = status(&config, &clock, &shared).unwrap();
    assert!(!empty.contains("roles and helpers"), "{empty}");
    assert!(!empty.contains("; role flywheel A-"), "{empty}");
    assert!(!empty.contains("; helper job "), "{empty}");
    assert!(!empty.contains('{'), "{empty}");
    let row = store
        .start_activation("flywheel", Subject::parse("improve").unwrap(), "owner")
        .unwrap();
    store
        .bind_role_route(
            &row,
            &RoleMapping {
                account: None,
                runner: None,
                remote: None,
                granted: true,
            },
            &config.service.host,
        )
        .unwrap();
    store
        .mark_running(
            row.id,
            &Started {
                key: row.job_key(),
                ..Default::default()
            },
        )
        .unwrap();
    let store = store.with_activation(row.id, "flywheel");
    let helper = store.new_helper("model-a").unwrap();
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert!(!text.contains('{'), "{text}");
    assert!(
        text.contains(&format!("; role flywheel A-{}: running", row.id)),
        "{text}"
    );
    assert!(
        text.contains(&format!("; helper job {}: starting", helper.id.0)),
        "{text}"
    );
    let host = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|host| host["name"] == config.service.host)
        .unwrap();
    assert_eq!(host["role_members"]["roles"][0]["activation"], row.id);
    assert_eq!(host["role_members"]["helpers"][0]["job"], helper.id.0);
}
