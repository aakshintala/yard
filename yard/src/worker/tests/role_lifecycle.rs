//! The public account-runner protocol fences retries and stale generations.
//! No harness is launched: route refusals must happen before any execution.

use super::role::{Serving, own_uid, role_config};
use super::*;
use crate::worker::protocol::RelayRoute;
use std::os::unix::net::UnixStream;

fn route(config: &WorkerConfig) -> RelayRoute {
    RelayRoute {
        role: "alpha".into(),
        activation: 1,
        key: "t-0-activation-1000-1".into(),
        host: "remote".into(),
        generation: 1,
        uid: own_uid(),
        account: "yard-role-alpha".into(),
        runner: config.runner.to_string_lossy().into_owned(),
        mapping_revision: "mapping-1".into(),
    }
}

fn call(config: &WorkerConfig, route: RelayRoute, call: Message) -> Message {
    let mut stream = UnixStream::connect(&config.runner).unwrap();
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    stream
        .write_all(
            Message::RoleCall {
                id: 42,
                route: Box::new(route),
                call: Box::new(call),
            }
            .line()
            .as_bytes(),
        )
        .unwrap();
    read(&mut BufReader::new(stream)).unwrap().unwrap()
}

#[test]
fn saved_route_survives_runner_restart_and_refuses_redirected_or_unscoped_calls() {
    let dir = temp_dir("lifecycle-route");
    let mut config = role_config(&dir, own_uid());
    config.role.as_mut().unwrap().target = Some(
        serde_json::from_value(serde_json::json!({
            "name": "alpha", "account": "yard-role-alpha", "home": dir.join("home"),
            "policy": dir.join("policy"), "protected": []
        }))
        .unwrap(),
    );
    let saved = route(&config);
    let find = || Message::Find {
        id: 0,
        key: saved.key.clone(),
    };
    let runner = Serving::start(&config);
    let inventory = || Message::RoleInventory {
        id: 0,
        key: saved.key.clone(),
    };
    assert!(
        matches!(call(&config, saved.clone(), inventory()), Message::Reply { id: 42, ok } if ok.is_null())
    );
    // A completed job fixture is inventoried only through its bound role
    // route, not as a lane completion or a caller-supplied different key.
    let job = config.state.join(&saved.key);
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("lock"), "stopped\n").unwrap();
    fs::write(job.join("exit"), "0\n").unwrap();
    let Message::Reply { ok, .. } = call(&config, saved.clone(), inventory()) else {
        panic!("expected role inventory")
    };
    let entry: Option<crate::worker::protocol::JobEntry> = serde_json::from_value(ok).unwrap();
    let entry = entry.unwrap();
    assert_eq!(entry.key, saved.key);
    assert_eq!(entry.state, crate::worker::protocol::JobDirState::Ended);
    fs::remove_dir_all(job).unwrap();
    for _ in 0..2 {
        assert!(
            matches!(call(&config, saved.clone(), find()), Message::Reply { id: 42, ok } if ok.is_null())
        );
    }
    // The account uid must never be allowed to send. The trusted worker
    // validates with Find and posts on the supervisor socket itself.
    assert!(matches!(
        call(
            &config,
            saved.clone(),
            Message::Send {
                id: 0,
                key: saved.key.clone(),
                text: "hello".into()
            }
        ),
        Message::Error { id: 42, .. }
    ));
    runner.stop();
    let runner = Serving::start(&config);
    assert!(
        matches!(call(&config, saved.clone(), find()), Message::Reply { id: 42, ok } if ok.is_null())
    );
    let mut raw = UnixStream::connect(&config.runner).unwrap();
    raw.set_read_timeout(Some(wait::bound())).unwrap();
    raw.write_all(find().with_id(43).line().as_bytes()).unwrap();
    assert!(matches!(
        read(&mut BufReader::new(raw)).unwrap(),
        Some(Message::Error { id: 43, .. })
    ));
    for field in [
        "role",
        "host",
        "generation",
        "uid",
        "account",
        "runner",
        "mapping_revision",
    ] {
        let mut wrong = saved.clone();
        match field {
            "role" => wrong.role = "beta".into(),
            "host" => wrong.host = "elsewhere".into(),
            "generation" => wrong.generation = 2,
            "uid" => wrong.uid += 1,
            "account" => wrong.account = "another-account".into(),
            "runner" => wrong.runner = "another.sock".into(),
            _ => wrong.mapping_revision = "mapping-2".into(),
        }
        assert!(
            matches!(call(&config, wrong, find()), Message::Error { id: 42, .. }),
            "{field}"
        );
    }
    for forbidden in [
        Message::Jobs { id: 0 },
        Message::Find {
            id: 0,
            key: "t-0-activation-1000-2".into(),
        },
        Message::Cancel {
            id: 0,
            key: saved.key.clone(),
            kind: JobKind::Build,
        },
        Message::RoleCall {
            id: 0,
            route: Box::new(saved.clone()),
            call: Box::new(find()),
        },
    ] {
        assert!(matches!(
            call(&config, saved.clone(), forbidden),
            Message::Error { id: 42, .. }
        ));
    }
    runner.stop();
}
