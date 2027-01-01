//! The hold on a tool's roles until the activation check passes its
//! installed version (t-1821).

use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::activations::tool_check::{RETRY_UNAVAILABLE_MS, expire, settle};

/// A tool and a check of it, both shell scripts reading files the test
/// writes.
pub(super) struct Tool {
    pub(super) h: Harness,
}

impl Tool {
    pub(super) fn new() -> Tool {
        Tool::with("")
    }

    /// [`Tool::new`] with `role` added to the role's table.
    fn with(role: &str) -> Tool {
        let mut h = harness(&format!(
            "max_parallel = 3\nimprove_every_hours = 0\n{role}"
        ));
        let roles = h.config.roles.as_mut().unwrap();
        let mut chief = roles[ROLE].clone();
        chief.chief = true;
        chief.activations = false;
        roles.insert("chief".to_string(), chief);
        let dir = h._dir.path().to_path_buf();
        let program = dir.join("claude");
        let version = dir.join("version");
        std::fs::write(&program, format!("#!/bin/sh\ncat {version:?}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        h.config.harness.get_mut("claude").unwrap().program = program.display().to_string();
        h.config.harness.get_mut("claude").unwrap().models = vec!["model-a".to_string()];
        // Each run of the check adds a line to `runs`.
        let script = format!(
            "echo \"$0 $2\" >> {:?}; cat {:?}",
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

    pub(super) fn version(&self, version: &str) {
        std::fs::write(self.h._dir.path().join("version"), version).unwrap();
    }

    /// The check's report: its result, the required refusal step's and the
    /// optional compaction step's.
    pub(super) fn report(&self, result: &str, refusal: &str, compaction: &str) {
        let version = std::fs::read_to_string(self.h._dir.path().join("version")).unwrap();
        let report = json!({"driver": "claude", "version": version, "result": result, "steps": [
            {"step": 6, "name": "refusal", "required": true,
             "result": refusal, "detail": "the call ran"},
            {"step": 7, "name": "compaction", "required": false,
             "result": compaction, "detail": "no state"},
        ]});
        std::fs::write(self.h._dir.path().join("report"), report.to_string()).unwrap();
    }

    pub(super) fn alerts(&self, to: &str) -> Vec<String> {
        self.h
            .store
            .read_posts(&PostFilter {
                addressee: to,
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    }

    pub(super) fn open(&self, key: &str) -> bool {
        self.h.store.open_card_for(key, true).unwrap().is_some()
    }

    pub(super) fn runs(&self) -> usize {
        std::fs::read_to_string(self.h._dir.path().join("runs"))
            .map_or(0, |runs| runs.lines().count())
    }

    /// Queue a run of the role on a new ticket.
    pub(super) fn queue(&self) -> i64 {
        let ticket = ticket(&self.h.store, "t", &[]).id;
        self.h.park(ticket);
        self.h.rows().last().unwrap().id
    }

    /// Whether a tick starts each of `ids`; it may start other runs of
    /// the role too.
    pub(super) fn starts(started: Vec<i64>, ids: &[i64]) {
        assert!(ids.iter().all(|id| started.contains(id)), "{started:?}");
    }

    /// Two ticks with the check ending between them; the second's starts.
    fn check(&self) -> Vec<i64> {
        assert_eq!(self.h.tick(), Vec::<i64>::new());
        settle(&self.h.config.jobs.state);
        self.h.tick()
    }

    pub(super) fn held(&self, id: i64) -> Option<String> {
        self.h.row(id).held
    }
}

#[test]
fn a_timed_out_check_cannot_pass_even_if_it_wrote_a_pass_report() {
    let mut tool = Tool::new();
    let marker = tool.h._dir.path().join("check-started");
    let report = tool.h._dir.path().join("report");
    let script = format!("cat {report:?}; touch {marker:?}; sleep 60");
    tool.h.config.jobs.activation_check =
        Some(["/bin/sh", "-c", &script].map(str::to_string).to_vec());
    let id = tool.queue();
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    for _ in 0..200 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(marker.exists(), "the check did not write its report");
    expire(&tool.h.config.jobs.state, "claude");
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude 1.0 is not checked: the check timed out"
    );
    assert_eq!(
        tool.h
            .store
            .tool_check(&tool.h.config.service.host, "claude")
            .unwrap()
            .passed,
        None
    );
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
    let alerts = tool.alerts("chief");
    assert!(tool.alerts("owner").is_empty());
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    for part in [
        "flywheel cannot start",
        "The chief fixes claude or goes back to a version that passed.",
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

    let alerts = tool.alerts("chief");
    assert!(tool.alerts("owner").is_empty());
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("flywheel can carry on"));
    assert!(alerts[0].contains("The chief fixes claude or goes back to a version that passed."));
    assert!(alerts[0].contains("Failed: step 7 compaction: no state"));
    assert!(tool.open("tool-check-optional:claude:1.0"));

    // A later version that passes whole ends it.
    tool.version("2.0");
    tool.report("passed", "passed", "passed");
    let next = tool.queue();
    Tool::starts(tool.check(), &[next]);
    assert!(!tool.open("tool-check-optional:claude:1.0"));
}

#[test]
fn an_explicit_sign_in_failure_goes_to_the_owner() {
    let tool = Tool::new();
    let report = json!({"driver":"claude", "version":"1.0", "result":"failed", "steps":[
        {"step":1, "name":"codeword", "required":true, "result":"failed", "detail":"Not logged in; please log in"}
    ]});
    std::fs::write(tool.h._dir.path().join("report"), report.to_string()).unwrap();
    let id = tool.queue();
    assert!(tool.check().is_empty());
    assert!(tool.held(id).is_some());
    let alerts = tool.alerts("owner");
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].contains("The owner needs to sign in to claude"));
    assert!(alerts[0].contains("flywheel cannot start"));
    assert!(tool.alerts("chief").is_empty());

    // A retry must not send a second alert to a different recipient.
    tool.h.clock.advance(Duration::from_secs(6 * 60 * 60));
    assert!(tool.check().is_empty());
    assert_eq!(tool.alerts("owner").len(), 1);
    assert!(tool.alerts("chief").is_empty());
    tool.version("2.0");
    tool.report("passed", "passed", "passed");
    Tool::starts(tool.check(), &[id]);
    assert!(!tool.open("tool-check:claude:1.0"));
}

#[test]
fn fiber_version_in_pass_report_starts_the_role() {
    let mut tool = Tool::new();
    let fiber = tool.h.config.harness.remove("claude").unwrap();
    tool.h.config.harness.insert("fiber".into(), fiber);
    tool.version("fiber 1.2.0 (5cfc3f3)");
    let report = json!({"driver": "fiber", "version": "1.2.0", "result": "passed", "steps": []});
    std::fs::write(tool.h._dir.path().join("report"), report.to_string()).unwrap();
    let id = tool.queue();
    let started = tool.check();
    assert!(started.contains(&id), "held: {:?}", tool.held(id));
}

/// Whether a fiber tool printing `printed` starts its queued role on `report`.
fn fiber_starts(printed: &str, report: serde_json::Value) -> bool {
    let mut tool = Tool::new();
    let fiber = tool.h.config.harness.remove("claude").unwrap();
    tool.h.config.harness.insert("fiber".into(), fiber);
    tool.version(printed);
    std::fs::write(tool.h._dir.path().join("report"), report.to_string()).unwrap();
    let id = tool.queue();
    tool.check().contains(&id)
}

#[test]
fn a_fiber_report_of_another_version_or_tool_is_no_pass() {
    let pass = |driver: &str, version: &str| json!({"driver": driver, "version": version, "result": "passed", "steps": []});
    assert!(!fiber_starts(
        "fiber 1.2.0 (5cfc3f3)",
        pass("fiber", "1.2.1")
    ));
    assert!(!fiber_starts(
        "fiber 1.2.0 (5cfc3f3)",
        pass("claude", "1.2.0")
    ));
    // A line with no version after the name has nothing to match.
    assert!(!fiber_starts("fiber", pass("fiber", "")));
}

#[test]
fn a_report_of_another_version_is_no_pass() {
    let tool = Tool::new();
    tool.report("passed", "passed", "passed");
    tool.version("2.0");
    let id = tool.queue();

    assert_eq!(tool.check(), Vec::<i64>::new());

    assert_eq!(
        tool.held(id).unwrap(),
        "claude 2.0 is not checked: the check reported claude 1.0, not this version"
    );
    // The check was given the program the version was read from.
    let program = tool.h._dir.path().join("claude").display().to_string();
    let runs = std::fs::read_to_string(tool.h._dir.path().join("runs")).unwrap();
    assert_eq!(runs, format!("claude {program}\n"));
}

#[test]
fn a_version_command_that_hangs_holds_the_role_and_says_why() {
    let tool = Tool::new();
    let program = tool.h._dir.path().join("claude");
    std::fs::write(&program, "#!/bin/sh\nsleep 600\n").unwrap();
    let id = tool.queue();

    assert_eq!(tool.h.tick(), Vec::<i64>::new());

    assert_eq!(
        tool.held(id).unwrap(),
        "the version of claude cannot be read: --version did not end in 2 s"
    );
}

#[test]
fn with_no_check_set_the_version_in_use_goes_on_and_the_next_is_held() {
    let mut tool = Tool::new();
    tool.h.config.jobs.activation_check = None;
    let first = tool.queue();

    Tool::starts(tool.h.tick(), &[first]);
    assert!(tool.open("tool-check-unset:claude:1.0"));
    let alerts = tool.alerts("chief");
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].contains("flywheel can carry on for now"));
    assert!(alerts[0].contains("When claude updates, they stop until a check passes"));
    assert!(alerts[0].contains("The chief sets up"));
    assert!(tool.alerts("owner").is_empty());

    tool.version("2.0");
    let id = tool.queue();
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude 2.0 has no activation check: [jobs] activation_check is not set"
    );
    assert!(tool.open("tool-check-unset:claude:2.0"));
    let alerts = tool.alerts("chief");
    assert!(
        alerts
            .iter()
            .any(|alert| alert.contains("flywheel cannot start"))
    );
}

#[test]
fn an_existing_owner_alert_is_not_rewritten_or_duplicated_to_the_chief() {
    use crate::store::cards::Card;

    let mut tool = Tool::new();
    tool.h.config.jobs.activation_check = None;
    let card = Card {
        first: "claude 1.0 has no activation check.".into(),
        means: "Roles go on with this version.".into(),
        act: vec!["The operator sets [jobs] activation_check.".into()],
        controls: vec![],
        evidence: vec!["Installed version: 1.0.".into()],
        detail: None,
        key: None,
    };
    tool.h
        .store
        .card_once(
            PostKind::Alert,
            "owner",
            None,
            "tool-check-unset:claude:1.0",
            card,
        )
        .unwrap();
    let original = tool.alerts("owner");
    assert_eq!(original.len(), 1);
    let id = tool.queue();
    Tool::starts(tool.h.tick(), &[id]);
    assert_eq!(tool.alerts("owner"), original);
    assert!(tool.alerts("chief").is_empty());
    assert!(tool.open("tool-check-unset:claude:1.0"));
}

#[test]
fn a_run_is_held_on_the_tool_of_the_model_it_takes() {
    let mut tool = Tool::with(
        "wake_models.alert = { model = \"model-b\", effort = \"low\", family = \"family-a\" }",
    );
    let mut other = tool.h.config.harness["claude"].clone();
    other.program = "/no/such/tool".to_string();
    other.models = vec!["model-b".to_string()];
    tool.h.config.harness.insert("fiber".to_string(), other);
    let ticket = ticket(&tool.h.store, "t", &[]).id;
    tool.h
        .store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some(ROLE.into()),
            kind: PostKind::Alert,
            ticket: Some(ticket),
            reply_to: None,
            body: format!("{ticket} stalled"),
        })
        .unwrap();

    // Alerts are swept up on the quarter hour.
    assert_eq!(super::role_sweeps::boundary(&tool.h), Vec::<i64>::new());
    settle(&tool.h.config.jobs.state);
    assert_eq!(tool.h.tick(), Vec::<i64>::new());

    let id = tool.h.rows().last().unwrap().id;
    let why = tool.held(id).unwrap();
    assert!(
        why.starts_with("the version of fiber cannot be read"),
        "{why}"
    );
    // Claude, which serves the role's own model, was never asked.
    assert_eq!(tool.runs(), 0);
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
    assert!(tool.alerts("chief").is_empty());
    assert!(tool.alerts("owner").is_empty());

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

#[test]
fn a_role_placed_elsewhere_needs_its_account_logged_in_and_a_pass_kept_for_it() {
    use crate::ports::job_runner::TargetTool;
    use crate::worker::protocol::ToolReport;
    let tool = Tool::new();
    let host = tool.h.config.service.host.clone();
    tool.h.store.tool_passed(&host, "claude", "1.0").unwrap();
    let digest = "a".repeat(64);
    for (place, version) in [
        (format!("third/yard-role/{digest}"), "1.0"),
        (format!("second/another-role/{digest}"), "1.0"),
        (format!("second/yard-role/{}", "b".repeat(64)), "1.0"),
        (format!("second/yard-role/{digest}"), "2.0"),
    ] {
        tool.h.store.tool_passed(&place, "claude", version).unwrap();
    }
    let target = |signed_in| TargetTool {
        host: "second".to_string(),
        account: "yard-role".to_string(),
        policy_digest: digest.clone(),
        report: ToolReport {
            found: true,
            signed_in,
            login_unread: false,
            version: Some("1.0".to_string()),
            home: None,
            sign_in_made: None,
        },
    };
    tool.h.jobs.place_on(target(Some(false)));
    let id = tool.queue();

    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude is not logged in for account yard-role on second"
    );

    tool.h.jobs.place_on(target(Some(true)));
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude 1.0 is being checked for account yard-role on second"
    );

    tool.h
        .store
        .tool_passed(&format!("second/yard-role/{digest}"), "claude", "1.0")
        .unwrap();
    // A login status command that did not finish holds, pass or not.
    let mut unread = target(None);
    unread.report.login_unread = true;
    tool.h.jobs.place_on(unread);
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "whether claude is logged in cannot be checked for account yard-role on second"
    );

    tool.h.jobs.place_on(target(Some(true)));
    Tool::starts(tool.h.tick(), &[id]);
    assert_eq!(tool.held(id), None);

    // A runner that cannot be asked holds, though yardd's own tool passed.
    let id = tool.queue();
    tool.h.jobs.unaskable("the link is down");
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude cannot be asked about: job runner: the link is down"
    );
}

#[test]
fn no_activation_check_still_holds_a_role_whose_account_is_not_ready() {
    use crate::ports::job_runner::TargetTool;
    use crate::worker::protocol::ToolReport;
    let mut tool = Tool::new();
    tool.h.config.jobs.activation_check = Some(Vec::new());
    let target = |found, signed_in| TargetTool {
        host: "second".to_string(),
        account: "yard-role".to_string(),
        policy_digest: "a".repeat(64),
        report: ToolReport {
            found,
            signed_in,
            login_unread: false,
            version: None,
            home: None,
            sign_in_made: None,
        },
    };
    tool.h.jobs.place_on(target(false, None));
    let id = tool.queue();

    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude is not installed for account yard-role on second"
    );

    tool.h.jobs.place_on(target(true, Some(false)));
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    assert_eq!(
        tool.held(id).unwrap(),
        "claude is not logged in for account yard-role on second"
    );

    // Ready, with no version and no pass anywhere: it starts.
    tool.h.jobs.place_on(target(true, Some(true)));
    Tool::starts(tool.h.tick(), &[id]);
}

#[test]
fn a_placed_role_starts_when_its_tool_has_no_way_to_ask_for_a_login() {
    use crate::ports::job_runner::TargetTool;
    use crate::worker::protocol::ToolReport;
    let tool = Tool::new();
    let digest = "a".repeat(64);
    tool.h
        .store
        .tool_passed(&format!("second/yard-role/{digest}"), "claude", "1.0")
        .unwrap();
    tool.h.jobs.place_on(TargetTool {
        host: "second".to_string(),
        account: "yard-role".to_string(),
        policy_digest: digest,
        report: ToolReport {
            found: true,
            signed_in: None,
            login_unread: false,
            version: Some("1.0".to_string()),
            home: None,
            sign_in_made: None,
        },
    });
    let id = tool.queue();

    // A tool with no way to ask reports the same `None`, and starts.
    Tool::starts(tool.h.tick(), &[id]);
    assert_eq!(tool.runs(), 0);
}
