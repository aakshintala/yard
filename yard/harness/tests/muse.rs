//! Contract tests: recorded Muse Code 1.4.28 `muse exec --json` streams and
//! the result the parser must give. No test starts a model, except the
//! ignored live test at the end.
//!
//! `muse-limit` is not a recording of `muse exec --json`: the account had
//! quota and a limit cannot be made on demand. It is `muse-harness-error`
//! with its model, its HTTP status 429, its `error_kind` (`tier_limit`) and
//! its reason (`API error 429 [request_id=..]: Subscription quota exhausted.
//! Your usage window resets at .. (rate_limit_error)`) set to what Muse's own
//! session log recorded for a real limit (2026-11-08, `muse-spark-1.3`). The
//! others are
//! real recordings made with `scripts/record-muse.sh`, and
//! `muse-compaction.session.jsonl` is the two records of that run's Muse
//! session log that name a compaction, cut to the fields read.
//! Every recorded run's `run.usage` record carries the Muse subscription's
//! allowance: the runs billed the subscription. `contract.rs`'s leak scan
//! covers these streams with the rest.

use harness::claude::NO_RESULT;
use harness::muse::{Parser, compactions};
use harness::{Event, Outcome, Usage, status};
use std::path::{Path, PathBuf};

#[path = "../../src/testing/hermetic.rs"]
mod hermetic;

fn streams() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streams")
}

/// The outcome, the events and the run id of a recorded stream.
fn replay(name: &str, clean_exit: bool) -> (Outcome, Vec<Event>, Option<String>) {
    let dir = streams();
    let stdout = std::fs::read_to_string(dir.join(format!("muse-{name}.stdout"))).unwrap();
    let stderr = std::fs::read_to_string(dir.join(format!("muse-{name}.stderr"))).unwrap();
    let mut parser = Parser::new();
    let mut events: Vec<Event> = stdout.lines().flat_map(|l| parser.line(l)).collect();
    events.extend(parser.flush());
    let run = parser.run_id().map(String::from);
    (parser.finish(clean_exit, stderr, None), events, run)
}

fn usage(input: u64, output: u64, cache_read: u64) -> Usage {
    Usage {
        input,
        output,
        cache_read,
        cache_write: 0,
    }
}

const SESSION: &str = "ec37e16c-4fd4-41fd-91fc-b9413f4aa20d";

#[test]
fn a_clean_end() {
    let (out, events, _) = replay("clean-end", true);
    assert_eq!(out.text, "hello-yard\nSTATUS: DONE");
    assert_eq!(out.error, None);
    assert_eq!(out.is_error, Some(false));
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "DONE"
    );
    assert_eq!(out.usage, usage(81299 - 30705, 593, 30705));
    // No price row and no cost in the stream: the cost stays unknown.
    assert_eq!(out.cost_usd, None);
    assert_eq!(out.session_id.as_deref(), Some(SESSION));
    assert_eq!(out.model.as_deref(), Some("muse-spark-1.3"));
    assert_eq!(events[0], Event::Session(SESSION.into()));
    let tools: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Tool {
                name,
                input,
                result,
                failed,
                ..
            } => Some((
                name.as_str(),
                input.as_str(),
                result.contains("echo hi"),
                *failed,
            )),
            _ => None,
        })
        .collect();
    // The input is the command, read from the result: a session reader
    // sees what Muse ran without the result.
    assert_eq!(tools, [("bash", r#"{"command":"echo hi"}"#, true, false)]);
    assert_eq!(
        events.last(),
        Some(&Event::Said("hello-yard\nSTATUS: DONE".into()))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Usage(_)))
            .count(),
        1
    );
}

/// A resumed run's usage is that run's own, and the same session goes on.
#[test]
fn a_resumed_run_keeps_the_session_and_counts_its_own_usage() {
    let (out, _, _) = replay("resumed", true);
    assert_eq!(out.text, "again-yard\nSTATUS: DONE");
    assert_eq!(out.session_id.as_deref(), Some(SESSION));
    assert_eq!(out.usage, usage(41140 - 40817, 121, 40817));
}

#[test]
fn a_harness_error_is_never_the_text() {
    let (out, _, _) = replay("harness-error", false);
    assert_eq!(out.text, "");
    assert_eq!(out.is_error, Some(true));
    assert_eq!(out.api_error_status, Some(404));
    assert!(!out.limit);
    let error = out.error.as_deref().unwrap();
    assert!(
        error.starts_with("model `no-such-model` does not exist"),
        "{error}"
    );
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "ERROR"
    );
    assert_eq!(out.usage, Usage::default());
}

const LIMIT_TEXT: &str = "API error 429 [request_id=a22a784a-a68a-4462-93eb-63e3743384ac]: Subscription quota exhausted. Your usage window resets at 2026-11-09T00:00:00Z. (rate_limit_error)";

#[test]
fn a_limit_message_is_a_limit() {
    let (out, _, _) = replay("limit", false);
    assert!(out.limit);
    assert_eq!(out.api_error_status, Some(429));
    assert_eq!(out.text, "");
    assert_eq!(out.error.as_deref(), Some(LIMIT_TEXT));
}

/// The edited stream cannot show that a real limit message carries both the
/// 429 facet and the limit text, so the parser must call a limit on either
/// signal alone. The two tests drop one of them from `muse-limit`.
fn limit_variant(edit: impl Fn(&str) -> String) -> Outcome {
    let stdout = std::fs::read_to_string(streams().join("muse-limit.stdout")).unwrap();
    let mut parser = Parser::new();
    for l in edit(&stdout).lines() {
        parser.line(l);
    }
    parser.finish(false, String::new(), None)
}

#[test]
fn a_429_alone_is_a_limit() {
    let out = limit_variant(|s| s.replace(LIMIT_TEXT, "request refused"));
    assert!(out.limit);
    assert_eq!(out.api_error_status, Some(429));
    assert_eq!(out.error.as_deref(), Some("request refused"));
}

#[test]
fn limit_text_alone_is_a_limit() {
    let out = limit_variant(|s| s.replace("\"http_status\":429", "\"http_status\":500"));
    assert!(out.limit);
    assert_eq!(out.api_error_status, Some(500));
    let out = limit_variant(|s| s.replace("\"http_status\":429,", ""));
    assert!(out.limit);
    assert_eq!(out.api_error_status, None);
}

/// The stream shows no compaction; Muse's session log does, for this run.
#[test]
fn a_compaction_is_read_from_the_session_log() {
    let (out, events, run) = replay("compaction", true);
    assert!(!events.iter().any(|e| matches!(e, Event::Compacted { .. })));
    assert_eq!(out.usage, usage(156434 - 117075, 726, 117075));
    let run = run.unwrap();
    assert_eq!(run, "01a269b9-3ae0-71c1-a4b2-701d88dd60a4");
    let log = std::fs::read(streams().join("muse-compaction.session.jsonl")).unwrap();
    assert_eq!(
        compactions(log.as_slice(), &run),
        [Event::Compacted {
            before: 31809,
            after: 46248
        }]
    );
    assert_eq!(compactions(log.as_slice(), "another-run"), []);
}

/// Stopped during a tool call: no terminal record, the session is kept and
/// the tool was running.
#[test]
fn a_stream_cut_short() {
    let dir = streams();
    let stdout = std::fs::read_to_string(dir.join("muse-cut-short.stdout")).unwrap();
    let mut parser = Parser::new();
    for l in stdout.lines() {
        parser.line(l);
    }
    assert!(parser.in_tool());
    let out = parser.finish(false, String::new(), None);
    assert_eq!(out.error.as_deref(), Some(NO_RESULT));
    assert_eq!(out.text, "");
    assert_eq!(
        out.session_id.as_deref(),
        Some("ebcc662b-101c-4673-ade0-f4110b552378")
    );
    assert_eq!(out.usage, Usage::default());
}

/// H2's mid-run channel against the real program: a message sent while a
/// tool call runs is answered `held`, because `muse exec` takes no session
/// message, and the model reads it in the one more turn the run gives it.
/// The tool call writes `started` when it begins and waits for `sent`, which
/// the test writes after the send, so the send is always inside the call.
/// Needs `muse` on PATH and its subscription; it starts a model.
#[test]
#[ignore = "starts the real muse CLI"]
fn a_message_sent_during_a_tool_call_is_held_and_read() {
    use harness::{Driver, Handle, Sent, Spec};
    use std::time::{Duration, Instant};
    let cwd = hermetic::temp_path("muse-live");
    std::fs::create_dir_all(&cwd).unwrap();
    let spec = Spec {
        driver: Driver::Muse,
        program: "muse".into(),
        cwd: cwd.clone(),
        model: "muse/muse-spark-1.3".into(),
        effort: None,
        prompt: "Run exactly this shell command: \
                 touch started; i=0; while [ ! -f sent ] && [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done\n\
                 When it returns, reply with the single word first."
            .into(),
        env: Vec::new(),
        resume: None,
        idle: Duration::from_secs(300),
        tool_idle: Duration::from_secs(300),
        deadline: None,
        grace: Duration::from_secs(5),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    };
    let handle = Handle::default();
    let sender = handle.clone();
    let dir = cwd.clone();
    // Wait for the tool call's own marker, send, then let the call return.
    let poster = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(180);
        while !dir.join("started").exists() {
            if Instant::now() > end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let sent = sender.send("Also reply with the word mango on its own line.");
        std::fs::write(dir.join("sent"), "").unwrap();
        Some(sent)
    });
    let finished = harness::run(&spec, &handle, &mut |_| {});
    let sent = poster.join().unwrap();
    let _ = std::fs::remove_dir_all(&cwd);
    assert_eq!(sent, Some(Sent::Held), "the model never started the tool");
    assert!(
        finished.last.text.to_lowercase().contains("mango"),
        "{}",
        finished.last.text
    );
    assert_eq!(
        finished.last.version.as_deref().map(|v| !v.is_empty()),
        Some(true)
    );
}
