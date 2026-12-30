//! The hold on a tool's roles until the activation check passes its
//! installed version (t-1821).

use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::activations::tool_check::{RETRY_UNAVAILABLE_MS, settle};

/// A tool and a check of it, both shell scripts reading files the test
/// writes.
struct Tool {
    h: Harness,
}

impl Tool {
    fn new() -> Tool {
        let mut h = harness("max_parallel = 3\nimprove_every_hours = 0");
        let dir = h._dir.path().to_path_buf();
        let program = dir.join("claude");
        let version = dir.join("version");
        std::fs::write(&program, format!("#!/bin/sh\ncat {version:?}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        h.config.harness.get_mut("claude").unwrap().program = program.display().to_string();
        h.config.harness.get_mut("claude").unwrap().models = vec!["model-a".to_string()];
        // Each run of the check adds a line to `runs`.
        let script = format!(
            "echo \"$0\" >> {:?}; cat {:?}",
            dir.join("runs"),
            dir.join("report")
        );
        h.config.jobs.activation_check =
            Some(["/bin/sh", "-c", &script].map(str::to_string).to_vec());
        let tool = Tool { h };
        tool.version("1.0");
        tool.report("passed", "passed", "passed");
        tool
    }

    fn version(&self, version: &str) {
        std::fs::write(self.h._dir.path().join("version"), version).unwrap();
    }

    /// The check's report: its result, the required refusal step's and the
    /// optional compaction step's.
    fn report(&self, result: &str, refusal: &str, compaction: &str) {
        let report = json!({"result": result, "steps": [
            {"step": 6, "name": "refusal", "required": true,
             "result": refusal, "detail": "the call ran"},
            {"step": 7, "name": "compaction", "required": false,
             "result": compaction, "detail": "no state"},
        ]});
        std::fs::write(self.h._dir.path().join("report"), report.to_string()).unwrap();
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.h._dir.path().join("runs"))
            .map_or(0, |runs| runs.lines().count())
    }

    /// Queue a run of the role on a new ticket.
    fn queue(&self) -> i64 {
        let ticket = ticket(&self.h.store, "t", &[]).id;
        self.h.park(ticket);
        self.h.rows().last().unwrap().id
    }

    /// Whether a tick starts each of `ids`; it may start other runs of
    /// the role too.
    fn starts(started: Vec<i64>, ids: &[i64]) {
        assert!(ids.iter().all(|id| started.contains(id)), "{started:?}");
    }

    /// Two ticks with the check ending between them; the second's starts.
    fn check(&self) -> Vec<i64> {
        assert_eq!(self.h.tick(), Vec::<i64>::new());
        settle(&self.h.config.jobs.state);
        self.h.tick()
    }

    fn held(&self, id: i64) -> Option<String> {
        self.h.row(id).held
    }
}

#[test]
fn a_new_version_is_checked_once_and_held_roles_then_start() {
    let tool = Tool::new();
    let id = tool.queue();

    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(tool.held(id).unwrap(), "claude 1.0 is being checked");
    let line = crate::cli::activation_line(&tool.h.row(id));
    assert!(
        line.ends_with(" held: claude 1.0 is being checked"),
        "{line}"
    );
    settle(&tool.h.config.jobs.state);
    Tool::starts(tool.h.tick(), &[id]);
    assert_eq!(tool.held(id), None);
    assert_eq!(tool.runs(), 1);

    // The same version is not checked again.
    let next = tool.queue();
    Tool::starts(tool.h.tick(), &[next]);
    assert_eq!(tool.runs(), 1);
}

#[test]
fn a_required_failure_holds_every_activation_with_one_alert_until_one_passes() {
    let tool = Tool::new();
    let first = tool.queue();
    assert_eq!(tool.check(), [first]);
    tool.version("2.0");
    tool.report("failed", "failed", "passed");
    let (a, b) = (tool.queue(), tool.queue());

    assert_eq!(tool.check(), Vec::<i64>::new());

    let why = "claude 2.0 failed its activation check: step 6 refusal: the call ran";
    assert_eq!(tool.held(a).unwrap(), why);
    assert_eq!(tool.held(b).unwrap(), why);
    assert_eq!(tool.runs(), 2);
    let alerts = tool.h.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    for part in [
        "claude 2.0 failed its activation check.",
        "Last version that passed: 1.0. New version: 2.0.",
        "Failed: step 6 refusal: the call ran",
    ] {
        assert!(alerts[0].contains(part), "{}", alerts[0]);
    }

    tool.version("2.1");
    tool.report("passed", "passed", "passed");
    Tool::starts(tool.check(), &[a, b]);
}

#[test]
fn an_optional_failure_alerts_and_lets_roles_start() {
    let tool = Tool::new();
    tool.report("passed", "passed", "failed");
    let id = tool.queue();

    assert_eq!(tool.check(), [id]);

    let alerts = tool.h.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("Failed: step 7 compaction: no state"));
}

#[test]
fn an_unavailable_check_holds_a_new_version_and_runs_again_later() {
    let tool = Tool::new();
    let first = tool.queue();
    assert_eq!(tool.check(), [first]);
    tool.version("2.0");
    tool.report("unavailable", "unavailable", "passed");
    let id = tool.queue();

    assert_eq!(tool.check(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude 2.0 is not checked: unavailable, step 6 refusal: the call ran"
    );
    assert_eq!(tool.runs(), 2);
    assert!(tool.h.alerts().is_empty());

    // The version that passed keeps its result.
    tool.version("1.0");
    Tool::starts(tool.h.tick(), &[id]);

    tool.version("2.0");
    tool.report("passed", "passed", "passed");
    tool.h
        .clock
        .advance(Duration::from_millis(RETRY_UNAVAILABLE_MS as u64));
    let next = tool.queue();
    Tool::starts(tool.check(), &[next]);
    assert_eq!(tool.runs(), 3);
}

#[test]
fn an_unavailable_check_keeps_the_result_a_version_has() {
    let tool = Tool::new();
    let host = tool.h.config.service.host.clone();
    let store = &tool.h.store;
    store.tool_passed(&host, "claude", "1.0").unwrap();

    store
        .tool_not_passed(&host, "claude", "1.0", "unavailable", false)
        .unwrap();

    let id = tool.queue();
    Tool::starts(tool.h.tick(), &[id]);
    assert_eq!(tool.runs(), 0);
}

#[test]
fn a_version_that_cannot_be_read_holds_the_role_and_says_why() {
    let tool = Tool::new();
    std::fs::remove_file(tool.h._dir.path().join("version")).unwrap();
    let id = tool.queue();

    assert_eq!(tool.h.tick(), Vec::<i64>::new());

    let why = tool.held(id).unwrap();
    assert!(
        why.starts_with("the version of claude cannot be read: --version exited"),
        "{why}"
    );
    assert_eq!(tool.runs(), 0);
}
