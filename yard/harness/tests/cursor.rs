//! Contract tests: recorded `cursor-agent --print --output-format
//! stream-json` streams and the result the parser must give, then a Cursor
//! job run end to end against a stand-in CLI. No test starts a model.
//!
//! The `cursor-*` streams are delegate's Cursor recordings (its
//! `tests/fixtures/contract/cursor/`), made with the Cursor plan, with the
//! scratch directories they named cut to `/tmp/`. Each `.argv` is the
//! command delegate recorded; yard's own argv is tested in `cursor.rs`.
//! `cancel-mid-tool` was stopped during its `sleep 40` and has no result
//! line; `error-bad-model` named a model Cursor does not have and printed
//! only stderr. `contract.rs`'s leak scan covers these streams with the
//! rest, and its shared suite holds Cursor beside Claude Code; the sends
//! are tested in `send.rs`.

use harness::claude::NO_RESULT;
use harness::cursor::Parser;
use harness::{Driver, Event, Handle, Outcome, Spec, Usage, status};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "../../src/testing/hermetic.rs"]
mod hermetic;

fn streams() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streams")
}

/// The outcome and the events of a recorded stream, and whether a tool
/// call was running when it ended.
fn replay(name: &str, clean_exit: bool, launched: Option<&str>) -> (Outcome, Vec<Event>, bool) {
    let dir = streams();
    let stdout = std::fs::read_to_string(dir.join(format!("cursor-{name}.stdout"))).unwrap();
    let stderr = std::fs::read_to_string(dir.join(format!("cursor-{name}.stderr"))).unwrap();
    let mut parser = Parser::new();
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

const PLAIN: &str = "54b96753-cec4-4820-ade9-aa49ebbb463a";

#[test]
fn a_plain_answer() {
    let (out, events, in_tool) = replay("plain-answer", true, None);
    assert_eq!(out.text, "391\n\nSTATUS: DONE");
    assert_eq!(out.error, None);
    assert_eq!(out.is_error, Some(false));
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "DONE"
    );
    assert_eq!(out.session_id.as_deref(), Some(PLAIN));
    assert_eq!(out.usage, usage(9451, 72, 3872));
    // The stream carries no cost.
    assert_eq!(out.cost_usd, None);
    assert_eq!(out.model.as_deref(), Some("Composer 2.5"));
    assert!(!in_tool);
    assert_eq!(events[0], Event::Session(PLAIN.into()));
    assert!(events.contains(&Event::Said("391\n\nSTATUS: DONE".into())));
    assert_eq!(events.last(), Some(&Event::Usage(usage(9451, 72, 3872))));
}

#[test]
fn a_resumed_answer_keeps_its_session() {
    let (out, _, _) = replay("resume-answer", true, Some(PLAIN));
    assert_eq!(out.text, "392\n\nSTATUS: DONE");
    assert_eq!(out.session_id.as_deref(), Some(PLAIN));
    assert_eq!(out.is_error, Some(false));
}

#[test]
fn glued_messages_are_split_a_line_apart() {
    let (out, events, _) = replay("glued-messages", true, None);
    assert_eq!(
        out.text,
        "I'll read `calc.py` first.\n\
         `calc.py` defines a single `add` function that returns the sum of its two arguments.\n\
         VERDICT: APPROVE\n\n\
         `calc.py` contains one function, `add`, which returns the sum of its two arguments. \
         The workspace listing shows only that file.\n\nSTATUS: DONE"
    );
    assert_eq!(
        out.session_id.as_deref(),
        Some("80738d80-1e82-44cf-85ff-5ef96e2850cb")
    );
    assert_eq!(out.usage, usage(22477, 1126, 26112));
    let tools = tools(&events);
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].0, "read");
    assert!(!tools[0].1);
    assert_eq!(tools[1], ("shell", false, "calc.py\n"));
}

#[test]
fn tool_calls_carry_their_input_result_and_failure() {
    let (out, events, _) = replay("tool-calls-fix", true, None);
    assert_eq!(out.is_error, Some(false));
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "DONE"
    );
    assert_eq!(
        out.session_id.as_deref(),
        Some("bb3318e2-e011-46ea-b778-3d20c9a507d7")
    );
    let names: Vec<_> = tools(&events).iter().map(|t| t.0).collect();
    assert_eq!(
        names,
        ["glob", "glob", "read", "read", "shell", "edit", "shell"]
    );
    let failed: Vec<_> = tools(&events).iter().map(|t| t.1).collect();
    assert_eq!(failed, [false, false, false, false, true, false, false]);
    assert_eq!(tools(&events)[2].2, "def add(a, b):\n    return a - b\n");
    assert_eq!(tools(&events)[6].2, "ok\n");
    let shell_input = events.iter().find_map(|e| match e {
        Event::Tool { name, input, .. } if name == "shell" => Some(input.clone()),
        _ => None,
    });
    let input: serde_json::Value = serde_json::from_str(&shell_input.unwrap()).unwrap();
    assert_eq!(input["command"], "cd /tmp/w-cursor && python3 test_calc.py");
}

#[test]
fn a_run_stopped_mid_tool_has_no_result() {
    let (out, events, in_tool) = replay("cancel-mid-tool", false, None);
    assert!(in_tool, "the sleep was running when the run ended");
    assert_eq!(out.error.as_deref(), Some(NO_RESULT));
    assert_eq!(out.is_error, Some(true));
    assert_eq!(out.text, "");
    assert_eq!(
        out.session_id.as_deref(),
        Some("2a2056ae-a4c8-48ba-aaf1-e493a08074a5")
    );
    // The unanswered call is flushed with an empty result.
    let last = tools(&events).pop().unwrap();
    assert_eq!(last, ("shell", false, ""));
}

#[test]
fn a_start_with_only_stderr_says_why() {
    let (out, events, _) = replay("error-bad-model", false, None);
    assert!(events.is_empty());
    assert!(
        out.error
            .as_deref()
            .unwrap()
            .starts_with("Cannot use this model: no-such-model."),
        "{:?}",
        out.error
    );
    assert_eq!(out.is_error, Some(true));
    assert!(!out.limit);
    assert_eq!(out.session_id, None);
}

/// One test at a time: a stand-in script is written and then run, and
/// another spawn forking in between can make the exec fail as busy.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A scratch directory with a stand-in `cursor-agent`. `--version` prints a
/// version; a run writes its argv to `argv` and its whole stdin to `stdin`,
/// then prints `stdout`.
fn stand_in(stdout: &str) -> PathBuf {
    let dir = hermetic::temp_path("harness-cursor");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(streams().join(stdout), dir.join("stdout")).unwrap();
    let script = dir.join("cursor-agent");
    std::fs::write(
        &script,
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$1" = "--version" ]; then echo "2026.12.01-stub"; exit 0; fi
printf '%s\n' "$@" > "$d/argv"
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

fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Cursor,
        program: dir.join("cursor-agent").display().to_string(),
        cwd: dir.to_path_buf(),
        model: "composer-2.5".into(),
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
fn a_cursor_job_runs_end_to_end_against_a_stand_in() {
    let _serial = serial();
    let dir = stand_in("cursor-plain-answer.stdout");
    let s = spec(&dir);
    let mut events = Vec::new();
    let done = harness::run(&s, &Handle::default(), &mut |e| events.push(e.clone()));
    assert_eq!(done.status, "DONE");
    assert_eq!(done.retries, 0);
    assert_eq!(done.last.text, "391\n\nSTATUS: DONE");
    assert_eq!(done.last.session_id.as_deref(), Some(PLAIN));
    assert_eq!(done.usage, usage(9451, 72, 3872));
    // No cost in the stream and no price row for a Cursor model.
    assert_eq!(done.cost_usd, None);
    assert_eq!(done.last.version.as_deref(), Some("2026.12.01-stub"));
    assert!(done.last.clean_exit);
    let told = status::prompt(&s.prompt, true);
    assert_eq!(events[0], Event::Told(told.clone()));
    assert!(events.contains(&Event::Session(PLAIN.into())));
    assert!(events.contains(&Event::Said("391\n\nSTATUS: DONE".into())));
    // The whole prompt goes in on stdin, not in the argv.
    assert_eq!(std::fs::read_to_string(dir.join("stdin")).unwrap(), told);
    let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
    let argv: Vec<&str> = argv.lines().collect();
    let workspace = dir.display().to_string();
    assert_eq!(
        argv,
        [
            "--print",
            "--output-format",
            "stream-json",
            "--trust",
            "--approve-mcps",
            "--model",
            "composer-2.5",
            "--sandbox",
            "disabled",
            "--force",
            "--workspace",
            workspace.as_str(),
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_resumed_cursor_job_names_its_session() {
    let _serial = serial();
    let dir = stand_in("cursor-resume-answer.stdout");
    let mut s = spec(&dir);
    s.resume = Some(PLAIN.into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    assert_eq!(done.last.text, "392\n\nSTATUS: DONE");
    assert_eq!(done.last.session_id.as_deref(), Some(PLAIN));
    let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
    assert!(argv.ends_with(&format!("--resume\n{PLAIN}\n")), "{argv}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cursor_job_on_a_priced_model_gets_an_estimated_cost() {
    let _serial = serial();
    let dir = stand_in("cursor-plain-answer.stdout");
    let mut s = spec(&dir);
    s.model = "claude-sonnet-5-5".into();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.usage, usage(9451, 72, 3872));
    // 9451 input at $2, 72 output at $10, 3872 cache reads at $0.2 per million.
    let want = (9451.0 * 2.0 + 72.0 * 10.0 + 3872.0 * 0.2) / 1e6;
    let got = done.cost_usd.expect("a priced model has a cost");
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    assert!(done.cost_estimated);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in that prints the recorded stream stopped mid-tool, starts a
/// long command of its own as the model's tool would, writes its pid to
/// `child` and waits.
fn stuck_in_a_tool() -> PathBuf {
    let dir = stand_in("cursor-cancel-mid-tool.stdout");
    std::fs::write(
        dir.join("cursor-agent"),
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$1" = "--version" ]; then echo "2026.12.01-stub"; exit 0; fi
printf '%s\n' "$@" > "$d/argv"
cat > "$d/stdin"
cat "$d/stdout"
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
fn a_cancelled_cursor_job_stops_its_group_and_keeps_its_session() {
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
    assert_eq!(
        done.last.session_id.as_deref(),
        Some("2a2056ae-a4c8-48ba-aaf1-e493a08074a5")
    );
    // The call that was running is given with an empty result.
    assert_eq!(tools(&events).pop(), Some(("shell", false, "")));
    let child = std::fs::read_to_string(dir.join("child")).unwrap();
    assert!(gone(child.trim()), "the tool's command outlived the stop");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_silent_cursor_tool_call_ends_on_the_tool_idle_window() {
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
