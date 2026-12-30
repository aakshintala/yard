//! Expectations for shared values that must survive moving below storage.

use std::time::Duration;

use super::clock::Clock;
use super::clock::fake::FakeClock;
use super::git::{closed_ref, kept_ref, parked_ref, wip_ref};
use super::ids::{TicketId, Timestamp};
use super::runner::{Description, Diagnosis, JobKind, JobOutput, JobResult};

// Wrong reference names strand the saved work a move or close must restore.
#[test]
fn saved_work_reference_names_keep_their_namespaces_and_branch() {
    assert_eq!(wip_ref("yard/topic"), "refs/yard/wip/yard/topic");
    assert_eq!(parked_ref("yard/topic"), "refs/yard/parked/yard/topic");
    assert_eq!(kept_ref("yard/topic"), "refs/yard/kept/yard/topic");
    assert_eq!(closed_ref(TicketId(12)), "refs/yard/closed/t-12");
}

// A backwards wall-clock step must not delay a job's in-memory wait.
#[test]
fn the_fake_clock_keeps_elapsed_time_when_the_wall_clock_steps_back() {
    let clock = FakeClock::new(Timestamp(10_000));
    clock.advance(Duration::from_millis(500));
    clock.step(Timestamp(1_000));
    assert_eq!(clock.now(), Timestamp(1_000));
    assert_eq!(clock.monotonic(), Duration::from_millis(500));
    clock.sleep(Duration::from_secs(2));
    assert_eq!(clock.now(), Timestamp(3_000));
    assert_eq!(clock.monotonic(), Duration::from_millis(2_500));
}

// Changed wire values would lose a worker's finished result or misread its verdict.
#[test]
fn runner_wire_values_and_legacy_result_defaults_are_unchanged() {
    use serde_json::json;

    assert_eq!(
        serde_json::to_value(JobKind::Behaviour).unwrap(),
        json!("review-behaviour")
    );
    assert_eq!(
        serde_json::to_value(JobKind::PlanVerify).unwrap(),
        json!("plan-verify")
    );
    assert_eq!(
        serde_json::to_value(Description::Both).unwrap(),
        json!("problem,after")
    );
    let diagnosis = JobOutput::Diagnosis(Diagnosis::NotFound {
        ruled_out: vec!["race".to_string()],
    });
    let wire = json!({"type": "diagnosis", "verdict": "not_found", "ruled_out": ["race"]});
    assert_eq!(serde_json::to_value(&diagnosis).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<JobOutput>(wire).unwrap(),
        diagnosis
    );
    let result: JobResult = serde_json::from_value(json!({
        "log": "job.log", "tokens": null, "output": {"type": "none"}
    }))
    .unwrap();
    assert_eq!(result.log, "job.log");
    assert_eq!(result.tokens, None);
    assert_eq!(result.usage.input_tokens, None);
    assert_eq!(result.usage.cost_usd, None);
    assert_eq!(result.output, JobOutput::None);
    assert_eq!(result.errors, None);
    assert!(!result.cut);
}
