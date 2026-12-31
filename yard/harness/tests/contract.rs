//! Contract tests: recorded Claude Code 2.1.337 streams and the result the
//! parser must give, then the shared suite every driver listed in it must
//! pass on its own recordings (Claude Code and Grok Build). No test starts a
//! model.
//!
//! `antigravity-start` and `antigravity-resume` are redacted recordings from
//! agy 1.6.4. `antigravity-cut` is the prefix of a recorded interrupted
//! run before its result. `antigravity-bad-model` is a recording; its limit
//! case was made by hand because no limit was encountered.
//!
//! `limit` is not a real recording: no limit message was available to
//! record. It is `clean-end` with its result line edited to the error a
//! usage limit gives (`is_error` true, the limit text). The others are real
//! recordings made with `scripts/record.sh`. `grok-limit` is not a real
//! recording either, for the same reason: it is `grok-plain-answer` with
//! everything after its first line replaced by an `error` record with a usage
//! limit's text. The other `grok-*` streams are described in `grok.rs`.

use crate::hermetic;

use harness::claude::{NO_RESULT, Parser};
use harness::{Driver, Event, Outcome, Usage, status};
use std::path::{Path, PathBuf};

fn streams() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streams")
}

/// The outcome and the events of a recorded stream.
fn replay(name: &str, resumed: bool, clean_exit: bool) -> (Outcome, Vec<Event>) {
    let dir = streams();
    let stdout = std::fs::read_to_string(dir.join(format!("{name}.stdout"))).unwrap();
    let stderr = std::fs::read_to_string(dir.join(format!("{name}.stderr"))).unwrap();
    let mut parser = Parser::new(resumed);
    let events = stdout.lines().flat_map(|l| parser.line(l)).collect();
    (parser.finish(clean_exit, stderr, None), events)
}

fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Usage {
    Usage {
        input,
        output,
        cache_read,
        cache_write,
    }
}

const SESSION: &str = "4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647";

#[test]
fn a_clean_end() {
    let (out, events) = replay("clean-end", false, true);
    assert_eq!(out.text, "hello-yard\n\nSTATUS: DONE");
    assert_eq!(out.error, None);
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "DONE"
    );
    assert_eq!(out.usage, usage(4, 96, 37766, 20197));
    assert_eq!(out.cost_usd, Some(0.00446546));
    assert_eq!(out.session_id.as_deref(), Some(SESSION));
    assert_eq!(out.version.as_deref(), Some("2.1.337"));
    assert_eq!(out.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(events[0], Event::Session(SESSION.into()));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Usage(_)))
            .count(),
        2
    );
}

/// The same session resumed: the result's usage and cost are this run's
/// own, and the earlier run's are in neither.
#[test]
fn a_resumed_run_counts_only_its_own_turns() {
    let (first, _) = replay("clean-end", false, true);
    let (out, _) = replay("resumed", true, true);
    assert_eq!(out.session_id, first.session_id);
    assert_eq!(out.usage, usage(2, 16, 30092, 623));
    assert_eq!(out.cost_usd, Some(0.00043372));
    // The harness's total covers both runs; it is never this run's cost.
    let text = std::fs::read_to_string(streams().join("resumed.stdout")).unwrap();
    assert!(text.contains("\"total_cost_usd\":0.00489918"));
}

#[test]
fn a_harness_error() {
    let (out, _) = replay("harness-error", false, false);
    assert_eq!(out.text, "");
    assert!(
        out.error
            .as_deref()
            .unwrap()
            .starts_with("There's an issue with the selected model (no-such-model)")
    );
    assert!(!out.limit);
    assert_eq!(out.api_error_status, Some(404));
    assert!(out.stderr.contains("unrecognized_model"));
    assert_eq!(out.model.as_deref(), Some("no-such-model"));
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "ERROR"
    );
    assert!(!harness::retryable(&out, false));
}

#[test]
fn a_limit_message() {
    let (out, _) = replay("limit", false, true);
    assert_eq!(out.text, "");
    assert!(out.limit);
    assert_eq!(
        out.error.as_deref(),
        Some("You've hit your limit · resets 5pm (UTC)")
    );
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "ERROR"
    );
}

#[test]
fn a_compaction() {
    let (out, events) = replay("compaction", true, true);
    assert!(events.contains(&Event::Compacted {
        before: 30733,
        after: 9090
    }));
    assert_eq!(out.session_id.as_deref(), Some(SESSION));
    assert_eq!(out.error, None);
}

/// SIGTERM mid-answer: no result line, so the run is an error with the
/// session kept for a resume.
#[test]
fn a_stream_cut_short() {
    let (out, _) = replay("cut-short", false, false);
    assert_eq!(out.error.as_deref(), Some(NO_RESULT));
    assert_eq!(out.text, "");
    assert_eq!(
        out.session_id.as_deref(),
        Some("c384f141-c1af-4294-ba2d-579499ea429b")
    );
    assert_eq!(
        status::derive(&out.text, out.is_error, out.clean_exit),
        "ERROR"
    );
}

/// The outcome and the events of a recorded stream, read by `driver`'s
/// parser as a run that continued `launched` (None for a fresh one).
fn replay_as(
    driver: Driver,
    name: &str,
    clean_exit: bool,
    launched: Option<&str>,
) -> (Outcome, Vec<Event>) {
    let dir = streams();
    let stdout = std::fs::read_to_string(dir.join(format!("{name}.stdout"))).unwrap();
    let stderr = if driver == Driver::Antigravity {
        String::new()
    } else {
        std::fs::read_to_string(dir.join(format!("{name}.stderr"))).unwrap()
    };
    match driver {
        Driver::Claude => {
            let mut parser = Parser::new(launched.is_some());
            let mut events: Vec<Event> = stdout.lines().flat_map(|l| parser.line(l)).collect();
            events.extend(parser.flush());
            (parser.finish(clean_exit, stderr, launched), events)
        }
        Driver::Grok => {
            // The id the run was started with is in its recorded argv.
            let argv = std::fs::read_to_string(dir.join(format!("{name}.argv"))).unwrap();
            let mut words = argv.split_whitespace();
            words.find(|w| *w == "--session-id" || *w == "--resume");
            let mut parser = harness::grok::Parser::new(words.next());
            let mut events: Vec<Event> = stdout.lines().flat_map(|l| parser.line(l)).collect();
            events.extend(parser.flush());
            (parser.finish(clean_exit, stderr, launched), events)
        }
        Driver::Antigravity => {
            let mut parser = harness::antigravity::Parser::new();
            let events = stdout.lines().flat_map(|l| parser.line(l)).collect();
            (parser.finish(clean_exit, stderr, launched), events)
        }
        Driver::Pi => {
            let mut parser = harness::pi::Parser::new();
            let mut events: Vec<Event> = stdout.lines().flat_map(|l| parser.line(l)).collect();
            events.extend(parser.flush());
            (parser.finish(clean_exit, stderr, launched), events)
        }
        Driver::Codex | Driver::Fiber => unreachable!("not in the shared suite"),
    }
}

/// The drivers the shared suite holds, and each one's recording of a case.
struct Recordings {
    driver: Driver,
    clean_end: &'static str,
    /// The same session as `clean_end`, resumed.
    resumed: &'static str,
    harness_error: &'static str,
    limit: &'static str,
    /// Stopped mid-run: no result line.
    cut_short: &'static str,
}

const DRIVERS: [Recordings; 4] = [
    Recordings {
        driver: Driver::Pi,
        clean_end: "pi-plain-answer",
        resumed: "pi-resume-answer",
        harness_error: "pi-error-bad-model",
        limit: "pi-limit",
        cut_short: "pi-cancelled",
    },
    Recordings {
        driver: Driver::Antigravity,
        clean_end: "antigravity-start",
        resumed: "antigravity-resume",
        harness_error: "antigravity-bad-model",
        limit: "antigravity-limit",
        cut_short: "antigravity-cut",
    },
    Recordings {
        driver: Driver::Claude,
        clean_end: "clean-end",
        resumed: "resumed",
        harness_error: "harness-error",
        limit: "limit",
        cut_short: "cut-short",
    },
    Recordings {
        driver: Driver::Grok,
        clean_end: "grok-plain-answer",
        resumed: "grok-resume-answer",
        harness_error: "grok-error-bad-model",
        limit: "grok-limit",
        cut_short: "grok-cancel-mid-tool",
    },
];

/// Every driver: a clean end is `DONE` with its text, its session first in
/// the events, the model's text as an event and a usage.
#[test]
fn every_driver_reads_a_clean_end() {
    for d in DRIVERS {
        let (out, events) = replay_as(d.driver, d.clean_end, true, None);
        let at = format!("{:?}", d.driver);
        assert!(out.text.ends_with("STATUS: DONE"), "{at}: {}", out.text);
        assert_eq!(out.error, None, "{at}");
        assert_eq!(out.is_error, Some(false), "{at}");
        assert!(!out.limit, "{at}");
        assert_eq!(
            status::derive(&out.text, out.is_error, out.clean_exit),
            "DONE",
            "{at}"
        );
        let session = out.session_id.clone().expect(&at);
        assert_eq!(events[0], Event::Session(session), "{at}");
        assert!(out.model.is_some(), "{at}");
        assert!(
            events.iter().any(|e| matches!(e, Event::Said(_))),
            "{at}: {events:?}"
        );
        assert_ne!(out.usage, Usage::default(), "{at}");
        // Claude Code's per-turn counts are the stream's own and may lag the
        // result line's, so only their presence is shared.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Usage(u) if *u != Usage::default())),
            "{at}: a usage event: {events:?}"
        );
    }
}

/// Every driver: a resumed session keeps its id and counts its own usage.
#[test]
fn every_driver_resumes_the_same_session() {
    for d in DRIVERS {
        let at = format!("{:?}", d.driver);
        let (first, _) = replay_as(d.driver, d.clean_end, true, None);
        let id = first.session_id.clone().expect(&at);
        let (out, _) = replay_as(d.driver, d.resumed, true, Some(&id));
        assert_eq!(out.session_id.as_deref(), Some(id.as_str()), "{at}");
        assert_eq!(
            status::derive(&out.text, out.is_error, out.clean_exit),
            "DONE",
            "{at}"
        );
        assert_ne!(out.usage, first.usage, "{at}: the resumed run's own usage");
    }
}

/// Every driver: an error the harness reports is never the text, is not a
/// limit and is not retried.
#[test]
fn every_driver_keeps_a_harness_error_out_of_the_text() {
    for d in DRIVERS {
        let at = format!("{:?}", d.driver);
        let (out, _) = replay_as(d.driver, d.harness_error, false, None);
        assert_eq!(out.text, "", "{at}");
        assert!(!out.error.as_deref().expect(&at).is_empty(), "{at}");
        assert_eq!(out.is_error, Some(true), "{at}");
        assert!(!out.limit, "{at}");
        assert_eq!(
            status::derive(&out.text, out.is_error, out.clean_exit),
            "ERROR",
            "{at}"
        );
        assert!(!harness::retryable(&out, false), "{at}");
    }
}

/// Every driver: a usage limit is read as one, with its message as the
/// error and never the text.
#[test]
fn every_driver_reads_a_limit() {
    for d in DRIVERS {
        let at = format!("{:?}", d.driver);
        let (out, _) = replay_as(d.driver, d.limit, true, None);
        assert!(out.limit, "{at}");
        assert_eq!(out.text, "", "{at}");
        assert!(
            harness::claude::is_limit(out.error.as_deref().expect(&at)),
            "{at}"
        );
        assert_eq!(
            status::derive(&out.text, out.is_error, out.clean_exit),
            "ERROR",
            "{at}"
        );
    }
}

/// Every driver: a run stopped mid-stream has no result, is an error, and
/// keeps the session the stream showed for a resume.
#[test]
fn every_driver_keeps_the_session_of_a_stream_cut_short() {
    for d in DRIVERS {
        let at = format!("{:?}", d.driver);
        let (out, events) = replay_as(d.driver, d.cut_short, false, None);
        assert_eq!(out.error.as_deref(), Some(NO_RESULT), "{at}");
        assert_eq!(out.text, "", "{at}");
        assert_eq!(out.is_error, Some(true), "{at}");
        let session = out.session_id.clone().expect(&at);
        assert!(events.contains(&Event::Session(session)), "{at}");
        assert_eq!(
            status::derive(&out.text, out.is_error, out.clean_exit),
            "ERROR",
            "{at}"
        );
    }
}

#[test]
fn every_recorded_stream_passes_the_leak_scan() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = hermetic::command("bash")
        .arg(dir.join("scripts/leak-scan.sh"))
        .arg(streams())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
