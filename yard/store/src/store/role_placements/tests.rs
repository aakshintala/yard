//! Placement tests prevent work moving on reload and a role widening its access.
use super::*;
use crate::store::{Activating, NewPost, PostKind, Started};

/// A store whose one role, `flywheel`, runs on the service's host.
fn setup() -> (Store, RoleMapping) {
    let (mut store, _) = crate::store::testing::store();
    let mut routing = crate::store::ParkRouting {
        role_host: "lane-host".into(),
        role_hosts: [("flywheel".into(), "lane-host".into())].into(),
        roles: vec!["flywheel".into()],
        set_up: vec!["flywheel".into()],
        starting: vec!["flywheel".into()],
        unknown_filer: "flywheel".into(),
        triage: "flywheel".into(),
        ..Default::default()
    };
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
    let mapping = RoleMapping {
        account: None,
        runner: None,
        remote: None,
        granted: true,
    };
    (store, mapping)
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
    conn.execute_batch(super::super::MIGRATIONS[0].1).unwrap();
    // Recreate the historical migration's input while retaining later columns.
    conn.execute_batch(
        "DROP TABLE role_routes; DROP TABLE activation_placements;
         DROP TABLE role_placements; DROP TABLE role_defaults;",
    )
    .unwrap();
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
    conn.execute_batch(include_str!(
        "../testdata/squashed/202612291306_role_placements.sql"
    ))
    .unwrap();
    // The later role-moves and hand-placement migrations preserve these rows.
    conn.execute_batch(
        "ALTER TABLE role_defaults ADD COLUMN configured TEXT;
         INSERT INTO role_hand_placements (role, subject)
         SELECT role, subject FROM role_placements;",
    )
    .unwrap();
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
    // Who chose these machines is not known, so yardd moves none by itself.
    let leave: Vec<_> = store.host_threads().unwrap();
    let leave: Vec<_> = leave.iter().map(|thread| thread.leave).collect();
    assert_eq!(leave, [crate::store::Leave::ByHand; 3]);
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
    let (store, mut mapping) = setup();
    let subject = thread(&store);
    let queued = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    store
        .bind_role_route(&queued, &mapping, "lane-host")
        .unwrap();
    let saved = store.role_route(queued.id).unwrap().unwrap();
    assert_eq!(saved.placement.host, "lane-host");
    assert_eq!(saved.account, None);
    assert_eq!(saved.runner, None);
    assert_eq!(saved.key, "t-0-activation-1000-1");
    store
        .bind_role_route(&queued, &mapping, "lane-host")
        .unwrap();
    mapping.account = Some("different-role-account".into());
    assert!(
        store
            .bind_role_route(&queued, &mapping, "lane-host")
            .unwrap_err()
            .to_string()
            .contains("route changed")
    );
    assert_eq!(store.role_route(queued.id).unwrap(), Some(saved));
    assert!(
        store
            .bind_role_route(&queued, &mapping, "elsewhere")
            .is_err()
    );
    // Binding a route before launch must not prevent the normal withdrawal
    // of queued work when a live session takes over the thread.
    store.attach_topic(subject.id.unwrap(), "flywheel").unwrap();
    assert!(store.activation(queued.id).is_err());
    assert_eq!(store.role_route(queued.id).unwrap(), None);
}

#[test]
fn failure_alerts_use_the_execution_host_and_startability_uses_the_default_host() {
    use crate::store::alerts::AlertKind;
    use crate::store::{EndReason, Ended, Exit};
    for held in ["remote", "lane-host"] {
        let (mut store, _) = setup();
        let mut routing = store.routing.clone();
        routing
            .activating
            .get_mut("flywheel")
            .unwrap()
            .max_tokens_per_day = Some(1000);
        store.set_routing(routing).unwrap();
        store.set_runner_up(true);
        store
            .conn
            .execute(
                "UPDATE role_defaults SET host = 'remote' WHERE role = 'flywheel'",
                [],
            )
            .unwrap();
        assert!(store.can_start("flywheel").unwrap());
        let subject = thread(&store);
        let first = store
            .start_activation("flywheel", subject, "owner")
            .unwrap();
        store
            .mark_running(
                first.id,
                &Started {
                    key: first.job_key(),
                    ..Started::default()
                },
            )
            .unwrap();
        store
            .end_activation(first.id, Exit::Timeout, &Ended::default())
            .unwrap();
        let retry = store
            .startable_activations()
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        store
            .mark_running(
                retry.id,
                &Started {
                    key: retry.job_key(),
                    ..Started::default()
                },
            )
            .unwrap();
        for _ in 0..3 {
            store
                .activation_host_ended_on(
                    held,
                    EndReason::Failed,
                    &Ended {
                        tokens: Some(0),
                        ..Ended::default()
                    },
                )
                .unwrap();
        }
        assert_eq!(store.can_start("flywheel").unwrap(), held != "remote");
        // Changing the default does not move an already-running activation.
        store
            .conn
            .execute(
                "UPDATE role_defaults SET host = 'lane-host' WHERE role = 'flywheel'",
                [],
            )
            .unwrap();
        assert_eq!(store.can_start("flywheel").unwrap(), held != "lane-host");
        store
            .end_activation(retry.id, Exit::Timeout, &Ended::default())
            .unwrap();
        let alerts = store.open_alert_keys(AlertKind::ActivationFailed).unwrap();
        assert_eq!(alerts.len(), usize::from(held != "remote"));
    }
}

#[test]
fn stale_generation_keeps_history_without_settling_or_retrying_the_subject() {
    use crate::store::{ActivationState, EndReason, Ended, Exit};
    let (store, mapping) = setup();
    let subject = thread(&store);
    let old = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    store.bind_role_route(&old, &mapping, "lane-host").unwrap();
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
    let session = store.activation(old.id).unwrap().session_id.unwrap();
    let post = subject.id.unwrap();
    store
        .record_post_deliveries(session, &[(post, 1)], true)
        .unwrap();
    store
        .record_owner_messages(session, old.id, &[post])
        .unwrap();
    store
        .session_turn_ended(
            session,
            crate::values::ids::Timestamp(42),
            Some(crate::values::transcript::TranscriptSize {
                tokens: 100,
                estimated: false,
            }),
            false,
        )
        .unwrap();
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
                owner_unread: Some(1),
                last_context: Some(900),
                ..Ended::default()
            },
        )
        .unwrap();
    assert_eq!(ended.end_reason, Some(EndReason::Stopped));
    assert_eq!(ended.tokens, Some(12));
    assert_eq!(ended.log.as_deref(), Some("late log"));
    assert_eq!(store.posts_given(session).unwrap(), [post].into());
    assert!(store.posts_unread(session).unwrap().is_empty());
    let run_posts: Vec<i64> = store
        .conn
        .prepare("SELECT post FROM run_posts WHERE activation = ?1")
        .unwrap()
        .query_map([old.id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(run_posts, vec![post]);
    let conversation: (i64, i64, bool) = store.conn.query_row(
        "SELECT last_ended_at, transcript_tokens, transcript_estimated FROM sessions WHERE id = ?1",
        [session], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(conversation, (42, 100, false));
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
            .startable_activations()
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
    assert!(store.startable_activations().unwrap().is_empty());
    store.resume_activations().unwrap();
    assert!(!store.activations_held_on("remote").unwrap());
    assert!(!store.activations_held_on("lane-host").unwrap());
}

/// A list is the administrator's: a hand may choose within it, for one
/// thread, and never beside it.
#[test]
fn a_list_role_is_placed_by_hand_only_for_a_thread_and_only_within_the_list() {
    let (mut store, _) = setup();
    let mut routing = store.routing.clone();
    for host in ["mac", "other"] {
        let key = ("flywheel".to_string(), host.to_string());
        routing.remote_hosts.insert(key, Ok(()));
    }
    let list = vec!["mac".to_string(), "lane-host".to_string()];
    routing.role_lists = [("flywheel".to_string(), list)].into();
    store.set_routing(routing).unwrap();
    let owner = Actor::Owner;
    let refused = |result: Result<(), StoreError>| result.unwrap_err().to_string();

    // No read calls the first choice the default: work may go to any of them.
    let subject = thread(&store);
    let root = subject.id.unwrap();
    let of_role = store.role_machines("flywheel").unwrap();
    let in_thread = store.thread_machines(&["flywheel"], root).unwrap();
    for read in [&of_role, &in_thread[0]] {
        assert_eq!(read["default_host"], serde_json::Value::Null);
        assert_eq!(read["hosts"], serde_json::json!(["mac", "lane-host"]));
    }

    let why = refused(store.set_role_host(&owner, "flywheel", "mac"));
    assert!(why.contains("edit `hosts` in its config"), "{why}");
    let outside = "other is not in the hosts list of role flywheel (mac, lane-host)";
    let why = refused(store.set_role_subject_host(&owner, "flywheel", subject, "other"));
    assert!(why.contains(outside), "{why}");
    let ask = crate::store::MoveAsk {
        role: "flywheel",
        subject,
        host: "other",
        abandon_lost: false,
        confirm: true,
    };
    let why = store.move_role(&owner, &ask).unwrap_err().to_string();
    assert!(why.contains(outside), "{why}");

    store
        .set_role_subject_host(&owner, "flywheel", subject, "lane-host")
        .unwrap();
    let id = store
        .queue_activation("flywheel", subject, None, false, "")
        .unwrap()
        .unwrap();
    assert_eq!(store.activation_placement(id).unwrap().host, "lane-host");
}
