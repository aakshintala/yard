//! The common path, diagnosis and platform-only causes.

use super::*;

#[test]
fn the_common_path_advances_one_step_per_event() {
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    let path = [
        (claimed(), Step::Questions),
        (asked(&[]), Step::Build),
        (
            Event::Built {
                job: JobId(1),
                commit: sha("c1"),
                node: None,
            },
            Step::Check,
        ),
        (
            Event::Checked {
                job: JobId(2),
                commit: sha("c1"),
                receipt: None,
            },
            Step::Push,
        ),
        (Event::Pushed { commit: sha("c1") }, Step::OpenPr),
        (Event::PrOpened { pr: PrNumber(5) }, Step::WaitCi),
        (
            Event::CiPassed {
                commit: sha("c1"),
                checks: Vec::new(),
            },
            Step::Review,
        ),
        (reviewed(&[]), Step::Review),
        (review(ReviewKind::Behaviour, &[]), Step::Merge),
        (
            Event::Merged {
                pr: PrNumber(5),
                commit: sha("m1"),
            },
            Step::AfterMerge,
        ),
    ];

    let mut events = Vec::new();
    assert_eq!(at_published(&events, None), Position::Run(Step::Claim));
    for (event, next) in path {
        events.push(event);
        let pr = events.contains(&Event::PrOpened { pr: PrNumber(5) });
        assert_eq!(
            at_published(&events, pr.then_some(&green)),
            Position::Run(next)
        );
    }
    events.push(Event::AfterMerge {
        unblocked: vec![TicketId(2)],
    });
    assert_eq!(at_published(&events, None), Position::Finished);
}

#[test]
fn an_adopted_head_waits_on_ci_again_even_when_ci_passed_on_it_before() {
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    let mut events = up_to_review(&[]);
    events.push(Event::HeadAdopted {
        from: sha("c1"),
        commit: sha("c1"),
        by: "flywheel".to_string(),
        note: "back on c1".to_string(),
        rewritten: false,
        abandoned: None,
    });
    assert_eq!(
        at_published(&events, Some(&green)),
        Position::Run(Step::Check)
    );
    events.push(Event::Checked {
        job: JobId(9),
        commit: sha("c1"),
        receipt: None,
    });
    assert_eq!(
        at_published(&events, Some(&green)),
        Position::Run(Step::WaitCi)
    );
}

#[test]
fn a_bug_is_diagnosed_before_it_is_built() {
    let mut events = vec![claimed(), asked(&[])];
    let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
    assert_eq!(bug(&events), Position::Run(Step::Diagnose));
    events.push(Event::Diagnosed {
        job: JobId(1),
        report: "logs/job-1.log".to_string(),
        verdict: None,
        host_refused: None,
        node: None,
    });
    assert_eq!(bug(&events), Position::Run(Step::Build));
}

fn diagnosed(job: i64, verdict: Diagnosis) -> Event {
    Event::Diagnosed {
        job: JobId(job),
        report: format!("logs/job-{job}.log"),
        verdict: Some(verdict),
        host_refused: None,
        node: None,
    }
}

fn not_found(why: &str) -> Diagnosis {
    Diagnosis::NotFound {
        ruled_out: vec![why.to_string(), "the cache".to_string()],
    }
}

/// review-rounds.md section 2a: a `diagnose.done` with no `verdict`, as
/// recorded before verdicts, reads as a confirmed cause; one with a
/// verdict reads it back with every field.
#[test]
fn a_diagnosis_record_without_a_verdict_reads_as_confirmed() {
    let old = serde_json::json!({"job": 1, "report": "logs/job-1.log"});
    let row = |payload: serde_json::Value| crate::store::EventRow {
        seq: 1,
        ticket: crate::types::TicketId(1),
        name: "diagnose.done".to_string(),
        payload,
        at: crate::types::Timestamp(0),
    };
    let event = Event::from_row(&row(old)).unwrap();
    assert!(
        matches!(&event, Event::Diagnosed { verdict: None, .. }),
        "{event:?}"
    );
    let events = vec![claimed(), asked(&[]), event];
    let at = position(TicketKind::Bug.into(), &events, None).position;
    assert_eq!(at, Position::Run(Step::Build));

    let confirmed = diagnosed(
        1,
        Diagnosis::Confirmed {
            file: "src/a.rs".to_string(),
            line: 4,
            test: None,
            command: Some("cargo test a".to_string()),
            local: false,
            ci_job: Some("check-macos".to_string()),
            host: None,
            written: false,
            test_patch: None,
        },
    );
    let (_, payload) = confirmed.to_row().unwrap();
    assert_eq!(
        payload,
        serde_json::json!({
            "job": 1, "report": "logs/job-1.log", "verdict": "confirmed",
            "file": "src/a.rs", "line": 4, "command": "cargo test a",
            "local": false, "ci_job": "check-macos"
        })
    );
    assert_eq!(Event::from_row(&row(payload)).unwrap(), confirmed);
    let missing = not_found("the parser");
    let (_, payload) = diagnosed(1, missing).to_row().unwrap();
    assert_eq!(
        payload,
        serde_json::json!({
            "job": 1, "report": "logs/job-1.log", "verdict": "not_found",
            "ruled_out": ["the parser", "the cache"]
        })
    );
}

/// review-rounds.md section 2b: a cause not found parks at `diagnose`;
/// a ruling sends the ticket to build. A diagnosis run again after
/// `diagnose.again` that finds none parks again.
#[test]
fn a_cause_not_found_parks_until_a_ruling_or_a_second_diagnosis() {
    let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
    let stop = park(
        Step::Diagnose,
        ParkReason::CauseNotFound,
        "no cause found; ruled out: the parser | the cache".to_string(),
    );
    let mut events = vec![claimed(), asked(&[]), diagnosed(1, not_found("the parser"))];
    assert_eq!(bug(&events), stop);
    events.push(parked(Step::Diagnose, ParkReason::CauseNotFound));
    // The ruling gives the cause: the build goes on.
    let mut ruled = events.clone();
    ruled.push(Event::Unparked {
        by: "surveyor".to_string(),
        ruling: Some("D-1-1".to_string()),
        findings: Vec::new(),
        not_a_gap: false,
        causes: crate::store::Causes::new(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert_eq!(bug(&ruled), Position::Run(Step::Build));

    // Run again: the diagnosis runs, and a second not found parks.
    events.push(Event::DiagnoseAgain {
        by: "surveyor".to_string(),
    });
    events.push(Event::Unparked {
        by: "surveyor".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: crate::store::Causes::new(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert_eq!(bug(&events), Position::Run(Step::Diagnose));
    assert!(Facts::fold(&events).diagnosed_again);
    events.push(diagnosed(2, not_found("the parser")));
    assert_eq!(bug(&events), stop);
}

/// move.md section 4a: a capture ends the `cause_not_found` park and the
/// diagnosis runs again on the ordinary list; a second cause not found
/// parks again, and `diagnose.again` is still unused.
#[test]
fn a_capture_runs_the_diagnosis_again_on_the_ordinary_list() {
    let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
    let mut events = vec![
        claimed(),
        asked(&[]),
        diagnosed(1, not_found("the parser")),
        parked(Step::Diagnose, ParkReason::CauseNotFound),
        Event::CaptureFiled {
            capture: crate::types::TicketId(2),
            by: "surveyor".to_string(),
        },
        unparked(None),
    ];
    assert_eq!(bug(&events), Position::Run(Step::Diagnose));
    let facts = Facts::fold(&events);
    assert!(!facts.diagnose_deep && !facts.diagnosed_again);
    assert_eq!(facts.captures, [crate::types::TicketId(2)]);
    events.push(diagnosed(2, not_found("the lock")));
    let stop = park(
        Step::Diagnose,
        ParkReason::CauseNotFound,
        "no cause found; ruled out: the lock | the cache".to_string(),
    );
    assert_eq!(bug(&events), stop);
    assert_eq!(
        Facts::fold(&events).ruled_out,
        ["the parser", "the cache", "the lock"]
    );
}

/// move.md section 4a: a ticket reopened after a quiet close starts at
/// its claim and then diagnoses, no park left, with what was ruled out
/// and a used `diagnose.again` kept.
#[test]
fn a_reopened_ticket_diagnoses_again_keeping_its_record() {
    let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
    let mut events = vec![
        claimed(),
        asked(&[]),
        diagnosed(1, not_found("the parser")),
        parked(Step::Diagnose, ParkReason::CauseNotFound),
        Event::DiagnoseAgain {
            by: "surveyor".to_string(),
        },
        unparked(None),
        diagnosed(2, not_found("the lock")),
        parked(Step::Diagnose, ParkReason::CauseNotFound),
        Event::CloseRequested {
            reason: crate::store::QUIET.to_string(),
            by: "yardd".to_string(),
        },
        Event::TicketReopened {
            by: "yardd".to_string(),
        },
    ];
    assert_eq!(bug(&events), Position::Run(Step::Claim));
    events.push(claimed());
    assert_eq!(bug(&events), Position::Run(Step::Diagnose));
    let facts = Facts::fold(&events);
    assert!(facts.reopened && facts.diagnosed_again && !facts.diagnose_deep);
    assert_eq!(facts.ruled_out, ["the parser", "the cache", "the lock"]);
}

/// A confirmed cause that fails only where the local check does not
/// run, with the CI job that runs there, or `null`.
fn platform_only(ci_job: Option<&str>) -> Event {
    diagnosed(
        1,
        Diagnosis::Confirmed {
            file: "src/a.rs".to_string(),
            line: 4,
            test: Some("a::on_macos".to_string()),
            command: None,
            local: false,
            ci_job: ci_job.map(str::to_string),
            host: None,
            written: false,
            test_patch: None,
        },
    )
}

/// A role's unpark naming a CI job, or waiving the proof.
fn unparked_proof(ci_job: Option<&str>, waive_proof: bool) -> Event {
    Event::Unparked {
        by: "surveyor".to_string(),
        ruling: Some("D-1-1".to_string()),
        findings: Vec::new(),
        not_a_gap: false,
        causes: crate::store::Causes::new(),
        ci_job: ci_job.map(str::to_string),
        waive_proof,
        recheck: false,
        why: None,
        pushed: None,
    }
}

/// A green read of `c1` with check `ci` and each named check, ended
/// with its conclusion.
fn read_with(named: &[(&str, &str)]) -> PrRead {
    let mut read = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    let PrRead::Ready(snapshot) = &mut read else {
        unreachable!()
    };
    for (name, conclusion) in named {
        snapshot.checks.push(Check {
            name: name.to_string(),
            state: CheckState::Passed,
            run: None,
            queued: false,
            platform: None,
            conclusion: Some(conclusion.to_string()),
        });
    }
    read
}

/// review-rounds.md section 2c: `local: false` with `ci_job` null parks
/// with `no_ci_job` at `diagnose`; naming a job or waiving the proof
/// sends the ticket to build. A local reproduction needs no CI job.
#[test]
fn a_platform_only_cause_with_no_ci_job_parks_at_diagnose() {
    let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
    let mut events = vec![claimed(), asked(&[]), platform_only(None)];
    assert_eq!(
        bug(&events),
        park(
            Step::Diagnose,
            ParkReason::NoCiJob,
            "reproduces only where the local check does not run; no CI job runs there".to_string(),
        )
    );
    events.push(parked(Step::Diagnose, ParkReason::NoCiJob));
    for unpark in [
        unparked_proof(Some("check-macos"), false),
        unparked_proof(None, true),
    ] {
        let mut released = events.clone();
        released.push(unpark);
        assert_eq!(bug(&released), Position::Run(Step::Build));
    }
    let named = Facts::fold(&[
        platform_only(None),
        unparked_proof(Some("check-macos"), false),
    ]);
    assert_eq!(named.proof_job(), Some("check-macos"));
    // A plain ruling changes nothing about the proof.
    events.push(unparked_proof(None, false));
    assert!(matches!(
        bug(&events),
        Position::Park(ParkReport {
            reason: ParkReason::NoCiJob,
            ..
        })
    ));
}

/// review-rounds.md section 2c: at the CI wait, a green read proves the
/// fix only when the named check ended `success` on the head; absent,
/// `skipped` or `neutral` parks with `no_ci_job`. A waived proof, or a
/// job a role named since, decides it instead.
#[test]
fn a_platform_only_fix_waits_on_its_ci_job_succeeding() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        platform_only(Some("check-macos")),
        Event::Built {
            job: JobId(1),
            commit: sha("c1abcdef99"),
            node: None,
        },
        Event::Checked {
            job: JobId(2),
            commit: sha("c1abcdef99"),
            receipt: None,
        },
        Event::Pushed {
            commit: sha("c1abcdef99"),
        },
        Event::PrOpened { pr: PrNumber(5) },
    ];
    let bug = |events: &[Event], read: &PrRead| {
        position(
            Shape::from(TicketKind::Bug).on(publish_first()),
            events,
            Some(read),
        )
        .position
    };
    let stop = |conclusion: &str| {
        park(
            Step::WaitCi,
            ParkReason::NoCiJob,
            format!(
                "the fix's proof, CI job check-macos, did not succeed on c1abcde ({conclusion})"
            ),
        )
    };
    assert_eq!(bug(&events, &read_with(&[])), stop("absent"));
    for conclusion in ["skipped", "neutral"] {
        let read = read_with(&[("check-macos", conclusion)]);
        assert_eq!(bug(&events, &read), stop(conclusion));
    }
    let proven = read_with(&[("check-macos", "success")]);
    assert_eq!(bug(&events, &proven), Position::Run(Step::WaitCi));
    // Two check runs of the name: one `success` proves it, in either order.
    for order in [["skipped", "success"], ["success", "skipped"]] {
        let read = read_with(&[("check-macos", order[0]), ("check-macos", order[1])]);
        assert_eq!(
            bug(&events, &read),
            Position::Run(Step::WaitCi),
            "{order:?}"
        );
    }
    // A status of the name has no conclusion and proves nothing.
    let mut status = read_with(&[]);
    if let PrRead::Ready(snapshot) = &mut status {
        snapshot.checks.push(Check {
            name: "check-macos".to_string(),
            state: CheckState::Passed,
            run: None,
            queued: false,
            platform: None,
            conclusion: None,
        });
    }
    assert_eq!(bug(&events, &status), stop("absent"));
    // A failed check is a CI failure as before, not a missing proof.
    let mut failed = read_with(&[]);
    if let PrRead::Ready(snapshot) = &mut failed {
        snapshot.checks.push(Check {
            name: "check-macos".to_string(),
            state: CheckState::Failed,
            run: None,
            queued: false,
            platform: None,
            conclusion: Some("failure".to_string()),
        });
    }
    assert_eq!(bug(&events, &failed), Position::Run(Step::RerunCi));

    events.push(parked(Step::WaitCi, ParkReason::NoCiJob));
    // Waived: the green read without the job is enough.
    let mut waived = events.clone();
    waived.push(unparked_proof(None, true));
    assert_eq!(bug(&waived, &read_with(&[])), Position::Run(Step::WaitCi));
    // Named anew: that job is the proof from then on.
    events.push(unparked_proof(Some("check-arm"), false));
    let read = read_with(&[("check-macos", "success")]);
    assert_eq!(
        bug(&events, &read),
        park(
            Step::WaitCi,
            ParkReason::NoCiJob,
            "the fix's proof, CI job check-arm, did not succeed on c1abcde (absent)".to_string(),
        )
    );
    let read = read_with(&[("check-arm", "success")]);
    assert_eq!(bug(&events, &read), Position::Run(Step::WaitCi));
    // A local reproduction needs no CI job's proof.
    events[2] = diagnosed(
        1,
        Diagnosis::Confirmed {
            file: "src/a.rs".to_string(),
            line: 4,
            test: Some("a::fails".to_string()),
            command: None,
            local: true,
            ci_job: None,
            host: None,
            written: false,
            test_patch: None,
        },
    );
    events.truncate(7);
    assert_eq!(bug(&events, &read_with(&[])), Position::Run(Step::WaitCi));
}

/// A platform-only cause the diagnosis proves on `host`, which the
/// conductor marked the ticket for, or `refused` it.
fn on_host(refused: Option<&str>) -> Event {
    let Event::Diagnosed {
        job,
        report,
        verdict: Some(Diagnosis::Confirmed {
            file, line, test, ..
        }),
        node,
        ..
    } = platform_only(None)
    else {
        unreachable!()
    };
    Event::Diagnosed {
        job,
        report,
        verdict: Some(Diagnosis::Confirmed {
            file,
            line,
            test,
            command: None,
            local: false,
            ci_job: None,
            host: Some("mac".to_string()),
            written: false,
            test_patch: None,
        }),
        host_refused: refused.map(str::to_string),
        node,
    }
}

/// t-823, review-rounds.md section 2c: a cause proven on a host the
/// ticket was marked for builds with no CI job, and through the CI wait
/// with no proof job; a refused mark parks `no_ci_job` at `diagnose`
/// naming why, and an unpark that waives the proof builds.
#[test]
fn a_platform_only_cause_on_a_marked_host_builds_and_a_refused_one_parks() {
    let bug = |events: &[Event]| position(TicketKind::Bug.into(), events, None).position;
    let events = vec![claimed(), asked(&[]), on_host(None)];
    assert_eq!(bug(&events), Position::Run(Step::Build));
    let facts = Facts::fold(&events);
    assert!(!facts.proof_needed);
    assert_eq!(facts.proof_job(), None);

    let why = "the diagnosis names host mac, and t-1 was not marked for it: mac does not list r";
    let mut events = vec![claimed(), asked(&[]), on_host(Some(why))];
    assert_eq!(
        bug(&events),
        park(
            Step::Diagnose,
            ParkReason::NoCiJob,
            format!("reproduces only where the local check does not run; {why}"),
        )
    );
    events.push(parked(Step::Diagnose, ParkReason::NoCiJob));
    events.push(unparked_proof(None, true));
    assert_eq!(bug(&events), Position::Run(Step::Build));
}

/// t-823: a host diagnosis clears `proof_needed`; a role who names a CI
/// job in its place (after the mark changed) makes that job the proof
/// again, so a skipped or absent job cannot pass the wait.
#[test]
fn a_ci_job_named_in_place_of_a_host_proof_is_required_again() {
    let host = Facts::fold(&[claimed(), asked(&[]), on_host(None)]);
    assert!(!host.proof_needed);
    assert_eq!(host.proof_host.as_deref(), Some("mac"));

    let named = Facts::fold(&[
        claimed(),
        asked(&[]),
        on_host(None),
        unparked_proof(Some("check-macos"), false),
    ]);
    assert!(named.proof_needed);
    assert_eq!(named.proof_host, None);
    assert_eq!(named.proof_job(), Some("check-macos"));
}

/// D-823-11: a hand mark naming the host a refused diagnosis chose mends
/// the refusal and makes that host the proof, so the check on it proves the
/// fix and one on another host does not; a hand mark naming another host
/// leaves the refusal.
#[test]
fn a_hand_mark_for_the_refused_host_makes_it_the_proof() {
    let marked = |host: &str| Event::Other {
        name: crate::store::TICKET_MARKED.to_string(),
        payload: serde_json::json!({"by": "surveyor", "host": host}),
    };
    let why = "the diagnosis names host mac, and t-1 was already marked for linux";
    let refused = vec![claimed(), asked(&[]), on_host(Some(why))];
    let facts = Facts::fold(&refused);
    assert!(facts.proof_needed);
    assert_eq!(facts.proof_host, None);

    let mut other = refused.clone();
    other.push(marked("linux"));
    let facts = Facts::fold(&other);
    assert_eq!(facts.host_refused.as_deref(), Some(why));
    assert_eq!(facts.proof_host, None);

    let mut mended = refused.clone();
    mended.push(marked("mac"));
    let facts = Facts::fold(&mended);
    assert_eq!(facts.host_refused, None);
    assert!(!facts.proof_needed);
    // The check on mac is the proof; the guard parks a check on any host
    // the mark does not name. The guard is `check_step`, in drive, so the
    // checks themselves run in tests/end_to_end/diagnose_hosts.rs,
    // `a_hand_mark_mending_a_refusal_makes_the_check_on_that_host_the_proof`:
    // a pass on the other host is refused the ticket, a mark moved off mac
    // parks the check with no Check job, and the check on mac runs.
    assert_eq!(facts.proof_host.as_deref(), Some("mac"));
}
