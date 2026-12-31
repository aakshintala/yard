//! Antigravity 1.6.4: replay recorded streams and run a stand-in, never a model.
//! Error and permission examples below are made by hand, except the recorded
//! unknown-model stream. Send and stop replay real recorded turns; the send
//! recording is split at its first result to simulate the driver's held turn.

use crate::hermetic;
use crate::serial;

use harness::{
    Driver, Event, Handle, Sent, Spec, Usage,
    antigravity::{self, Parser},
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

const START: &str = include_str!("streams/antigravity-start.stdout");
const RESUME: &str = include_str!("streams/antigravity-resume.stdout");
const CUT: &str = include_str!("streams/antigravity-cut.stdout");
const BAD_MODEL: &str = include_str!("streams/antigravity-bad-model.stdout");
const SEND: &str = include_str!("streams/antigravity-send.stdout");
const STOP_RESULT: &str = include_str!("streams/antigravity-stop-result.stdout");

fn replay(stream: &str, clean: bool) -> harness::Outcome {
    let mut p = Parser::new();
    for line in stream.lines() {
        p.line(line);
    }
    p.finish(clean, String::new(), None)
}

#[test]
fn recording_counts_only_new_steps_when_resumed() {
    let first = replay(START, true);
    let second = replay(RESUME, true);
    assert_eq!(first.session_id, second.session_id);
    assert_eq!(first.text, "hello-yard\nSTATUS: DONE");
    assert_eq!(second.text, "resumed\nSTATUS: DONE");
    assert_eq!(
        first.usage,
        Usage {
            input: 13023,
            output: 57,
            cache_read: 0,
            cache_write: 0
        }
    );
    assert_eq!(
        second.usage,
        Usage {
            input: 2469,
            output: 38,
            cache_read: 10823,
            cache_write: 0
        }
    );
    assert_eq!(second.last_turn, second.usage);
    assert_eq!(second.cost_usd, None);
}

#[test]
fn settings_are_the_complete_allow_and_deny_lists() {
    let args = antigravity::argv("model", Some("high"), Some("session"));
    let settings = args.iter().position(|s| s == "--settings").unwrap();
    let actual: serde_json::Value = serde_json::from_str(&args[settings + 1]).unwrap();
    assert_eq!(
        actual,
        json!({"agentMode":"","enableTerminalSandbox":false,"permissions":{"allow":["command(*)","read_file(*)","write_file(*)","read_url(*)","execute_url(*)","mcp(*)"],"deny":["command(git push)"]}})
    );
    assert!(actual["permissions"].get("ask").is_none());
    assert_eq!(
        args,
        vec![
            "-p".to_string(),
            "".into(),
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--log-file".into(),
            "/dev/null".into(),
            "--settings".into(),
            actual.to_string(),
            "--model".into(),
            "model".into(),
            "--effort".into(),
            "high".into(),
            "--conversation".into(),
            "session".into(),
        ]
    );
}

fn result(value: serde_json::Value) -> String {
    json!({"event":"result", "result":value}).to_string()
}

#[test]
fn ask_and_empty_answer_fail_but_a_refused_deny_with_answer_succeeds() {
    for value in [
        json!({"status":"SUCCESS","response":"answer","denied_actions":[{"action":"command"}]}),
        json!({"status":"SUCCESS","response":""}),
    ] {
        let out = replay(&result(value), true);
        assert_eq!(out.is_error, Some(true));
        assert!(out.error.is_some());
        assert!(out.text.is_empty());
    }
    // A deny-rule refusal is not reported in denied_actions (D-2185-1).
    let out = replay(
        &result(json!({"status":"SUCCESS","response":"refused, continuing"})),
        true,
    );
    assert_eq!(out.is_error, Some(false));
    assert_eq!(out.text, "refused, continuing");
}

#[test]
fn step_updates_report_tool_errors_and_incremental_usage() {
    let mut parser = Parser::new();
    let active = json!({"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"tool","tool_name":"run_command"}}).to_string();
    assert!(parser.line(&active).is_empty());
    let done = json!({"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"parameters":{"CommandLine":"false"},"error":{"message":"refused"}}}}).to_string();
    let events = parser.line(&done);
    assert!(
        matches!(&events[..], [Event::Tool { name, input, failed: true, .. }] if name == "run_command" && input.contains("false"))
    );
    let u = json!({"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":10,"output_tokens":2,"cache_read_tokens":3}}}).to_string();
    assert!(matches!(&parser.line(&u)[..], [Event::Usage(_)]));
    assert!(parser.line(&u).is_empty());
}

#[test]
fn errors_limits_unreadable_and_missing_results_are_not_success() {
    let bad = replay(BAD_MODEL, false);
    assert!(
        bad.error
            .unwrap()
            .contains("not recognized as a known model")
    );
    let limit = replay(
        &result(json!({"status":"ERROR","error":"usage limit reached","response":""})),
        false,
    );
    assert!(limit.limit);
    let provider = replay(
        &result(json!({"status":"ERROR","error":"provider unavailable","response":""})),
        false,
    );
    assert_eq!(provider.error.as_deref(), Some("provider unavailable"));
    for text in ["", "not json", "{\"event\":\"result\",\"result\":{}}"] {
        assert_eq!(replay(text, true).is_error, Some(true));
    }
    assert_eq!(replay(CUT, false).error.as_deref(), Some("no result line"));
    assert_eq!(
        replay(&format!("{START}broken"), true).error.as_deref(),
        Some("unreadable Antigravity stream")
    );
}

fn stand_in() -> PathBuf {
    let dir = hermetic::temp_path("harness-antigravity");
    std::fs::create_dir_all(&dir).unwrap();
    let split = SEND.find("{\"event\":\"step_update\",\"step_update\":{\"conversation_id\":\"redacted-send\",\"step_index\":2").unwrap();
    std::fs::write(dir.join("start"), &SEND[..split]).unwrap();
    std::fs::write(dir.join("resume"), &SEND[split..]).unwrap();
    std::fs::write(dir.join("cut"), CUT).unwrap();
    std::fs::write(dir.join("stop-result"), STOP_RESULT).unwrap();
    let program = dir.join("agy");
    std::fs::write(
        &program,
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$1" = --version ]; then echo 'agy 1.6.4-stub'; exit 0; fi
if [ "$1" = login ]; then
  printf '%s\n' "$@" > "$d/login-argv"
  printf '%s' "$AGY_CLI_DISABLE_AUTO_UPDATE" > "$d/login-update"
  if [ -f "$d/login-stall" ]; then : > "$d/login-ready"; exec sleep 600; fi
  [ ! -f "$d/signed-out" ]; exit $?
fi
printf '%s\n' "$@" > "$d/argv"
printf '%s' "$AGY_CLI_DISABLE_AUTO_UPDATE" > "$d/update"
cat > "$d/input"
if [ -f "$d/corrupt" ]; then cat "$d/start"; printf '\377\n'; exit; fi
if [ -f "$d/stubborn-stop" ]; then cat "$d/cut"; [ ! -f "$d/stubborn-unreadable" ] || printf '\377\n'; [ ! -f "$d/stubborn-result" ] || printf '%s\n' '{"event":"result","result":{"status":"ERROR","error":"provider unavailable"}}'; trap 'cat "$d/stop-result"; exit 1' TERM; sh -c 'trap "" TERM; : > "$1/ready"; exec sleep 600' sh "$d"; exit; fi
if [ -f "$d/stop" ]; then cat "$d/cut"; trap 'cat "$d/stop-result"; exit 1' TERM; sleep 600 & : > "$d/ready"; wait; exit; fi
if [ -f "$d/first" ]; then cp "$d/input" "$d/resume-input"; cat "$d/resume"; exit; fi
: > "$d/first"
: > "$d/ready"
while [ ! -f "$d/go" ]; do sleep 0.02; done
cat "$d/start"
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Antigravity,
        program: dir.join("agy").display().to_string(),
        cwd: dir.to_path_buf(),
        model: "Gemini Neon (High)".into(),
        effort: None,
        prompt: "first".into(),
        env: Vec::new(),
        resume: None,
        idle: Duration::from_secs(30),
        tool_idle: Duration::from_secs(30),
        deadline: None,
        grace: Duration::from_millis(200),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    }
}

fn wait_for(path: &Path) {
    for _ in 0..3000 {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("stand-in did not start");
}

#[test]
fn send_is_held_and_given_in_a_resumed_turn() {
    let _serial = serial();
    let dir = stand_in();
    let handle = Handle::default();
    let (s, h) = (spec(&dir), handle.clone());
    let run = std::thread::spawn(move || {
        let mut events = Vec::new();
        let out = harness::run(&s, &h, &mut |e| events.push(e.clone()));
        (out, events)
    });
    wait_for(&dir.join("ready"));
    assert_eq!(handle.send("hello again"), Sent::Held);
    std::fs::write(dir.join("go"), "").unwrap();
    let (done, events) = run.join().unwrap();
    assert_eq!(done.status, "DONE");
    assert_eq!(done.last.version.as_deref(), Some("agy 1.6.4-stub"));
    assert_eq!(
        std::fs::read_to_string(dir.join("login-argv")).unwrap(),
        "login\n--status\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("login-update")).unwrap(),
        "true"
    );
    assert_eq!(done.last.text, "SECOND\nSTATUS: DONE");
    assert_eq!(
        done.usage,
        Usage {
            input: 15319,
            output: 66,
            cache_read: 10817,
            cache_write: 0
        }
    );
    let input: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("resume-input")).unwrap()).unwrap();
    assert!(
        input["message"]["content"]
            .as_str()
            .unwrap()
            .contains("hello again")
    );
    let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
    let settings = antigravity::settings().to_string();
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            "-p",
            "",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--log-file",
            "/dev/null",
            "--settings",
            &settings,
            "--model",
            "Gemini Neon (High)",
            "--conversation",
            "redacted-send",
        ]
    );
    assert_eq!(std::fs::read_to_string(dir.join("update")).unwrap(), "true");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Said(text) if text.contains("SECOND")))
    );
    assert_eq!(handle.send("late"), Sent::Ended);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_utf8_after_a_result_is_not_success() {
    let _serial = serial();
    let dir = stand_in();
    std::fs::write(dir.join("corrupt"), "").unwrap();
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    assert_eq!(
        done.last.error.as_deref(),
        Some("unreadable Antigravity stream")
    );
    assert_eq!(done.status, "ERROR");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_stalled_login_check_can_be_stopped() {
    let _serial = serial();
    let dir = stand_in();
    std::fs::write(dir.join("login-stall"), "").unwrap();
    let handle = Handle::default();
    let (s, h) = (spec(&dir), handle.clone());
    let run = std::thread::spawn(move || harness::run(&s, &h, &mut |_| {}));
    wait_for(&dir.join("login-ready"));
    handle.stop();
    let done = run.join().unwrap();
    assert_eq!(done.last.ended, harness::Ended::Stopped);
    assert!(!dir.join("argv").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

fn local_host_name() -> String {
    let mut name = [0_u8; 256];
    assert_eq!(
        unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) },
        0
    );
    let end = name.iter().position(|b| *b == 0).unwrap();
    String::from_utf8(name[..end].to_vec()).unwrap()
}

#[test]
fn missing_program_reports_the_host_and_what_is_missing() {
    let _serial = serial();
    let dir = stand_in();
    let mut s = spec(&dir);
    s.program = dir.join("missing-agy").display().to_string();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    let error = done.last.error.unwrap();
    assert!(
        error.contains("Antigravity program missing or unavailable"),
        "{error}"
    );
    assert!(error.contains(&local_host_name()), "{error}");
    assert_eq!(done.status, "ERROR");
    assert!(!dir.join("argv").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stopped_run_without_a_result_is_interrupted() {
    let _serial = serial();
    for (marker, expected) in [
        (None, "interrupted"),
        (Some("stubborn-unreadable"), "unreadable Antigravity stream"),
        (Some("stubborn-result"), "provider unavailable"),
    ] {
        let dir = stand_in();
        std::fs::write(dir.join("stubborn-stop"), "").unwrap();
        if let Some(marker) = marker {
            std::fs::write(dir.join(marker), "").unwrap();
        }
        let handle = Handle::default();
        let (s, h) = (spec(&dir), handle.clone());
        let run = std::thread::spawn(move || harness::run(&s, &h, &mut |_| {}));
        wait_for(&dir.join("ready"));
        handle.stop();
        let done = run.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(done.last.ended, harness::Ended::Stopped);
        assert_eq!(done.last.session_id.as_deref(), Some("redacted-stop"));
        assert_eq!(done.last.error.as_deref(), Some(expected));
        assert_eq!(done.status, "ERROR");
    }
}

#[test]
fn stop_keeps_the_recorded_session_and_preflight_rejects_a_missing_login() {
    let _serial = serial();
    let dir = stand_in();
    std::fs::write(dir.join("signed-out"), "").unwrap();
    let out = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    let error = out.last.error.unwrap();
    assert!(error.contains("Antigravity login missing"), "{error}");
    assert!(error.contains(&local_host_name()), "{error}");
    assert!(!dir.join("argv").exists());
    std::fs::remove_file(dir.join("signed-out")).unwrap();
    std::fs::write(dir.join("stop"), "").unwrap();
    let handle = Handle::default();
    let (s, h) = (spec(&dir), handle.clone());
    let run = std::thread::spawn(move || harness::run(&s, &h, &mut |_| {}));
    wait_for(&dir.join("ready"));
    handle.stop();
    let done = run.join().unwrap();
    assert_eq!(done.last.ended, harness::Ended::Stopped);
    assert_eq!(done.last.session_id.as_deref(), Some("redacted-stop"));
    assert_eq!(done.last.error.as_deref(), Some("interrupted"));
    assert_eq!(done.status, "ERROR");
    std::fs::remove_dir_all(dir).unwrap();
}
