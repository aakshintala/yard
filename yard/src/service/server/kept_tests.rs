//! When `yard job wait` over the socket counts as a kept helper's read
//! (t-1446): once its answer was written, not before.

use super::*;
use crate::store::CommitmentState;
use std::path::Path;

const TOKEN: &str = "yard_role_testtokenofakepthelper";

/// The state of the kept helper's commitment after its role's
/// `yard job wait`, whose client left before the answer when `leaves`, and
/// what the client read.
fn waited(name: &str, text: Option<&str>, leaves: bool) -> (CommitmentState, String) {
    let world = deploy_tests::world(name);
    assert!(world.store.confirm_deploy(world.deploy.id).unwrap());
    let dir = crate::testing::TempDir::new("kept", name);
    let log = dir.path().join("text");
    if let Some(text) = text {
        std::fs::write(&log, text).unwrap();
    }
    let (store, job) =
        crate::store::testing::ended_kept_helper(world.store, "surveyor", TOKEN, Path::new(&log));
    let command = Command::Job {
        command: crate::cli::JobCommand::Wait { job: job.0 },
    };
    let request = Request {
        command,
        stdin: String::new(),
        token: Some(TOKEN.into()),
    };
    let (mut client, server) = UnixStream::pair().unwrap();
    serde_json::to_writer(&mut client, &request).unwrap();
    client.write_all(b"\n").unwrap();
    let mut answer = String::new();
    // An activation's job has another uid than yardd's, which is admin's.
    let uid = Ok(actor::own_uid() + 1);
    if leaves {
        drop(client);
        world.server.connection_of(server, uid);
    } else {
        world.server.connection_of(server, uid);
        client.read_to_string(&mut answer).unwrap();
    }
    (store.kept_commitment(job).unwrap().unwrap().state, answer)
}

#[test]
fn a_delivered_answer_is_the_read_of_a_kept_helper() {
    let (state, answer) = waited("kept-read", Some("The result."), false);
    assert!(answer.contains("The result."), "{answer}");
    assert_eq!(state, CommitmentState::Done);
}

#[test]
fn a_kept_helper_whose_text_cannot_be_read_stays_unread() {
    let (state, answer) = waited("kept-missing", None, false);
    assert!(answer.contains("cannot be read"), "{answer}");
    assert_eq!(state, CommitmentState::Open);
}

#[test]
fn a_client_that_left_before_the_answer_has_not_read_a_kept_helper() {
    let (state, _) = waited("kept-left", Some("The result."), true);
    assert_eq!(state, CommitmentState::Open);
}
