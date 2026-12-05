//! Holding a run: a stand-in program plays recorded streams, so no model is
//! started.

use harness::{Driver, Ended, Handle, Spec, Usage};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A scratch directory with a stand-in harness. Attempt N prints
/// `N.stdout`, writes its argv to `N.argv` and `$PROBE` to `N.env`, then
/// runs `N.sh` when there is one.
fn fake() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "harness-run-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake-claude");
    std::fs::write(
        &script,
        r#"#!/bin/sh
d="$(dirname "$0")"
n=$(( $(cat "$d/count" 2>/dev/null || echo 0) + 1 ))
echo $n > "$d/count"
printf '%s\n' "$@" > "$d/$n.argv"
printf '%s' "${PROBE:-}" > "$d/$n.env"
[ -f "$d/$n.stdout" ] && cat "$d/$n.stdout"
[ -f "$d/$n.sh" ] && . "$d/$n.sh"
exit 0
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Claude,
        program: dir.join("fake-claude").display().to_string(),
        cwd: dir.to_path_buf(),
        model: "claude-sonnet-5-5".into(),
        prompt: "do it".into(),
        env: vec![("PROBE".into(), "job-1".into())],
        resume: None,
        idle: Duration::from_secs(30),
        tool_idle: Duration::from_secs(30),
        deadline: None,
        grace: Duration::from_secs(2),
    }
}

fn stream(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/streams/{name}.stdout")),
    )
    .unwrap()
}

#[test]
fn a_clean_run_reports_the_harness_cost_and_carries_the_env() {
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    let mut events = 0;
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| events += 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(done.retries, 0);
    assert_eq!(done.cost_usd, Some(0.00446546));
    assert!(!done.cost_estimated);
    assert!(events >= 3);
    assert_eq!(std::fs::read_to_string(dir.join("1.env")).unwrap(), "job-1");
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(argv.contains("--session-id\n"), "{argv}");
    assert!(argv.contains("STATUS: NEEDS_CONTEXT."), "{argv}");
}

/// A 529 is resumed once; usage adds up over both attempts and the cost
/// becomes an estimate when an attempt reported none.
#[test]
fn a_passing_failure_is_resumed_and_usage_summed() {
    let dir = fake();
    std::fs::write(
        dir.join("1.stdout"),
        concat!(
            r#"{"type":"system","subtype":"init","session_id":"s-1","model":"claude-sonnet-5-5","claude_code_version":"2.1.337"}"#,
            "\n",
            r#"{"type":"result","is_error":true,"result":"API Error: 529 Overloaded","api_error_status":529,"session_id":"s-1","usage":{"input_tokens":10,"output_tokens":5}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("2.stdout"), stream("resumed")).unwrap();
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    assert_eq!(done.retries, 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(
        done.usage,
        Usage {
            input: 12,
            output: 21,
            cache_read: 30092,
            cache_write: 623
        }
    );
    assert!(done.cost_estimated);
    assert!(done.cost_usd.unwrap() > 0.0);
    let argv = std::fs::read_to_string(dir.join("2.argv")).unwrap();
    assert!(argv.contains("--resume\ns-1\n"), "{argv}");
}

#[test]
fn a_silent_harness_is_stopped_after_the_idle_window() {
    let dir = fake();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let mut s = spec(&dir);
    s.idle = Duration::from_millis(500);
    let start = Instant::now();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::Idle);
    assert_eq!(done.status, "ERROR");
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_tool_window_applies_while_a_tool_runs() {
    let dir = fake();
    std::fs::write(
        dir.join("1.stdout"),
        concat!(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","name":"Bash"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let mut s = spec(&dir);
    s.idle = Duration::from_millis(1000);
    s.tool_idle = Duration::from_millis(2500);
    let start = Instant::now();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::ToolIdle);
    assert!(start.elapsed() >= Duration::from_millis(2500));
}

#[test]
fn a_stop_and_a_deadline_end_the_run() {
    let dir = fake();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let handle = Handle::default();
    let stopper = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stopper.stop();
    });
    let done = harness::run(&spec(&dir), &handle, &mut |_| {});
    assert_eq!(done.last.ended, Ended::Stopped);
    assert_eq!(handle.send("late"), harness::Sent::Ended);

    let dir = fake();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let mut s = spec(&dir);
    s.deadline = Some(Instant::now() + Duration::from_millis(300));
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);
}

#[test]
fn a_missing_program_is_an_error() {
    let dir = fake();
    let mut s = spec(&dir);
    s.program = dir.join("no-such-harness").display().to_string();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    assert!(done.last.error.unwrap().contains("no-such-harness"));
}
