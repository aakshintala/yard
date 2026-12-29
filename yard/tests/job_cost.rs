//! t-456: a job's cost reaches the store, per runner, from a recorded usage
//! line. The real `yardd supervise` runs a job on each harness that reports
//! usage: Claude's from a program that plays a recorded stream, Fiber's
//! from a fake hub that plays a recorded one (the files `harness`'s own
//! tests use). The job's result is stored as the conductor stores it, and
//! the row is read back: `cost_usd`, `cost_source` and `harness`.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yard::config::Harness;
use yard::ports::clock::SystemClock;
use yard::ports::job_runner::live::{Harnesses, LiveConfig, LiveJobRunner, Model};
use yard::ports::job_runner::{JobHandle, JobKind, JobRunner, JobState};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::Tier;

use crate::hermetic;

const SESSION: &str = "s_36e63d22c39750e1";

fn streams() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("harness/tests/streams")
}

/// A live runner over the job dirs under `root/state`.
fn runner(root: &Path) -> LiveJobRunner {
    runner_with(root, Default::default(), Default::default())
}

/// A live runner over `models`, with the harnesses of `table`.
fn runner_with(
    root: &Path,
    models: HashMap<(JobKind, Tier), Vec<Model>>,
    table: BTreeMap<String, Harness>,
) -> LiveJobRunner {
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
        path: "/usr/bin:/bin".into(),
        state: root.join("state"),
        briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into(),
        models,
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
        cache_max_gb: None,
        measure_build: false,
        running_test_pattern: None,
        test_report: None,
        job_timeout: None,
        session_keep_days: 60,
        harness: Harnesses {
            table,
            idle_secs: 3600,
            tool_idle_secs: 3600,
            refuse: Vec::new(),
            session_log: Default::default(),
        },
    })
}

/// A fake hub at `<home>/run/hub`: it acks each command and, at the prompt,
/// plays `lines` (`$C` is the prompt's id). With `hold`, it stops after the
/// first line of that kind and waits for recovery to close the session on a
/// new connection; otherwise it sends the stream's `fiber_exited` at `close`.
fn hub(home: &Path, lines: Vec<String>, hold: Option<&'static str>) {
    fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/hub")).unwrap();
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        if hold.is_some() {
            // Recovery is a separate connection; it need not wait for the
            // dead supervisor's original connection to reach EOF.
            std::thread::spawn(move || {
                let Ok((conn, _)) = listener.accept() else {
                    return;
                };
                let mut out = conn.try_clone().unwrap();
                let hello = json!({"kind":"hub_hello","schema_version":1,"payload":{"fiber_version":"0.0.0"}});
                let _ = writeln!(out, "{hello}");
                for line in BufReader::new(conn).lines() {
                    let Ok(line) = line else { return };
                    let cmd: Value = serde_json::from_str(&line).unwrap();
                    let id = cmd["id"].as_str().unwrap();
                    let accepted =
                        json!({"kind":"command_accepted","payload":{"command_id":id,"result":{}}});
                    let _ = writeln!(out, "{accepted}");
                    if cmd["command"] == "close" {
                        let exited = json!({"kind":"fiber_exited","session_id":SESSION,"payload":{"exit_code":0}});
                        let _ = writeln!(out, "{exited}");
                        break;
                    }
                }
            });
        }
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
        let mut exit = None;
        for line in BufReader::new(conn).lines() {
            let Ok(line) = line else { return };
            let cmd: Value = serde_json::from_str(&line).unwrap();
            let id = cmd["id"].as_str().unwrap().to_string();
            let accept = |result: Value| json!({"kind":"command_accepted","payload":{"command_id":id,"result":result}});
            match cmd["command"].as_str().unwrap() {
                "start" => send(&mut out, accept(json!({"session_id": SESSION}))),
                "prompt" => {
                    send(&mut out, accept(Value::Null));
                    for raw in &lines {
                        let value: Value = serde_json::from_str(&raw.replace("$C", &id)).unwrap();
                        if value["kind"] == "fiber_exited" {
                            exit = Some(value);
                            continue;
                        }
                        send(&mut out, value.clone());
                        if hold.is_some_and(|kind| value["kind"] == kind) {
                            break;
                        }
                    }
                }
                "close" => {
                    send(&mut out, accept(Value::Null));
                    if let Some(exit) = exit.take() {
                        send(&mut out, exit);
                    }
                }
                _ => send(&mut out, accept(json!({}))),
            }
        }
    });
}

/// A job dir for `harness` on model `model`, as yardd writes one.
fn job_dir(root: &Path, key: &str, harness: Value, model: &str) -> PathBuf {
    job_dir_of(root, key, "review", harness, model)
}

/// A job dir for a job of `kind` (`review` or `verify`).
fn job_dir_of(root: &Path, key: &str, kind: &str, harness: Value, model: &str) -> PathBuf {
    let dir = root.join("state").join(key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), kind).unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    fs::write(dir.join("prompt.md"), "# Review t-1\n\nReview it.\n").unwrap();
    let order = json!({
        "kind": kind, "ticket": "t-1", "worktree": root, "findings": [],
        "model": model, "start_within_secs": null, "harness": harness,
    });
    fs::write(dir.join("order.json"), order.to_string()).unwrap();
    dir
}

fn supervise(dir: &Path, home: &Path) -> std::process::Child {
    hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .args(["supervise", "--dir"])
        .arg(dir)
        .arg("--builtin")
        .env("FIBER_HOME", home)
        .spawn()
        .unwrap()
}

/// What a job row holds after its result is stored as the conductor stores
/// it: `(cost_usd, cost_source, harness, input_tokens)`.
type Row = (Option<f64>, String, Option<String>, Option<i64>);

fn stored(root: &Path, key: &str, handle: &JobHandle) -> Row {
    stored_as(root, key, handle, JobKind::Review)
}

fn stored_as(root: &Path, key: &str, handle: &JobHandle, kind: JobKind) -> Row {
    let result = runner(root).result(handle).unwrap();
    let store = Store::open(&root.join("yard.db"), Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Review the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, kind).unwrap();
    store
        .finish_job_using(job.id, JobState::Failed, key, result.tokens, &result.usage)
        .unwrap();
    let db = rusqlite::Connection::open(root.join("yard.db")).unwrap();
    db.query_row(
        "SELECT cost_usd, cost_source, harness, input_tokens FROM jobs WHERE id = ?1",
        [job.id.0],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    // Short: the hub's socket path has a 103-byte limit.
    let root = PathBuf::from("/tmp").join(format!("yjc-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

/// A program that plays the recorded Claude stream `stream` (or none).
fn claude(root: &Path, stream: Option<&str>) -> PathBuf {
    let program = root.join("claude");
    let play = match stream {
        Some(name) => format!(
            "cat '{}'",
            streams().join(format!("{name}.stdout")).display()
        ),
        None => "true".to_string(),
    };
    fs::write(
        &program,
        format!("#!/bin/sh\nhead -n 1 > /dev/null\n{play}\n"),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    program
}

fn claude_order(program: &Path, model: &str) -> Value {
    json!({"name": "claude", "program": program, "model": model,
        "idle_secs": 60, "tool_idle_secs": 60, "carries_env": true})
}

fn fiber_order() -> Value {
    json!({"name": "fiber", "program": "fiber",
        "model": "fiber/opencode-go/muse-spark-1.3-contributor",
        "idle_secs": 60, "tool_idle_secs": 60, "carries_env": false})
}

fn fiber_lines() -> Vec<String> {
    fs::read_to_string(streams().join("fiber-clean-end.jsonl"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect()
}

fn ended(root: &Path, key: &str) -> JobHandle {
    let handle = JobHandle(key.to_string());
    runner(root).wait(&handle).unwrap();
    handle
}

/// A Claude job's recorded result line carries a reported cost.
#[test]
fn a_claude_jobs_reported_cost_is_stored() {
    let root = scratch("claude");
    let key = "t-1-review-1-1";
    let program = claude(&root, Some("clean-end"));
    let dir = job_dir(
        &root,
        key,
        claude_order(&program, "claude-haiku-5-5"),
        "claude-haiku-5-5",
    );
    assert!(supervise(&dir, &root).wait().unwrap().success());
    let row = stored(&root, key, &ended(&root, key));
    let _ = fs::remove_dir_all(&root);
    assert_eq!(row.0, Some(0.00446546));
    assert_eq!(row.1, "reported");
    assert_eq!(row.2.as_deref(), Some("claude"));
}

/// A Fiber job's recorded `usage_recorded` and exit lines give its cost.
#[test]
fn a_fiber_jobs_cost_is_stored() {
    let root = scratch("fiber");
    let key = "t-1-review-1-2";
    let dir = job_dir(&root, key, fiber_order(), "fiber/m");
    let home = root.join("h");
    hub(&home, fiber_lines(), None);
    assert!(supervise(&dir, &home).wait().unwrap().success());
    let row = stored(&root, key, &ended(&root, key));
    let _ = fs::remove_dir_all(&root);
    assert_eq!(row.0, Some(0.000603378));
    assert_eq!(row.1, "estimated");
    assert_eq!(row.2.as_deref(), Some("fiber"));
    assert_eq!(row.3, Some(5712));
}

/// t-932: a verify job run through the real supervisor on each harness
/// stores its harness and the usage it reported, as a review job does, and
/// a verify that reported no usage stores no cost with its harness named.
#[test]
fn a_verify_job_on_each_harness_stores_its_harness_and_cost() {
    let root = scratch("verify-claude");
    let key = "t-1-verify-1-1";
    let program = claude(&root, Some("clean-end"));
    let dir = job_dir_of(
        &root,
        key,
        "verify",
        claude_order(&program, "claude-haiku-5-5"),
        "claude-haiku-5-5",
    );
    assert!(supervise(&dir, &root).wait().unwrap().success());
    let claude_row = stored_as(&root, key, &ended(&root, key), JobKind::Verify);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(claude_row.0, Some(0.00446546));
    assert_eq!(claude_row.1, "reported");
    assert_eq!(claude_row.2.as_deref(), Some("claude"));

    let root = scratch("verify-fiber");
    let key = "t-1-verify-1-2";
    let dir = job_dir_of(&root, key, "verify", fiber_order(), "fiber/m");
    let home = root.join("h");
    hub(&home, fiber_lines(), None);
    assert!(supervise(&dir, &home).wait().unwrap().success());
    let fiber_row = stored_as(&root, key, &ended(&root, key), JobKind::Verify);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(fiber_row.0, Some(0.000603378));
    assert_eq!(fiber_row.1, "estimated");
    assert_eq!(fiber_row.2.as_deref(), Some("fiber"));
    assert_eq!(fiber_row.3, Some(5712));

    let root = scratch("verify-none");
    let key = "t-1-verify-1-3";
    let program = claude(&root, None);
    let dir = job_dir_of(
        &root,
        key,
        "verify",
        claude_order(&program, "claude-sonnet-5-5"),
        "claude-sonnet-5-5",
    );
    let _ = supervise(&dir, &root).wait().unwrap();
    let none_row = stored_as(&root, key, &ended(&root, key), JobKind::Verify);
    let _ = fs::remove_dir_all(&root);
    assert_eq!((none_row.0, none_row.1.as_str()), (None, "none"));
    assert_eq!(none_row.2.as_deref(), Some("claude"));
}

/// A run that reported no usage has no cost, even on a priced model: not an
/// estimate of $0.
#[test]
fn a_run_that_reports_no_usage_stores_no_cost_and_its_runner() {
    let root = scratch("none");
    let key = "t-1-review-1-3";
    let program = claude(&root, None);
    let dir = job_dir(
        &root,
        key,
        claude_order(&program, "claude-sonnet-5-5"),
        "claude-sonnet-5-5",
    );
    let _ = supervise(&dir, &root).wait().unwrap();
    let row = stored(&root, key, &ended(&root, key));
    let _ = fs::remove_dir_all(&root);
    assert_eq!(row.0, None);
    assert_eq!(row.1, "none");
    assert_eq!(row.2.as_deref(), Some("claude"));
}

/// A Fiber supervisor killed after the hub reported usage, before the
/// session ended, still has the tokens it incurred.
#[test]
fn a_fiber_job_lost_mid_attempt_keeps_the_usage_the_hub_reported() {
    let root = scratch("lost");
    let key = "t-1-review-1-4";
    let dir = job_dir(&root, key, fiber_order(), "fiber/m");
    let home = root.join("h");
    let order_path = dir.join("order.json");
    let mut order: Value = serde_json::from_slice(&fs::read(&order_path).unwrap()).unwrap();
    order["env"] = json!([["FIBER_HOME", home]]);
    fs::write(&order_path, order.to_string()).unwrap();
    hub(&home, fiber_lines(), Some("usage_recorded"));
    let mut supervisor = supervise(&dir, &home);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !fs::read_to_string(dir.join("events.jsonl")).is_ok_and(|log| log.contains("\"usage\"")) {
        assert!(
            Instant::now() < deadline,
            "no usage line in the session log"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    supervisor.kill().unwrap();
    supervisor.wait().unwrap();
    let row = stored(&root, key, &ended(&root, key));
    let _ = fs::remove_dir_all(&root);
    assert_eq!(row.3, Some(5542));
    assert_eq!(row.2.as_deref(), Some("fiber"));
}

/// D-642-1 through the real supervisor and harness: a build run with the
/// lane's token ends through `yard job end`, so its prompt carries no
/// status instruction and a `STATUS: BLOCKED` line in its text is not read.
/// It ends `Succeeded` with no form, which the conductor reads as
/// `no_result` (`tests/job_end/`); a review-less job with no token, which
/// reports through the line, is told to and has the line read.
#[test]
fn a_form_ending_job_gets_no_status_instruction_and_its_status_line_is_not_read() {
    let play = |name: &str, token: Option<&str>| {
        let root = scratch(name);
        let key = "t-1-build-1-1";
        let blocked = fs::read_to_string(streams().join("clean-end.stdout"))
            .unwrap()
            .replace("STATUS: DONE", "STATUS: BLOCKED");
        fs::write(root.join("played"), blocked).unwrap();
        let program = root.join("claude");
        // The harness holds standard input open until the turn ends, so
        // the script reads only the prompt's one stream-json line. Not
        // `timeout`: stock macOS has none, and the prompt was left empty.
        let script = format!(
            "#!/bin/sh\nhead -n 1 > '{}'\ncat '{}'\n",
            root.join("prompt").display(),
            root.join("played").display()
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let dir = root.join("state").join(key);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("kind"), "build").unwrap();
        fs::write(dir.join("findings"), "[]").unwrap();
        fs::write(dir.join("prompt.md"), "# Build t-1\n\nBuild it.\n").unwrap();
        let order = json!({
            "kind": "build", "ticket": "t-1", "worktree": root, "findings": [],
            "model": "claude-haiku-5-5", "start_within_secs": null,
            "harness": claude_order(&program, "claude-haiku-5-5"),
        });
        fs::write(dir.join("order.json"), order.to_string()).unwrap();
        let mut command = hermetic::command(env!("CARGO_BIN_EXE_yardd"));
        command
            .args(["supervise", "--dir"])
            .arg(&dir)
            .arg("--builtin")
            .env_remove("YARD_TOKEN");
        if let Some(token) = token {
            command.env("YARD_TOKEN", token);
        }
        assert!(command.status().unwrap().success());
        let state = runner(&root).wait(&ended(&root, key)).unwrap();
        let prompt = fs::read_to_string(root.join("prompt")).unwrap();
        let _ = fs::remove_dir_all(&root);
        (state, prompt)
    };

    let (state, prompt) = play("formend", Some("yard_lane_secret"));
    assert_eq!(state, JobState::Succeeded);
    assert!(!prompt.contains("STATUS:"), "{prompt}");

    let (state, prompt) = play("lineend", None);
    assert_eq!(state, JobState::Failed);
    assert!(prompt.contains("STATUS: NEEDS_CONTEXT."), "{prompt}");
}

/// t-932: a review job whose model was picked and recorded, then ended
/// because the runner was never asked to start it, still reads as a job
/// that named a model. It must record its harness and a cost, or say the
/// cost is unknown: today both are null.
#[test]
fn a_review_job_with_a_picked_model_that_never_started_records_a_harness() {
    use yard::ports::job_runner::JobModel;
    use yard::store::Held;
    let root = scratch("unstarted");
    let store = Store::open(&root.join("yard.db"), Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Review the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let lease = Duration::from_secs(60);
    store.claim(ticket, "host", lease).unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap();
    store
        .set_job_model(
            job.id,
            &JobModel::of("claude-haiku-5-5", "claude"),
            Tier::Normal,
        )
        .unwrap();
    let held = Held {
        ticket,
        holder: "host",
        lease,
    };
    store
        .end_unstarted_job(held, &job.key, "not started")
        .unwrap();
    let db = rusqlite::Connection::open(root.join("yard.db")).unwrap();
    let row: (Option<String>, Option<String>, Option<f64>, String) = db
        .query_row(
            "SELECT model, harness, cost_usd, cost_source FROM jobs WHERE id = ?1",
            [job.id.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    let _ = fs::remove_dir_all(&root);
    assert_eq!(row.0.as_deref(), Some("claude-haiku-5-5"));
    assert!(row.1.is_some(), "model set, harness null: {row:?}");
}

/// t-932: a review or verify job whose model the real picker chose on either
/// harness, ended before its runner reported, keeps the harness the pick
/// named, and its cost reads as unknown: `cost_usd` null with `cost_source`
/// `none`. The pick runs through `LiveJobRunner`, not a hand-made model.
#[test]
fn a_review_and_a_verify_job_on_each_harness_keep_the_picked_harness() {
    use yard::ports::job_runner::{JobSpec, LaneJob, QuotaView};
    use yard::store::Held;
    let root = scratch("picked");
    let entry = |model: &str, harness: &str| Model {
        model: model.to_string(),
        effort: None,
        family: model.to_string(),
        provider: format!("model:{model}"),
        quota_key: None,
        harness: Some(harness.to_string()),
        equal: false,
    };
    let harness = |prefix: &str| Harness {
        program: "true".to_string(),
        models: vec![prefix.to_string()],
        carries_env: true,
        cache_ttl_minutes: None,
    };
    let mut models = HashMap::new();
    for kind in [JobKind::Review, JobKind::Verify] {
        let list = vec![
            entry("claude-haiku-5-5", "claude"),
            entry("fiber/m", "fiber"),
        ];
        models.insert((kind, Tier::Normal), list);
    }
    let table = BTreeMap::from([
        ("claude".to_string(), harness("claude-")),
        ("fiber".to_string(), harness("fiber/")),
    ]);
    let runner = runner_with(&root, models, table);
    let store = Store::open(&root.join("yard.db"), Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Review the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let lease = Duration::from_secs(60);
    store.claim(ticket, "host", lease).unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let db = rusqlite::Connection::open(root.join("yard.db")).unwrap();
    let mut rows = Vec::new();
    for kind in [JobKind::Review, JobKind::Verify] {
        // Marking one harness out leaves the pick the other's entry.
        for (harness, skip) in [("claude", "fiber"), ("fiber", "claude")] {
            let tier = Tier::Normal;
            let spec = JobSpec {
                edit: false,
                ticket,
                ticket_kind: TicketKind::Task,
                kind,
                worktree: root.join("worktree"),
                brief: "Add the widget".to_string(),
                revision: 1,
                findings: Vec::new(),
                authors: Vec::new(),
                family_preference: None,
                builder: None,
                tier,
                repair: None,
                check_log: None,
                conflict: None,
                merge_review: None,
                activation: None,
                docs: String::new(),
                not_harness: vec![skip.to_string()],
                token: None,
                quota: QuotaView::default(),
                models: None,
                head: None,
                slot: None,
                command: None,
                builds: None,
                lane: LaneJob::default(),
                token_limit: None,
                build_only: false,
                failed_first: Vec::new(),
                compare_base: false,
            };
            let picked = runner.pick(&spec).unwrap().chosen.unwrap();
            let job = store.new_job(run, ticket, kind).unwrap();
            store.set_job_model(job.id, &picked, tier).unwrap();
            let held = Held {
                ticket,
                holder: "host",
                lease,
            };
            store
                .end_unstarted_job(held, &job.key, "not started")
                .unwrap();
            let row: (Option<String>, Option<f64>, String) = db
                .query_row(
                    "SELECT harness, cost_usd, cost_source FROM jobs WHERE id = ?1",
                    [job.id.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            rows.push((kind, harness, row));
        }
    }
    let _ = fs::remove_dir_all(&root);
    assert_eq!(rows.len(), 4);
    for (kind, harness, row) in rows {
        assert_eq!(row.0.as_deref(), Some(harness), "{kind:?} on {harness}");
        assert_eq!(
            (row.1, row.2.as_str()),
            (None, "none"),
            "{kind:?} on {harness}"
        );
    }
}
