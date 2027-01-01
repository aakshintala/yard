//! Deploy engine tests: config checks and workers keep/undo safety.
use std::os::unix::fs::PermissionsExt;

use super::*;

/// A `yard` that runs `script`.
fn yard(dir: &Path, script: &str) -> PathBuf {
    let path = dir.join("yard");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Prevent keeping an unverified build, losing restart checks, or telling the
/// chief that a failed/timed-out verification passed. Ordinary deploys still
/// accept a returned host and undo a missing one without any verification I/O.
#[test]
fn workers_deadline_keeps_a_reconnected_fallback_but_undoes_a_missing_host() {
    use crate::ports::job_runner::remote::Connection;
    use crate::store::testing::store;
    use crate::testing::TempDir;
    use crate::update_helper::Helper;
    use std::net::{TcpListener, TcpStream};

    for (connected, mode, expected) in [
        (true, "ordinary", DeployEnding::Keep),
        (false, "ordinary", DeployEnding::Undo),
        (true, "pass", DeployEnding::Keep),
        (true, "fail", DeployEnding::Undo),
        (true, "panic", DeployEnding::Undo),
        (true, "timeout", DeployEnding::Undo),
        (true, "restart", DeployEnding::Keep),
        (true, "keep_restart", DeployEnding::Keep),
    ] {
        let dir = TempDir::new("deploy-run", if connected { "back" } else { "missing" });
        let mut config =
            Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
        let host = config.hosts.keys().next().unwrap().clone();
        config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
        config.service.host = "own-host".to_string();
        let (store, clock) = store();
        let deploy = store
            .begin_deploy("abc123", std::slice::from_ref(&host))
            .unwrap()
            .unwrap();
        store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
        let id = store.deploy_request(deploy.id).unwrap().unwrap();
        let helper = Helper {
            dir: dir.path().to_path_buf(),
            ..Helper::default()
        };
        let answer = |id: &str, action: &str, outcome: &str| {
            serde_json::json!({
                "id": id, "action": action, "commit": "abc123", "outcome": outcome,
                "reason": "", "running": "abc123", "from": null, "to": null,
            })
        };
        std::fs::write(
            helper.result_file(),
            answer(&id, "previous", "answering").to_string(),
        )
        .unwrap();
        let shared = Arc::new(Shared::new(1));
        shared.helpers.set(helper, "abc123", "token");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = None;
        if connected {
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            peer = Some(listener.accept().unwrap());
            assert!(
                shared
                    .workers
                    .insert(Arc::new(Connection::new(&host, stream)))
            );
        }
        let fallback: Answer =
            serde_json::from_value(answer(&format!("{id}-install"), "install", "installed"))
                .unwrap();
        shared.helpers.registered_install(&host, fallback.clone());
        shared.helpers.registered_install(&host, fallback);
        if mode == "ordinary" {
            clock.advance(Duration::from_secs(301));
        }
        let mut engine = Engine::new(
            Live::from(config.clone()),
            dir.path().join("yard.toml"),
            clock.clone(),
            shared.clone(),
        );
        let (release, wait) = std::sync::mpsc::channel();
        let (started, starts) = std::sync::mpsc::channel();
        let wait = Arc::new(std::sync::Mutex::new(wait));
        if mode != "ordinary" {
            crate::store::testing::execute(
                &store,
                "UPDATE ticket_state_version SET unchecked = 1",
                [],
            );
            engine.verify = Arc::new(move |cancelled| {
                started.send(cancelled).unwrap();
                wait.lock().unwrap().recv().unwrap();
                assert_ne!(mode, "panic", "stand-in verification panicked");
                if mode == "fail" {
                    Err("t-42 still differs".to_string())
                } else {
                    Ok(super::super::verification::Report {
                        checked: 7,
                        rebuilt: vec!["t-42".to_string()],
                    })
                }
            });
        }
        engine
            .workers(&store, &config, &store.deploy().unwrap().unwrap())
            .unwrap();
        if mode != "ordinary" {
            let cancelled = starts.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(store.deploy().unwrap().unwrap().ending, None);
            let status = super::super::status(&config, &store, &shared, clock.as_ref()).unwrap();
            assert!(status.text.contains("waits on state verification"));
            if mode == "restart" {
                let verify = engine.verify.clone();
                drop(engine);
                assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
                engine = Engine::new(
                    Live::from(config.clone()),
                    dir.path().join("yard.toml"),
                    clock.clone(),
                    shared.clone(),
                );
                engine.verify = verify;
                engine
                    .workers(&store, &config, &store.deploy().unwrap().unwrap())
                    .unwrap();
                assert_eq!(store.deploy().unwrap().unwrap().ending, None);
                let fresh = starts.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(!fresh.load(std::sync::atomic::Ordering::Acquire));
                release.send(()).unwrap();
            }
            if mode == "timeout" {
                clock.advance(Duration::from_secs(300));
                // Enforce the deadline while the verifier is still blocked;
                // releasing first would race a legitimately ready result.
                engine
                    .workers(&store, &config, &store.deploy().unwrap().unwrap())
                    .unwrap();
                assert_eq!(
                    store.deploy().unwrap().unwrap().ending,
                    Some(DeployEnding::Undo)
                );
            }
            release.send(()).unwrap();
            let limit = std::time::Instant::now() + Duration::from_secs(5);
            while store.deploy().unwrap().unwrap().ending.is_none() {
                assert!(std::time::Instant::now() < limit);
                engine
                    .workers(&store, &config, &store.deploy().unwrap().unwrap())
                    .unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(store.deploy().unwrap().unwrap().ending, Some(expected));
            if mode == "timeout" {
                assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
            }
            assert_eq!(
                super::super::verification::read(&config.database, deploy.id + 1).unwrap(),
                None
            );
            let result = super::super::verification::read(&config.database, deploy.id)
                .unwrap()
                .unwrap();
            let report = super::super::verification::describe(&result);
            if mode == "keep_restart" {
                // yardd stops before the helper has acted on the keep.
                drop(engine);
                engine = Engine::new(
                    Live::from(config.clone()),
                    dir.path().join("yard.toml"),
                    clock.clone(),
                    shared.clone(),
                );
                engine.verify = Arc::new(|_| Err("t-42 differs now".to_string()));
                let limit = std::time::Instant::now() + Duration::from_secs(5);
                while store.deploy().unwrap().unwrap().ending == Some(DeployEnding::Keep) {
                    assert!(
                        std::time::Instant::now() < limit,
                        "keep was not checked again"
                    );
                    engine
                        .workers(&store, &config, &store.deploy().unwrap().unwrap())
                        .unwrap();
                    std::thread::sleep(Duration::from_millis(1));
                }
                let now = store.deploy().unwrap().unwrap();
                assert_eq!(now.ending, Some(DeployEnding::Undo));
                assert!(store.state_unchecked().unwrap());
            } else if expected == DeployEnding::Keep {
                assert_eq!(
                    report,
                    "State verification passed: 7 checked; rebuilt: t-42."
                );
                store.deploy_step(deploy.id, DeployStep::Caps).unwrap();
                drop(engine);
                engine = Engine::new(
                    Live::from(config.clone()),
                    dir.path().join("yard.toml"),
                    clock.clone(),
                    shared.clone(),
                );
                let status =
                    super::super::status(&config, &store, &shared, clock.as_ref()).unwrap();
                assert!(status.text.contains(&report));
                engine
                    .finish(&store, &config, &store.deploy().unwrap().unwrap())
                    .unwrap();
                let posts = store
                    .read_posts(&crate::store::PostFilter {
                        addressee: config.chief().unwrap_or(OWNER),
                        after: 0,
                        kind: None,
                        open_questions: false,
                    })
                    .unwrap();
                assert!(posts.iter().any(|post| {
                    format!(
                        "{}{}",
                        post.body,
                        post.detail.as_deref().unwrap_or_default()
                    )
                    .contains(&report)
                }));
            } else {
                assert!(report.contains(if mode == "fail" {
                    "t-42 still differs"
                } else if mode == "panic" {
                    "without a result"
                } else {
                    "deadline"
                }));
            }
        }
        if mode == "ordinary" {
            assert_eq!(
                super::super::verification::read(&config.database, deploy.id).unwrap(),
                None
            );
        }
        if mode == "ordinary" || expected == DeployEnding::Undo {
            assert_eq!(store.deploy().unwrap().unwrap().ending, Some(expected));
        }
        drop(peer);
    }
}

#[test]
fn a_check_that_printed_its_alerts_is_taken_from_any_build() {
    let dir = crate::testing::TempDir::new("deploy-run", "check");
    let check = |script: &str, limit| {
        config_check(
            &yard(dir.path(), script),
            Path::new("yard.toml"),
            Duration::from_millis(limit),
        )
    };
    let asked = r#"[ "$*" = "--json --config yard.toml config check" ] || exit 9"#;
    // The new build's check: its output, and exit 0.
    let new = format!(
        "{asked}\necho '{{\"alerts\":[{{\"repo\":\"example/widgets\",\"key\":\"ci\",\"role\":\"ops\"}}]}}'"
    );
    assert_eq!(check(&new, 60_000), Ok(()));
    // An older build's check, which also printed `changed` and exited 1.
    let older = format!("{asked}\necho '{{\"changed\": [1], \"alerts\": []}}'\nexit 1");
    assert_eq!(check(&older, 60_000), Ok(()));
    let refused = check("echo 'unknown key: lanez' >&2\nexit 2", 60_000);
    assert_eq!(refused, Err("unknown key: lanez".to_string()));
    assert!(
        check("exec sleep 60", 50)
            .unwrap_err()
            .contains("did not end")
    );
    let missing = config_check(&dir.path().join("none"), Path::new("x"), CHECK_LIMIT);
    assert!(missing.unwrap_err().contains("did not start"));
}

/// The line the ending alert gives for a host left out asleep shows its
/// display name, not its key.
#[test]
fn the_ending_alert_names_a_sleeping_host_by_its_display_name() {
    use crate::store::testing::store;
    let key = "alert-sleeper";
    crate::values::host_names::publish([(key.to_string(), Some("Rented 2".to_string()))]);
    let (store, _) = store();
    let deploy = store
        .begin_deploy(
            "0123456789abcdef0123456789abcdef01234567",
            &[key.to_string()],
        )
        .unwrap()
        .unwrap();
    assert!(
        store
            .leave_out_asleep(deploy.id, &[key.to_string()])
            .unwrap()
    );
    let deploy = store.deploy().unwrap().unwrap();
    let line = crate::service::deploy::checks::asleep_line(&deploy).unwrap();
    assert!(line.starts_with("Asleep, so left out: Rented 2."), "{line}");
    crate::values::host_names::publish([(key.to_string(), None)]);
}
