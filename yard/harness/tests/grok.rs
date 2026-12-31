//! Contract tests: recorded `grok -p --output-format streaming-json`
//! streams and the result the parser must give, then a Grok Build job run
//! end to end against a stand-in CLI. No test starts a model.
//!
//! The `grok-*` streams are grok 2.0.25's, run on grok-4.7 from a scratch
//! directory and redacted as `scripts/record.sh` does, with the directory cut
//! to `/tmp/w`. Each `.argv` is the command that made it. `cancel-mid-tool`
//! was sent TERM during its `sleep 30`; `error-bad-model` named a model that
//! does not exist. `grok-limit` is made by hand (`contract.rs`).
//! `contract.rs`'s leak scan covers these streams with the rest, and its
//! shared suite holds Grok Build beside Claude Code; the sends are tested in
//! `send.rs`.

use crate::serial;
use harness::claude::NO_RESULT;
use harness::grok::Parser;
use harness::{Driver, Event, Handle, Outcome, Spec, Usage, status};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::hermetic;

fn streams() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streams")
}

/// The outcome and the events of a recorded stream, and whether a tool
/// call was running when it ended.
fn replay(name: &str, clean_exit: bool, launched: Option<&str>) -> (Outcome, Vec<Event>, bool) {
    let dir = streams();
    let stdout = std::fs::read_to_string(dir.join(format!("grok-{name}.stdout"))).unwrap();
    let stderr = std::fs::read_to_string(dir.join(format!("grok-{name}.stderr"))).unwrap();
    let argv = std::fs::read_to_string(dir.join(format!("grok-{name}.argv"))).unwrap();
    let mut words = argv.split_whitespace();
    words.find(|w| *w == "--session-id" || *w == "--resume");
    let mut parser = Parser::new(words.next());
    let mut events: Vec<Event> = stdout.lines().flat_map(|l| parser.line(l)).collect();
    let in_tool = parser.in_tool();
    events.extend(parser.flush());
    (parser.finish(clean_exit, stderr, launched), events, in_tool)
}

fn usage(input: u64, output: u64, cache_read: u64) -> Usage {
    Usage {
        input,
        output,
        cache_read,
        cache_write: 0,
    }
}

/// Each tool call's name, whether it failed and its result.
fn tools(events: &[Event]) -> Vec<(&str, bool, &str)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Tool {
                name,
                result,
                failed,
                ..
            } => Some((name.as_str(), *failed, result.as_str())),
            _ => None,
        })
        .collect()
}

const PLAIN: &str = "27f008e1-ede0-4f40-b914-a4bfe4c30ea7";
const STOPPED: &str = "f689ba02-118a-4489-84c5-9661e8dfb092";
const ANSWER: &str = "391\nSTATUS: DONE";

#[test]
fn a_plain_answer() {
    let (out, events, in_tool) = replay("plain-answer", true, None);
    assert_eq!(out.text, ANSWER);
    assert_eq!(out.error, None);
    assert_eq!(out.is_error, Some(false));
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "DONE"
    );
    assert_eq!(out.session_id.as_deref(), Some(PLAIN));
    // The `usage` and `end` records give the same counts, taken once.
    assert_eq!(out.usage, usage(11381, 108, 7808));
    // The stream's cost is not read.
    assert_eq!(out.cost_usd, None);
    assert_eq!(out.model.as_deref(), Some("grok-4.7"));
    assert!(!in_tool);
    assert_eq!(events[0], Event::Session(PLAIN.into()));
    // The pieces are one message.
    assert!(events.contains(&Event::Said(ANSWER.into())));
    assert_eq!(events.last(), Some(&Event::Usage(usage(11381, 108, 7808))));
}

#[test]
fn a_resumed_answer_keeps_its_session() {
    let (out, _, _) = replay("resume-answer", true, Some(PLAIN));
    assert_eq!(out.text, "392\nSTATUS: DONE");
    assert_eq!(out.session_id.as_deref(), Some(PLAIN));
    assert_eq!(out.usage, usage(361, 45, 19072));
    assert_eq!(out.is_error, Some(false));
}

#[test]
fn a_tool_call_splits_the_messages_and_carries_its_input_and_result() {
    let (out, events, _) = replay("tool-calls", true, None);
    assert_eq!(out.text, "hi\n\nSTATUS: DONE");
    assert_eq!(out.usage, usage(11569, 88, 26880));
    assert_eq!(tools(&events), [("run_terminal_command", false, "hi\n")]);
    let said: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            Event::Said(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        said,
        [
            "I'll run the requested command and reply with its output.",
            "hi\n\nSTATUS: DONE"
        ]
    );
    let input = events.iter().find_map(|e| match e {
        Event::Tool { input, .. } => Some(input.clone()),
        _ => None,
    });
    let input: serde_json::Value = serde_json::from_str(&input.unwrap()).unwrap();
    assert_eq!(input["command"], "echo hi");
}

#[test]
fn a_non_zero_exit_and_a_failed_call_are_both_failures() {
    let (out, events, _) = replay("tool-failures", true, None);
    assert_eq!(out.is_error, Some(false));
    assert_eq!(
        tools(&events),
        [
            (
                "run_terminal_command",
                true,
                "ls: cannot access '/nonexistent-yard': No such file or directory\n"
            ),
            ("read_file", true, "File not found"),
        ]
    );
}

/// Recorded from the role launch with no person present: the reviewer holds
/// the call, and rejects the retry that asks for an approval.
#[test]
fn a_role_launchs_refused_call_is_not_run() {
    let (out, events, _) = replay("role-refusal", true, None);
    assert_eq!(out.is_error, Some(false));
    // The call that asked for approval fails; the held one has no result.
    let no_one = "No one can approve this action in a non-interactive session, so it was not run. Do not retry it.";
    let mut calls = tools(&events);
    calls.sort_by_key(|call| call.1);
    assert_eq!(
        calls,
        [
            ("run_terminal_command", false, ""),
            ("run_terminal_command", true, no_one),
        ]
    );
}

#[test]
fn a_run_stopped_mid_tool_has_no_result() {
    let (out, events, in_tool) = replay("cancel-mid-tool", false, None);
    assert!(in_tool, "the sleep was running when the run ended");
    assert_eq!(out.error.as_deref(), Some(NO_RESULT));
    assert_eq!(out.is_error, Some(true));
    assert_eq!(out.text, "");
    assert_eq!(out.session_id.as_deref(), Some(STOPPED));
    assert_eq!(out.usage, Usage::default());
    // The unanswered call is flushed with an empty result.
    let last = tools(&events).pop().unwrap();
    assert_eq!(last, ("run_terminal_command", false, ""));
}

#[test]
fn an_out_of_usage_error_is_a_limit() {
    let message = "Increase limits for faster responses: You're out of usage. Switch to Auto, or increase your limit to continue.";
    let mut parser = Parser::new(None);
    parser.line(&serde_json::json!({"type": "error", "message": message}).to_string());
    let out = parser.finish(false, String::new(), None);
    assert_eq!(out.error.as_deref(), Some(message));
    assert_eq!(out.is_error, Some(true));
    assert!(out.limit);
}

#[test]
fn a_bad_model_is_the_error_record_and_no_session() {
    let (out, events, _) = replay("error-bad-model", false, None);
    assert!(events.is_empty());
    assert!(
        out.error
            .as_deref()
            .unwrap()
            .starts_with("Couldn't create session: Cannot use this model: no-such-model."),
        "{:?}",
        out.error
    );
    assert_eq!(out.is_error, Some(true));
    assert!(!out.limit);
    assert_eq!(out.session_id, None);
}

/// A scratch directory with a stand-in `grok`. `--version` prints a
/// version; a run writes its argv to `argv`, its whole stdin to `stdin` and
/// the API key it was given to `key`, then prints `stdout`.
fn stand_in(stdout: &str) -> PathBuf {
    let dir = hermetic::temp_path("harness-grok");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(streams().join(stdout), dir.join("stdout")).unwrap();
    let script = dir.join("grok");
    std::fs::write(
        &script,
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$2" = "--version" ]; then echo "grok 0.0.0-stub"; exit 0; fi
printf '%s\n' "$@" > "$d/argv"
echo "${XAI_API_KEY-unset}" > "$d/key"
cat > "$d/stdin"
cat "$d/stdout"
exit 0
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// The session id the argv gives after `flag`.
fn after<'a>(argv: &'a str, flag: &str) -> &'a str {
    let mut lines = argv.lines();
    lines.find(|l| *l == flag).expect("the flag");
    lines.next().expect("its value")
}

fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Grok,
        program: dir.join("grok").display().to_string(),
        cwd: dir.to_path_buf(),
        model: "grok-4.7".into(),
        effort: Some("high".into()),
        prompt: "What is 17 * 23?\nEnd with STATUS: DONE.".into(),
        env: Vec::new(),
        resume: None,
        idle: Duration::from_secs(30),
        tool_idle: Duration::from_secs(30),
        deadline: None,
        grace: Duration::from_secs(2),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    }
}

#[test]
fn a_grok_job_runs_end_to_end_against_a_stand_in() {
    let _serial = serial();
    let dir = stand_in("grok-plain-answer.stdout");
    let mut s = spec(&dir);
    s.env = vec![("XAI_API_KEY".into(), "not-a-key".into())];
    let mut events = Vec::new();
    let done = harness::run(&s, &Handle::default(), &mut |e| events.push(e.clone()));
    assert_eq!(done.status, "DONE");
    assert_eq!(done.retries, 0);
    assert_eq!(done.last.text, ANSWER);
    assert_eq!(done.last.session_id.as_deref(), Some(PLAIN));
    assert_eq!(done.usage, usage(11381, 108, 7808));
    // No price row for a Grok model.
    assert_eq!(done.cost_usd, None);
    assert_eq!(done.last.version.as_deref(), Some("grok 0.0.0-stub"));
    assert!(done.last.clean_exit);
    let told = status::prompt(&s.prompt, true);
    assert_eq!(events[0], Event::Told(told.clone()));
    assert!(events.contains(&Event::Said(ANSWER.into())));
    // The whole prompt goes in on stdin, not in the argv.
    assert_eq!(std::fs::read_to_string(dir.join("stdin")).unwrap(), told);
    // An API key would bill the API instead of the plan.
    assert_eq!(
        std::fs::read_to_string(dir.join("key")).unwrap().trim(),
        "unset"
    );
    let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
    // The session is named at the start, under the id the run was given.
    let id = after(&argv, "--session-id");
    assert_eq!(id.len(), 36, "{id}");
    assert!(events.contains(&Event::Session(id.into())));
    let workspace = dir.display().to_string();
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            "--no-auto-update",
            "-p",
            "--output-format",
            "streaming-json",
            "--always-approve",
            "--model",
            "grok-4.7",
            "--cwd",
            workspace.as_str(),
            "--reasoning-effort",
            "high",
            "--session-id",
            id,
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_resumed_grok_job_names_its_session() {
    let _serial = serial();
    let dir = stand_in("grok-resume-answer.stdout");
    let mut s = spec(&dir);
    s.resume = Some(PLAIN.into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    assert_eq!(done.last.text, "392\nSTATUS: DONE");
    assert_eq!(done.last.session_id.as_deref(), Some(PLAIN));
    let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
    assert_eq!(after(&argv, "--resume"), PLAIN);
    assert!(!argv.contains("--session-id"), "{argv}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_grok_job_on_a_priced_model_gets_an_estimated_cost() {
    let _serial = serial();
    let dir = stand_in("grok-plain-answer.stdout");
    let mut s = spec(&dir);
    s.model = "claude-sonnet-5-5".into();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.usage, usage(11381, 108, 7808));
    // 11381 input at $2, 108 output at $10, 7808 cache reads at $0.2 per million.
    let want = (11381.0 * 2.0 + 108.0 * 10.0 + 7808.0 * 0.2) / 1e6;
    let got = done.cost_usd.expect("a priced model has a cost");
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    assert!(done.cost_estimated);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in that prints the recorded stream up to where it was stopped,
/// starts a long command of its own as the model's tool would, writes its pid
/// to `child` and waits. On TERM it prints the `end` record grok printed.
fn stuck_in_a_tool() -> PathBuf {
    let dir = stand_in("grok-cancel-mid-tool.stdout");
    std::fs::write(
        dir.join("grok"),
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$2" = "--version" ]; then echo "grok 0.0.0-stub"; exit 0; fi
printf '%s\n' "$@" > "$d/argv"
cat > "$d/stdin"
trap 'tail -n 1 "$d/stdout"; exit 143' TERM
sed '$d' "$d/stdout"
sleep 600 &
echo $! > "$d/child"
wait
"#,
    )
    .unwrap();
    dir
}

fn wait_for(path: &Path) {
    for _ in 0..3000 {
        if path.exists() && !std::fs::read_to_string(path).unwrap().is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{} never appeared", path.display());
}

/// Whether a process of this id is alive, waiting up to 10 s for it to go.
fn gone(pid: &str) -> bool {
    for _ in 0..100 {
        let alive = hermetic::command("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !alive {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn a_cancelled_grok_job_stops_its_group_and_keeps_its_session() {
    let _serial = serial();
    let dir = stuck_in_a_tool();
    let handle = Handle::default();
    let (s, h) = (spec(&dir), handle.clone());
    let run = std::thread::spawn(move || {
        let mut events = Vec::new();
        let done = harness::run(&s, &h, &mut |e| events.push(e.clone()));
        (done, events)
    });
    wait_for(&dir.join("child"));
    handle.stop();
    let (done, events) = run.join().unwrap();
    assert_eq!(done.last.ended, harness::Ended::Stopped);
    assert_eq!(done.status, "ERROR");
    assert_eq!(done.retries, 0);
    assert_eq!(done.last.error.as_deref(), Some(NO_RESULT));
    assert_eq!(done.last.session_id.as_deref(), Some(STOPPED));
    // The call that was running is given with an empty result.
    assert_eq!(
        tools(&events).pop(),
        Some(("run_terminal_command", false, ""))
    );
    let child = std::fs::read_to_string(dir.join("child")).unwrap();
    assert!(gone(child.trim()), "the tool's command outlived the stop");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_grok_run_stopped_before_its_first_record_keeps_its_session() {
    let _serial = serial();
    let dir = stand_in("grok-plain-answer.stdout");
    // Prints nothing: stopped while grok is still starting.
    std::fs::write(
        dir.join("grok"),
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$2" = "--version" ]; then echo "grok 0.0.0-stub"; exit 0; fi
printf '%s\n' "$@" > "$d/argv"
cat > "$d/stdin"
echo up > "$d/up"
exec sleep 600
"#,
    )
    .unwrap();
    let handle = Handle::default();
    let (s, h) = (spec(&dir), handle.clone());
    let run = std::thread::spawn(move || harness::run(&s, &h, &mut |_| {}));
    wait_for(&dir.join("up"));
    handle.stop();
    let done = run.join().unwrap();
    let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
    assert_eq!(done.last.ended, harness::Ended::Stopped);
    assert_eq!(
        done.last.session_id.as_deref(),
        Some(after(&argv, "--session-id"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_silent_grok_tool_call_ends_on_the_tool_idle_window() {
    let _serial = serial();
    let dir = stuck_in_a_tool();
    let mut s = spec(&dir);
    s.idle = Duration::from_secs(600);
    s.tool_idle = Duration::from_secs(1);
    s.grace = Duration::from_millis(200);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, harness::Ended::ToolIdle);
    assert_eq!(done.status, "ERROR");
    let child = std::fs::read_to_string(dir.join("child")).unwrap();
    assert!(gone(child.trim()), "the tool's command outlived the window");
    let _ = std::fs::remove_dir_all(&dir);
}
