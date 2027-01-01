//! A review that loses Fiber's hub, on the real runner: `yardd supervise`
//! runs the Fiber harness against a hub that goes away mid-turn, the live
//! runner reads how that ended, and the conductor is given what it read. The
//! other cases of a lost hub (`no_verdict_retries.rs`) script that reading.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;

use serde_json::{Value, json};
use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner};
use yard::ports::job_runner::{JobHandle, JobRunner};

use super::*;

const KEY: &str = "t-1-review-1-1";
const SESSION: &str = "s_lost_hub";

/// A hub at `<home>/run/hub` that starts the prompt's turn, then is gone:
/// its socket is removed and the connection closed.
fn hub_that_goes_away(home: &Path) -> std::thread::JoinHandle<()> {
    let socket = home.join("run/hub");
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        let mut out = conn.try_clone().unwrap();
        let mut send = |line: Value| writeln!(out, "{line}").unwrap();
        send(json!({"kind":"hub_hello","schema_version":1,"payload":{"fiber_version":"0.0.0"}}));
        for line in BufReader::new(conn).lines() {
            let cmd: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let command = cmd["command"].as_str().unwrap();
            let result = match command {
                "start" => json!({"session_id": SESSION}),
                _ => json!({}),
            };
            send(json!({"kind":"command_accepted",
                "payload":{"command_id":cmd["id"],"result":result}}));
            if command == "prompt" {
                send(
                    json!({"kind":"turn_started","session_id":SESSION,"schema_version":1,
                    "seq":1,"turn_id":"t_1","payload":{"input":[{"command_id":cmd["id"],
                    "content":[],"source":"driver","type":"message"}]}}),
                );
                break;
            }
        }
        fs::remove_file(&socket).unwrap();
    })
}

/// A live runner over the job dirs under `root/state`, wired as yardd
/// wires it: its supervisors are `yardd supervise`.
fn runner(root: &Path) -> LiveJobRunner {
    hermetic::no_rustc_wrapper(root);
    LiveJobRunner::new(LiveConfig {
        builds: None,
        lease: None,
        credential_config: None,
        url: None,
        token: None,
        api_url: None,
        own_uid_sends: false,
        send_dir: None,
        sender_uid: None,
        test_threads: 1,
        yard: env!("CARGO_BIN_EXE_yardd").into(),
        // The test's own PATH, as a config's [jobs] path names its toolchain's.
        path: hermetic::path_with(&["git", "sh"]),
        state: root.join("state"),
        briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into(),
        models: Default::default(),
        check: "true".to_string(),
        check_split: None,
        check_tests: None,
        format: None,
        base_branch: "main".to_string(),
        clones: root.join("clones"),
        worktrees: root.join("worktrees"),
        check_tmp: root.join("tmp"),
        check_env: Vec::new(),
        check_timeout: Duration::from_secs(60),
        base_timeout: Duration::from_secs(60),
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        job_timeout: None,
        session_keep_days: 60,
        harness: Harnesses {
            table: Default::default(),
            idle_secs: 3600,
            tool_idle_secs: 3600,
            refuse: Vec::new(),
            session_log: Default::default(),
        },
        cache_max_gb: None,
        measure_build: false,
    })
}

#[test]
fn a_review_that_exits_0_with_empty_text_as_the_hub_goes_is_read_failed_and_retried() {
    let root = hermetic::temp_path("yard-lost-hub");
    let dir = root.join("state").join(KEY);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "review").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": "review", "ticket": "t-1", "worktree": root, "findings": [],
        "model": "fiber/m", "start_within_secs": null,
        "ending": include_str!("../../briefs/ending.md"),
        "harness": {"name": "fiber", "program": "fiber", "model": "fiber/m",
            "idle_secs": 60, "tool_idle_secs": 60, "carries_env": false},
    });
    fs::write(dir.join("order.json"), order.to_string()).unwrap();
    // A short home: a socket path has a 103-byte limit.
    let home = hermetic::temp_path("ylh");
    let hub = hub_that_goes_away(&home);
    hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .args(["supervise", "--dir"])
        .arg(&dir)
        .arg("--builtin")
        .env("FIBER_HOME", &home)
        .env("YARD_TOKEN", "yard_lane_testtokenforlosthub")
        .env("YARD_JOB", KEY)
        .env("YARD_URL", "http://127.0.0.1:9")
        .status()
        .unwrap();
    hub.join().unwrap();

    let live = runner(&root);
    let job = JobHandle(KEY.to_string());
    let state = live.wait(&job).unwrap();
    let result = live.result(&job).unwrap();
    let exit = fs::read_to_string(dir.join("exit")).unwrap();
    let text = fs::read_to_string(&result.log).unwrap();
    let errors = fs::read_to_string(result.errors.as_ref().unwrap()).unwrap();
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(exit, "0", "{errors}");
    assert_eq!(text.trim(), "");
    assert_eq!(state, JobState::Failed, "{errors}");
    assert_eq!(result.output, JobOutput::None);
    assert!(!result.cut);
    assert!(
        result
            .usage
            .failure
            .as_deref()
            .unwrap_or_default()
            .contains("cannot connect to hub socket"),
        "failure: {:?}",
        result.usage.failure
    );

    // The conductor, given that reading, retries the review once.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script_text(JobKind::Review, state, result.output, &text);
    world.jobs.script_errors(JobKind::Review, &errors);
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.jobs.hub_asked(), 1, "{errors}");
    assert_eq!(count(&world, JobKind::Review), 2);
    assert_eq!(retries(&world, ticket).len(), 1);
}
