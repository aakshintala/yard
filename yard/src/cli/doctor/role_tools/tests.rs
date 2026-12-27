use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;

use super::super::tests::{install, temp_dir};
use super::*;
use crate::config::testing;

/// The doctor tests' install with an activating coordinator on Claude Code,
/// whose program is `script`.
fn with_role(dir: &Path, script: &str) -> Config {
    let path = install(dir);
    fs::write(
        dir.join("charter.md"),
        format!("# Coordinator\n{}", testing::MAY_DECIDE),
    )
    .unwrap();
    let text = fs::read_to_string(&path).unwrap()
        + "\n[roles.coordinator]\ncharter = \"charter.md\"\nmodel = { model = \"model-a\", \
           effort = \"medium\", family = \"family-a\" }\nactivations = false\n";
    fs::write(&path, text).unwrap();
    let claude = dir.join("bin/claude");
    fs::write(&claude, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = Config::load(&path).unwrap();
    config
        .roles
        .as_mut()
        .and_then(|roles| roles.get_mut("coordinator"))
        .unwrap()
        .activations = true;
    config
}

fn said(config: &Config) -> (Option<String>, Option<String>) {
    let mut found = checks(config, None);
    assert_eq!(found.len(), 1);
    let check = found.remove(0);
    assert_eq!(check.name, "[roles.coordinator] claude tool");
    (check.problem, check.note)
}

#[test]
fn a_missing_program_and_a_missing_login_each_fail() {
    let dir = temp_dir("role-tool");
    // It prints what a status command might, which must not be repeated.
    let mut config = with_role(&dir, "echo secret; test \"$1 $2\" != 'auth status'");
    assert_eq!(
        said(&config),
        (
            Some("claude's login is missing in this user's account".to_string()),
            None
        )
    );
    config.harness.get_mut("claude").unwrap().program = "no-such-claude".to_string();
    assert_eq!(
        said(&config),
        (
            Some("program no-such-claude is missing in this user's account".to_string()),
            None
        )
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_role_with_an_account_is_asked_of_its_own_runner() {
    let dir = temp_dir("role-runner");
    let mut config = with_role(&dir, "exit 0");
    let socket = dir.join("runner.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let runner = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let asked = crate::worker::read(&mut reader).unwrap();
        let reply = Message::Reply {
            id: 1,
            ok: serde_json::json!({"found": true, "signed_in": null}),
        };
        stream.write_all(reply.line().as_bytes()).unwrap();
        asked
    });
    let role = config
        .roles
        .as_mut()
        .and_then(|roles| roles.get_mut("coordinator"))
        .unwrap();
    role.account = Some("yard-role-coordinator".to_string());
    role.runner = Some(socket);
    assert_eq!(
        said(&config),
        (
            None,
            Some("login unknown: claude could not be asked".to_string())
        )
    );
    assert_eq!(
        runner.join().unwrap(),
        Some(Message::Tool {
            id: 1,
            harness: "claude".to_string(),
            program: "claude".to_string(),
        })
    );
    let _ = fs::remove_dir_all(&dir);
}
