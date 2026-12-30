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
fn migration_preserves_reply_threads_without_inventing_non_thread_placements() {
    let (template, _) = setup();
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let migrations = super::super::MIGRATIONS;
    let index = migrations
        .iter()
        .position(|(name, _)| *name == "202612291306_role_placements")
        .unwrap();
    for (_, sql) in &migrations[..index] {
        conn.execute_batch(sql).unwrap();
    }
    // The role's only historical activation on thread 10 is on reply 11.
    // Question 13 is a legacy root without a topic_roots row; post 12 is
    // not a thread. Old rows without a subject must not break the upgrade.
    conn.execute_batch(
        "UPDATE activation_host SET host = 'original-local';
         INSERT INTO posts (id, at, sender, addressee, kind, body) VALUES
             (10, 1, 'owner', 'flywheel', 'post', 'Thread'),
             (12, 1, 'yardd', 'flywheel', 'alert', 'Not a thread'),
             (13, 1, 'owner', 'flywheel', 'question', '{}'),
             (14, 1, 'owner', 'flywheel', 'post', 'Another thread');
         INSERT INTO topic_roots (root) VALUES (10), (14);
         INSERT INTO posts (id, at, sender, addressee, kind, body, reply_to, topic)
             VALUES (11, 2, 'owner', 'all', 'post', 'Reply', 10, 10);
         INSERT INTO activations (id, role, subject_kind, subject_id, state, end_reason, queued_at)
             VALUES (1, 'flywheel', 'post', '11', 'ended', 'stopped', 1),
                    (2, 'flywheel', 'post', '12', 'ended', 'stopped', 1),
                    (3, 'flywheel', 'post', NULL, 'ended', 'stopped', 1),
                    (4, 'flywheel', 'topic', NULL, 'ended', 'stopped', 1),
                    (5, 'flywheel', 'post', '13', 'ended', 'stopped', 1),
                    (6, 'flywheel', 'topic', '14', 'ended', 'stopped', 1);",
    )
    .unwrap();
    conn.execute_batch(migrations[index].1).unwrap();
    let mut store = Store::bare(conn, template.clock.clone()).unwrap();
    // No placement is created for a reply id, a non-thread post or a NULL
    // subject. The migration keeps exactly the three actual thread roots.
    let subjects: Vec<String> = store
        .conn
        .prepare("SELECT subject FROM role_placements ORDER BY subject")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(subjects, ["topic:10", "topic:13", "topic:14"]);
    let mut routing = template.routing.clone();
    routing.role_host = "new-local".into();
    routing
        .role_hosts
        .insert("flywheel".into(), "new-local".into());
    store.set_routing(routing).unwrap();
    for subject in ["topic:10", "post:13", "topic:14"] {
        let returning = store
            .start_activation("flywheel", Subject::parse(subject).unwrap(), "owner")
            .unwrap();
        assert_eq!(
            store.activation_placement(returning.id).unwrap(),
            Placement {
                host: "original-local".into(),
                generation: 1,
            }
        );
    }
    let non_thread = store
        .start_activation("flywheel", Subject::parse("post:12").unwrap(), "owner")
        .unwrap();
    assert_eq!(
        store.activation_placement(non_thread.id).unwrap().host,
        "new-local"
    );
    for id in 1..=6 {
        assert_eq!(
            store.activation_placement(id).unwrap().host,
            "original-local"
        );
    }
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
fn stale_generation_keeps_history_without_settling_or_retrying_the_subject() {
    use crate::store::{ActivationState, EndReason, Ended, Exit};
    let (store, config) = setup();
    let subject = thread(&store);
    let old = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    store.bind_role_route(&old, &config).unwrap();
    store
        .mark_running(
            old.id,
            &Started {
                key: old.job_key(),
                ..Started::default()
            },
        )
        .unwrap();
    assert!(store.activation_placement_current(old.id).unwrap());
    // Fixture for a future explicit owner/admin abandonment; no move control
    // is enabled by this slice. The immutable old snapshot remains unchanged.
    store
        .conn
        .execute("UPDATE role_placements SET generation = 2", [])
        .unwrap();
    assert!(!store.activation_placement_current(old.id).unwrap());
    let ended = store
        .end_activation(
            old.id,
            Exit::Job { succeeded: true },
            &Ended {
                tokens: Some(12),
                log: Some("late log".into()),
                ..Ended::default()
            },
        )
        .unwrap();
    assert_eq!(ended.end_reason, Some(EndReason::Stopped));
    assert_eq!(ended.tokens, Some(12));
    assert_eq!(ended.log.as_deref(), Some("late log"));
    assert!(
        store.startable_activations().unwrap().is_empty(),
        "late result must not retry"
    );
    let replacement = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    assert_eq!(
        store
            .activation_placement(replacement.id)
            .unwrap()
            .generation,
        2
    );
    assert!(
        store
            .end_activation(old.id, Exit::Job { succeeded: true }, &Ended::default())
            .is_err()
    );
    assert_eq!(
        store.activation(replacement.id).unwrap().state,
        ActivationState::Queued
    );
}

#[test]
fn a_broken_host_holds_only_its_queued_work_and_keeps_its_own_streak() {
    use crate::store::{EndReason, Ended};
    let (store, _) = setup();
    let queued = store
        .start_activation("flywheel", thread(&store), "owner")
        .unwrap();
    let failed = Ended {
        tokens: Some(0),
        ..Ended::default()
    };
    for _ in 0..3 {
        store
            .activation_host_ended_on("remote", EndReason::Failed, &failed)
            .unwrap();
        store
            .activation_host_ended_on("lane-host", EndReason::Settled, &failed)
            .unwrap();
    }
    assert!(store.activations_held_on("remote").unwrap());
    assert!(!store.activations_held_on("lane-host").unwrap());
    assert_eq!(
        store
            .startable_activations_on(Some("lane-host"))
            .unwrap()
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        vec![queued.id]
    );
    for _ in 0..3 {
        store
            .activation_host_ended_on("lane-host", EndReason::Failed, &failed)
            .unwrap();
    }
    assert!(
        store
            .startable_activations_on(Some("lane-host"))
            .unwrap()
            .is_empty()
    );
    store.resume_activations().unwrap();
    assert!(!store.activations_held_on("remote").unwrap());
    assert!(!store.activations_held_on("lane-host").unwrap());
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
