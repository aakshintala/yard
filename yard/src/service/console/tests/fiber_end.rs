//! A review job on the fiber harness, whose hub runs the session with none
//! of the job's environment (`carries_env = false`), ends with `yard job
//! end` from what its prompt says (t-483). A fake hub stands in for
//! Fiber's: it runs the command the prompt gives in a shell with an empty
//! environment, as a session in the hub would.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::ports::job_runner::JobKind;
use crate::service::actor;

const LANE: &str = "yard_lane_testtokenforthefiberhub";
const SESSION: &str = "s_fiber_end";

/// What the fake hub saw of the session it ran.
struct Seen {
    prompt: String,
    /// The token file's mode while the session ran, if it existed.
    mode: Option<u32>,
    /// What the shell printed for the command the prompt gave, if any.
    ran: Option<String>,
}

/// A fake hub at `<home>/run/hub` that serves one turn: it acks `start`,
/// `subscribe` and `prompt`, runs the prompt's ending command with the
/// outcome `approved` and an empty list of findings, then completes the
/// turn and exits at `close`.
fn hub(home: &Path, token_file: PathBuf) -> mpsc::Receiver<Seen> {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut out = conn.try_clone().unwrap();
        let mut seq = 0u64;
        let mut send = |out: &mut std::os::unix::net::UnixStream, mut line: Value| {
            if line["kind"] != "command_accepted" {
                seq += 1;
                line["seq"] = json!(seq);
            }
            let _ = writeln!(out, "{line}");
        };
        let hello =
            json!({"kind":"hub_hello","schema_version":1,"payload":{"fiber_version":"0.0.0"}});
        let _ = writeln!(out, "{hello}");
        for line in BufReader::new(conn).lines() {
            let Ok(line) = line else { return };
            let cmd: Value = serde_json::from_str(&line).unwrap();
            let id = cmd["id"].as_str().unwrap().to_string();
            let accept = |result: Value| json!({"kind":"command_accepted","payload":{"command_id":id,"result":result}});
            match cmd["command"].as_str().unwrap() {
                "start" => send(&mut out, accept(json!({"session_id": SESSION}))),
                "subscribe" | "model" => send(&mut out, accept(json!({}))),
                "prompt" => {
                    send(&mut out, accept(Value::Null));
                    let prompt = cmd["args"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    let mode = fs::metadata(&token_file)
                        .ok()
                        .map(|meta| meta.permissions().mode() & 0o777);
                    let ran = run_ending(&prompt);
                    tx.send(Seen { prompt, mode, ran }).unwrap();
                    for line in [
                        json!({"kind":"turn_started","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"input":[{"command_id":id,"content":[],
                            "source":"driver","type":"message"}]}}),
                        json!({"kind":"text_completed","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","action_id":"a_1","payload":{"text":"DONE"}}),
                        json!({"kind":"turn_completed","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"outcome":"completed"}}),
                    ] {
                        send(&mut out, line);
                    }
                }
                "close" => {
                    send(&mut out, accept(Value::Null));
                    send(
                        &mut out,
                        json!({"kind":"fiber_exited","session_id":SESSION,"schema_version":1,
                            "payload":{"exit_code":0,"text":"DONE"}}),
                    );
                }
                _ => {}
            }
        }
    });
    rx
}

/// Run the command the prompt's "Ending this job" section gives, as a
/// session in the hub would: a shell with no environment but `PATH`.
fn run_ending(prompt: &str) -> Option<String> {
    let section = prompt.split("## Ending this job").nth(1)?;
    let block = section.split("```\n").nth(1)?.split("\n```").next()?;
    let script = block
        .replace("<outcome>", "approved")
        .replace("<the form>", r#"{"findings": []}"#);
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(&script)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    Some(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

/// A review job of a claimed ticket, with the lane's token issued for it,
/// and its job dir with an order on the fiber harness that carries the
/// environment as `carries_env` says. The supervisor runs it through a fake
/// hub; what the hub saw, the job dir and the job's id come back.
fn fiber_review(name: &str, carries_env: bool) -> (World, Seen, PathBuf, crate::types::JobId) {
    let world = world_from(
        name,
        Duration::from_secs(5),
        None,
        Some(false),
        &crate::config::testing::text("yard.db"),
    );
    let address = world.config.job_api_url().unwrap();
    let ticket = super::tickets::ticket_n(&world, 1, "example/widgets", "Work", "", None);
    let holder = "run@lane-host";
    world
        .store
        .claim(ticket, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    world
        .store
        .issue_job_token(ticket, holder, &actor::hash(LANE), &job.key)
        .unwrap();

    let dir = world.dir.join("jobs").join(&job.key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": "review", "ticket": ticket, "worktree": world.dir.to_path_buf(), "findings": [],
        "model": "fiber/m", "start_within_secs": null,
        "harness": {"name": "fiber", "program": "fiber", "model": "fiber/m",
            "idle_secs": 30, "tool_idle_secs": 30, "carries_env": carries_env},
    });
    fs::write(dir.join("order.json"), order.to_string()).unwrap();

    // A short home: a socket path has a 103-byte limit.
    let home = PathBuf::from("/tmp").join(format!("yfe-{}-{carries_env}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let seen = hub(
        &home,
        dir.join(crate::ports::job_runner::builtin::TOKEN_FILE),
    );
    // The supervisor's environment, as the runner sets it for a lane job.
    let mut supervisor = Command::new(crate::worker::tests::yard_binary());
    supervisor
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", &job.key);
    crate::ports::job_runner::live::reach_at(&mut supervisor, &address);
    let status = supervisor.status().unwrap();
    let _ = fs::remove_dir_all(&home);
    assert!(
        status.success(),
        "{}",
        fs::read_to_string(dir.join("stderr")).unwrap_or_default()
    );
    let seen = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    (world, seen, dir, job.id)
}

/// Every file the job dir holds, as text.
fn every_file(dir: &Path) -> Vec<(PathBuf, String)> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let text = fs::read(&path).ok()?;
            Some((path, String::from_utf8_lossy(&text).into_owned()))
        })
        .collect()
}

#[test]
fn a_fiber_review_job_ends_with_yard_job_end_from_its_prompt() {
    let (world, seen, dir, job) = fiber_review("fiber-end", false);
    let ran = seen.ran.unwrap_or_else(|| {
        panic!(
            "the prompt gives no command to end the job:\n{}",
            seen.prompt
        )
    });
    assert_eq!(ran.trim(), "recorded", "{}", seen.prompt);
    let handoff = world.store.handoff(job).unwrap().expect("no handoff");
    assert_eq!(handoff.outcome, "approved");
    // The prompt names the program, the key, yardd and the token file.
    let yard = crate::worker::tests::yard_binary();
    let key = dir.file_name().unwrap().to_str().unwrap();
    let token_file = dir.join(crate::ports::job_runner::builtin::TOKEN_FILE);
    for part in [
        yard.display().to_string(),
        key.to_string(),
        world.config.job_api_url().unwrap(),
        token_file.display().to_string(),
    ] {
        assert!(seen.prompt.contains(&part), "{part}: {}", seen.prompt);
    }
    // The file held the token, for its owner only, while the session ran,
    // and is gone at the end.
    assert_eq!(seen.mode, Some(0o600));
    assert!(!token_file.exists());
    // The token's value is in no prompt and no file the job leaves: the
    // session log, the record, the order or its output.
    assert!(!seen.prompt.contains(LANE));
    for (path, text) in every_file(&dir) {
        assert!(!text.contains(LANE), "{}", path.display());
    }
}

#[test]
fn a_job_on_a_harness_that_carries_the_environment_gets_no_token_file_or_lines() {
    let (_world, seen, dir, _job) = fiber_review("fiber-carries", true);
    let key = dir.file_name().unwrap().to_str().unwrap();
    assert!(seen.prompt.starts_with("# Review t-1\n\nReview it.\n"));
    assert!(
        !seen.prompt.contains("## Ending this job"),
        "{}",
        seen.prompt
    );
    assert!(!seen.prompt.contains(key), "{}", seen.prompt);
    assert_eq!(seen.ran, None);
    assert_eq!(seen.mode, None);
    assert!(
        !dir.join(crate::ports::job_runner::builtin::TOKEN_FILE)
            .exists()
    );
}
