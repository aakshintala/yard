//! Tests of a placed role session's slot hold.
//! Edit when how that hold is kept or freed changes.

use super::*;
use crate::worker::protocol::{CacheCall, Message};
use std::io::BufRead;

const JOB: &str = "t-0-activation-0-1";
const HOST: &str = "second";

/// The next line `yardd` sent the worker.
fn sent(reader: &mut std::io::BufReader<std::net::TcpStream>) -> Message {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

/// The sweep asks the role's own account runner, over the job's saved
/// route, which guards it has: a live guard keeps its hold, and a killed
/// one gives the slot back.
#[test]
fn a_placed_role_hold_lasts_while_its_account_runner_lists_the_guard() {
    let root = crate::testing::TempDir::new("slot", "role-listed");
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, &root).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let shared = crate::service::started(&config, &store, Vec::new()).unwrap();
    shared.slots(HOST).set_cap(1);
    let mut worker = std::io::BufReader::new(connect(&shared, HOST));
    let connection = shared.workers.get(HOST).unwrap();
    let holder = Holder::Role {
        key: JOB.to_string(),
        host: HOST.to_string(),
    };
    let taken = take(
        &config,
        &store,
        &shared,
        holder.clone(),
        JOB,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap()
    .value;
    let key = taken["key"].as_str().unwrap().to_string();
    claim(&config, &store, &shared, holder, &key, Some(7)).unwrap();
    let mark = serde_json::json!({
        "account": "yard-role-surveyor",
        "socket": "role.sock",
        "remote": {
            "policy_digest": "0".repeat(64),
            "route": {
                "role": "surveyor", "activation": 1, "key": JOB, "host": HOST,
                "generation": 1, "uid": 7, "account": "yard-role-surveyor",
                "runner": "role.sock", "mapping_revision": "mapping-1",
            },
        },
    });
    let dir = config.jobs.state.join(JOB);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("runner"), mark.to_string()).unwrap();
    let hold = store.slot_holds(HOST).unwrap().remove(0);

    // The guard the account runner finds in its own state folder.
    let state = root.join("role-state");
    let mut guard = crate::testing::command("sleep").arg("60").spawn().unwrap();
    slots::mark_guard(&state, &key, &[guard.id()]).unwrap();
    for (killed, kept) in [(false, Some(1)), (true, None)] {
        if killed {
            guard.kill().unwrap();
            guard.wait().unwrap();
        }
        std::thread::scope(|scope| {
            scope.spawn(|| crate::service::daemon::drop_if_unlisted(&config, &shared, &hold));
            let Message::RoleCall { id, route, call } = sent(&mut worker) else {
                panic!("not a role call");
            };
            assert_eq!(route.key, JOB);
            assert!(matches!(
                *call,
                Message::Cache {
                    call: CacheCall::Guards,
                    ..
                }
            ));
            connection.receive(Message::Reply {
                id,
                ok: serde_json::json!(slots::running_guards(&state).unwrap()),
            });
        });
        assert_eq!(shared.slots(HOST).number(&key), kept);
    }
    assert!(store.slot_holds(HOST).unwrap().is_empty());
}

#[test]
fn a_placed_role_hold_is_freed_at_its_deadline() {
    let root = crate::testing::TempDir::new("slot", "role-deadline");
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, &root).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let shared = crate::service::started(&config, &store, Vec::new()).unwrap();
    shared.slots(HOST).set_cap(1);
    let holder = Holder::Role {
        key: JOB.to_string(),
        host: HOST.to_string(),
    };
    let taken = take(
        &config,
        &store,
        &shared,
        holder.clone(),
        JOB,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap()
    .value;
    let key = taken["key"].as_str().unwrap().to_string();
    claim(&config, &store, &shared, holder, &key, Some(7)).unwrap();
    store.extend_slot_hold(&key, 1).unwrap();

    shared.slots(HOST).sweep_holds_now();

    // The ledger records the expiry on a thread of its own.
    let limit = std::time::Instant::now() + Duration::from_secs(30);
    while shared.slots(HOST).number(&key).is_some() {
        assert!(std::time::Instant::now() < limit, "the slot is still held");
        std::thread::sleep(Duration::from_millis(10));
        shared.slots(HOST).sweep_holds_now();
    }
    assert!(store.slot_holds(HOST).unwrap().is_empty());
}
