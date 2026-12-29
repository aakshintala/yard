//! Writes must not appear sent and then disappear when an update is undone.

use super::files::upload;
use super::passkey::{enrolled_with, request};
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
