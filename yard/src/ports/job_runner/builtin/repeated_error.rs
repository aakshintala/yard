//! Whether a run's shell tool failed twice at the same command with the
//! same error text (`docs/design/roles.md`, section 10, "Owner threads").
//!
//! Holds: The supervisor's watch for a repeated command failure.
//!
//! Edit it for: What makes two failures the same one. It is read here, from
//! the harness's own events, because the session log cuts and redacts them.

use std::collections::HashSet;
use std::sync::LazyLock;

use harness::Event;
use regex::Regex;
use serde_json::Value;

/// What changes between two runs of one command that fails the same way: a
/// date, a clock time with seconds, and a duration.
static VARYING: LazyLock<Regex> = LazyLock::new(|| {
    let time = r"\d{1,2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?";
    let date = format!(r"\d{{4}}-\d{{2}}-\d{{2}}([T ]{time})?");
    let duration = r"\b\d+(\.\d+)?\s?(ns|us|µs|ms|s)\b";
    #[allow(clippy::expect_used)] // a fixed pattern, compiled by the tests
    Regex::new(&format!("{date}|{time}|{duration}")).expect("a fixed pattern")
});

/// The failed commands one run has seen.
#[derive(Debug, Default)]
pub(super) struct RepeatedError {
    failed: HashSet<(String, String)>,
    /// When the first repeat was seen, in milliseconds since the epoch.
    pub(super) seen_at: Option<i64>,
}

impl RepeatedError {
    /// Take one event of the run, seen at `now`. The shell tool is `Bash`
    /// on Claude Code and `shell` on Fiber; only its `command` is compared,
    /// not the description beside it.
    pub(super) fn watch(&mut self, event: &Event, now: i64) {
        let Event::Tool {
            name,
            input,
            result,
            failed: true,
            ..
        } = event
        else {
            return;
        };
        if !matches!(name.as_str(), "Bash" | "shell") {
            return;
        }
        let Some(command) = serde_json::from_str::<Value>(input)
            .ok()
            .and_then(|input| Some(input.get("command")?.as_str()?.to_string()))
        else {
            return;
        };
        let error = VARYING.replace_all(result, "_").into_owned();
        if !self.failed.insert((command, error)) {
            self.seen_at.get_or_insert(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, command: &str, description: &str, result: &str, failed: bool) -> Event {
        Event::Tool {
            name: name.to_string(),
            input: serde_json::json!({"command": command, "description": description}).to_string(),
            result: result.to_string(),
            failed,
            action: None,
        }
    }

    fn seen(events: &[Event]) -> bool {
        let mut watch = RepeatedError::default();
        for event in events {
            watch.watch(event, 1);
        }
        watch.seen_at.is_some()
    }

    #[test]
    fn the_same_command_failing_twice_alike_is_seen() {
        let first = call("Bash", "make", "Build", "Exit code 2", true);
        let again = call("Bash", "make", "Build again", "Exit code 2", true);
        let other = call("Bash", "ls", "List", "Exit code 2", true);
        assert!(!seen(std::slice::from_ref(&first)));
        assert!(seen(&[first, other, again]));
    }

    #[test]
    fn dates_times_and_durations_do_not_make_an_error_new() {
        let at = |time: &str, took: &str| {
            let out = format!("{time} error: src/a.rs:12:40 bad, after {took}\nExit code 2");
            call("Bash", "make", "Build", &out, true)
        };
        assert!(seen(&[
            at("2026-01-02T10:11:12.5Z", "3.2s"),
            at("2026-01-03 23:59:01", "410 ms"),
        ]));
        let line = |n: u32| {
            call(
                "Bash",
                "make",
                "Build",
                &format!("src/a.rs:{n}:40 bad"),
                true,
            )
        };
        assert!(!seen(&[line(12), line(13)]));
    }

    #[test]
    fn fibers_shell_tool_counts_and_the_first_repeat_sets_the_time() {
        let fail = call("shell", "make", "", "Exit code 2.", true);
        let mut watch = RepeatedError::default();
        for (now, seen_at) in [(5, None), (7, Some(7)), (9, Some(7))] {
            watch.watch(&fail, now);
            assert_eq!(watch.seen_at, seen_at);
        }
    }

    #[test]
    fn a_different_command_error_tool_or_a_success_is_not() {
        let first = call("Bash", "make", "Build", "Exit code 2", true);
        for second in [
            call("Bash", "make all", "Build", "Exit code 2", true),
            call("Bash", "make", "Build", "Exit code 1", true),
            call("Bash", "make", "Build", "Exit code 2", false),
        ] {
            assert!(!seen(&[first.clone(), second]));
        }
        let read = call("Read", "make", "Build", "Exit code 2", true);
        assert!(!seen(&[read.clone(), read]));
    }
}
