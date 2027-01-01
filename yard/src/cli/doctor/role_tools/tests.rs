use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;

use super::super::tests::{install, temp_dir};
use super::*;
use crate::config::testing;
use crate::ports::clock::SystemClock;
use crate::store::Store;

/// The doctor tests' install with an activating coordinator on Claude Code,
/// whose program is `script`.
fn with_role(dir: &Path, script: &str) -> Config {
    let path = install(dir);
    fs::write(
        dir.join("charter.md"),
        format!("# Coordinator\n{}", testing::MAY_DECIDE),
    )
    .unwrap();
    testing::authority_file(dir);
    testing::rules_file(dir);
    let mut text = fs::read_to_string(&path).unwrap();
    for key in [
        "authority = \"authority.md\"",
        "auto_mode_rules = \"auto-mode.json\"",
    ] {
        let unset = format!("\n# {key}\n");
        assert!(text.contains(&unset), "{key}");
        text = text.replacen(&unset, &format!("\n{key}\n"), 1);
    }
    let text = text
        + "\n[roles.coordinator]\ncharter = \"charter.md\"\nmodel = { model = \"model-a\", \
           effort = \"medium\", family = \"family-a\" }\nactivations = true\n";
    fs::write(&path, text).unwrap();
    let claude = dir.join("bin/claude");
    fs::write(&claude, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    Config::load(&path).unwrap()
}

fn said(config: &Config) -> (Option<String>, Option<String>) {
    let mut found = checks(config, None, None);
    assert_eq!(found.len(), 1);
    let check = found.remove(0);
    assert_eq!(check.name, "[roles.coordinator] claude tool");
    (check.problem, check.note)
}

#[test]
fn a_missing_program_and_a_missing_login_each_fail() {
    let dir = temp_dir("role-tool");
    // It prints what a status command might, which must not be repeated.
    let mut config = with_role(
        &dir,
        "test \"$1\" = auth && echo secret; test \"$1 $2\" != 'auth status'",
    );
    // The socket peer has the same user as this doctor. Other doctor checks
    // also connect, so accept and close their requests until the test ends.
    let listener = UnixListener::bind(&config.service.socket).unwrap();
    let stopping = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = stopping.clone();
    let yardd = std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            drop(stream);
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
        }
    });
    assert_eq!(
        said(&config),
        (
            Some("claude's login is missing in this user's account".to_string()),
            None
        )
    );
    // The command says it too.
    let mut out = Vec::new();
    let path = dir.join("yard.toml").into_os_string();
    let code = super::super::run(["doctor".into(), "--config".into(), path], &mut out);
    let out = String::from_utf8(out).unwrap();
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(
            "FAIL [roles.coordinator] claude tool: claude's login is missing in this \
             user's account\n"
        ),
        "{out}"
    );
    assert!(!out.contains("secret"), "{out}");
    config.harness.get_mut("claude").unwrap().program = "no-such-claude".to_string();
    assert_eq!(
        said(&config),
        (
            Some("program no-such-claude is missing in this user's account".to_string()),
            None
        )
    );
    stopping.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = UnixStream::connect(&config.service.socket);
    yardd.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_when_daemon_account_cannot_be_determined() {
    let dir = temp_dir("role-tool-unknown-daemon");
    let mut config = with_role(&dir, "exit 0");
    config.harness.get_mut("claude").unwrap().program = "no-such-claude".to_string();
    let (problem, note) = said(&config);
    assert!(problem.is_none(), "unexpected failure: {problem:?}");
    assert!(note.as_deref().is_some_and(|note| note.contains("unknown")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_different_daemon_user_is_unknown_not_a_failure() {
    let dir = temp_dir("role-tool-other-user");
    let mut config = with_role(&dir, "exit 0");
    config.harness.get_mut("claude").unwrap().program = "no-such-claude".to_string();
    // SAFETY: geteuid cannot fail. The injected peer is a different user.
    let other = unsafe { libc::geteuid() }.wrapping_add(1);
    let found = checks_with_daemon_user(&config, None, None, || Ok(other));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].problem, None);
    assert_eq!(
        found[0].note.as_deref(),
        Some("tool unknown: doctor is not running as yardd's user")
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
            models: Vec::new(),
        })
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_role_on_fiber_reports_what_its_home_check_said() {
    let dir = temp_dir("role-fiber");
    let mut config = with_role(&dir, "exit 0");
    let socket = dir.join("runner.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let answers = [
        serde_json::json!({"Err": "no Fiber login for p in the role's own home"}),
        serde_json::json!({"Ok": null}),
    ];
    let runner = std::thread::spawn(move || {
        answers.map(|home| {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let asked = crate::worker::read(&mut reader).unwrap();
            let ok = serde_json::json!({"found": true, "signed_in": null, "home": home});
            let reply = Message::Reply { id: 1, ok };
            stream.write_all(reply.line().as_bytes()).unwrap();
            asked
        })
    });
    let role = config
        .roles
        .as_mut()
        .and_then(|roles| roles.get_mut("coordinator"))
        .unwrap();
    role.account = Some("yard-role-coordinator".to_string());
    role.runner = Some(socket);
    // The role's model, served by Fiber instead of Claude Code.
    let model = role.model_steps()[0].1.get(crate::types::Tier::ALL[0])[0]
        .model
        .clone();
    config.harness.retain(|name, _| name == "fiber");
    config.harness.get_mut("fiber").unwrap().models = vec![model.clone()];
    let said = || {
        let found = checks(&config, None, None).remove(0);
        assert_eq!(found.name, "[roles.coordinator] fiber tool");
        (found.problem, found.note)
    };
    let whose = "in the account yard-role-coordinator";
    let missing = format!("{whose}: no Fiber login for p in the role's own home");
    assert_eq!(said(), (Some(missing), None));
    let clean = format!("clean Fiber home with a login and a hub, {whose}");
    assert_eq!(said(), (None, Some(clean)));
    let fiber = &config.harness["fiber"].program;
    let asked = Message::Tool {
        id: 1,
        harness: "fiber".to_string(),
        program: fiber.clone(),
        models: vec![model],
    };
    assert_eq!(runner.join().unwrap(), [Some(asked.clone()), Some(asked)]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_tool_with_no_passing_check_on_this_host_says_so() {
    let dir = temp_dir("role-tool-unchecked");
    let mut config = with_role(&dir, "true");
    config.jobs.activation_check = Some(vec!["check".to_string()]);
    let store = Store::open(&dir.join("yard.db"), std::sync::Arc::new(SystemClock)).unwrap();
    let me = || -> Result<u32, String> { Ok(unsafe { libc::geteuid() }) };
    let note = |store: Option<&Store>| {
        checks_with_daemon_user(&config, None, store, me)
            .remove(0)
            .note
            .unwrap_or_default()
    };
    assert!(note(Some(&store)).contains("no activation check has passed claude on this host"));
    store
        .tool_passed(&config.service.host, "claude", "2.1.337 (Claude Code)")
        .unwrap();
    assert!(!note(Some(&store)).contains("no activation check has passed"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_role_on_an_account_says_where_no_check_has_passed() {
    let dir = temp_dir("role-tool-account");
    let mut config = with_role(&dir, "true");
    config.jobs.activation_check = Some(vec!["check".to_string()]);
    let digest = "a".repeat(64);
    let role = config
        .roles
        .as_mut()
        .and_then(|roles| roles.get_mut("coordinator"))
        .unwrap();
    role.account = Some("yard-role-coordinator".to_string());
    role.runner = Some(dir.join("no-runner.sock"));
    role.machines.insert(
        "far".to_string(),
        crate::config::RoleMachine {
            account: "yard-role-far".to_string(),
            uid: 1001,
            runner: dir.join("far.sock"),
            policy_digest: digest.clone(),
        },
    );
    let store = Store::open(&dir.join("yard.db"), std::sync::Arc::new(SystemClock)).unwrap();
    let note = |store: &Store| {
        checks_with_daemon_user(&config, None, Some(store), || Err("unused".to_string()))
            .remove(0)
            .note
            .unwrap_or_default()
    };
    let before = note(&store);
    assert!(before.contains("no activation check has passed claude on this host"));
    assert!(before.contains(
        "no activation check has passed claude for account yard-role-far on far: a role placed there is held until one does"
    ));
    // A pass on the other machine, under its own key, clears only that note.
    let far = crate::activations::machine_key("far", "yard-role-far", &digest);
    store
        .tool_passed(&far, "claude", "2.1.337 (Claude Code)")
        .unwrap();
    let after_far = note(&store);
    assert!(after_far.contains("on this host"));
    assert!(!after_far.contains("for account yard-role-far"));
    store
        .tool_passed(&config.service.host, "claude", "2.1.337 (Claude Code)")
        .unwrap();
    assert!(!note(&store).contains("no activation check has passed"));
    let _ = fs::remove_dir_all(&dir);
}
