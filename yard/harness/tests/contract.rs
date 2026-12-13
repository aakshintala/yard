//! Contract tests: recorded Claude Code 2.1.337 streams and the result the
//! parser must give. No test starts a model.
//!
//! `limit` is not a real recording: no limit message was available to
//! record. It is `clean-end` with its result line edited to the error a
//! usage limit gives (`is_error` true, the limit text). The others are real
//! recordings made with `scripts/record.sh`.

#[path = "../../src/testing/hermetic.rs"]
mod hermetic;

use harness::claude::{NO_RESULT, Parser};
use harness::{Event, Outcome, Usage, status};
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
