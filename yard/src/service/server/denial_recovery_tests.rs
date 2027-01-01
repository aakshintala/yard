//! Correction of a denied park through the service and the host's transcript reader.

use super::*;
use crate::conductor::{ConductorError, Report};
use crate::ports::PortError;
use crate::ports::github::BaseCi;
use crate::ports::job_runner::{JobKind, JobState, Usage};
use std::path::PathBuf;

struct TranscriptHost(PathBuf);

impl Lanes for TranscriptHost {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!()
    }
    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        unreachable!()
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!()
    }
    fn recover_denial(
        &self,
        _: &str,
        session: &str,
        stored: serde_json::Value,
        rules: serde_json::Value,
    ) -> Result<serde_json::Value, ConductorError> {
        let stored = serde_json::from_value(stored).unwrap();
        let rules = serde_json::from_value(rules).unwrap();
        let call =
            crate::session_log::recover::transcript(&self.0, session, &stored, &rules, vec![])
                .map_err(|why| PortError::Failed {
                    port: "job_runner",
                    message: why.into(),
                })?;
        Ok(serde_json::to_value(call).unwrap())
    }
}

#[test]
fn corrects_an_open_park_only_from_a_matching_transcript() {
    let dir = crate::testing::TempDir::new("denial", "service-correction");
    let config = slot_host_tests::config(&dir, &[], 1);
    let (mut server, _) = slot_host_tests::server(config, &[]);
    let projects = dir.join("projects");
    let project = projects.join("project");
    std::fs::create_dir_all(&project).unwrap();
    server.lanes = Arc::new(TranscriptHost(projects));
    let store = Store::open_configured(&server.config.get(), server.clock.clone()).unwrap();
    let ticket = crate::store::testing::ticket(&store, "work", &[]).id;
    let run = store.start_run(ticket, "host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let session = "12345678-1234-1234-1234-123456789abc";
    let command = format!("printf first\nprintf '%s' '{}'", "x".repeat(2200));
    let input = json!({"command": command}).to_string();
    let result = "The user doesn't want to proceed";
    store.log_append(&job.key, 0, &[json!({"kind":"tool", "at":1, "name":"Bash", "text": &input[..2000], "result":result, "failed":true, "left_out":input.len()-2000})]).unwrap();
    let usage = Usage {
        session_id: Some(session.into()),
        harness: Some("claude".into()),
        ..Usage::default()
    };
    store
        .finish_job_using(job.id, JobState::Failed, "log", None, &usage)
        .unwrap();
    let seen = format!(
        "command: [summary]\nrefused: no\nhost: host\njob: {}\nmodel: test",
        job.id.0
    );
    store
        .append_event(
            ticket,
            "parked",
            &json!({"step":"build", "reason":"denied", "seen":seen}),
        )
        .unwrap();
    let path = project.join(format!("{session}.jsonl"));
    let call = json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":command}}]}});
    let reply = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","is_error":true,"content":result}]}});
    std::fs::write(&path, format!("{call}\n{reply}\n")).unwrap();
    let ask = || {
        let request = Request {
            command: Command::Park {
                command: ParkCommand::CorrectDenial { ticket },
            },
            stdin: String::new(),
            token: None,
        };
        let caller = Caller {
            actor: actor::Actor::Admin,
            token: Presented::None,
        };
        server.execute(&request, &caller, None, &mut || false)
    };
    std::fs::remove_file(&path).unwrap();
    let error = ask().unwrap_err().to_string();
    assert!(error.contains("transcript"), "{error}");
    assert_eq!(
        store
            .denial_recovery(ticket, "admin", true)
            .unwrap()
            .selector,
        "[summary]"
    );
    std::fs::write(&path, format!("{call}\n{reply}\n")).unwrap();
    ask().unwrap();
    assert_eq!(
        store
            .denial_recovery(ticket, "admin", true)
            .unwrap()
            .selector,
        command
    );
}

#[test]
fn historical_secret_cut_from_the_stored_event_never_reaches_a_correction() {
    let dir = crate::testing::TempDir::new("denial", "historical-secret");
    let config = slot_host_tests::config(&dir, &[], 1);
    let (mut server, _) = slot_host_tests::server(config, &[]);
    let projects = dir.join("projects");
    let project = projects.join("project");
    std::fs::create_dir_all(&project).unwrap();
    server.lanes = Arc::new(TranscriptHost(projects));
    let store = Store::open_configured(&server.config.get(), server.clock.clone()).unwrap();
    let ticket = crate::store::testing::ticket(&store, "work", &[]).id;
    let run = store.start_run(ticket, "host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let session = "12345678-1234-1234-1234-123456789abc";
    let secret = "former-job-credential-no-longer-in-inventory";
    let command = format!("printf '{}{secret}'", "x".repeat(2200));
    let input = json!({"command":command}).to_string();
    let old = crate::session_log::Redactor::new(
        &crate::session_log::LogRules::default(),
        vec![secret.into()],
        None,
    )
    .unwrap();
    let cleaned = old.remove(&input).0;
    let result = "The user doesn't want to proceed";
    store.log_append(&job.key, 0, &[json!({"kind":"tool", "at":1, "name":"Bash", "text": &cleaned[..2000], "result":result, "failed":true, "left_out":cleaned.len()-2000})]).unwrap();
    let usage = Usage {
        session_id: Some(session.into()),
        harness: Some("claude".into()),
        ..Usage::default()
    };
    store
        .finish_job_using(job.id, JobState::Failed, "log", None, &usage)
        .unwrap();
    let seen = format!(
        "command: [summary]\nrefused: no\nhost: host\njob: {}\nmodel: test",
        job.id.0
    );
    store
        .append_event(
            ticket,
            "parked",
            &json!({"step":"build", "reason":"denied", "seen":seen}),
        )
        .unwrap();
    let call = json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":command}}]}});
    let reply = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","is_error":true,"content":result}]}});
    std::fs::write(
        project.join(format!("{session}.jsonl")),
        format!("{call}\n{reply}\n"),
    )
    .unwrap();
    let request = Request {
        command: Command::Park {
            command: ParkCommand::CorrectDenial { ticket },
        },
        stdin: String::new(),
        token: None,
    };
    let caller = Caller {
        actor: actor::Actor::Admin,
        token: Presented::None,
    };
    let error = server
        .execute(&request, &caller, None, &mut || false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("different retained length"), "{error}");
    assert!(!error.contains(secret));
    let plan = store.denial_recovery(ticket, "admin", true).unwrap();
    assert!(!serde_json::to_string(&plan.tools).unwrap().contains(secret));
    assert_eq!(plan.selector, "[summary]");
}
