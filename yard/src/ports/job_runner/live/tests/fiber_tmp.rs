//! Fiber activation launch and resume through a fake hub, never a model.

use super::temp_dirs::activation;
use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};

const SESSION: &str = "s_role";

fn assert_role_rules(path: &Path) {
    let rules = fs::read_to_string(path).unwrap();
    let actual: Vec<Value> = rules
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let expected = [
        "post",
        "read",
        "react",
        "topic",
        "work",
        "resolve",
        "ticket",
        "note",
        "answer",
        "park",
        "unpark",
        "settle",
        "finding",
        "decision",
        "approve",
        "commitment",
        "journal",
        "lesson",
        "entry",
        "report",
        "shelf",
        "card",
        "page",
        "activation",
        "session list",
        "session show",
        "session search",
        "job show",
        "job wait",
        "status",
        "waits",
        "stats",
        "search",
        "query",
        "find",
        "guide",
        "skill",
        "help",
    ];
    let expected: Vec<Value> = expected
        .iter()
        .map(|command| {
            json!({
                "decision": "allow", "tool": "shell", "prefix": format!("yard {command}")
            })
        })
        .collect();
    assert_eq!(actual, expected);
}

/// A clean role home, which a start requires. Keep the first session's
/// environment for its resumes and inspect each activation's identity while
/// its private files still exist. What the hub records goes beside the home,
/// which may hold only what Fiber needs.
fn hub(home: &Path, turns: usize) {
    let extension = home.join("extensions/example");
    fs::create_dir_all(&extension).unwrap();
    fs::write(
        extension.join("extension.json"),
        r#"{"name":"github.com/aakshintala/fiber/providers/example",
            "providers":{"example":[]}}"#,
    )
    .unwrap();
    fs::create_dir_all(home.join("credentials/example")).unwrap();
    fs::write(home.join("credentials/example/label"), "").unwrap();
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let records = home.parent().unwrap().to_path_buf();
    let rules = home.join("rules");
    thread::spawn(move || {
        let env = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        for turn in 1..=turns {
            let (conn, _) = listener.accept().unwrap();
            let mut out = conn.try_clone().unwrap();
            let mut seq = 0;
            let mut send = |mut event: Value| {
                if event["kind"] != "hub_hello" && event["kind"] != "command_accepted" {
                    seq += 1;
                    event["seq"] = json!(seq);
                }
                event["schema_version"] = json!(1);
                event["session_id"] = json!(SESSION);
                writeln!(out, "{event}").unwrap();
            };
            send(json!({"kind":"hub_hello", "payload":{"fiber_version":"test"}}));
            let mut started = false;
            for line in BufReader::new(conn).lines() {
                let command: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let args = &command["args"];
                let result = match command["command"].as_str().unwrap() {
                    "start" => {
                        started = true;
                        fs::copy(&rules, records.join("start-rules")).unwrap();
                        fs::write(records.join("start.json"), args.to_string()).unwrap();
                        *env.lock().unwrap() = args["env"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter_map(|p| p.as_str()?.split_once('='))
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .collect();
                        json!({"session_id": SESSION})
                    }
                    "subscribe" if !started && args["level"] != "summary" => {
                        fs::copy(&rules, records.join("resume-rules")).unwrap();
                        json!({"last_seq":1})
                    }
                    _ => json!({}),
                };
                send(
                    json!({"kind":"command_accepted", "payload":{"command_id":command["id"],"result":result}}),
                );
                match command["command"].as_str().unwrap() {
                    "subscribe" if !started && args["level"] != "summary" => {
                        send(json!({"kind":"session_started", "payload":{"supervised":true}}))
                    }
                    "prompt" => {
                        let env = env.lock().unwrap().clone();
                        let startup = env.iter().find(|(k, _)| k == "BASH_ENV").unwrap().1.clone();
                        let target =
                            fs::canonicalize(Path::new(&startup).parent().unwrap()).unwrap();
                        let token_mode = fs::metadata(target.join("token"))
                            .unwrap()
                            .permissions()
                            .mode()
                            & 0o777;
                        let env_mode = fs::metadata(target.join("role-env"))
                            .unwrap()
                            .permissions()
                            .mode()
                            & 0o777;
                        let shell = crate::testing::command("bash")
                            .args([
                                "-c",
                                "printf '%s\\n%s\\n%s\\n' \"$YARD_TOKEN\" \"$YARD_ACTIVATION\" \"$YARD_FIBER_ROLE\"",
                            ])
                            .envs(env)
                            .output()
                            .unwrap();
                        assert!(shell.status.success());
                        fs::write(
                            records.join(format!("observed-{turn}.json")),
                            json!({
                                "shell": String::from_utf8(shell.stdout).unwrap(),
                                "target": target, "token_mode": token_mode, "env_mode": env_mode,
                            })
                            .to_string(),
                        )
                        .unwrap();
                        send(
                            json!({"kind":"turn_started", "turn_id":"t_1", "payload":{"input":[{"command_id":command["id"],"source":"driver","type":"message","content":[{"type":"text","text":"go"}]}]}}),
                        );
                        send(
                            json!({"kind":"text_completed", "turn_id":"t_1", "action_id":"a_1", "payload":{"text":"STATUS: DONE"}}),
                        );
                        send(
                            json!({"kind":"turn_completed", "turn_id":"t_1", "payload":{"outcome":"completed"}}),
                        );
                    }
                    "close" => {
                        send(
                            json!({"kind":"fiber_exited", "payload":{"exit_code":0,"final_action_id":"a_1","text":"STATUS: DONE"}}),
                        );
                        break;
                    }
                    _ => {}
                }
            }
        }
    });
}

fn runner(setup: &Setup, account: &Path) -> LiveJobRunner {
    let mut config = setup.config();
    let mut entry = config.harness.table.remove("claude").unwrap();
    entry.carries_env = false;
    config.harness.table.insert("fiber".to_string(), entry);
    let yard = setup.bin("yard-fiber-role");
    fs::write(&yard, format!("#!/bin/sh\nunset YARD_JOB\nexport HOME='{}' FIBER_HOME='{}/wrong-home'\nexec '{}' \"$@\"\n", account.display(), account.display(), config.yard.display())).unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();
    config.yard = yard;
    LiveJobRunner::new(config)
}

#[test]
fn a_fiber_activation_and_resume_use_the_current_private_identity() {
    let setup = Setup::new("fiber-role-launch");
    let account = setup.root.join("account");
    let home = account.join(".fiber");
    hub(&home, 2);
    let runner = runner(&setup, &account);
    let first_key = "t-0-activation-1000-9";
    let first = runner
        .start(first_key, &activation(&setup, 9, "first-role-token"))
        .unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    let rules = home.join("rules");
    assert_role_rules(&rules);
    assert_role_rules(&account.join("start-rules"));
    fs::remove_file(&rules).unwrap();
    let first_dir = setup.job_dir(first_key);
    let start: Value =
        serde_json::from_slice(&fs::read(account.join("start.json")).unwrap()).unwrap();
    let env = start["env"].as_array().unwrap();
    let session = fs::read_to_string(first_dir.join("fiber-session-env")).unwrap();
    assert!(env.contains(&json!(format!("BASH_ENV={session}/role-env"))));
    assert!(!start.to_string().contains("first-role-token"));
    assert!(!start.to_string().contains("YARD_ACTIVATION="));
    assert!(
        start["overrides"]
            .as_array()
            .unwrap()
            .contains(&json!("reviewer.enabled=true"))
    );
    assert!(
        start["overrides"]
            .as_array()
            .unwrap()
            .contains(&json!("sandbox.enabled=true"))
    );
    let one: Value =
        serde_json::from_slice(&fs::read(account.join("observed-1.json")).unwrap()).unwrap();
    assert_eq!(one["shell"], "first-role-token\n9\n1\n");
    assert_eq!(one["target"], json!(fs::canonicalize(&first_dir).unwrap()));
    assert_eq!(
        (one["token_mode"].as_u64(), one["env_mode"].as_u64()),
        (Some(0o600), Some(0o600))
    );
    assert!(!first_dir.join("token").exists());
    let second_key = "t-0-activation-1000-10";
    let second = runner
        .resume(
            second_key,
            &first,
            &activation(&setup, 10, "second-role-token"),
            "continue",
        )
        .unwrap();
    assert_eq!(runner.wait(&second).unwrap(), JobState::Succeeded);
    assert_role_rules(&rules);
    assert_role_rules(&account.join("resume-rules"));
    let second_dir = setup.job_dir(second_key);
    assert_eq!(
        fs::read_to_string(second_dir.join("fiber-session-env")).unwrap(),
        session
    );
    let two: Value =
        serde_json::from_slice(&fs::read(account.join("observed-2.json")).unwrap()).unwrap();
    assert_eq!(two["shell"], "second-role-token\n10\n1\n");
    assert_eq!(two["target"], json!(fs::canonicalize(&second_dir).unwrap()));
    assert_eq!(
        (two["token_mode"].as_u64(), two["env_mode"].as_u64()),
        (Some(0o600), Some(0o600))
    );
    assert!(!second_dir.join("token").exists());

    fs::write(&rules, "tampered rules\n").unwrap();
    let third_key = "t-0-activation-1000-11";
    let third = runner
        .resume(
            third_key,
            &second,
            &activation(&setup, 11, "third-role-token"),
            "continue",
        )
        .unwrap();
    assert_eq!(runner.wait(&third).unwrap(), JobState::Failed);
    let error = fs::read_to_string(setup.job_dir(third_key).join("stderr")).unwrap();
    assert!(error.contains(&rules.display().to_string()), "{error}");
    assert_eq!(fs::read_to_string(&rules).unwrap(), "tampered rules\n");
}

#[test]
fn resuming_without_the_conversation_environment_is_refused() {
    let setup = Setup::new("fiber-role-no-environment");
    let account = setup.root.join("account");
    hub(&account.join(".fiber"), 1);
    let runner = runner(&setup, &account);
    let first_key = "t-0-activation-1000-9";
    let first = runner
        .start(first_key, &activation(&setup, 9, "first-role-token"))
        .unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Succeeded);
    fs::remove_file(setup.job_dir(first_key).join("fiber-session-env")).unwrap();
    let next_key = "t-0-activation-1000-10";
    let next = runner
        .resume(
            next_key,
            &first,
            &activation(&setup, 10, "second-role-token"),
            "continue",
        )
        .unwrap();
    assert_eq!(runner.wait(&next).unwrap(), JobState::Failed);
    let error = fs::read_to_string(setup.job_dir(next_key).join("stderr")).unwrap();
    assert!(error.contains("no activation environment"), "{error}");
    assert!(!setup.job_dir(next_key).join("role-env").exists());
}
