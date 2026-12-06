//! Holding a run: a stand-in program plays recorded streams, so no model is
//! started.
//!
//! No test measures elapsed time. Each ends on an outcome that only the
//! window or signal under test gives, so a slow or descheduled test process
//! cannot fail it.

use harness::{Driver, Ended, Handle, Spec, Usage};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// One test at a time. A stand-in script is written and then run: another
/// test's spawn, forking in between, can carry the script's write handle
/// into its child and make the exec fail with "text file busy".
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A scratch directory with a stand-in harness. Attempt N prints
/// `N.stdout`, writes its argv to `N.argv`, its stdin to `N.stdin` and
/// `$PROBE` to `N.env`, then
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
cat > "$d/$n.stdin"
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
        effort: None,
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
    let _serial = serial();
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
    assert!(!argv.contains("do it"), "{argv}");
    let stdin = std::fs::read_to_string(dir.join("1.stdin")).unwrap();
    assert!(stdin.starts_with("do it"), "{stdin}");
    assert!(stdin.contains("STATUS: NEEDS_CONTEXT."), "{stdin}");
}

/// A brief longer than an argument can be reaches the harness whole, and
/// the effort of the entry is passed on.
#[test]
fn a_long_brief_goes_in_on_stdin_and_the_effort_on_argv() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    let mut s = spec(&dir);
    s.prompt = "x".repeat(4 * 1024 * 1024);
    s.effort = Some("high".into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    let stdin = std::fs::read_to_string(dir.join("1.stdin")).unwrap();
    assert!(stdin.starts_with(&s.prompt));
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(argv.contains("--effort\nhigh\n"), "{argv}");
}

/// A 529 is resumed once; usage adds up over both attempts and the cost
/// becomes an estimate when an attempt reported none.
#[test]
fn a_passing_failure_is_resumed_and_usage_summed() {
    let _serial = serial();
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
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let mut s = spec(&dir);
    s.idle = Duration::from_millis(500);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::Idle);
    assert_eq!(done.status, "ERROR");
}

#[test]
fn the_tool_window_applies_while_a_tool_runs() {
    let _serial = serial();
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
    // The plain window is long: only the tool window can end this run.
    s.idle = Duration::from_secs(600);
    s.tool_idle = Duration::from_millis(500);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::ToolIdle);
}

/// After a tool's result the plain window applies again.
#[test]
fn the_plain_window_applies_once_a_tool_has_answered() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(
        dir.join("1.stdout"),
        concat!(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t"}]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let mut s = spec(&dir);
    s.idle = Duration::from_millis(500);
    s.tool_idle = Duration::from_secs(600);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::Idle);
}

#[test]
fn a_stop_and_a_deadline_end_the_run() {
    let _serial = serial();
    let dir = fake();
    // The stand-in shows its session, then holds. The stop is asked for
    // when the session event arrives: the run is known to be up.
    std::fs::write(
        dir.join("1.stdout"),
        stream("clean-end").lines().next().unwrap().to_string() + "\n",
    )
    .unwrap();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let handle = Handle::default();
    let done = harness::run(&spec(&dir), &handle, &mut |event| {
        if matches!(event, harness::Event::Session(_)) {
            handle.stop();
        }
    });
    assert_eq!(done.last.ended, Ended::Stopped);
    assert_eq!(handle.send("late"), harness::Sent::Ended);

    let dir = fake();
    std::fs::write(dir.join("1.sh"), "sleep 30\n").unwrap();
    let mut s = spec(&dir);
    s.deadline = Some(Instant::now());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);
}

/// A harness that closes its stdout and stderr and runs on is still held to
/// the windows, the deadline and a stop.
#[test]
fn a_harness_with_closed_pipes_is_still_watched() {
    let _serial = serial();
    let silent = |s: &mut Spec| {
        let dir = fake();
        std::fs::write(dir.join("1.sh"), "exec >&- 2>&-\nsleep 30\n").unwrap();
        s.program = dir.join("fake-claude").display().to_string();
        s.cwd = dir;
    };
    let dir = fake();
    let mut s = spec(&dir);
    silent(&mut s);
    s.deadline = Some(Instant::now());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);

    let mut s = spec(&dir);
    silent(&mut s);
    s.idle = Duration::from_millis(500);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::Idle);

    let mut s = spec(&dir);
    silent(&mut s);
    let handle = Handle::default();
    handle.stop();
    let done = harness::run(&s, &handle, &mut |_| {});
    assert_eq!(done.last.ended, Ended::Stopped);
}

#[test]
fn a_missing_program_is_an_error() {
    let _serial = serial();
    let dir = fake();
    let mut s = spec(&dir);
    s.program = dir.join("no-such-harness").display().to_string();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    assert!(done.last.error.unwrap().contains("no-such-harness"));
}
