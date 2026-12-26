//! Fix rounds, stuck findings, spec gaps, environment findings and round limits.

use super::*;

#[test]
fn an_older_verify_preserves_a_new_reviews_unsent_finding() {
    let mut events = up_to_review(&[1]);
    let mut fixing = round_open(1, &[], &[]);
    let mut original_verify = fixing.pop().expect("the round ends with verify");
    events.extend(fixing);
    // The resumed verify was sent F1 before a new review on the same head
    // raised F2. Its empty verdict answers F1, not the unsent F2.
    let mut new_review = reviewed(&[2]);
    if let Event::Reviewed { commit, .. } = &mut new_review {
        *commit = sha("f1");
    }
    events.push(new_review);
    assert_eq!(
        Facts::fold(&events).open_findings,
        [FindingId(1), FindingId(2)]
    );
    // Construct the event through the store, as the conductor does: the
    // verdict is scoped to F1, but the event must report every open finding.
    let (store, _) = crate::store::testing::store();
    let ticket = crate::store::testing::ticket(&store, "work", &[]).id;
    let lease = std::time::Duration::from_secs(60);
    store.claim(ticket, "lane-a", lease).unwrap();
    let held = crate::store::Held {
        ticket,
        holder: "lane-a",
        lease,
    };
    let run = store.start_run(ticket, "test-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap().id;
    for (id, body) in [(FindingId(1), "first"), (FindingId(2), "second")] {
        let (_, ids) = store
            .record_review(
                held,
                ReviewKind::Code,
                &sha("f1"),
                job,
                &[(body.to_string(), Cause::Implementation)],
                |_, _| Ok(("review.test".to_string(), serde_json::json!({}))),
            )
            .unwrap();
        assert_eq!(ids, [id]);
    }
    let commit = sha("f1");
    let verdict = crate::store::Verdict {
        commit: &commit,
        job,
        sent: &[FindingId(1)],
        open: &[],
        surveyor: &[],
        blocks_main: &[],
        new: &[],
        preexisting: &[],
        causes: &[],
        elsewhere: &[],
        branch: &[],
    };
    store
        .record_verify(held, verdict, |open, _, _| {
            if let Event::Verified { open: recorded, .. } = &mut original_verify {
                *recorded = open.to_vec();
            }
            original_verify.to_record()
        })
        .unwrap();
    events.push(original_verify);
    assert_eq!(Facts::fold(&events).open_findings, [FindingId(2)]);
    let green = pr_read("f1", PrState::Open, &[CheckState::Passed]);
    assert_ne!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn an_unsent_review_finding_is_not_counted_by_an_older_verify() {
    let mut events = up_to_review(&[1]);
    let mut fixing = round_open(1, &[], &[]);
    fixing.pop();
    events.extend(fixing);
    let mut later_review = reviewed(&[2]);
    if let Event::Reviewed { job, commit, .. } = &mut later_review {
        *job = JobId(6);
        *commit = sha("f1");
    }
    events.push(later_review);
    events.push(Event::VerifyInputs {
        job: JobId(5),
        sent: vec![FindingId(1)],
    });
    events.push(verified_unquoted(1, &[2], &[]));
    let facts = Facts::fold(&events);
    assert_eq!(facts.open_findings, [FindingId(2)]);
    assert_eq!(facts.left_open, [(FindingId(2), 0)]);
    assert!(!facts.verify_counted.contains(&FindingId(2)));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));

    let mut next = round_open(2, &[2], &[]);
    if let Some(Event::Verified { job, .. }) = next.last_mut() {
        *job = JobId(8);
    }
    let verify = next.pop().unwrap();
    events.extend(next);
    events.push(Event::VerifyInputs {
        job: JobId(8),
        sent: vec![FindingId(2)],
    });
    events.push(verify);
    let facts = Facts::fold(&events);
    assert_eq!(facts.left_open, [(FindingId(2), 1)]);
    assert!(facts.stuck().is_empty());
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
}

#[test]
fn an_unsent_finding_is_not_counted_during_an_unquoted_verify_retry() {
    let mut events = up_to_review(&[1]);
    let mut fixing = round_open(1, &[], &[]);
    fixing.pop();
    events.extend(fixing);
    let mut later_review = reviewed(&[2]);
    if let Event::Reviewed { commit, .. } = &mut later_review {
        *commit = sha("f1");
    }
    events.push(later_review);
    events.push(Event::VerifyInputs {
        job: JobId(5),
        sent: vec![FindingId(1)],
    });
    events.push(verified_unquoted(1, &[1, 2], &[1]));
    let facts = Facts::fold(&events);
    assert_eq!(facts.left_open, [(FindingId(1), 0), (FindingId(2), 0)]);
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    events.push(Event::VerifyInputs {
        job: JobId(5),
        sent: vec![FindingId(1)],
    });
    events.push(verified_unquoted(1, &[2], &[]));
    let facts = Facts::fold(&events);
    assert_eq!(facts.left_open, [(FindingId(2), 0)]);
    assert!(facts.stuck().is_empty());
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
}

#[test]
fn verify_inputs_are_read_from_jobs_without_changing_the_event_record() {
    let (store, _) = crate::store::testing::store();
    let ticket = crate::store::testing::ticket(&store, "work", &[]).id;
    let run = store.start_run(ticket, "test-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Verify).unwrap();
    store.set_job_sent(job.id, &[FindingId(1)]).unwrap();
    let mut verify = verified_unquoted(1, &[2], &[]);
    if let Event::Verified { job: id, .. } = &mut verify {
        *id = job.id;
    }
    let record = verify.to_record().unwrap();
    let annotated = super::super::with_verify_inputs(&store, vec![verify.clone()]).unwrap();
    assert_eq!(
        annotated,
        [
            Event::VerifyInputs {
                job: job.id,
                sent: vec![FindingId(1)]
            },
            verify
        ]
    );
    assert_eq!(annotated[1].to_record().unwrap(), record);
    assert!(annotated[0].to_record().is_err());
    let mut missing = verified_unquoted(1, &[2], &[]);
    if let Event::Verified { job: id, .. } = &mut missing {
        *id = JobId(999999);
    }
    assert_eq!(
        super::super::with_verify_inputs(&store, vec![missing.clone()]).unwrap(),
        [missing]
    );
}

#[test]
fn a_scoped_verify_counts_its_own_new_finding() {
    let mut events = up_to_review(&[1]);
    let mut round = round_open(1, &[2], &[]);
    let mut verify = round.pop().unwrap();
    if let Event::Verified { causes, .. } = &mut verify {
        causes.insert(FindingId(2), Cause::Regression);
    }
    events.extend(round);
    events.push(Event::VerifyInputs {
        job: JobId(5),
        sent: vec![FindingId(1)],
    });
    events.push(verify);
    assert_eq!(Facts::fold(&events).left_open, [(FindingId(2), 1)]);
}

#[test]
fn a_finding_is_fixed_shipped_again_and_verified_before_merge() {
    let mut events = up_to_review(&[1]);
    assert_eq!(at(&events, None), Position::Run(Step::Fix));

    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("c2"),
        report: None,
        round: 1,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    assert_eq!(at(&events, None), Position::Run(Step::Check));
    events.extend(shipped("c2"));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));

    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(5),
        commit: sha("c2"),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
    });
    let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_fix_is_verified_even_when_its_last_open_finding_was_settled() {
    let mut events = up_to_review(&[1]);
    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("c2"),
        report: None,
        round: 1,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    events.extend(shipped("c2"));
    events.push(Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "flywheel".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

#[test]
fn merge_waits_on_a_pr_read_that_is_absent_or_says_wait() {
    let events = up_to_review(&[]);
    let stale = PrWait::StaleHead {
        seen: sha("c0"),
        pushed: sha("c1"),
    };
    let cases = [
        (None, Wait::PrNotRead),
        (Some(PrRead::Wait(stale.clone())), Wait::Pr(stale)),
        (
            Some(PrRead::Wait(PrWait::NoChecks {
                mergeable: Mergeable::Unknown,
            })),
            Wait::Pr(PrWait::NoChecks {
                mergeable: Mergeable::Unknown,
            }),
        ),
    ];
    for (pr, on) in cases {
        let step = Step::Merge;
        assert_eq!(at(&events, pr.as_ref()), Position::Wait { step, on });
    }

    // The same reads do not hold a review back once CI passed on the head.
    let mut events = events;
    events.pop();
    assert_eq!(at(&events, None), Position::Run(Step::Review));
}

#[test]
fn merge_judges_the_checks_again_a_failure_reruns_and_a_pending_check_waits() {
    let mut events = up_to_review(&[]);
    let failed = pr_read("c1", PrState::Open, &[CheckState::Failed]);
    assert_eq!(at(&events, Some(&failed)), Position::Run(Step::RerunCi));

    let pending = pr_read(
        "c1",
        PrState::Open,
        &[CheckState::Passed, CheckState::Pending],
    );
    let waits = Position::Wait {
        step: Step::Merge,
        on: Wait::ChecksPending,
    };
    assert_eq!(at(&events, Some(&pending)), waits);

    // A rerun at the merge step sends the ticket back to the CI wait,
    // which records the green and files the flakes before the merge.
    events.push(rerun("c1", 0));
    let old_attempt = Position::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(at(&events, Some(&failed)), old_attempt);
    let green = pr_read_at("c1", PrState::Open, &[CheckState::Passed], 2);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::WaitCi));
    events.push(Event::CiPassed { commit: sha("c1") });
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_verify_that_leaves_a_finding_open_starts_another_round() {
    let mut events = up_to_review(&[1]);
    events.extend(round(1));
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(derived.position, Position::Run(Step::Fix));
    assert_eq!(derived.rounds, Rounds::starting(2, false));
}

#[test]
fn rounds_alert_from_4_and_stop_at_6_unless_acknowledged() {
    let mut events = up_to_review(&[1]);
    let mut seen = Vec::new();
    for number in 1..=6 {
        let derived = position(TicketKind::Task.into(), &events, None);
        assert_eq!(derived.rounds.round, number);
        let runs = derived.position == Position::Run(Step::Fix);
        seen.push((derived.rounds.alert, runs));
        events.extend(round(number));
    }
    assert_eq!(
        seen,
        [
            (false, true),
            (false, true),
            (false, true),
            (true, true),
            (true, true),
            (true, false)
        ]
    );

    let mut events = up_to_review(&[1]);
    (1..=5).for_each(|number| events.extend(round(number)));
    match at(&events, None) {
        Position::Park(report) => {
            assert_eq!(report.step, Step::Fix);
            assert_eq!(report.reason, ParkReason::RoundLimit);
        }
        other => panic!("expected a park, got {other:?}"),
    }

    events.push(Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    });
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(derived.position, Position::Run(Step::Fix));
    assert_eq!(derived.rounds, Rounds::starting(6, true));
    assert!(derived.rounds.alert);
}

fn stuck_on(events: &[Event]) -> ParkReport {
    match at(events, None) {
        Position::Park(report) if report.reason == ParkReason::FindingStuck => report,
        other => panic!("expected a finding_stuck park, got {other:?}"),
    }
}

#[test]
fn a_finding_two_verifies_leave_open_parks() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    events.extend(round_open(2, &[1], &[]));
    let report = stuck_on(&events);
    assert_eq!(report.step, Step::Verify);
    assert_eq!(report.seen, "findings 2 verifies in a row left open:\n1");
    assert_eq!(Facts::fold(&events).stuck(), [FindingId(1)]);
}

/// A record up to a first review whose code review gave each finding
/// its cause.
fn up_to_review_with(findings: &[(i64, Cause)]) -> Vec<Event> {
    let mut events = up_to_review(&[]);
    let code = events.len() - 2;
    events[code] = Event::Reviewed {
        node: None,
        job: JobId(3),
        review: ReviewId(1),
        commit: sha("c1"),
        findings: findings.iter().map(|(id, _)| FindingId(*id)).collect(),
        kind: ReviewKind::Code,
        causes: findings.iter().map(|(_, cause)| *cause).collect(),
    };
    events
}

#[test]
fn a_spec_gap_finding_parks_at_fix_before_any_round_until_a_ruling_names_it() {
    let mut events = up_to_review_with(&[(1, Cause::Implementation), (2, Cause::SpecGap)]);
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(
        derived.position,
        park(Step::Fix, ParkReason::SpecGap, "spec gap: [2]".to_string())
    );
    assert_eq!(derived.rounds.round, 0);
    events.push(parked(Step::Fix, ParkReason::SpecGap));
    // A bare unpark names no finding: the park holds.
    events.push(unparked(None));
    assert!(matches!(
        at(&events, None),
        Position::Park(ParkReport {
            reason: ParkReason::SpecGap,
            ..
        })
    ));
    events.push(parked(Step::Fix, ParkReason::SpecGap));
    events.push(ruled(&[2]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    // The finding stays open with its cause; the ruling answered it.
    let facts = Facts::fold(&events);
    assert_eq!(facts.open_findings, [FindingId(1), FindingId(2)]);
    assert!(facts.spec_gaps().is_empty());
}

#[test]
fn a_verify_that_makes_another_finding_a_spec_gap_parks_again_naming_only_it() {
    let mut events = up_to_review_with(&[(1, Cause::Implementation), (2, Cause::SpecGap)]);
    events.push(parked(Step::Fix, ParkReason::SpecGap));
    events.push(ruled(&[2]));
    let mut round = round_open(1, &[1, 2], &[]);
    if let Some(Event::Verified { causes, .. }) = round.last_mut() {
        causes.insert(FindingId(1), Cause::SpecGap);
    }
    events.extend(round);
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(
        derived.position,
        park(Step::Fix, ParkReason::SpecGap, "spec gap: [1]".to_string())
    );
    assert_eq!(derived.rounds.round, 1);
}

/// A verify of the fix of round `round` with no fix before it: what
/// the unpark of an `environment` park runs.
fn verified_again(round: u32, open: &[i64], causes: &[(i64, Cause)]) -> Event {
    Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(6),
        commit: sha(&format!("f{round}")),
        open: open.iter().copied().map(FindingId).collect(),
        surveyor: Vec::new(),
        causes: causes.iter().map(|(id, c)| (FindingId(*id), *c)).collect(),
        failed: Vec::new(),
        refused: Vec::new(),
    }
}

#[test]
fn an_environment_finding_parks_before_any_fix_and_its_unpark_runs_the_verify_again() {
    let mut events = up_to_review(&[1, 2]);
    let mut round = round_open(1, &[1, 2], &[]);
    if let Some(Event::Verified { causes, .. }) = round.last_mut() {
        causes.insert(FindingId(1), Cause::Environment);
    }
    events.extend(round);
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(
        derived.position,
        park(
            Step::Fix,
            ParkReason::Environment,
            "environment: [1]".to_string()
        )
    );
    // The park is no round: the next fix would be round 2.
    assert_eq!(derived.rounds.round, 1);
    events.push(parked(Step::Fix, ParkReason::Environment));
    // A plain unpark after the repair runs the verify, not a fix.
    events.push(unparked(None));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // That verify judged a broken host before: a finding it leaves open
    // again, now as the change's, is not stuck, and goes to a fix.
    events.push(verified_again(1, &[1, 2], &[(1, Cause::Implementation)]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    assert!(Facts::fold(&events).stuck().is_empty());
}

/// The command a verify named for its cause `environment`, kept when the
/// replacement verify keeps the finding open and omits the cause, which
/// review-rounds.md section 1d permits (t-819).
#[test]
fn a_repeated_environment_park_names_the_command_the_first_verify_gave() {
    let failed = "`cargo test widget`: signal: 9, SIGKILL: kill";
    let mut events = up_to_review(&[1]);
    let mut round = round_open(1, &[1], &[]);
    if let Some(Event::Verified {
        causes,
        failed: given,
        ..
    }) = round.last_mut()
    {
        causes.insert(FindingId(1), Cause::Environment);
        given.push((FindingId(1), failed.to_string()));
    }
    events.extend(round);
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    // The replacement verify leaves 1 open, its cause standing: it names
    // neither the cause nor the command.
    events.push(verified_again(1, &[1], &[]));
    let Position::Park(park) = at(&events, None) else {
        panic!("not parked: {:?}", at(&events, None));
    };
    assert_eq!(park.reason, ParkReason::Environment);
    assert_eq!(park.seen, format!("environment: [1]\n  failed: {failed}"));
    // Fresh evidence replaces it.
    let mut again = verified_again(1, &[1], &[(1, Cause::Environment)]);
    if let Event::Verified { failed: given, .. } = &mut again {
        given.push((FindingId(1), "`df`: no space".to_string()));
    }
    events.push(again);
    let Position::Park(park) = at(&events, None) else {
        panic!("not parked");
    };
    assert_eq!(park.seen, "environment: [1]\n  failed: `df`: no space");
    // A finding that is no longer `environment` keeps no evidence.
    events.push(verified_again(1, &[1], &[(1, Cause::Implementation)]));
    assert!(Facts::fold(&events).verify_failed.is_empty());
}

/// A verify that leaves one finding to an evidenced `environment` cause and
/// one whose `environment` cause was refused counts the second at 0: the
/// unpark that runs the verify again leaves it at 0, not below (t-819).
#[test]
fn an_unpark_of_an_environment_park_leaves_a_refused_finding_uncounted() {
    let mut events = up_to_review(&[1, 2]);
    let mut round = round_open(1, &[1, 2], &[]);
    if let Some(Event::Verified {
        causes,
        failed,
        refused,
        ..
    }) = round.last_mut()
    {
        causes.insert(FindingId(1), Cause::Environment);
        failed.push((FindingId(1), "`cargo test`: killed".to_string()));
        refused.push(FindingId(2));
    }
    events.extend(round);
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // The replacement verify leaves both open as the change's: 1 was
    // undone, 2 never counted, so each is at 1 and neither is stuck.
    events.push(verified_again(
        1,
        &[1, 2],
        &[(1, Cause::Implementation), (2, Cause::Implementation)],
    ));
    let facts = Facts::fold(&events);
    assert_eq!(facts.left_open, vec![(FindingId(1), 1), (FindingId(2), 1)]);
    assert!(facts.stuck().is_empty());
}

/// A finding an earlier verify left at count 1 and a later one refused an
/// `environment` cause for is not counted by the later one, so the unpark
/// of the park it caused leaves that count at 1: the replacement verify
/// brings it to 2 and the finding is stuck, not given another fix (t-819).
#[test]
fn an_unpark_of_an_environment_park_keeps_the_count_a_refused_finding_had() {
    let mut events = up_to_review(&[1, 2]);
    events.extend(round_open(1, &[1, 2], &[]));
    assert_eq!(
        Facts::fold(&events).left_open,
        vec![(FindingId(1), 1), (FindingId(2), 1)]
    );
    let mut second = verified_again(2, &[1, 2], &[(2, Cause::Environment)]);
    if let Event::Verified {
        failed, refused, ..
    } = &mut second
    {
        failed.push((FindingId(2), "`cargo test`: killed".to_string()));
        refused.push(FindingId(1));
    }
    events.push(second);
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    assert_eq!(
        Facts::fold(&events).left_open,
        vec![(FindingId(1), 1), (FindingId(2), 1)]
    );
    events.push(verified_again(
        2,
        &[1, 2],
        &[(1, Cause::Implementation), (2, Cause::Implementation)],
    ));
    let facts = Facts::fold(&events);
    assert_eq!(facts.left_open, vec![(FindingId(1), 2), (FindingId(2), 2)]);
    assert_eq!(facts.stuck(), vec![FindingId(1), FindingId(2)]);
}

#[test]
fn a_corrected_environment_cause_runs_the_fix_and_does_not_park_again() {
    // t-569: the verify tagged code defects `environment`.
    let mut events = up_to_review(&[1, 2]);
    let mut round = round_open(1, &[1, 2], &[]);
    if let Some(Event::Verified { causes, .. }) = round.last_mut() {
        causes.insert(FindingId(1), Cause::Environment);
        causes.insert(FindingId(2), Cause::Environment);
    }
    events.extend(round);
    events.push(parked(Step::Fix, ParkReason::Environment));
    let corrected = |ids: &[i64]| Event::FindingsCauseSet {
        findings: ids.iter().copied().map(FindingId).collect(),
        cause: Cause::Implementation,
        by: "coordinator".to_string(),
        ruling: "D-1-1".to_string(),
    };
    // One corrected, one still the host's: the park stands.
    events.push(corrected(&[1]));
    assert_eq!(
        Facts::fold(&events).environment_findings(),
        vec![FindingId(2)]
    );
    events.push(corrected(&[2]));
    assert!(Facts::fold(&events).environment_findings().is_empty());
    // The unpark that follows runs the fix on the verify's verdict, not the
    // verify again, and nothing parks it.
    events.push(unparked(Some("D-1-1")));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
}

#[test]
fn an_environment_finding_parks_ahead_of_a_spec_gap_which_the_verify_run_again_decides() {
    let mut events = up_to_review(&[1, 2]);
    let mut round = round_open(1, &[1, 2], &[]);
    if let Some(Event::Verified { causes, .. }) = round.last_mut() {
        causes.insert(FindingId(1), Cause::Environment);
        causes.insert(FindingId(2), Cause::SpecGap);
    }
    events.extend(round);
    assert_eq!(
        at(&events, None),
        park(
            Step::Fix,
            ParkReason::Environment,
            "environment: [1]".to_string()
        )
    );
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // The verify closes the host's finding; the gap still stands.
    events.push(verified_again(1, &[2], &[]));
    assert_eq!(
        at(&events, None),
        park(Step::Fix, ParkReason::SpecGap, "spec gap: [2]".to_string())
    );
}

#[test]
fn a_replacement_verify_that_ended_blocked_leaves_no_verdict_for_a_second_unpark_to_undo() {
    // 1 survived a clean verify, then the verify on a broken host left
    // it open: two verifies in a row, with the second one undone.
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    let mut round = round_open(2, &[1], &[]);
    if let Some(Event::Verified { causes, .. }) = round.last_mut() {
        causes.insert(FindingId(1), Cause::Environment);
    }
    events.extend(round);
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    // The replacement verify exits BLOCKED environment: no verify.done.
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // The replacement verify leaves 1 open again, now as the change's:
    // the clean verify's count stands, so this is the second in a row.
    events.push(verified_again(2, &[1], &[(1, Cause::Implementation)]));
    assert_eq!(Facts::fold(&events).stuck(), vec![FindingId(1)]);
}

#[test]
fn a_bare_unpark_of_another_park_runs_no_verify() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    events.push(parked(Step::Fix, ParkReason::Environment));
    events.push(unparked(None));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
}

#[test]
fn a_finding_a_verify_added_counts_from_that_verify() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    // 1 closed, 2 added: neither was left open twice.
    events.extend(round_open(2, &[2], &[]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    events.extend(round_open(3, &[2], &[]));
    assert_eq!(
        stuck_on(&events).seen,
        "findings 2 verifies in a row left open:\n2"
    );
}

#[test]
fn after_an_unpark_a_stuck_finding_parks_again_after_two_more_verifies() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    events.extend(round_open(2, &[1], &[]));
    events.push(Event::Parked(stuck_on(&events)));
    events.push(Event::Unparked {
        by: "flywheel".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    events.extend(round_open(3, &[1], &[]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    events.extend(round_open(4, &[1], &[]));
    stuck_on(&events);
}

/// A verify of the fix of round `round`, keeping `open` open with no
/// quoted line for `unquoted` (D-203-1).
fn verified_unquoted(round: u32, open: &[i64], unquoted: &[i64]) -> Event {
    let ids = |ids: &[i64]| ids.iter().copied().map(FindingId).collect();
    Event::Verified {
        unquoted: ids(unquoted),
        node: None,
        warning: None,
        reading: None,
        job: JobId(5),
        commit: sha(&format!("f{round}")),
        open: ids(open),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
    }
}

#[test]
fn a_verify_that_repeats_a_finding_with_no_quote_does_not_park() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    // Round 2's verify repeats finding 1 with no quote from its commit:
    // not counted, and the fix is verified once more.
    let mut second = round_open(2, &[1], &[]);
    *second.last_mut().unwrap() = verified_unquoted(2, &[1], &[1]);
    events.extend(second);
    let facts = Facts::fold(&events);
    assert_eq!(facts.unquoted, [FindingId(1)]);
    assert!(facts.stuck().is_empty());
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // The retry quotes the line: counted as any verify, it parks.
    let mut quoted = events.clone();
    quoted.push(verified_unquoted(2, &[1], &[]));
    assert!(Facts::fold(&quoted).unquoted.is_empty());
    stuck_on(&quoted);
    // The retry closes it: nothing is stuck.
    let mut closed = events.clone();
    closed.push(verified_unquoted(2, &[], &[]));
    assert!(!matches!(at(&closed, None), Position::Park(_)));
}

#[test]
fn a_retry_verify_that_again_has_no_quote_counts_toward_finding_stuck() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    let mut second = round_open(2, &[1], &[]);
    *second.last_mut().unwrap() = verified_unquoted(2, &[1], &[1]);
    events.extend(second);
    // The retry is an ordinary verify (D-203-1, option A).
    events.push(verified_unquoted(2, &[1], &[1]));
    assert!(Facts::fold(&events).unquoted.is_empty());
    stuck_on(&events);
}

#[test]
fn the_first_unquoted_verify_of_each_fix_gets_its_retry() {
    let mut events = up_to_review(&[1]);
    let mut first = round_open(1, &[1], &[]);
    *first.last_mut().unwrap() = verified_unquoted(1, &[1], &[1]);
    events.extend(first);
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    events.push(verified_unquoted(1, &[1], &[1]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    // A new fix starts afresh: its first unquoted verify is retried too.
    let mut second = round_open(2, &[1], &[]);
    *second.last_mut().unwrap() = verified_unquoted(2, &[1], &[1]);
    events.extend(second);
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

#[test]
fn an_unquoted_finding_does_not_hold_back_a_quoted_one() {
    // Verify 1 keeps 1 (quoted) and 2 (unquoted) open: 1 counts once, 2
    // is retried.
    let mut events = up_to_review(&[1, 2]);
    let mut first = round_open(1, &[1, 2], &[]);
    *first.last_mut().unwrap() = verified_unquoted(1, &[1, 2], &[2]);
    events.extend(first);
    let facts = Facts::fold(&events);
    assert_eq!(facts.unquoted, [FindingId(2)]);
    assert_eq!(facts.left_open, [(FindingId(1), 1), (FindingId(2), 0)]);
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // The retry closes 2 and keeps 1 quoted: two quoted verifies park 1.
    events.push(verified_unquoted(1, &[1], &[]));
    stuck_on(&events);
}

#[test]
fn a_retry_is_owed_per_finding() {
    // Verify 1 leaves 1 unquoted; the retry quotes 1 but leaves 2
    // unquoted for the first time: 2 has had no retry, so it is not
    // counted and nothing parks.
    let mut events = up_to_review(&[1, 2]);
    let mut first = round_open(1, &[1, 2], &[]);
    *first.last_mut().unwrap() = verified_unquoted(1, &[1], &[1]);
    events.extend(first);
    events.push(verified_unquoted(1, &[1, 2], &[2]));
    let facts = Facts::fold(&events);
    assert_eq!(facts.unquoted, [FindingId(2)]);
    assert!(facts.stuck().is_empty());
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
    // 2's own retry, unquoted again, counts for 2.
    events.push(verified_unquoted(1, &[1, 2], &[2]));
    assert_eq!(
        Facts::fold(&events).left_open,
        [(FindingId(1), 2), (FindingId(2), 1)]
    );
}

#[test]
fn a_settled_stuck_finding_parks_no_more() {
    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[]));
    events.extend(round_open(2, &[1], &[]));
    events.push(Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "flywheel".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    assert_eq!(
        next_step(TicketKind::Task.into(), &Facts::fold(&events)),
        Step::Merge
    );
    assert!(!matches!(at(&events, None), Position::Park(_)));
}

#[test]
fn a_stuck_park_at_the_round_limit_keeps_the_round_alert() {
    let mut events = up_to_review(&[1]);
    (1..=4).for_each(|number| events.extend(round(number)));
    events.extend(round_open(5, &[4], &[]));
    let derived = position(TicketKind::Task.into(), &events, None);
    assert!(matches!(derived.position, Position::Park(_)));
    assert_eq!(derived.rounds, Rounds::starting(6, false));
    assert!(derived.rounds.alert);
}

#[test]
fn a_stuck_finding_wins_over_the_round_limit_and_surveyor() {
    let mut events = up_to_review(&[1]);
    (1..=4).for_each(|number| events.extend(round(number)));
    events.extend(round_open(5, &[4], &[]));
    let report = stuck_on(&events);
    assert_eq!(
        report.seen,
        "findings 2 verifies in a row left open:\n4\nthe round limit is reached too: \
         round 6 would start and no role has acknowledged"
    );

    let mut events = up_to_review(&[1]);
    events.extend(round_open(1, &[1], &[1]));
    events.extend(round_open(2, &[1], &[1]));
    stuck_on(&events);
}

#[test]
fn a_ruling_on_a_round_limit_park_runs_one_fix_round_past_a_stuck_finding() {
    // Round 5's verify leaves 4 open twice, on a record parked at the
    // round limit: an acknowledged bare unpark parks again at once.
    let mut events = up_to_review(&[1]);
    (1..=4).for_each(|number| events.extend(round(number)));
    events.extend(round_open(5, &[4], &[]));
    events.push(parked(Step::Fix, ParkReason::RoundLimit));
    events.push(Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    });
    let mut bare = events.clone();
    bare.push(unparked(None));
    stuck_on(&bare);

    events.push(unparked(Some("D-1-1")));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    // One round only: the next verify that leaves 4 open parks.
    events.extend(round_open(6, &[4], &[]));
    stuck_on(&events);
}

#[test]
fn a_ruling_on_an_unacknowledged_round_limit_runs_one_round_then_parks() {
    let mut events = up_to_review(&[1]);
    (1..=5).for_each(|number| events.extend(round(number)));
    events.push(parked(Step::Fix, ParkReason::RoundLimit));
    let mut bare = events.clone();
    bare.push(unparked(None));
    assert!(matches!(
        at(&bare, None),
        Position::Park(ParkReport {
            reason: ParkReason::RoundLimit,
            ..
        })
    ));

    events.push(unparked(Some("D-1-1")));
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(derived.position, Position::Run(Step::Fix));
    assert!(!derived.rounds.stop);
    events.extend(round(6));
    assert!(matches!(
        at(&events, None),
        Position::Park(ParkReport {
            reason: ParkReason::RoundLimit,
            ..
        })
    ));
}

#[test]
fn a_ruling_on_a_ci_failed_park_runs_a_fix_in_place_of_the_rerun() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::PrOpened { pr: PrNumber(5) },
    ];
    events.extend(shipped("c1"));
    events.pop();
    events.push(parked(Step::WaitCi, ParkReason::CiFailed));
    let failed = pr_read("c1", PrState::Open, &[CheckState::Failed]);
    let mut bare = events.clone();
    bare.push(unparked(None));
    assert_eq!(
        at_published(&bare, Some(&failed)),
        Position::Run(Step::RerunCi)
    );

    events.push(unparked(Some("D-1-1")));
    assert_eq!(
        at_published(&events, Some(&failed)),
        Position::Run(Step::Fix)
    );
    // With no failed check on the read, the CI wait judges it as usual.
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(
        at_published(&events, Some(&green)),
        Position::Run(Step::WaitCi)
    );

    // CI passing ends the debt: a later failure reruns.
    let mut passed = events.clone();
    passed.push(Event::CiPassed { commit: sha("c1") });
    assert_eq!(Facts::fold(&passed).fix_owed, None);

    // The fix ends it too, and goes through check, push and CI.
    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("f1"),
        round: 1,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_owed, None);
    assert_eq!(facts.fix_base, Some(sha("c1")));
    assert_eq!(
        at_published(&events, Some(&failed)),
        Position::Run(Step::Check)
    );
}

#[test]
fn a_ci_fix_on_an_imported_ticket_counts_the_rounds_before_yard() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::PrOpened { pr: PrNumber(5) },
    ];
    events.extend(shipped("c1"));
    events.pop();
    events.push(parked(Step::WaitCi, ParkReason::CiFailed));
    events.push(unparked(Some("D-1-1")));
    let failed = pr_read("c1", PrState::Open, &[CheckState::Failed]);
    let shape = |rounds_before| Shape {
        kind: TicketKind::Task,
        diagnose_first: false,
        rounds_before,
        labels: Default::default(),
        pipeline: publish_first(),
        limits: Limits::DEFAULT,
    };

    let derived = position(shape(3), &events, Some(&failed));
    assert_eq!(derived.position, Position::Run(Step::Fix));
    assert_eq!(derived.rounds, Rounds::starting(4, false));
    assert!(derived.rounds.alert);

    // Five rounds before: the fix is round 6, past the limit, and the
    // ruling buys it.
    let derived = position(shape(5), &events, Some(&failed));
    assert_eq!(derived.position, Position::Run(Step::Fix));
    assert_eq!(derived.rounds.round, 6);
    assert!(derived.rounds.alert);
}

#[test]
fn a_ci_fix_on_an_unverified_fix_keeps_that_fix_for_the_verify() {
    let mut events = up_to_review(&[1]);
    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("f1"),
        round: 1,
        report: Some("fix-1.log".to_string()),
        findings: vec![FindingId(1)],
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    events.extend(shipped("f1"));
    events.pop();
    events.push(parked(Step::WaitCi, ParkReason::CiFailed));
    events.push(unparked(Some("D-1-1")));
    let failed = pr_read("f1", PrState::Open, &[CheckState::Failed]);
    assert_eq!(
        at_published(&events, Some(&failed)),
        Position::Run(Step::Fix)
    );
    events.push(Event::Fixed {
        job: JobId(5),
        commit: sha("f2"),
        round: 2,
        report: Some("fix-2.log".to_string()),
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    let facts = Facts::fold(&events);
    assert_eq!(facts.head, Some(sha("f2")));
    assert_eq!(facts.fix_base, Some(sha("c1")));
    assert_eq!(facts.fix_findings, [FindingId(1)]);
    assert_eq!(facts.fix_report.as_deref(), Some("fix-1.log"));
    assert!(facts.fix_unverified);
}

#[test]
fn mid_round_there_is_no_alert() {
    let mut events = up_to_review(&[1]);
    (1..=4).for_each(|number| events.extend(round(number)));
    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("f5"),
        report: None,
        round: 5,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(derived.position, Position::Run(Step::Check));
    assert_eq!(derived.rounds, Rounds::during(5));
}

/// t-803: a `fix.done` with the same head and the same claims as the one
/// before is an equal event, whatever its job and round; at `no_progress`
/// of them the ticket parks.
#[test]
fn three_claims_only_fixes_with_the_same_head_and_claims_park_no_progress() {
    let mut events = up_to_review(&[1]);
    for n in 1..=3 {
        events.push(Event::Fixed {
            job: JobId(10 + n),
            commit: sha("c1"),
            round: n as u32,
            report: None,
            findings: vec![FindingId(1)],
            unclaimed: vec![FindingId(1)],
            claims: vec![(FindingId(1), "not_a_defect: fine".to_string())],
            evidence_notes: Vec::new(),
            node: None,
        });
    }
    match at(&events, None) {
        Position::Park(report) => assert_eq!(report.reason, ParkReason::NoProgress),
        other => panic!("expected a no_progress park, got {other:?}"),
    }
}

/// A fix of round `round` that committed nothing at `c1` and claimed each
/// of `claims` not a defect with its line.
fn claims_only_fix(round: u32, claims: &[(i64, &str)]) -> Event {
    let ids: Vec<FindingId> = claims.iter().map(|(id, _)| FindingId(*id)).collect();
    Event::Fixed {
        job: JobId(100 + i64::from(round)),
        commit: sha("c1"),
        round,
        report: None,
        findings: ids.clone(),
        unclaimed: ids,
        claims: claims
            .iter()
            .map(|(id, line)| (FindingId(*id), format!("not_a_defect: {line}")))
            .collect(),
        evidence_notes: Vec::new(),
        node: None,
    }
}

/// A verify at `c1`, the head a claims-only fix leaves, that keeps `open`.
fn verified_at_c1(job: i64, open: &[i64]) -> Event {
    Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(job),
        commit: sha("c1"),
        open: open.iter().copied().map(FindingId).collect(),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
    }
}

/// t-803: a fix that commits nothing and only claims goes to the verify,
/// which judges the claims, not to another fix.
#[test]
fn a_claims_only_fix_with_no_commit_goes_to_verify() {
    let mut events = up_to_review(&[1]);
    events.push(claims_only_fix(1, &[(1, "fine")]));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

/// t-803: every fix round counts toward the round limit, though none
/// changed the head. Findings 1 to 8 are open from the first review; each
/// claims-only fix claims one, and its verify closes it. The findings the
/// verifies leave open twice are stuck: a bare unpark of that park lets the
/// next fix run, as a role's does, so the rounds go on to the limit.
#[test]
fn fix_rounds_with_no_change_reach_the_round_limit_and_park() {
    let all: Vec<i64> = (1..=8).collect();
    let mut events = up_to_review(&all);
    for n in 1..=5u32 {
        let finding = i64::from(n);
        events.push(claims_only_fix(n, &[(finding, &format!("line {n}"))]));
        assert_eq!(at(&events, None), Position::Run(Step::Verify));
        let open: Vec<i64> = ((finding + 1)..=8).collect();
        events.push(verified_at_c1(200 + finding, &open));
        match at(&events, None) {
            Position::Run(Step::Fix) => {}
            Position::Park(report) if report.reason == ParkReason::FindingStuck => {
                events.push(parked(Step::Verify, ParkReason::FindingStuck));
                events.push(unparked(None));
                assert_eq!(at(&events, None), Position::Run(Step::Fix));
            }
            Position::Park(report) if n == 5 => {
                assert_eq!(report.reason, ParkReason::RoundLimit)
            }
            other => panic!("round {n}: unexpected {other:?}"),
        }
    }
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(derived.rounds.round, 6);
    match derived.position {
        Position::Park(report) => assert_eq!(report.reason, ParkReason::RoundLimit),
        other => panic!("expected a round_limit park, got {other:?}"),
    }
}

/// t-803: the t-350 history, claims-only fixes at one head with no verify
/// run between them, parks `no_progress` at the third, whatever the job
/// and round of each. Each fix on its own goes to the verify.
#[test]
fn three_claims_only_fixes_in_a_row_park_no_progress_at_the_third() {
    let mut events = up_to_review(&[1]);
    for n in 1..=3u32 {
        events.push(claims_only_fix(n, &[(1, "fine")]));
        match (n, at(&events, None)) {
            (3, Position::Park(report)) => {
                assert_eq!(report.reason, ParkReason::NoProgress);
                assert!(
                    report
                        .seen
                        .starts_with("the last 3 events are the same: fix.done")
                );
            }
            (3, other) => panic!("expected a no_progress park, got {other:?}"),
            (_, position) => assert_eq!(position, Position::Run(Step::Verify)),
        }
    }
}

/// t-803: with a verify between the fixes, a finding the verifies leave
/// open is stuck at the second verify, before a third equal fix could be
/// dispatched: `finding_stuck` stands, and no `no_progress` is owed.
#[test]
fn verifies_between_equal_claims_only_fixes_park_finding_stuck_first() {
    let mut events = up_to_review(&[1]);
    events.push(claims_only_fix(1, &[(1, "fine")]));
    events.push(verified_at_c1(201, &[1]));
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    events.push(claims_only_fix(2, &[(1, "fine")]));
    events.push(verified_at_c1(202, &[1]));
    match at(&events, None) {
        Position::Park(report) => assert_eq!(report.reason, ParkReason::FindingStuck),
        other => panic!("expected a finding_stuck park, got {other:?}"),
    }
}

/// t-803: the verify, review, evidence and smell events between two equal
/// fixes neither join nor break the run: the third equal fix parks
/// `no_progress`, and none of those events counts as a fix itself.
#[test]
fn events_between_equal_fixes_neither_join_nor_break_the_run() {
    let between = |n: i64| {
        vec![
            verified_at_c1(300 + n, &[1]),
            Event::Reviewed {
                node: None,
                job: JobId(400 + n),
                review: ReviewId(n),
                commit: sha("c1"),
                findings: vec![FindingId(1)],
                kind: ReviewKind::Code,
                causes: vec![Cause::Implementation],
            },
            Event::FindingEvidence {
                job: JobId(500 + n),
                finding: FindingId(1),
                text: "evidence".to_string(),
            },
            Event::FixEvidence {
                job: JobId(500 + n),
                text: "free evidence".to_string(),
            },
            Event::PipelineSmell {
                job: JobId(600 + n),
                finding: FindingId(1),
                smell: "smell".to_string(),
                line: "l".to_string(),
                why: "w".to_string(),
            },
        ]
    };
    let count = |events: &[Event]| Facts::fold(events).repeated.map(|(_, n)| n);
    let mut events = up_to_review(&[1]);
    events.push(claims_only_fix(1, &[(1, "fine")]));
    for n in 1..=2u32 {
        events.extend(between(i64::from(n)));
        assert_eq!(
            count(&events),
            Some(n),
            "events between fixes joined the run"
        );
        events.push(claims_only_fix(n + 1, &[(1, "fine")]));
        assert_eq!(count(&events), Some(n + 1));
    }
    assert_eq!(
        Facts::fold(&events).free_evidence,
        Some((JobId(502), "free evidence".to_string())),
        "the latest free evidence is kept (t-1237)"
    );
    match at(&events, None) {
        Position::Park(report) => assert_eq!(report.reason, ParkReason::NoProgress),
        other => panic!("expected a no_progress park, got {other:?}"),
    }
}

/// t-803: a fix with another claim set at the same head starts the run
/// again.
#[test]
fn a_different_claim_set_resets_the_no_progress_run() {
    let mut events = up_to_review(&[1, 2]);
    events.push(claims_only_fix(1, &[(1, "fine"), (2, "fine")]));
    events.push(claims_only_fix(2, &[(2, "fine"), (1, "fine")]));
    assert_eq!(Facts::fold(&events).repeated.map(|(_, n)| n), Some(2));
    events.push(claims_only_fix(3, &[(1, "fine"), (2, "intended")]));
    let facts = Facts::fold(&events);
    assert_eq!(facts.repeated.map(|(_, n)| n), Some(1));
    assert!(!matches!(
        at(&events, None),
        Position::Park(ParkReport {
            reason: ParkReason::NoProgress,
            ..
        })
    ));
}

#[test]
fn a_fix_step_with_every_finding_settled_and_a_green_head_starts_no_job() {
    let mut events = up_to_review(&[1]);
    events.push(Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "flywheel".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    // Not placed at fix: a placement runs the fix whatever is open (t-1037).
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_fix_step_with_one_open_finding_and_a_green_head_still_runs() {
    let mut events = up_to_review(&[1, 2]);
    events.push(Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "flywheel".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "fix".to_string(),
        by: "coordinator".to_string(),
        decision: "D-1-1".to_string(),
    });
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Fix));
}

/// t-813: a ticket parked at fix with every finding settled and a green
/// head goes on to merge when it is unparked; it neither runs a fix nor
/// stays parked.
#[test]
fn an_unpark_with_every_finding_settled_and_a_green_head_goes_on_to_merge() {
    let mut events = up_to_review(&[1]);
    events.push(Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "flywheel".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    events.push(Event::Parked(ParkReport {
        step: Step::Fix,
        reason: ParkReason::NoProgress,
        seen: "no commit".to_string(),
        logs: Vec::new(),
    }));
    events.push(Event::Unparked {
        by: "flywheel".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_claims_fix_after_a_place_at_fix_goes_to_verify_not_another_fix() {
    // The behaviour review raised findings 1 and 2; the ticket was placed at
    // fix; a fix then ended with claims and no commit, at the same head.
    let mut events = up_to_review(&[]);
    events.pop();
    events.push(review(ReviewKind::Behaviour, &[1, 2]));
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "fix".to_string(),
        by: "coordinator".to_string(),
        decision: "D-1-1".to_string(),
    });
    events.push(claims_only_fix(1, &[(1, "a"), (2, "b")]));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

#[test]
fn a_claims_fix_after_both_reviews_approve_the_unchanged_head_goes_to_verify() {
    // Findings 1 and 2 were raised on c1. A fix committed f1 and shipped it;
    // code review and behaviour review both approved f1 with no new finding,
    // yet 1 and 2 stay open. A fix then ended with claims and no new commit.
    let mut events = up_to_review(&[1, 2]);
    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("f1"),
        round: 1,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    events.extend(shipped("f1"));
    for kind in [ReviewKind::Code, ReviewKind::Behaviour] {
        let mut approved = review(kind, &[]);
        if let Event::Reviewed { commit, .. } = &mut approved {
            *commit = sha("f1");
        }
        events.push(approved);
    }
    let mut claims = claims_only_fix(2, &[(1, "a"), (2, "b")]);
    if let Event::Fixed { commit, .. } = &mut claims {
        *commit = sha("f1");
    }
    events.push(claims);
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

#[test]
fn two_same_claims_fixes_after_a_place_at_fix_go_to_verify_not_a_third_fix() {
    // Two fixes in a row end with the same claims at the same head: the
    // next job is the verify, never a third fix.
    let mut events = up_to_review(&[]);
    events.pop();
    events.push(review(ReviewKind::Behaviour, &[1, 2]));
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "fix".to_string(),
        by: "coordinator".to_string(),
        decision: "D-1-1".to_string(),
    });
    events.push(claims_only_fix(1, &[(1, "a"), (2, "b")]));
    events.push(claims_only_fix(2, &[(1, "a"), (2, "b")]));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

/// t-1696: t-1668's events. An imported ticket placed at fix has no commit
/// before its first fix, so a verify after it has nothing to diff from and
/// the pass ends in an error. The walk runs a fix, or a verify with a base.
#[test]
fn a_fix_placed_with_no_earlier_commit_never_runs_a_verify_with_no_base() {
    let mut events = vec![
        claimed(),
        Event::TicketPlaced {
            after_job: None,
            node: "fix".to_string(),
            by: "fiber".to_string(),
            decision: "D-1-1".to_string(),
        },
        Event::Fixed {
            job: JobId(1),
            commit: sha("c1"),
            round: 1,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: Some("fix".to_string()),
        },
        shipped("c1")[0].clone(),
        review(ReviewKind::Code, &[]),
        review(ReviewKind::Behaviour, &[1]),
    ];
    // The walk may publish before it answers the finding.
    events.extend(shipped("c1").split_off(1));
    events.push(Event::PrOpened { pr: PrNumber(5) });
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    let next = at(&events, Some(&green));
    let base = Facts::fold(&events).fix_base;
    match next {
        Position::Run(Step::Fix) => {}
        Position::Run(Step::Verify) => {
            assert!(base.is_some(), "a verify with no commit before the fix")
        }
        other => panic!("expected a fix or a verify, got {other:?}"),
    }
}
