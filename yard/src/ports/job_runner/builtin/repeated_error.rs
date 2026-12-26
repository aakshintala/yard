//! Whether a run's shell tool failed twice at the same command with the
//! same error text (`docs/design/roles.md`, section 10, "Owner threads").
//!
//! Holds: The supervisor's watch for a repeated command failure.
//!
//! Edit it for: What makes two failures the same one. It is read here, from
//! the harness's own events, because the session log cuts and redacts them.

use std::collections::HashSet;

use harness::Event;
use serde_json::Value;

/// The failed commands one run has seen.
#[derive(Debug, Default)]
pub(super) struct RepeatedError {
    failed: HashSet<(String, String)>,
    pub(super) seen: bool,
}

impl RepeatedError {
    /// Take one event of the run. Claude Code's shell tool is `Bash`; only
    /// its `command` is compared, not the description beside it.
    pub(super) fn watch(&mut self, event: &Event) {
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
        if name != "Bash" {
            return;
        }
        let Some(command) = serde_json::from_str::<Value>(input)
            .ok()
            .and_then(|input| Some(input.get("command")?.as_str()?.to_string()))
        else {
            return;
        };
        if !self.failed.insert((command, result.clone())) {
            self.seen = true;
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
            watch.watch(event);
        }
        watch.seen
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
