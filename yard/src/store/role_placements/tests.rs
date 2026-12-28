//! Placement tests prevent work moving on reload and a role widening its access.
use super::*;
use crate::store::{Activating, NewPost, PostKind, Started};
use std::path::Path;

fn setup() -> (Store, Config) {
    let config = Config::parse(
        &(crate::config::testing::only("yard.db", "flywheel") + "\n[roles.flywheel]\n"),
        Path::new(""),
    )
    .unwrap();
    let (mut store, _) = crate::store::testing::store();
    let mut routing = config.park_routing();
    routing.activating.insert(
        "flywheel".into(),
        Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.set_routing(routing).unwrap();
    (store, config)
}

fn thread(store: &Store) -> Subject {
    let root = store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Work here".into(),
        })
        .unwrap();
    Subject::of(SubjectKind::Topic, Some(root.id))
}

#[test]
fn reload_preserves_queued_and_returning_subjects_but_changes_new_work() {
    let (mut store, _) = setup();
    let subject = thread(&store);
    let queued = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    assert_eq!(
        store.activation_placement(queued.id).unwrap(),
        Placement {
            host: "lane-host".into(),
            generation: 1,
        }
    );
    let mut routing = store.routing.clone();
    routing.role_host = "another-local-host".into();
    routing
        .role_hosts
        .insert("flywheel".into(), "another-local-host".into());
    store.set_routing(routing).unwrap();
    assert_eq!(
        store.activation_placement(queued.id).unwrap().host,
        "lane-host"
    );
    store
        .mark_running(
            queued.id,
            &Started {
                key: queued.job_key(),
                ..Started::default()
            },
        )
        .unwrap();
    store.stop_activation(queued.id).unwrap();
    store
        .end_activation(
            queued.id,
            super::super::Exit::Stopped,
            &super::super::Ended::default(),
        )
        .unwrap();
    // Returning by the post alias still uses the thread's saved placement.
    let returning = store
        .start_activation(
            "flywheel",
            Subject::of(SubjectKind::Post, subject.id),
            "owner",
        )
        .unwrap();
    assert_eq!(
        store.activation_placement(returning.id).unwrap().host,
        "lane-host"
    );
    let next = store
        .start_activation("flywheel", thread(&store), "owner")
        .unwrap();
    assert_eq!(
        store.activation_placement(next.id).unwrap().host,
        "another-local-host"
    );
    let non_thread = store
        .start_activation("flywheel", Subject::parse("improve").unwrap(), "owner")
        .unwrap();
    assert_eq!(
        store.activation_placement(non_thread.id).unwrap().host,
        "another-local-host"
    );
}

#[test]
fn only_owner_and_admin_can_set_placement_and_remote_is_never_a_fallback() {
    let (store, _) = setup();
    let subject = thread(&store);
    for actor in [
        Actor::Identity("role:flywheel".into()),
        Actor::Identity("owner".into()),
        Actor::Uid(123),
    ] {
        assert!(
            store
                .set_role_host(&actor, "flywheel", "lane-host")
                .unwrap_err()
                .to_string()
                .contains("only the owner or admin")
        );
        assert!(
            store
                .set_role_subject_host(&actor, "flywheel", subject, "lane-host")
                .unwrap_err()
                .to_string()
                .contains("only the owner or admin")
        );
    }
    for actor in [Actor::Owner, Actor::Admin] {
        store
            .set_role_host(&actor, "flywheel", "lane-host")
            .unwrap();
        assert!(store.set_role_host(&actor, "flywheel", "remote").is_err());
        assert!(
            store
                .set_role_subject_host(&actor, "flywheel", subject, "remote")
                .is_err()
        );
    }
    store
        .set_role_subject_host(&Actor::Owner, "flywheel", subject, "lane-host")
        .unwrap();
    let queued = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    assert_eq!(store.activation_placement(queued.id).unwrap().generation, 1);
    assert!(
        store
            .set_role_subject_host(&Actor::Admin, "flywheel", subject, "lane-host")
            .is_err()
    );
}

#[test]
fn a_job_keeps_its_route_until_withdrawn_and_shared_account_stays_local() {
    let (store, mut config) = setup();
    let subject = thread(&store);
    let queued = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    store.bind_role_route(&queued, &config).unwrap();
    let saved = store.role_route(queued.id).unwrap().unwrap();
    assert_eq!(saved.placement.host, "lane-host");
    assert_eq!(saved.account, None);
    assert_eq!(saved.runner, None);
    assert_eq!(saved.key, "t-0-activation-1000-1");
    store.bind_role_route(&queued, &config).unwrap();
    config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .account = Some("different-role-account".into());
    assert!(
        store
            .bind_role_route(&queued, &config)
            .unwrap_err()
            .to_string()
            .contains("route changed")
    );
    assert_eq!(store.role_route(queued.id).unwrap(), Some(saved));
    config.service.host = "elsewhere".into();
    assert!(store.bind_role_route(&queued, &config).is_err());
    // Binding a route before launch must not prevent the normal withdrawal
    // of queued work when a live session takes over the thread.
    store.attach_topic(subject.id.unwrap(), "flywheel").unwrap();
    assert!(store.activation(queued.id).is_err());
    assert_eq!(store.role_route(queued.id).unwrap(), None);
}

#[test]
fn config_accepts_local_defaults_and_refuses_unknown_or_remote_hosts() {
    let base = crate::config::testing::only("yard.db", "flywheel");
    for host in [None, Some("lane-host")] {
        let key = host
            .map(|host| format!("host = {host:?}\n"))
            .unwrap_or_default();
        Config::parse(&format!("{base}\n[roles.flywheel]\n{key}"), Path::new("")).unwrap();
    }
    let unknown = Config::parse(
        &format!("{base}\n[roles.flywheel]\nhost = \"unknown\"\n"),
        Path::new(""),
    )
    .unwrap_err();
    assert!(unknown.to_string().contains("names no configured host"));
    let remote = base.replace(
        "[hosts.lane-host]",
        "[hosts.remote]\nlanes = 0\nbuilds = 0\n\n[hosts.lane-host]",
    );
    let refused = Config::parse(
        &format!("{remote}\n[roles.flywheel]\nhost = \"remote\"\n"),
        Path::new(""),
    )
    .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("remote placement is not enabled"),
        "{refused}"
    );
}
