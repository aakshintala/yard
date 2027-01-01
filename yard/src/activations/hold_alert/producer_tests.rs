//! Real remote preflight failures reach the alert without losing their cause.

use std::time::Duration;

use crate::activations::tests::{ROLE, harness};
use crate::config::{Enforce, RoleMachine};
use crate::ports::PortError;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::{JobHandle, JobResult, JobRunner, JobSpec, JobState, TargetTool};
use crate::store::{Subject, alerts::AlertKind};
use crate::worker::protocol::{TargetCheck, ToolReport};

/// Only the remote preflight replies differ from the ordinary fake runner.
struct Preflight<'a> {
    jobs: &'a FakeJobRunner,
    tool: Result<Option<TargetTool>, PortError>,
    check: Result<TargetCheck, PortError>,
    relay: Result<(), PortError>,
}

impl JobRunner for Preflight<'_> {
    fn target_tool(&self, _: &str, _: &str, _: &str) -> Result<Option<TargetTool>, PortError> {
        self.tool.clone()
    }
    fn target_check(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<TargetCheck, PortError> {
        self.check.clone()
    }
    fn open_relay(&self, _: &str) -> Result<(), PortError> {
        self.relay.clone()
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.jobs.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.jobs.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

fn failed() -> PortError {
    PortError::Failed {
        port: "runner",
        message: "refused".into(),
    }
}

fn disconnected() -> PortError {
    PortError::HostDown {
        host: "other".into(),
    }
}

#[test]
fn real_remote_refusals_keep_their_cause_in_the_waiting_alert() {
    // Each case drives a real tick, including persistence and alert reconciliation.
    // The literal cause and first line catch a producer misclassifying a fault.
    let cases = [
        (
            "mapping",
            "mapping",
            "its account mapping is missing",
            "Placing the role there",
        ),
        (
            "enforcement",
            "enforcement",
            "identity enforcement is off",
            "A new target machine's role account",
        ),
        (
            "changed",
            "mapping-changed",
            "its account mapping changed",
            "section 6",
        ),
        (
            "tool-link",
            "link",
            "the machine is not connected",
            "A lane host with",
        ),
        (
            "check-link",
            "link",
            "the machine is not connected",
            "A lane host with",
        ),
        (
            "relay-link",
            "link",
            "the machine is not connected",
            "A lane host with",
        ),
        (
            "runner",
            "runner",
            "its runner isn't answering",
            "A new target machine's role account",
        ),
        (
            "check-runner",
            "runner",
            "its runner isn't answering",
            "A new target machine's role account",
        ),
        (
            "relay",
            "relay",
            "its relay was refused",
            "A new target machine's role account",
        ),
        (
            "missing",
            "tool-missing:claude",
            "Claude isn't installed there",
            "Placing the role there",
        ),
        (
            "signed-out",
            "tool-signin:claude",
            "Claude isn't signed in there",
            "Placing the role there",
        ),
        (
            "unread-signin",
            "tool-signin-unread:claude",
            "Claude's sign-in can't be read there",
            "Placing the role there",
        ),
        (
            "unread-version",
            "tool-version:claude",
            "Claude's version can't be read there",
            "Placing the role there",
        ),
        (
            "checking",
            "check:claude",
            "Claude is waiting for its activation check",
            "A new target machine's role account",
        ),
    ];
    for (case, cause, reason, remedy) in cases {
        let mut h = harness("max_parallel = 3\nimprove_every_hours = 0");
        h.config.identity.enforce = Enforce::On;
        let claude = h.config.harness.get_mut("claude").unwrap();
        claude.models = vec!["model-a".into()];
        claude.carries_env = true;
        h.config.jobs.activation_check = Some(vec!["check".into()]);
        if case != "mapping" {
            h.config
                .roles
                .as_mut()
                .unwrap()
                .get_mut(ROLE)
                .unwrap()
                .machines
                .insert(
                    "other".into(),
                    RoleMachine {
                        account: "role-account".into(),
                        uid: 1234,
                        runner: "/run/role/runner.sock".into(),
                        policy_digest: "a".repeat(64),
                    },
                );
        }
        if case == "enforcement" {
            h.config.identity.enforce = Enforce::Off;
        }
        let row = h
            .store
            .start_activation(ROLE, Subject::parse("improve").unwrap(), "owner")
            .unwrap();
        let db = crate::store::testing::connection(&h.store);
        db.execute(
            "UPDATE activation_placements SET host = 'other' WHERE activation = ?1",
            [row.id],
        )
        .unwrap();
        if case == "changed" {
            db.execute("INSERT INTO role_routes (activation, key, host, generation, account, runner, mapping_revision) VALUES (?1, ?2, 'other', 1, 'role-account', '/run/role/runner.sock', 'old-revision')", rusqlite::params![row.id, row.job_key()]).unwrap();
        }
        let mut report = ToolReport {
            found: true,
            signed_in: Some(true),
            login_unread: false,
            version: Some("1.0".into()),
            home: None,
            sign_in_made: None,
        };
        match case {
            "missing" => report.found = false,
            "signed-out" => report.signed_in = Some(false),
            "unread-signin" => {
                report.signed_in = None;
                report.login_unread = true;
            }
            "unread-version" => report.version = None,
            _ => (),
        }
        let target = TargetTool {
            host: "other".into(),
            account: "role-account".into(),
            policy_digest: "a".repeat(64),
            report,
        };
        let tool = match case {
            "tool-link" => Err(disconnected()),
            "runner" => Err(failed()),
            _ => Ok(Some(target)),
        };
        let check = match case {
            "check-link" => Err(disconnected()),
            "check-runner" => Err(failed()),
            _ => Ok(TargetCheck::Running),
        };
        let relay = match case {
            "relay-link" => Err(disconnected()),
            "relay" => Err(failed()),
            _ => Ok(()),
        };
        // The relay is reached only after the tool check passes.
        if matches!(case, "relay" | "relay-link") {
            h.store
                .tool_passed(
                    &format!("other/role-account/{}", "a".repeat(64)),
                    "claude",
                    "1.0",
                )
                .unwrap();
        }
        let jobs = Preflight {
            jobs: &h.jobs,
            tool,
            check,
            relay,
        };
        assert!(
            crate::activations::tick(&h.store, &h.config, &jobs)
                .unwrap()
                .is_empty(),
            "{case}"
        );
        assert_eq!(
            h.store
                .activation_hold(row.id)
                .unwrap()
                .map(|(cause, _)| cause),
            Some(cause.into()),
            "{case}"
        );
        h.clock.advance(Duration::from_secs(301));
        assert!(
            crate::activations::tick(&h.store, &h.config, &jobs)
                .unwrap()
                .is_empty(),
            "{case}"
        );
        let keys = h.store.open_alert_keys(AlertKind::Host).unwrap();
        assert_eq!(keys.len(), 1, "{case}: {keys:?}");
        let alert = h.store.open_alert(&keys[0]).unwrap().unwrap();
        let post = h.store.post(alert.post.or(alert.owner).unwrap()).unwrap();
        let text = format!("{} {}", post.body, post.detail.unwrap_or_default());
        assert!(
            text.contains(&format!("Flywheel can't start on other: {reason}")),
            "{case}: {text}"
        );
        assert!(text.contains(remedy), "{case}: {text}");
        h.store.stop_activation(row.id).unwrap();
        crate::activations::tick(&h.store, &h.config, &jobs).unwrap();
        assert!(
            h.store.open_alert_keys(AlertKind::Host).unwrap().is_empty(),
            "{case}"
        );
    }
}
