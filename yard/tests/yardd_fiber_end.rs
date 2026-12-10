//! A Fiber job whose supervisor the real `yardd` runs, as yardd starts the
//! supervisors of its in-process jobs (`yardd supervise`), on a harness that
//! gives its session none of the job's environment (t-483). The prompt
//! names the `yard` CLI beside `yardd`, which has the `job end` command
//! yardd lacks. Killed while its session runs, the supervisor leaves the
//! token file, and the runner's recovery removes it before it records the
//! job `lost`. A fake hub stands in for Fiber's.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner};
use yard::ports::job_runner::{JobHandle, JobRunner, JobState};

const LANE: &str = "yard_lane_testtokenforyarddfiber";
const KEY: &str = "t-1-review-1-1";
const SESSION: &str = "s_yardd_fiber";

/// A fake hub at `<home>/run/hub` that acks `start`, `subscribe`, `model`
/// and `prompt`, sends the prompt and the token file's mode back, starts the
/// turn and never ends it.
fn hub(home: &Path, token_file: PathBuf) -> mpsc::Receiver<(String, Option<u32>)> {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut out = conn.try_clone().unwrap();
        let mut seq = 0u64;
        let mut send = |out: &mut UnixStream, mut line: Value| {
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
                "prompt" => {
                    send(&mut out, accept(Value::Null));
                    let prompt = cmd["args"]["content"][0]["text"].as_str().unwrap();
                    let mode = fs::metadata(&token_file)
                        .ok()
                        .map(|meta| meta.permissions().mode() & 0o777);
                    tx.send((prompt.to_string(), mode)).unwrap();
                    send(
                        &mut out,
                        json!({"kind":"turn_started","session_id":SESSION,"schema_version":1,
                            "turn_id":"t_1","payload":{"input":[{"command_id":id,"content":[],
                            "source":"driver","type":"message"}]}}),
                    );
                }
                _ => send(&mut out, accept(json!({}))),
            }
        }
    });
    rx
}

/// A live runner over the job dirs under `root/state`, wired as yardd
/// wires it: its supervisors are `yardd supervise`.
fn runner(root: &Path) -> LiveJobRunner {
    LiveJobRunner::new(LiveConfig {
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        test_threads: 1,
        yard: env!("CARGO_BIN_EXE_yardd").into(),
        path: None,
        state: root.join("state"),
        briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs"),
        models: Default::default(),
        check: "true".to_string(),
        check_tests: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        running_test_pattern: None,
        job_timeout: None,
        harness: Harnesses {
            table: Default::default(),
            idle_secs: 3600,
            tool_idle_secs: 3600,
            refuse: Vec::new(),
            session_log: Default::default(),
        },
        cache_max_gb: None,
    })
}

#[test]
fn a_fiber_job_under_yardd_names_the_yard_cli_and_its_killed_supervisors_token_goes() {
    let root = std::env::temp_dir().join(format!("yard-yardd-fiber-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("state").join(KEY);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": "review", "ticket": "t-1", "worktree": root, "findings": [],
        "model": "fiber/m", "start_within_secs": null,
        "harness": {"name": "fiber", "program": "fiber", "model": "fiber/m",
            "idle_secs": 3600, "tool_idle_secs": 3600, "carries_env": false},
    });
    fs::write(dir.join("order.json"), order.to_string()).unwrap();
    let token = dir.join("token");
    // A short home: a socket path has a 103-byte limit.
    let home = PathBuf::from("/tmp").join(format!("yyf-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let seen = hub(&home, token.clone());

    let mut supervisor = Command::new(env!("CARGO_BIN_EXE_yardd"))
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", KEY)
        .env("YARD_URL", "http://127.0.0.1:9")
        .env_remove("YARD_CONFIG")
        .spawn()
        .unwrap();
    let (prompt, mode) = seen
        .recv_timeout(Duration::from_secs(30))
        .unwrap_or_else(|_| panic!("{:?}", fs::read_to_string(dir.join("stderr"))));

    // The program the prompt names is the `yard` beside `yardd`, and it has
    // the `job end` command.
    let yardd = PathBuf::from(env!("CARGO_BIN_EXE_yardd"));
    let yard = yardd.with_file_name("yard");
    let command = format!("'{}' job end <outcome> --job '{KEY}'", yard.display());
    assert!(prompt.contains(&command), "{prompt}");
    assert!(
        !prompt.contains(&format!("'{}'", yardd.display())),
        "{prompt}"
    );
    let help = Command::new(&yard).args(["job", "end", "--help"]).output();
    assert!(help.unwrap().status.success());
    assert!(!prompt.contains(LANE));
    assert_eq!(mode, Some(0o600));

    // Killed while the session runs, it leaves the token; recovery removes
    // it and records the job lost.
    supervisor.kill().unwrap();
    supervisor.wait().unwrap();
    assert!(token.exists());
    let state = runner(&root).wait(&JobHandle(KEY.to_string()));
    let exit = fs::read_to_string(dir.join("exit"));
    let left = token.exists();
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(state.unwrap(), JobState::Failed);
    assert_eq!(exit.unwrap(), "lost");
    assert!(!left);
}
