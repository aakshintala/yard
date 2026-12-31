//! Authorization at the in-memory boundary prevents a stolen role token
//! becoming a network bearer credential or another account's authority.
use super::*;
use crate::store::Revoke;
use crate::types::Timestamp;
use std::path::Path;

const TOKEN: &str = "relay-activation-test";

fn setup() -> (Store, Config, RelayRoute) {
    let mut config =
        Config::parse(&crate::config::testing::full("yard.db"), Path::new("")).unwrap();
    let role = config.roles.as_mut().unwrap().get_mut("flywheel").unwrap();
    role.account = Some("yard-role-flywheel".into());
    role.runner = Some("/run/yard-role-flywheel/runner.sock".into());
    config.identity.enforce = Enforce::On;
    let (mut store, _) = crate::store::testing::store();
    store.set_routing(config.park_routing()).unwrap();
    let activation = crate::store::testing::running_activation(&store, "flywheel");
    let row = store.activation(activation).unwrap();
    crate::store::testing::execute(
        &store,
        "INSERT INTO activation_placements (activation, host, generation) VALUES (?1, ?2, 1)",
        rusqlite::params![activation, config.service.host],
    );
    store
        .bind_role_route(
            &row,
            &config
                .role_mapping(&row.role, &config.service.host)
                .unwrap(),
            &config.service.host,
        )
        .unwrap();
    let saved = store.role_route(activation).unwrap().unwrap();
    let route = RelayRoute {
        role: "flywheel".into(),
        activation,
        key: saved.key,
        host: saved.placement.host,
        generation: saved.placement.generation,
        uid: 12001,
        account: saved.account.unwrap(),
        runner: saved.runner.unwrap(),
        mapping_revision: saved.mapping_revision,
    };
    store
        .issue_relay_token(
            config.identity.enforce == Enforce::On,
            &config.role_mapping(&route.role, &route.host).unwrap(),
            &route,
            &hash(TOKEN),
            Timestamp(store.now().0 + 1000),
        )
        .unwrap();
    (store, config, route)
}

fn accepted(store: &Store, config: &Config, route: &RelayRoute, token: &str) -> bool {
    resolve_relay(store, config, token, &route.host, route, route.uid)
        .unwrap()
        .is_some()
}

#[test]
fn only_the_live_attested_route_may_run_the_role_command() {
    let (store, mut config, route) = setup();
    let caller = resolve_relay(&store, &config, TOKEN, &route.host, &route, route.uid)
        .unwrap()
        .unwrap();
    let command = crate::cli::Command::Ticket {
        command: crate::cli::TicketCommand::Ready,
    };
    crate::service::authz::authorize(&caller.actor, &command, &store, &config).unwrap();
    assert_eq!(caller.actor, Actor::Identity("role:flywheel".into()));
    let used = store.token_by_hash(&hash(TOKEN)).unwrap().unwrap();
    assert_eq!(used.activation_id, Some(route.activation));
    assert_eq!(
        used.last_used_from.as_deref(),
        Some(format!("relay:{}:{}:{}", route.host, route.activation, route.key).as_str())
    );
    assert!(
        resolve_bearer(&store, TOKEN, "elsewhere")
            .unwrap()
            .is_none()
    );
    assert!(resolve_bearer_unmarked(&store, TOKEN).unwrap().is_none());
    assert!(
        resolve(&store, &config, Some(TOKEN), route.uid, route.uid + 1)
            .unwrap()
            .token
            .is_rejected()
    );
    assert!(
        resolve_relay(&store, &config, TOKEN, "another-host", &route, route.uid)
            .unwrap()
            .is_none()
    );
    assert!(
        resolve_relay(&store, &config, TOKEN, &route.host, &route, route.uid + 1)
            .unwrap()
            .is_none()
    );
    for field in [
        "role",
        "activation",
        "key",
        "host",
        "generation",
        "uid",
        "account",
        "runner",
        "revision",
    ] {
        let mut wrong = route.clone();
        match field {
            "role" => wrong.role = "surveyor".into(),
            "activation" => wrong.activation += 1,
            "key" => wrong.key.push_str("-other"),
            "host" => wrong.host = "another-host".into(),
            "generation" => wrong.generation += 1,
            "uid" => wrong.uid += 1,
            "account" => wrong.account.push_str("-other"),
            "runner" => wrong.runner.push_str("-other"),
            _ => wrong.mapping_revision.push_str("-other"),
        }
        assert!(!accepted(&store, &config, &wrong, TOKEN), "{field}");
    }
    assert!(!accepted(&store, &config, &route, "stolen-worker-token"));
    for mode in [Enforce::Off, Enforce::Warn] {
        config.identity.enforce = mode;
        assert!(!accepted(&store, &config, &route, TOKEN));
        assert!(
            store
                .issue_relay_token(
                    config.identity.enforce == Enforce::On,
                    &config.role_mapping(&route.role, &route.host).unwrap(),
                    &route,
                    &hash("refused"),
                    Timestamp(i64::MAX)
                )
                .is_err()
        );
    }
    config.identity.enforce = Enforce::On;
    config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .runner = Some("/run/replacement.sock".into());
    assert!(!accepted(&store, &config, &route, TOKEN));
}

#[test]
fn revocation_expiry_and_stop_end_the_grant_without_changing_local_tokens() {
    for why in ["revoke", "expire", "stop"] {
        let (store, config, route) = setup();
        let token = store.token_by_hash(&hash(TOKEN)).unwrap().unwrap();
        match why {
            "revoke" => {
                store.revoke_tokens(&Revoke::Id(token.id), "admin").unwrap();
            }
            "expire" => store.expire_now(token.id).unwrap(),
            _ => {
                store.stop_activation(route.activation).unwrap();
                assert!(
                    store
                        .token_by_hash(&hash(TOKEN))
                        .unwrap()
                        .unwrap()
                        .revoked_at
                        .is_some()
                );
            }
        }
        assert!(!accepted(&store, &config, &route, TOKEN), "{why}");
    }
    let (store, config, route) = setup();
    store
        .issue_activation_token_for(
            route.activation,
            "flywheel",
            &hash("local"),
            Timestamp(i64::MAX),
            Some(route.uid),
        )
        .unwrap();
    assert!(matches!(
        resolve(&store, &config, Some("local"), route.uid, route.uid + 1)
            .unwrap()
            .token,
        Presented::Valid(_)
    ));
    assert!(
        resolve_bearer(&store, "local", "network")
            .unwrap()
            .is_none()
    );
}

#[test]
fn persisted_moves_fence_existing_role_and_helper_grants() {
    for helper in [false, true] {
        for changed in ["host", "generation"] {
            let (store, config, mut route) = setup();
            let post = store
                .new_post(&crate::store::NewPost {
                    sender: "owner".into(),
                    addressee: Some("flywheel".into()),
                    kind: crate::store::PostKind::Post,
                    ticket: None,
                    reply_to: None,
                    body: "Placement fence".into(),
                })
                .unwrap();
            crate::store::testing::execute(
                &store,
                "UPDATE activations SET subject_kind = 'post', subject_id = ?2 WHERE id = ?1",
                rusqlite::params![route.activation, post.id],
            );
            crate::store::testing::execute(
                &store,
                "INSERT INTO role_placements (role, subject, host, generation) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    route.role,
                    format!("topic:{}", post.id),
                    route.host,
                    route.generation
                ],
            );
            let store = store.with_activation(route.activation, "flywheel");
            let token = if helper {
                let (job, _) = store.new_kept_helper("model-a", 1).unwrap();
                route.key = job.key;
                store
                    .issue_relay_token(
                        config.identity.enforce == Enforce::On,
                        &config.role_mapping(&route.role, &route.host).unwrap(),
                        &route,
                        &hash("moving-helper"),
                        Timestamp(i64::MAX),
                    )
                    .unwrap();
                "moving-helper"
            } else {
                TOKEN
            };
            assert!(accepted(&store, &config, &route, token));
            let sql = if changed == "host" {
                "UPDATE role_placements SET host = 'another-host' WHERE role = 'flywheel'"
            } else {
                "UPDATE role_placements SET generation = generation + 1 WHERE role = 'flywheel'"
            };
            crate::store::testing::execute(&store, sql, []);
            // Replay the unchanged route and original token: only persisted
            // placement changed, not the grant or caller assertion.
            assert!(
                !accepted(&store, &config, &route, token),
                "helper={helper} {changed}"
            );
        }
    }
}

#[test]
fn a_kept_helper_has_its_own_grant_and_survives_only_until_its_own_end() {
    let (store, config, mut route) = setup();
    let post = store
        .new_post(&crate::store::NewPost {
            sender: "owner".into(),
            addressee: Some("flywheel".into()),
            kind: crate::store::PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Work here".into(),
        })
        .unwrap();
    crate::store::testing::execute(
        &store,
        "UPDATE activations SET subject_kind = 'post', subject_id = ?2 WHERE id = ?1",
        rusqlite::params![route.activation, post.id],
    );
    crate::store::testing::execute(
        &store,
        "INSERT INTO role_placements (role, subject, host, generation) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            route.role,
            format!("topic:{}", post.id),
            route.host,
            route.generation
        ],
    );
    let store = store.with_activation(route.activation, "flywheel");
    let (helper, _) = store.new_kept_helper("model-a", 1).unwrap();
    route.key = helper.key.clone();
    store
        .issue_relay_token(
            config.identity.enforce == Enforce::On,
            &config.role_mapping(&route.role, &route.host).unwrap(),
            &route,
            &hash("helper"),
            Timestamp(i64::MAX),
        )
        .unwrap();
    assert!(accepted(&store, &config, &route, "helper"));
    assert!(!accepted(&store, &config, &route, TOKEN));
    store.stop_activation(route.activation).unwrap();
    assert!(accepted(&store, &config, &route, "helper"));
    store
        .finish_helper(
            helper.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            (None, &Default::default()),
            None,
        )
        .unwrap();
    assert!(!accepted(&store, &config, &route, "helper"));
}
