//! An activation's row records the cache setting it started with (roles.md
//! section 1, `prompt_cache`), so two days can be compared with `yard query`.

use super::*;
use crate::store::testing::store;

/// A role's activation started with `setting` recorded, as `start()` gives it.
fn started(store: &Store, setting: Option<&str>) -> Activation {
    let row = store
        .start_activation("flywheel", Subject::parse("improve").unwrap(), "owner")
        .unwrap();
    let started = Started {
        key: row.job_key(),
        prompt_cache: setting.map(str::to_string),
        ..Started::default()
    };
    store.mark_running(row.id, &started).unwrap()
}

/// A store with `flywheel` activating, as the engine's own tests have it.
fn activating() -> Store {
    let (store, _) = store();
    let mut routing = store.routing.clone();
    routing.activating.insert(
        "flywheel".to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_minutes: 30,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.with_routing(routing)
}

#[test]
fn a_started_activation_records_the_cache_setting_it_ran_with() {
    let store = activating();
    let five = started(&store, Some("5m"));
    assert_eq!(five.prompt_cache.as_deref(), Some("5m"));
    assert_eq!(
        store.activation(five.id).unwrap().prompt_cache.as_deref(),
        Some("5m")
    );
    // One activation per subject at a time: a second store for the other case.
    let store = activating();
    let none = started(&store, None);
    assert_eq!(none.prompt_cache, None);
    assert_eq!(store.activation(none.id).unwrap().prompt_cache, None);
}
