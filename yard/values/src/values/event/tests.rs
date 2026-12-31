use super::*;
use crate::values::ids::Timestamp;
use crate::values::step::{ParkReason, Step};

fn row(name: &str, payload: Value) -> EventRow {
    EventRow {
        seq: 1,
        ticket: TicketId(1),
        name: name.to_string(),
        payload,
        at: Timestamp(0),
    }
}

#[test]
fn an_event_is_stored_as_its_name_and_a_payload_object() {
    let event = Event::Fixed {
        job: JobId(7),
        commit: CommitSha("c2".to_string()),
        round: 1,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        evidence_notes: Vec::new(),
        claims: Vec::new(),
        node: None,
    };
    let (name, payload) = event.to_row().unwrap();
    assert_eq!(name, "fix.done");
    assert_eq!(payload, json!({"job": 7, "commit": "c2", "round": 1}));
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), event);
    let (name, payload) = event.to_record().unwrap();
    assert_eq!(
        payload,
        json!({"job": 7, "commit": "c2", "round": 1, "node": "fix", "outcome": "done"})
    );
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), event);

    // The only current evidence note reports a finding not sent to the fix.
    let note = |case: &str| {
        row(
            "fix.done",
            json!({"job": 7, "commit": "c2", "round": 1,
                   "evidence_notes": [{"finding": 3, "case": case}]}),
        )
    };
    let Event::Fixed {
        evidence_notes,
        report,
        ..
    } = Event::from_row(&note("not_sent")).unwrap()
    else {
        panic!("not a fix event");
    };
    assert_eq!(report, None);
    assert_eq!(evidence_notes[0].finding, FindingId(3));
    assert_eq!(
        evidence_notes[0].case,
        super::super::evidence::Case::NotSent
    );
    for obsolete in ["repeated", "cut", "empty"] {
        assert!(Event::from_row(&note(obsolete)).is_err(), "{obsolete}");
    }
}

/// A CI failure and a suspected flake are stored and read back; a
/// failure written without `rerun_failed` reads as a first failure.
#[test]
fn a_ci_failure_and_a_suspected_flake_round_trip() {
    let failed = Event::CiFailed {
        commit: CommitSha("c1".to_string()),
        checks: vec!["test".to_string()],
        rerun_failed: true,
        new: vec!["t::a".to_string()],
        jobs: Vec::new(),
        build_failed: Vec::new(),
        tests: Vec::new(),
    };
    let (name, payload) = failed.to_row().unwrap();
    assert_eq!(name, "wait_ci.failed");
    assert_eq!(
        payload,
        json!({"commit": "c1", "checks": ["test"], "rerun_failed": true, "new": ["t::a"]})
    );
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), failed);
    let logged = Event::CiFailed {
        commit: CommitSha("c1".to_string()),
        checks: vec!["test".to_string()],
        rerun_failed: false,
        new: Vec::new(),
        jobs: Vec::new(),
        build_failed: Vec::new(),
        tests: vec!["t::a".to_string(), "job:ci/lint".to_string()],
    };
    let (_, payload) = logged.to_row().unwrap();
    assert_eq!(payload["tests"], json!(["t::a", "job:ci/lint"]));
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), logged);
    let first = row("wait_ci.failed", json!({"commit": "c1", "checks": []}));
    assert!(matches!(
        Event::from_row(&first).unwrap(),
        Event::CiFailed {
            rerun_failed: false,
            ..
        }
    ));
    let flake = Event::FlakeSuspected {
        job: JobId(4),
        commit: CommitSha("c1".to_string()),
        what: "passed 20 local runs".to_string(),
    };
    let (name, payload) = flake.to_row().unwrap();
    assert_eq!(name, "fix_ci.flake");
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), flake);
}

#[test]
fn a_node_event_without_node_and_outcome_reads_as_the_default_node_s() {
    let old = row("fix.done", json!({"job": 7, "commit": "c2", "round": 1}));
    let event = Event::from_row(&old).unwrap();
    assert!(matches!(event, Event::Fixed { round: 1, .. }), "{event:?}");
    let mark = event.mark().unwrap();
    assert_eq!((mark.node.as_str(), mark.outcome), ("fix", "done"));
    // An event no node writes as its result carries neither.
    let (_, payload) = Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    }
    .to_record()
    .unwrap();
    assert_eq!(payload, json!({"by": "flywheel"}));
}

#[test]
fn a_node_event_whose_outcome_is_not_its_work_is_no_such_event() {
    let asked = row(
        "fix.done",
        json!({"job": 7, "commit": "c2", "round": 1, "node": "fix", "outcome": "question"}),
    );
    assert!(matches!(
        Event::from_row(&asked).unwrap(),
        Event::Other { .. }
    ));
    let review = Event::Reviewed {
        node: None,
        job: JobId(3),
        review: ReviewId(1),
        commit: CommitSha("c1".to_string()),
        findings: vec![FindingId(4)],
        kind: ReviewKind::Behaviour,
        causes: Vec::new(),
    };
    let (name, payload) = review.to_record().unwrap();
    assert_eq!(payload["node"], "behaviour_review");
    assert_eq!(payload["outcome"], "findings");
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), review);
}

#[test]
fn a_verify_is_recorded_under_the_node_whose_findings_it_judged() {
    let verify = Event::Verified {
        job: JobId(5),
        commit: CommitSha("c2".to_string()),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Causes::default(),
        reading: None,
        unquoted: Vec::new(),
        node: Some("behaviour_review".to_string()),
        warning: None,
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    };
    let (name, payload) = verify.to_record().unwrap();
    assert_eq!(payload["node"], "behaviour_review");
    assert_eq!(payload["outcome"], "approved");
    assert!(payload.get("unsent").is_none());
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), verify);
    // One with no node is the first review node's, as before.
    let old = row("verify.done", json!({"job": 5, "commit": "c2", "open": []}));
    let event = Event::from_row(&old).unwrap();
    assert_eq!(event.mark().unwrap().node, "code_review");
    assert!(matches!(event, Event::Verified { unsent, .. } if unsent.is_empty()));
    let mut scoped = verify;
    if let Event::Verified { open, unsent, .. } = &mut scoped {
        open.push(FindingId(9));
        unsent.push(FindingId(9));
    }
    let (name, payload) = scoped.to_record().unwrap();
    assert_eq!(payload["unsent"], json!([9]));
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), scoped);
}

#[test]
fn a_park_report_is_the_parked_payload() {
    let event = Event::Parked(ParkReport {
        step: Step::WaitCi,
        reason: ParkReason::CiFailed,
        seen: "failed checks: ci".to_string(),
        logs: vec!["logs/job-1.log".to_string()],
    });
    let (name, payload) = event.to_row().unwrap();
    assert_eq!(name, "parked");
    assert_eq!(
        payload,
        json!({
            "step": "wait_ci",
            "reason": "ci_failed",
            "seen": "failed checks: ci",
            "logs": ["logs/job-1.log"],
        })
    );
    assert_eq!(Event::from_row(&row(&name, payload)).unwrap(), event);
}

#[test]
fn an_unknown_name_keeps_its_row_and_a_bad_payload_is_an_error() {
    let unknown = row("board.posted", json!({"thread": 3}));
    let other = Event::Other {
        name: "board.posted".to_string(),
        payload: json!({"thread": 3}),
    };
    assert_eq!(Event::from_row(&unknown).unwrap(), other);
    assert_eq!(
        other.to_row().unwrap(),
        ("board.posted".to_string(), json!({"thread": 3}))
    );
    assert!(Event::from_row(&row("push.done", json!({"commit": 5}))).is_err());
}

#[test]
fn an_unpark_reads_with_or_without_who() {
    let by = Event::from_row(&row("unparked", json!({"by": "flywheel"}))).unwrap();
    assert_eq!(
        by,
        Event::Unparked {
            by: "flywheel".to_string(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Causes::new(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        }
    );
    let bare = Event::from_row(&row("unparked", json!({}))).unwrap();
    assert_eq!(
        bare,
        Event::Unparked {
            by: String::new(),
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Causes::new(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        }
    );
}
