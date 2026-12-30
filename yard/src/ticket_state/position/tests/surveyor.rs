//! Questions, surveyor holds, moved heads, stops and no-progress parks.

use super::*;

#[test]
fn the_question_pass_parks_until_surveyor_answers() {
    let mut events = vec![claimed()];
    assert_eq!(at(&events, None), Position::Run(Step::Questions));
    events.push(asked(&["Which flag name?"]));
    let Position::Park(report) = at(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Questions);
    assert!(report.seen.contains("Which flag name?"));
    events.push(Event::QuestionsAnswered {
        by: "surveyor".to_string(),
    });
    assert_eq!(at(&events, None), Position::Run(Step::Build));
}

#[test]
fn findings_from_both_reviews_block_and_both_reviews_run_first() {
    let mut events = up_to_review(&[1]);
    events.pop();
    assert_eq!(at(&events, None), Position::Run(Step::Review));
    events.push(review(ReviewKind::Behaviour, &[2]));
    let facts = Facts::fold(&events);
    assert_eq!(facts.open_findings, [FindingId(1), FindingId(2)]);
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
}

#[test]
fn an_undecided_finding_held_for_surveyor_parks_until_settled() {
    let mut events = up_to_review(&[1, 2]);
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
    assert_eq!(Facts::fold(&events).fix_base, Some(sha("c1")));
    // 1 is fixed; 2 proposed a user-visible doc line.
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(5),
        commit: sha("c2"),
        open: vec![FindingId(2)],
        surveyor: vec![FindingId(2)],
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    let Position::Park(report) = at(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Surveyor);
    events.push(Event::FindingsSettled {
        findings: vec![FindingId(2)],
        by: "surveyor".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

/// A ruling on a `surveyor` park takes the findings it names out of the
/// hold and buys one fix round, with the ruling for its brief; a bare
/// unpark parks again (D-239-4).
#[test]
fn scratch_ruling_on_a_surveyor_park_buys_a_fix() {
    let mut events = up_to_review(&[1, 2]);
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
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(5),
        commit: sha("c2"),
        open: vec![FindingId(2)],
        surveyor: vec![FindingId(2)],
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    events.push(parked(Step::Fix, ParkReason::Surveyor));
    let mut bare = events.clone();
    bare.push(unparked(None));
    assert!(matches!(
        at(&bare, None),
        Position::Park(ParkReport {
            reason: ParkReason::Surveyor,
            ..
        })
    ));

    events.push(Event::Unparked {
        by: "surveyor".to_string(),
        ruling: Some("D-1-1".to_string()),
        findings: vec![FindingId(2)],
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert_eq!(at(&events, None), Position::Run(Step::Fix));
    let facts = Facts::fold(&events);
    assert!(facts.surveyor.is_empty());
    assert_eq!(facts.fix_owed, Some(ParkReason::Surveyor));
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));

    // The fix parks before `fix.done` and is unparked bare: the retry is
    // still the ruling's fix.
    events.push(parked(Step::Fix, ParkReason::JobFailed));
    assert_eq!(
        Facts::fold(&events).answering.as_deref(),
        Some("D-1-1"),
        "a park before fix.done keeps the ruling"
    );
    events.push(unparked(None));
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_owed, Some(ParkReason::Surveyor));
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
}

/// Surveyor settles a held finding while a verify sent it is running;
/// that verify's answer, recorded after, names it open and held.
#[test]
fn a_raise_is_the_higher_tier_and_never_lowers_the_set_one() {
    let raised = Facts::fold(&[Event::TierRaised {
        to: Tier::Deep,
        paths: vec!["yard/src/store/mod.rs".to_string()],
    }]);
    assert_eq!(raised.tier(Tier::Small), Tier::Deep);
    assert_eq!(raised.tier(Tier::Deep), Tier::Deep);
    let unraised = Facts::fold(&[]);
    assert_eq!(unraised.tier(Tier::Small), Tier::Small);
    assert_eq!(unraised.tier(Tier::Normal), Tier::Normal);
}

#[test]
fn a_settlement_is_final_whatever_a_verify_says_after_it() {
    let mut events = up_to_review(&[1, 2]);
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
        by: "surveyor".to_string(),
        cause: Some(Cause::Disputed),
        ruling: None,
    });
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(5),
        commit: sha("c2"),
        open: vec![FindingId(1)],
        surveyor: vec![FindingId(1)],
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    let facts = Facts::fold(&events);
    assert_eq!(facts.open_findings, Vec::new());
    assert_eq!(facts.surveyor, Vec::new());
    let green = pr_read("c2", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

/// Claimed, asked, built at `c1` and checked there.
fn checked_c1() -> Vec<Event> {
    vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::Checked {
            job: JobId(2),
            commit: sha("c1"),
            receipt: None,
        },
    ]
}

/// A head someone else pushed parks once CI passed too: the review, fix
/// and verify steps never read the PR, so only the fold stops them.
#[test]
fn a_moved_head_after_ci_parks_the_fix() {
    let moved = PrRead::Moved {
        seen: sha("x9"),
        pushed: sha("c1"),
    };
    let Position::Park(report) = at(&up_to_review(&[1]), Some(&moved)) else {
        panic!("a moved head parks");
    };
    assert_eq!(report.step, Step::Fix);
    assert_eq!(report.reason, ParkReason::HeadMoved);
}

#[test]
fn a_moved_worktree_is_the_head_and_not_yet_checked() {
    let mut events = checked_c1();
    events.push(Event::WorktreeMoved { commit: sha("h1") });
    let facts = Facts::fold(&events);
    assert_eq!(facts.head, Some(sha("h1")));
    assert_eq!(facts.checked, None);
    assert_eq!(at(&events, None), Position::Run(Step::Check));
}

#[test]
fn a_commit_by_hand_after_the_reviews_is_reviewed_before_merge() {
    let mut events = up_to_review(&[]);
    events.push(Event::WorktreeMoved { commit: sha("x9") });
    events.extend(shipped("x9"));
    let green = pr_read("x9", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));

    for kind in [ReviewKind::Code, ReviewKind::Behaviour] {
        events.push(Event::Reviewed {
            node: None,
            job: JobId(6),
            review: ReviewId(2),
            commit: sha("x9"),
            findings: Vec::new(),
            kind,
            causes: Vec::new(),
        });
    }
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_commit_by_hand_during_a_fix_round_is_left_to_its_verify() {
    let mut events = up_to_review(&[1]);
    events.push(Event::Fixed {
        job: JobId(4),
        commit: sha("f1"),
        report: None,
        round: 1,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    events.push(Event::WorktreeMoved { commit: sha("x9") });
    events.extend(shipped("x9"));
    let facts = Facts::fold(&events);
    assert_eq!(facts.fix_base, Some(sha("c1")));
    assert_eq!(at(&events, None), Position::Run(Step::Verify));
}

/// Review finding (#181): a stop that lands after the conductor read the
/// record, while its job's end is being written, still parks: the next
/// position parks on it until a park or an unpark follows.
#[test]
fn a_stop_followed_by_no_park_parks_until_a_park_or_an_unpark() {
    let mut events = checked_c1();
    events.push(Event::JobStopped {
        job: JobId(7),
        by: "admin".to_string(),
        why: None,
        head: None,
        uncommitted: Vec::new(),
    });
    events.push(Event::Pushed { commit: sha("c1") });
    let Position::Park(report) = at_published(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Stopped);
    assert_eq!(report.seen, "a job was stopped by admin");

    let mut parked = events.clone();
    parked.push(Event::Parked(report));
    assert_eq!(at_published(&parked, None), Position::Run(Step::OpenPr));

    events.push(Event::Unparked {
        by: "admin".to_string(),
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
    assert_eq!(at_published(&events, None), Position::Run(Step::OpenPr));
}

/// The limits a pass began with decide its parks (settings.md): a
/// lowered `no_progress` or `merge_refusals` parks sooner.
#[test]
fn a_lowered_limit_parks_sooner() {
    let lowered = Shape::from(TicketKind::Task)
        .on(publish_first())
        .under(Limits {
            no_progress: 2,
            merge_refusals: 2,
            ..Limits::DEFAULT
        });
    let pushed = || Event::Pushed { commit: sha("h1") };
    let mut events = checked_c1();
    events.extend([pushed(), pushed()]);
    assert_eq!(at_published(&events, None), Position::Run(Step::Push));
    let Position::Park(report) = position(lowered, &events, None).position else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::NoProgress);
    assert!(
        report.seen.starts_with("the last 2 events"),
        "{}",
        report.seen
    );

    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    let mut events = up_to_review(&[]);
    events.push(refused("c1", 1));
    assert_eq!(
        position(lowered, &events, Some(&green)).position,
        Position::Run(Step::Merge)
    );
    events.push(refused("c1", 2));
    assert_eq!(
        at_published(&events, Some(&green)),
        Position::Run(Step::Merge)
    );
    let Position::Park(report) = position(lowered, &events, Some(&green)).position else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeRefused);
}

#[test]
fn three_equal_events_park_as_no_progress_until_an_unpark() {
    let pushed = || Event::Pushed { commit: sha("h1") };
    let mut events = checked_c1();
    events.extend([pushed(), pushed()]);
    assert_eq!(at_published(&events, None), Position::Run(Step::Push));

    events.push(pushed());
    let Position::Park(report) = at_published(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Push);
    assert_eq!(report.reason, ParkReason::NoProgress);
    assert!(report.seen.contains("push.done"), "{}", report.seen);

    // The park it writes neither breaks the run nor joins it.
    events.push(Event::Parked(report));
    assert_eq!(
        reason(at_published(&events, None)),
        Some(ParkReason::NoProgress)
    );

    events.push(Event::Unparked {
        by: "lane".to_string(),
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
    assert_eq!(at_published(&events, None), Position::Run(Step::Push));
    // A fourth push after the unpark starts a new run of one.
    events.push(pushed());
    assert_eq!(at_published(&events, None), Position::Run(Step::Push));
}

#[test]
fn bookkeeping_between_equal_events_does_not_break_the_run() {
    let pushed = || Event::Pushed { commit: sha("h1") };
    let saved = || Event::Other {
        name: "wip.saved".to_string(),
        payload: serde_json::json!({"commit": "h1", "after_job": 1}),
    };
    let mut events = checked_c1();
    events.extend([
        pushed(),
        saved(),
        other("check_machine.reserved"),
        other("check_machine.started"),
        pushed(),
        saved(),
        other("check_machine.usage"),
        pushed(),
    ]);
    assert_eq!(reason(at(&events, None)), Some(ParkReason::NoProgress));
}

#[test]
fn lane_over_cap_records_do_not_park_or_break_repeated_fixes() {
    let over_cap = || Event::Other {
        name: "lane.over_cap".to_string(),
        payload: serde_json::json!({"host": "rh2"}),
    };
    let mut events = up_to_review(&[1]);
    events.extend([over_cap(), over_cap(), over_cap()]);
    assert_eq!(reason(at(&events, None)), None);

    let fixed = || Event::Fixed {
        job: JobId(4),
        commit: sha("c2"),
        report: None,
        round: 1,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    };
    events.extend([fixed(), over_cap(), fixed(), over_cap(), fixed()]);
    assert_eq!(reason(at(&events, None)), Some(ParkReason::NoProgress));
}

#[test]
fn an_event_the_fold_does_not_know_breaks_a_run() {
    let pushed = || Event::Pushed { commit: sha("h1") };
    let mut events = checked_c1();
    events.extend([pushed(), other("tier.set"), pushed(), pushed()]);
    assert_eq!(at_published(&events, None), Position::Run(Step::Push));
}

#[test]
fn three_equal_events_the_fold_does_not_know_park() {
    let mut events = checked_c1();
    events.extend([other("tier.set"), other("tier.set")]);
    assert_eq!(reason(at(&events, None)), None);
    events.push(other("tier.set"));
    let Position::Park(report) = at(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::NoProgress);
    assert!(report.seen.contains("tier.set"), "{}", report.seen);
    // The same name with another payload is progress.
    events.push(Event::Other {
        name: "tier.set".to_string(),
        payload: serde_json::json!({"tier": "normal", "by": "surveyor"}),
    });
    assert_eq!(reason(at(&events, None)), None);
}

#[test]
fn equal_events_with_different_payloads_are_progress() {
    let mut events = checked_c1();
    for commit in ["h1", "h2", "h3"] {
        events.push(Event::Pushed {
            commit: sha(commit),
        });
    }
    assert_eq!(reason(at(&events, None)), None);
}

/// t-762: passes that each end on the same head with a check and a wip save
/// and nothing else are a loop, though no two events are equal.
#[test]
fn checks_of_one_head_with_only_bookkeeping_between_park_no_progress() {
    let checked = |job: i64| Event::Checked {
        job: JobId(job),
        commit: sha("c1"),
        receipt: None,
    };
    let saved = || Event::Other {
        name: "wip.saved".to_string(),
        payload: serde_json::json!({"commit": "c1", "after_job": 1}),
    };
    let mut events = checked_c1();
    events.extend([
        saved(),
        other("check_machine.reserved"),
        other("check_machine.started"),
        checked(3),
        Event::Other {
            name: "lane.over_cap".to_string(),
            payload: serde_json::json!({"host": "rh2"}),
        },
        saved(),
        other("check_machine.usage"),
    ]);
    assert_eq!(reason(at(&events, None)), None);
    events.push(checked(4));
    let Position::Park(report) = at(&events, None) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::NoProgress);
    assert!(report.seen.contains("c1"), "{}", report.seen);

    // An unpark ends the run.
    events.push(Event::Parked(report));
    assert_eq!(reason(at(&events, None)), Some(ParkReason::NoProgress));
    events.push(unparked(None));
    assert_eq!(reason(at(&events, None)), None);
}

#[test]
fn an_event_between_checks_of_one_head_is_progress() {
    let checked = |job: i64| Event::Checked {
        job: JobId(job),
        commit: sha("c1"),
        receipt: None,
    };
    let mut events = checked_c1();
    events.extend([checked(3), other("tier.set"), checked(4), checked(5)]);
    assert_eq!(reason(at(&events, None)), None);
}
