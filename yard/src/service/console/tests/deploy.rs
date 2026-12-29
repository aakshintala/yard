//! Writes must not appear sent and then disappear when an update is undone.

use super::files::upload;
use super::passkey::{enrolled_with, request, send_with};
use super::topics::Q95;
use super::writes::root;
use super::*;
use crate::store::{DeployStep, PostKind};

#[test]
fn posts_answers_reactions_uploads_and_sign_in_wait_until_the_deploy_is_kept() {
    let (world, phone) = enrolled_with("deploy-writes", false);
    let post = root(&world, "owner", "surveyor", PostKind::Post, "keep this");
    let question = root(&world, "surveyor", "owner", PostKind::Question, Q95);
    let deploy = world.store.begin_deploy("abc123", &[]).unwrap().unwrap();
    world
        .store
        .deploy_step(deploy.id, DeployStep::Workers)
        .unwrap();
    let writes = [
        (
            format!("/api/topics/{post}/reply"),
            r#"{"text":"reply kept"}"#,
        ),
        (
            format!("/api/questions/{question}/answer"),
            r#"{"option":"A"}"#,
        ),
        (format!("/api/posts/{post}/reactions"), r#"{"emoji":"+1"}"#),
    ];
    let before = crate::store::testing::dump(&world.store);
    for (path, body) in &writes {
        let answer = request(world.addr, Some(&phone.session), "POST", path, body, None);
        assert_eq!(status(&answer), "409", "{answer}");
        assert!(self::body(&answer).contains(&deploy.name()), "{answer}");
    }
    let (code, value) = upload(&world, &phone.session, "note.txt", b"keep these bytes");
    assert_eq!(code, "409", "{value}");
    let auth = request(world.addr, None, "POST", "/auth/login/options", "{}", None);
    assert_eq!(status(&auth), "409", "{auth}");
    assert_eq!(crate::store::testing::dump(&world.store), before);
    assert!(world.store.topic(post).unwrap().replies.is_empty());
    assert!(world.store.topic(question).unwrap().open);

    world.store.confirm_deploy(deploy.id).unwrap();
    for (path, body) in &writes {
        let answer = request(world.addr, Some(&phone.session), "POST", path, body, None);
        assert_eq!(status(&answer), "200", "{answer}");
    }
    let (code, value) = upload(&world, &phone.session, "note.txt", b"keep these bytes");
    assert_eq!(code, "200", "{value}");
    assert_eq!(world.store.topic(post).unwrap().replies.len(), 1);
    assert!(!world.store.topic(question).unwrap().open);
}

#[test]
fn a_deploy_checks_bearer_authentication_before_refusing_a_write_without_any_token_marks() {
    use crate::service::{actor, server};
    use crate::store::{NewToken, Revoke};
    let world = world("deploy-bearer-auth", Duration::from_secs(5));
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    world
        .store
        .claim(ticket, "test", Duration::from_secs(600))
        .unwrap();
    let lane = "yard_lane_livefordeploy";
    let expired = "yard_lane_expiredfordeploy";
    let revoked = "yard_lane_revokedfordeploy";
    for token in [lane, expired, revoked] {
        let row = world
            .store
            .issue_lane_token(ticket, "test", &actor::hash(token))
            .unwrap();
        if token == expired {
            world.store.expire_now(row.id).unwrap();
        } else if token == revoked {
            world
                .store
                .revoke_tokens(&Revoke::Id(row.id), "admin")
                .unwrap();
        }
    }
    let worker = "yard_worker_livefordeploy";
    world
        .store
        .issue_token(
            &NewToken {
                identity: "worker:lane-host".into(),
                hash: actor::hash(worker),
                scope: json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    let deploy = world.store.begin_deploy("abc123", &[]).unwrap().unwrap();
    world
        .store
        .deploy_step(deploy.id, DeployStep::Workers)
        .unwrap();
    let command = crate::cli::Cli::try_parse_from([
        "yard",
        "ticket",
        "close",
        &ticket.to_string(),
        "--note",
        "no longer needed",
    ])
    .unwrap()
    .command;
    let payload = serde_json::to_string(&server::Request {
        command,
        stdin: String::new(),
        token: None,
    })
    .unwrap();
    let before = crate::store::testing::dump(&world.store);
    for token in ["yard_lane_unknown", expired, revoked, lane, worker] {
        let answer = send_with(
            world.addr,
            None,
            "POST",
            "/v1/command",
            &payload,
            &format!("Authorization: Bearer {token}\r\n"),
        );
        if token == lane || token == worker {
            assert_eq!(status(&answer), "200", "{answer}");
            let response: server::Response = serde_json::from_str(body(&answer)).unwrap();
            let server::Response::Error(error) = response else {
                panic!("write ran: {answer}")
            };
            assert_eq!(error.code, Some(server::FailureCode::Deploying), "{answer}");
        } else {
            assert_eq!(status(&answer), "401", "{answer}");
            assert_eq!(body(&answer), r#"{"error":"unauthorized"}"#);
            assert!(!body(&answer).contains(&deploy.name()), "{answer}");
        }
        assert_eq!(
            crate::store::testing::dump(&world.store),
            before,
            "{token} left a mark"
        );
    }
    assert!(
        world
            .shared
            .drops
            .lines()
            .iter()
            .any(|line| line.contains("bearer token is not a live lane or worker token"))
    );
}
