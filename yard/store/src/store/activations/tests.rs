//! An activation records its cache setting and selected skills, so its
//! accounting and version-pinned reads can use what it started with.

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
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.with_routing(routing)
}

#[test]
fn a_changed_start_hold_begins_a_new_observation_interval() {
    let (store, clock) = store();
    let mut routing = store.routing.clone();
    routing.activating.insert(
        "flywheel".into(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let row = store
        .start_activation("flywheel", Subject::parse("improve").unwrap(), "owner")
        .unwrap();
    assert_eq!(store.activation_held_since(row.id).unwrap(), None);
    store
        .hold_activation_cause(row.id, Some(("unreachable", "first diagnostic")))
        .unwrap();
    let first = store.activation_held_since(row.id).unwrap().unwrap();
    clock.advance(std::time::Duration::from_secs(301));
    store
        .hold_activation_cause(row.id, Some(("unreachable", "different diagnostic")))
        .unwrap();
    assert_eq!(
        store.activation(row.id).unwrap().held.as_deref(),
        Some("different diagnostic")
    );
    assert_eq!(store.activation_held_since(row.id).unwrap(), Some(first));
    assert_eq!(
        store.activation_hold(row.id).unwrap(),
        Some(("unreachable".into(), first))
    );
    store
        .hold_activation_cause(row.id, Some(("missing", "tool missing")))
        .unwrap();
    assert_eq!(
        store.activation_held_since(row.id).unwrap(),
        Some(first + 301_000)
    );
    store.hold_activation(row.id, None).unwrap();
    assert_eq!(store.activation_held_since(row.id).unwrap(), None);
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

#[test]
fn an_activation_keeps_its_selected_pack_version() {
    use crate::values::skills::{Pin, PinnedSkill, Skill};

    let store = activating();
    let run = started(&store, None);
    assert_eq!(store.activation_skills(run.id).unwrap(), None);
    let pin = Pin {
        node: "flywheel".into(),
        repo: "example/skills".into(),
        version: "first-version".into(),
        pack: None,
        skills: vec![PinnedSkill {
            always: true,
            skill: Skill {
                name: "method".into(),
                description: "A method".into(),
                size: 5,
                files: vec![],
            },
        }],
    };
    store.set_activation_skills(run.id, &pin).unwrap();
    assert_eq!(store.activation_skills(run.id).unwrap(), Some(pin));
    assert_eq!(store.activation_skills(run.id + 1000).unwrap(), None);
}

#[test]
fn role_pin_keeps_unselected_skills_available_at_the_same_version() {
    use crate::values::pipeline::SkillUse;
    use crate::values::skills::{Index, Pin, Skill};

    let skill = |name: &str| Skill {
        name: name.into(),
        description: "method".into(),
        size: 0,
        files: vec![],
    };
    let index = Index {
        version: "first".into(),
        skills: vec![skill("chosen"), skill("other")],
        problems: vec![],
    };
    let named = [
        ("chosen".to_string(), SkillUse::Always),
        ("missing".to_string(), SkillUse::Useful),
    ]
    .into();
    let (pin, missing) = Pin::for_role("example/skills", "flywheel", &named, Some(&index));
    assert_eq!(missing, ["missing"]);
    assert_eq!(pin.skills.len(), 1);
    assert!(pin.skills[0].always);
    assert_eq!(pin.index(), index);
    let store = activating();
    let run = started(&store, None);
    store.set_activation_skills(run.id, &pin).unwrap();
    assert_eq!(
        store.activation_skills(run.id).unwrap().unwrap().index(),
        index
    );
}
