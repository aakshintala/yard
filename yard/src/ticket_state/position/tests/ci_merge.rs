//! CI, reruns, merges of main, merge repairs and check parks.

use super::*;

fn waiting_for_ci() -> Vec<Event> {
    let mut events = up_to_review(&[]);
    events.truncate(6);
    events
}

/// A ticket whose PR is open has already passed review: the record holds it.
fn waiting_for_ci_reviewed() -> Vec<Event> {
    let mut events = waiting_for_ci();
    events.push(reviewed(&[]));
    events.push(review(ReviewKind::Behaviour, &[]));
    events
}

#[test]
fn ci_waits_on_an_untrusted_read_or_a_pending_check() {
    let events = waiting_for_ci();
    let stale = PrWait::StaleHead {
        seen: sha("c0"),
        pushed: sha("c1"),
    };
    let pending = [CheckState::Passed, CheckState::Pending];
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
        (
            Some(pr_read("c1", PrState::Open, &pending)),
            Wait::ChecksPending,
        ),
    ];
    for (pr, on) in cases {
        let step = Step::WaitCi;
        assert_eq!(
            at_published(&events, pr.as_ref()),
            Position::Wait { step, on }
        );
    }
}

/// repos.md section 4: a head is green only once every required check is
/// present and passed. One passed check with a required one missing waits.
#[test]
fn a_head_with_one_passed_check_and_a_required_one_missing_waits() {
    let events = waiting_for_ci();
    let PrRead::Ready(mut snapshot) = pr_read("c1", PrState::Open, &[CheckState::Passed]) else {
        unreachable!()
    };
    let ready = PrRead::Ready(snapshot.clone());
    assert_eq!(
        at_published(&events, Some(&ready)),
        Position::Run(Step::WaitCi)
    );
    snapshot.expect(&["check-0".to_string(), "late".to_string()]);
    let pr = PrRead::Ready(snapshot);
    assert_eq!(
        at_published(&events, Some(&pr)),
        Position::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
}

#[test]
fn a_failed_check_is_rerun_once_then_parks_and_names_the_check() {
    let mut events = waiting_for_ci();
    let checks = [CheckState::Passed, CheckState::Failed, CheckState::Pending];
    let pr = pr_read("c1", PrState::Open, &checks);
    assert_eq!(
        at_published(&events, Some(&pr)),
        Position::Run(Step::RerunCi)
    );

    // A rerun on an earlier commit does not count for this one.
    events.insert(1, rerun("c0", 1));
    assert_eq!(
        at_published(&events, Some(&pr)),
        Position::Run(Step::RerunCi)
    );
    events.push(rerun("c1", 1));
    let pr = pr_read_at("c1", PrState::Open, &checks, 2);
    // The rerun step merges main first, and parks on this when main is in.
    assert_eq!(
        at_published(&events, Some(&pr)),
        Position::Run(Step::RerunCi)
    );
    assert_eq!(
        seen_by_rerun_step(&events, &pr),
        Some("failed checks after a rerun: check-1".to_string())
    );
}

/// The park `seen` the rerun step reads off `pr` once main is in the branch.
fn seen_by_rerun_step(events: &[Event], pr: &PrRead) -> Option<String> {
    let PrRead::Ready(snapshot) = pr else {
        unreachable!()
    };
    failed_checks(&Facts::fold(events), &snapshot.checks).0
}

#[test]
fn after_a_rerun_the_first_attempt_s_failure_waits_and_only_a_later_attempt_parks() {
    let mut events = waiting_for_ci();
    let checks = [CheckState::Passed, CheckState::Failed];
    let original = pr_read("c1", PrState::Open, &checks);
    assert_eq!(
        at_published(&events, Some(&original)),
        Position::Run(Step::RerunCi)
    );
    events.push(rerun("c1", 1));

    // GitHub goes on showing the first attempt's failure: every pass waits.
    let waits = Position::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    for _ in 0..3 {
        assert_eq!(at_published(&events, Some(&original)), waits);
    }

    let failed_again = pr_read_at("c1", PrState::Open, &checks, 2);
    assert_eq!(
        at_published(&events, Some(&failed_again)),
        Position::Run(Step::RerunCi)
    );
    assert_eq!(
        seen_by_rerun_step(&events, &failed_again),
        Some("failed checks after a rerun: check-1".to_string())
    );

    let green = pr_read_at("c1", PrState::Open, &[CheckState::Passed; 2], 2);
    assert_eq!(
        at_published(&events, Some(&green)),
        Position::Run(Step::WaitCi)
    );
}

#[test]
fn a_failed_check_that_is_not_an_actions_job_goes_to_the_rerun_step_to_park() {
    let events = waiting_for_ci();
    let PrRead::Ready(mut snapshot) = pr_read("c1", PrState::Open, &[CheckState::Failed]) else {
        unreachable!()
    };
    snapshot.checks[0].run = None;
    let pr = PrRead::Ready(snapshot);
    assert_eq!(
        at_published(&events, Some(&pr)),
        Position::Run(Step::RerunCi)
    );
    assert_eq!(
        seen_by_rerun_step(&events, &pr),
        Some(
            "failed checks that are not GitHub Actions jobs and cannot be rerun: check-0"
                .to_string()
        )
    );
}

#[test]
fn a_merge_before_a_rerun_keeps_the_lane_s_job_with_a_repair_of_its_own() {
    let built = Event::Built {
        job: JobId(1),
        commit: sha("c1"),
        node: None,
    };
    let repaired = Event::CheckRepaired {
        job: JobId(2),
        commit: sha("c2"),
        node: None,
    };
    let mut events = vec![claimed(), built, repaired];
    assert!(Facts::fold(&events).repaired);
    events.push(Event::MainMergedBeforeRerun {
        commit: sha("m1"),
        failed: Vec::new(),
        check_failed: Vec::new(),
        carried: false,
    });
    let facts = Facts::fold(&events);
    assert_eq!(facts.head, Some(sha("m1")));
    assert_eq!(facts.head_job, Some(JobKind::Build));
    assert!(!facts.repaired);
    // A merge for a conflicting read keeps the present rule: no job.
    events.push(Event::MainMerged {
        commit: sha("m2"),
        carried: false,
    });
    assert_eq!(Facts::fold(&events).head_job, None);
}

#[test]
fn a_second_rerun_on_the_same_commit_adds_its_runs_and_tests() {
    let mut events = waiting_for_ci();
    events.push(Event::RerunRequested {
        checks: Vec::new(),
        commit: sha("c1"),
        tests: vec!["a".to_string()],
        runs: vec![RunAttempt { run: 1, attempt: 2 }],
    });
    events.push(Event::RerunRequested {
        checks: Vec::new(),
        commit: sha("c1"),
        tests: vec!["a".to_string(), "b".to_string()],
        runs: vec![
            RunAttempt { run: 1, attempt: 2 },
            RunAttempt { run: 2, attempt: 2 },
        ],
    });
    let facts = Facts::fold(&events);
    assert_eq!(facts.rerun_tests, ["a", "b"]);
    assert_eq!(facts.rerun_runs.len(), 2);
}

/// #172: a refused merge is tried again, past the no-progress rule, and
/// parks with a reason of its own at the cap, which holds until the
/// unpark resets the count.
#[test]
fn a_refused_merge_is_tried_again_up_to_the_cap_then_parks() {
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    let mut events = up_to_review(&[]);
    let cap = Limits::DEFAULT.merge_refusals;
    for count in 1..cap {
        events.push(refused("c1", count));
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
    }
    events.push(refused("c1", cap));
    let parked = match at(&events, Some(&green)) {
        Position::Park(report) => report,
        other => panic!("expected a park, got {other:?}"),
    };
    assert_eq!(parked.step, Step::Merge);
    assert_eq!(parked.reason, ParkReason::MergeRefused);
    assert!(
        parked.seen.contains("Base branch was modified"),
        "{}",
        parked.seen
    );

    events.push(Event::Parked(parked));
    assert!(matches!(at(&events, Some(&green)), Position::Park(_)));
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
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

/// #172: under a strict ruleset GitHub refuses a branch behind main while
/// `mergeable` stays true; after a refusal on the pushed head, a read
/// that says behind merges main. Behind with no refusal merges as before.
#[test]
fn a_branch_behind_main_merges_main_only_after_a_refusal_on_its_head() {
    let behind = match pr_read("c1", PrState::Open, &[CheckState::Passed]) {
        PrRead::Ready(snapshot) => PrRead::Ready(PrSnapshot {
            behind: true,
            draft: false,
            ..snapshot
        }),
        other => other,
    };
    let mut events = up_to_review(&[]);
    assert_eq!(at(&events, Some(&behind)), Position::Run(Step::Merge));
    events.push(refused("c0", 1));
    assert_eq!(at(&events, Some(&behind)), Position::Run(Step::Merge));
    events.push(refused("c1", 2));
    assert_eq!(at(&events, Some(&behind)), Position::Run(Step::MergeMain));
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));

    // Behind after a refusal, the checks are judged first.
    let behind_with = |state| match pr_read("c1", PrState::Open, &[state]) {
        PrRead::Ready(snapshot) => PrRead::Ready(PrSnapshot {
            behind: true,
            draft: false,
            ..snapshot
        }),
        other => other,
    };
    let failed = behind_with(CheckState::Failed);
    assert_eq!(at(&events, Some(&failed)), Position::Run(Step::RerunCi));
    let pending = behind_with(CheckState::Pending);
    let waits = Position::Wait {
        step: Step::Merge,
        on: Wait::ChecksPending,
    };
    assert_eq!(at(&events, Some(&pending)), waits);
}

fn conflicting() -> PrRead {
    PrRead::Ready(PrSnapshot {
        head: sha("c1"),
        state: PrState::Open,
        checks: Vec::new(),
        mergeable: Mergeable::Conflicting,
        merge_commit: None,
        behind: false,
        draft: false,
    })
}

#[test]
fn a_conflict_at_the_ci_wait_merges_main_every_time() {
    let mut events = waiting_for_ci();
    assert_eq!(
        at_published(&events, Some(&conflicting())),
        Position::Run(Step::MergeMain)
    );
    // Clean merges and repairs alike: no count parks the next conflict.
    for (n, commit) in ["m1", "r1", "m2", "r2", "m3", "r3"].into_iter().enumerate() {
        match n % 2 {
            0 => events.push(Event::MainMerged {
                commit: sha(commit),
                carried: false,
            }),
            _ => events.extend(repaired_merge(commit)),
        }
        // The merge is a new head: it is checked and pushed before CI
        // again.
        assert_eq!(at_published(&events, None), Position::Run(Step::Check));
        events.extend(shipped(commit).into_iter().take(2));
        assert_eq!(
            at_published(&events, Some(&conflicting())),
            Position::Run(Step::MergeMain)
        );
    }
    assert_eq!(Facts::fold(&events).repairs.len(), 3);
}

/// A conflicting merge of main sent to a fix job that finished it as `commit`.
fn repaired_merge(commit: &str) -> Vec<Event> {
    let files = vec!["src/lib.rs".to_string()];
    vec![
        Event::MergeRepairStarted {
            main: sha("main1"),
            files: files.clone(),
            after_job: None,
            failed: Vec::new(),
            check_failed: Vec::new(),
        },
        Event::MergeRepaired {
            job: JobId(8),
            commit: sha(commit),
            main: sha("main1"),
            files,
        },
    ]
}

/// `merge.resolved` for `commit`: git's own merge of its parents
/// conflicted in `conflicted` and differs from it in `differs`.
fn resolved(commit: &str, conflicted: &[&str], differs: &[&str]) -> Event {
    let list = |files: &[&str]| files.iter().map(|file| file.to_string()).collect();
    Event::MergeResolved {
        commit: sha(commit),
        conflicted: list(conflicted),
        differs: list(differs),
        added: 0,
        dropped: 0,
        full: None,
        skipped: None,
        merge_commit: None,
        follow_ups: Vec::new(),
    }
}

#[test]
fn a_resolution_past_a_measure_runs_the_code_and_behaviour_reviews_again_and_no_merge_review() {
    let mut events = up_to_review(&[]);
    events.extend(repaired_merge("r1"));
    events.push(Event::MergeResolved {
        commit: sha("r1"),
        conflicted: vec!["src/lib.rs".to_string()],
        differs: vec!["src/lib.rs".to_string()],
        added: 101,
        dropped: 0,
        full: Some(Full::Added),
        skipped: None,
        merge_commit: None,
        follow_ups: Vec::new(),
    });
    let facts = Facts::fold(&events);
    assert!(facts.resolution.is_empty());
    assert!(facts.reviewed.is_empty());
    assert_eq!(facts.repairs[0].full, Some(Full::Added));
    events.extend(shipped("r1"));
    let green = pr_read("r1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
    events.push(review(ReviewKind::Code, &[]));
    events.push(review(ReviewKind::Behaviour, &[]));
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn only_a_clean_repeat_after_a_conflict_repair_counts_as_one() {
    let full_repair = |commit: &str| {
        let mut events = repaired_merge(commit);
        let mut full = resolved(commit, &["src/lib.rs"], &["src/lib.rs"]);
        if let Event::MergeResolved { full, .. } = &mut full {
            *full = Some(Full::Added);
        }
        events.push(full);
        events
    };
    let after = |events: &[Event]| Facts::fold(events).after_clean_repeat();
    let clean = |events: &mut Vec<Event>| {
        events.push(review(ReviewKind::Code, &[]));
        events.push(review(ReviewKind::Behaviour, &[]));
    };
    // The first reviews are no repeat, so the first repeat stays full.
    let mut events = up_to_review(&[]);
    clean(&mut events);
    assert!(!after(&events));
    events.extend(full_repair("r1"));
    assert!(!after(&events));
    clean(&mut events);
    assert!(after(&events));
    // A second code node may finish after both kinds: it is part of the
    // same repeat, clean or blocking.
    for (findings, counts) in [(&[][..], true), (&[1][..], false)] {
        let mut second = events.clone();
        second.push(review(ReviewKind::Code, findings));
        assert_eq!(after(&second), counts);
    }
    // Reviews after a reset by a clean merge are no repeat.
    let mut merged = events.clone();
    merged.push(Event::MainMerged {
        commit: sha("h1"),
        carried: false,
    });
    let mut full = resolved("h1", &[], &["src/a.rs"]);
    if let Event::MergeResolved { full, .. } = &mut full {
        *full = Some(Full::Added);
    }
    merged.push(full);
    clean(&mut merged);
    assert!(!after(&merged));
    // A hand commit and an adopted head end it.
    for by_hand in [
        Event::WorktreeMoved { commit: sha("h1") },
        Event::HeadAdopted {
            from: sha("r1"),
            commit: sha("h1"),
            by: "flywheel".to_string(),
            note: "by hand".to_string(),
            rewritten: false,
            abandoned: None,
        },
    ] {
        let mut moved = events.clone();
        moved.push(by_hand);
        clean(&mut moved);
        assert!(!after(&moved));
    }
    // A repeat that blocked something keeps the next one full, and the clean
    // one after that counts again.
    events.extend(full_repair("r2"));
    events.push(review(ReviewKind::Code, &[1]));
    events.push(review(ReviewKind::Behaviour, &[]));
    assert!(!after(&events));
    events.extend(full_repair("r3"));
    clean(&mut events);
    assert!(after(&events));
}

#[test]
fn a_merge_repair_runs_whatever_the_pr_shows_and_its_resolution_is_reviewed() {
    let mut events = up_to_review(&[]);
    let [started, repaired] = <[Event; 2]>::try_from(repaired_merge("r1")).unwrap();
    events.push(started);
    for pr in [
        None,
        Some(pr_read("c1", PrState::Open, &[CheckState::Passed])),
    ] {
        assert_eq!(at(&events, pr.as_ref()), Position::Run(Step::MergeMain));
    }
    events.push(repaired);
    events.push(resolved("r1", &["src/lib.rs"], &["src/lib.rs"]));
    // The merge commit is the head before the next step starts.
    assert_eq!(Facts::fold(&events).head, Some(sha("r1")));
    assert_eq!(at(&events, None), Position::Run(Step::Check));
    events.extend(shipped("r1"));
    let green = pr_read("r1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
    // The code and behaviour reviews stand (D-52-1): one review of the
    // resolution, and the merge step follows.
    events.push(review(ReviewKind::Merge, &[]));
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_second_merge_of_main_does_not_hide_the_first_ones_unread_resolution() {
    let mut events = up_to_review(&[]);
    events.push(Event::MainMerged {
        commit: sha("h1"),
        carried: false,
    });
    events.push(resolved("h1", &[], &["src/a.rs"]));
    // CI is still pending on h1 when main moves again.
    events.push(Event::MainMerged {
        commit: sha("h2"),
        carried: false,
    });
    events.push(resolved("h2", &["src/b.rs"], &["src/b.rs"]));
    let facts = Facts::fold(&events);
    let commits: Vec<_> = facts.resolution.iter().map(|r| r.commit.clone()).collect();
    assert_eq!(commits, [sha("h1"), sha("h2")]);
    events.extend(shipped("h2"));
    let green = pr_read("h2", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
    // One review reads them both.
    events.push(review(ReviewKind::Merge, &[]));
    assert!(Facts::fold(&events).resolution.is_empty());
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_clean_merge_of_main_starts_no_review_and_its_commit_is_the_head() {
    let mut events = up_to_review(&[]);
    events.push(Event::MainMerged {
        commit: sha("m1"),
        carried: false,
    });
    assert_eq!(Facts::fold(&events).head, Some(sha("m1")));
    assert_eq!(at(&events, None), Position::Run(Step::Check));
    events.extend(shipped("m1"));
    let green = pr_read("m1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));
}

#[test]
fn a_merge_of_main_edited_by_hand_gets_a_resolution_review_whose_findings_are_fixed() {
    for event in [
        Event::MainMerged {
            commit: sha("h1"),
            carried: false,
        },
        Event::MainMergedBeforeRerun {
            commit: sha("h1"),
            failed: Vec::new(),
            check_failed: Vec::new(),
            carried: false,
        },
    ] {
        let mut events = up_to_review(&[]);
        events.push(event);
        events.push(resolved("h1", &[], &["src/other.rs"]));
        assert_eq!(Facts::fold(&events).head, Some(sha("h1")));
        assert_eq!(at(&events, None), Position::Run(Step::Check));
        events.extend(shipped("h1"));
        let green = pr_read("h1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Review));
        events.push(review(ReviewKind::Merge, &[7]));
        assert_eq!(at(&events, Some(&green)), Position::Run(Step::Fix));
    }
}

#[test]
fn a_park_after_a_repair_ends_it_and_the_next_conflict_is_repaired_again() {
    let mut events = waiting_for_ci();
    events.push(Event::MergeRepairStarted {
        main: sha("main1"),
        files: vec!["src/lib.rs".to_string()],
        after_job: None,
        failed: Vec::new(),
        check_failed: Vec::new(),
    });
    events.push(Event::Parked(ParkReport {
        step: Step::WaitCi,
        reason: ParkReason::MergeConflict,
        seen: "a repair was tried".to_string(),
        logs: Vec::new(),
    }));
    let facts = Facts::fold(&events);
    assert_eq!(facts.merge_repair, None);
    // The park holds until its unpark; then a conflicting read merges
    // main again, and a conflict gets a repair of its own.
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
    assert_eq!(
        at_published(&events, Some(&conflicting())),
        Position::Run(Step::MergeMain)
    );
}

/// The record up to a park after a check repair that changed nothing.
fn parked_after_an_unchanged_repair() -> Vec<Event> {
    vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::CheckFailed {
            job: JobId(2),
            commit: sha("c1"),
            tests: vec!["t".to_string()],
            log: "log-1".to_string(),
            running: None,
            named: false,
        },
        Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::JobFailed,
            seen: String::new(),
            logs: vec!["log-1".to_string()],
        }),
    ]
}

/// A ruling on a check-step `job_failed` park whose check failed keeps
/// the failure, so the check repair runs again with the ruling; a plain
/// unpark drops it and the check reruns.
#[test]
fn t239_ruling_on_check_job_failed_park_reruns_check_not_repair() {
    let mut bare = parked_after_an_unchanged_repair();
    bare.push(unparked(None));
    assert_eq!(at(&bare, None), Position::Run(Step::Check));
    let facts = Facts::fold(&bare);
    assert!(facts.check_failed.is_none());
    assert!(facts.rerun_unchanged);
    assert_eq!(facts.answering, None);

    let mut ruled = parked_after_an_unchanged_repair();
    ruled.push(unparked(Some("D-1-1")));
    let facts = Facts::fold(&ruled);
    assert!(
        facts.check_failed.is_some(),
        "ruling dropped the failure: the check reruns, no repair"
    );
    assert!(!facts.rerun_unchanged);
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
    assert_eq!(at(&ruled, None), Position::Run(Step::Check));
}

/// A ruling on a check-step park with no failed check recorded (one that
/// ran to no result) still reaches a model job: the repair runs with the
/// park's log and the ruling (t-912). A plain unpark reruns the check.
#[test]
fn a_ruling_on_a_check_park_with_no_failed_check_starts_the_repair() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::JobFailed,
            seen: "the local check on c1 was lost 3 times".to_string(),
            logs: vec!["log-1".to_string()],
        }),
        unparked(Some("D-1-1")),
    ];
    assert_eq!(at(&events, None), Position::Run(Step::Check));
    let facts = Facts::fold(&events);
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
    let failed = facts
        .check_failed
        .expect("the repair has a failure to answer");
    assert_eq!((failed.commit, failed.log.as_str()), (sha("c1"), "log-1"));
    events.pop();
    events.push(unparked(None));
    assert_eq!(Facts::fold(&events).check_failed, None);
    events.pop();
    events.push(unparked(None));
    assert_eq!(at(&events, None), Position::Run(Step::Check));
}

/// A ruling on a `merge_conflict` park of a repaired merge that failed
/// the check merges current main on top of it; a plain unpark reruns
/// the check on that merge, as before.
#[test]
fn a_ruling_on_a_merge_conflict_park_merges_current_main_onto_the_repaired_merge() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
    ];
    events.extend(repaired_merge("r1"));
    events.push(Event::Parked(ParkReport {
        step: Step::Check,
        reason: ParkReason::MergeConflict,
        seen: String::new(),
        logs: vec!["l".to_string()],
    }));
    let mut bare = events.clone();
    bare.push(unparked(None));
    assert_eq!(at(&bare, None), Position::Run(Step::Check));

    events.push(unparked(Some("D-1-1")));
    assert_eq!(
        at(&events, None),
        Position::Run(Step::MergeMain),
        "ruling on merge_conflict park must start a merge repair"
    );
    let facts = Facts::fold(&events);
    assert!(facts.merge_owed);
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
    // Its merge repair starts: the owed merge is done.
    events.push(Event::MergeRepairStarted {
        main: sha("main2"),
        files: vec!["a".to_string()],
        after_job: None,
        failed: Vec::new(),
        check_failed: Vec::new(),
    });
    let facts = Facts::fold(&events);
    assert!(!facts.merge_owed);
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
}

/// A PR closed without merging while the ticket is parked on a merge
/// conflict: a ruling's owed merge does not run, the PR-closed park does.
#[test]
fn a_ruling_on_a_merge_conflict_park_of_a_closed_pr_parks_pr_closed() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::MergeConflict,
            seen: String::new(),
            logs: Vec::new(),
        }),
    ];
    events.push(unparked(Some("D-1-1")));
    assert!(Facts::fold(&events).merge_owed);
    let closed = pr_read("c1", PrState::Closed, &[CheckState::Passed]);
    match at(&events, Some(&closed)) {
        Position::Park(report) => assert_eq!(report.reason, ParkReason::PrClosed),
        other => panic!("expected the pr_closed park, got {other:?}"),
    }
}

/// A plain unpark reruns the check on a head whose repair changed
/// nothing; the rerun fails and parks with its own log and the one it
/// reran. A ruling then keeps that failure for the repair, with the new
/// log; a rerun that recorded no failure gives the repair the park's log.
#[test]
fn a_ruling_after_a_failed_rerun_keeps_the_failure_for_the_repair() {
    let mut events = parked_after_an_unchanged_repair();
    events.push(unparked(None));
    events.push(Event::Parked(ParkReport {
        step: Step::Check,
        reason: ParkReason::JobFailed,
        seen: "the check job failed".to_string(),
        logs: vec!["log-2".to_string(), "log-1".to_string()],
    }));
    let mut plain = events.clone();
    plain.push(unparked(None));
    let facts = Facts::fold(&plain);
    assert!(facts.check_failed.is_none() && facts.rerun_unchanged);
    assert_eq!(facts.rerun_failure.map(|f| f.log).as_deref(), Some("log-2"));

    events.push(unparked(Some("D-1-1")));
    let facts = Facts::fold(&events);
    assert_eq!(facts.check_failed.map(|f| f.log).as_deref(), Some("log-2"));
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
    assert_eq!(at(&events, None), Position::Run(Step::Check));

    // A rerun whose failure no record holds: the ruling still reaches the
    // repair, with the park's own log (t-912).
    let mut lost = parked_after_an_unchanged_repair();
    lost.push(unparked(None));
    lost.push(Event::Parked(ParkReport {
        step: Step::Check,
        reason: ParkReason::JobFailed,
        seen: "the local check on c1 was lost 3 times".to_string(),
        logs: vec!["log-3".to_string()],
    }));
    lost.push(unparked(Some("D-1-1")));
    let facts = Facts::fold(&lost);
    assert_eq!(facts.check_failed.map(|f| f.log).as_deref(), Some("log-3"));
    assert_eq!(facts.answering.as_deref(), Some("D-1-1"));
}

/// A `merge_conflict` park at the claim has none of the ticket in the
/// worktree: a ruling retries the claim, as a plain unpark does.
#[test]
fn a_ruling_on_a_claim_merge_conflict_park_owes_no_merge() {
    let events = vec![
        Event::Parked(ParkReport {
            step: Step::Claim,
            reason: ParkReason::MergeConflict,
            seen: String::new(),
            logs: Vec::new(),
        }),
        unparked(Some("D-1-1")),
    ];
    let facts = Facts::fold(&events);
    assert!(!facts.merge_owed);
    assert_eq!(facts.answering, None);
}

#[test]
fn a_check_repair_after_the_verify_is_verified_before_merge() {
    let mut events = up_to_review(&[1]);
    events.extend(round(1));
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(6),
        commit: sha("f1"),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    events.push(Event::MainMergedBeforeRerun {
        commit: sha("m1"),
        failed: Vec::new(),
        check_failed: Vec::new(),
        carried: false,
    });
    events.push(Event::CheckFailed {
        job: JobId(7),
        commit: sha("m1"),
        tests: Vec::new(),
        log: "logs/check.log".to_string(),
        running: None,
        named: false,
    });
    events.push(Event::CheckRepaired {
        job: JobId(8),
        commit: sha("r1"),
        node: None,
    });
    events.extend(shipped("r1"));
    let green = pr_read("r1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Verify));
}

/// A PR at `head` with its checks green that GitHub now says conflicts.
fn conflicting_green(head: &str) -> PrRead {
    let PrRead::Ready(mut snapshot) = pr_read(head, PrState::Open, &[CheckState::Passed]) else {
        unreachable!()
    };
    snapshot.mergeable = Mergeable::Conflicting;
    PrRead::Ready(snapshot)
}

#[test]
fn a_conflict_at_the_merge_step_merges_main_and_comes_back_with_no_new_review() {
    let mut events = up_to_review(&[]);
    assert_eq!(
        at(&events, Some(&conflicting_green("c1"))),
        Position::Run(Step::MergeMain)
    );

    events.push(Event::MainMerged {
        commit: sha("m1"),
        carried: false,
    });
    assert_eq!(at(&events, None), Position::Run(Step::Check));
    events.extend(shipped("m1"));
    let green = pr_read("m1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Merge));

    // No cap: after more clean merges and a repair, the next conflict
    // still merges main.
    events.push(Event::MainMerged {
        commit: sha("m2"),
        carried: false,
    });
    events.extend(shipped("m2"));
    events.extend(repaired_merge("r1"));
    events.extend(shipped("r1"));
    events.extend([
        review(ReviewKind::Code, &[]),
        review(ReviewKind::Behaviour, &[]),
    ]);
    assert_eq!(
        at(&events, Some(&conflicting_green("r1"))),
        Position::Run(Step::MergeMain)
    );
}

#[test]
fn a_pr_merged_or_closed_outside_the_conductor_is_seen_on_the_pr() {
    let events = up_to_review(&[1]);
    let merged = pr_read("c1", PrState::Merged, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&merged)), Position::Run(Step::AfterMerge));

    let closed = pr_read("c1", PrState::Closed, &[CheckState::Passed]);
    match at(&events, Some(&closed)) {
        Position::Park(report) => {
            assert_eq!(report.step, Step::Fix);
            assert_eq!(report.reason, ParkReason::PrClosed);
        }
        other => panic!("expected a park, got {other:?}"),
    }
}

#[test]
fn park_records_and_unknown_events_do_not_move_the_position() {
    let mut events = waiting_for_ci();
    let before = Facts::fold(&events);
    events.push(Event::Parked(ParkReport {
        step: Step::WaitCi,
        reason: ParkReason::CiFailed,
        seen: "failed checks: ci".to_string(),
        logs: Vec::new(),
    }));
    events.push(other("board.posted"));
    // Only the no-progress run sees the unknown event.
    let after = Facts::fold(&events);
    assert_eq!(after.repeated, Some((other("board.posted"), 1)));
    assert_eq!(
        Facts {
            repeated: None,
            ..after
        },
        Facts {
            repeated: None,
            ..before
        }
    );
}

#[test]
fn no_checks_and_conflicting_merges_main() {
    let events = waiting_for_ci_reviewed();
    let pr = PrRead::Wait(PrWait::NoChecks {
        mergeable: Mergeable::Conflicting,
    });
    assert_eq!(at(&events, Some(&pr)), Position::Run(Step::MergeMain));
}

/// At the merge step too, a known conflict with no checks merges main; an
/// unknown `mergeable` stays a wait, read again next pass.
#[test]
fn no_checks_and_conflicting_at_merge_merges_main() {
    let events = up_to_review(&[]);
    let conflicting = PrRead::Wait(PrWait::NoChecks {
        mergeable: Mergeable::Conflicting,
    });
    assert_eq!(
        at(&events, Some(&conflicting)),
        Position::Run(Step::MergeMain)
    );
    let unknown = PrWait::NoChecks {
        mergeable: Mergeable::Unknown,
    };
    assert_eq!(
        at(&events, Some(&PrRead::Wait(unknown.clone()))),
        Position::Wait {
            step: Step::Merge,
            on: Wait::Pr(unknown),
        }
    );
}

/// The read as the GitHub port makes it: a conflicting PR at the pushed head
/// with no checks is `Ready` (judge), and both the CI wait and the merge step
/// go to the merge of main on the first pass. It is no wait, so the
/// `ci_missing` park (reached only from a `NoChecks` wait) cannot be written.
#[test]
fn a_judged_conflicting_pr_with_no_checks_merges_main_not_a_wait() {
    let snapshot = PrSnapshot {
        head: sha("c1"),
        state: PrState::Open,
        checks: Vec::new(),
        mergeable: Mergeable::Conflicting,
        merge_commit: None,
        behind: false,
        draft: false,
    };
    let read = PrRead::judge(snapshot.clone(), &sha("c1"));
    assert!(matches!(read, PrRead::Ready(_)), "{read:?}");
    for events in [waiting_for_ci_reviewed(), up_to_review(&[])] {
        assert_eq!(at(&events, Some(&read)), Position::Run(Step::MergeMain));
    }
    let unknown = PrSnapshot {
        mergeable: Mergeable::Unknown,
        ..snapshot
    };
    let read = PrRead::judge(unknown, &sha("c1"));
    assert!(
        matches!(read, PrRead::Wait(PrWait::NoChecks { .. })),
        "{read:?}"
    );
    assert!(matches!(
        at(&waiting_for_ci_reviewed(), Some(&read)),
        Position::Wait { .. }
    ));
}

/// A close requested while a pass was at work, which then parks merge_conflict,
/// is still pending: the unpark runs the close, not the walk's merge of main.
#[test]
fn a_close_requested_before_a_park_is_still_pending_after_the_unpark() {
    let events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        Event::CloseRequested {
            reason: "abandon".to_string(),
            by: "owner".to_string(),
        },
        Event::Parked(ParkReport {
            step: Step::Check,
            reason: ParkReason::MergeConflict,
            seen: String::new(),
            logs: Vec::new(),
        }),
        unparked(None),
    ];
    let open = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&open)), Position::Run(Step::AfterMerge));
}

/// A ticket at its CI wait whose head failed `tests`, merged main and was
/// pushed again as `m1` (t-1104).
fn merged_after_a_failure(tests: &[&str]) -> Vec<Event> {
    let mut events = waiting_for_ci();
    events.push(Event::MainMergedBeforeRerun {
        commit: sha("m1"),
        failed: tests.iter().map(|test| test.to_string()).collect(),
        check_failed: Vec::new(),
        carried: false,
    });
    events
}

fn ci_merged_failure(events: &[Event]) -> Option<(CommitSha, Vec<String>)> {
    Facts::fold(events).ci_merged_failure
}

#[test]
fn a_merge_for_a_ci_failure_records_it_and_a_green_head_a_fix_or_a_build_clears_it() {
    let events = merged_after_a_failure(&["a::t"]);
    let pushed = Facts::fold(&events).pushed.expect("a pushed head");
    assert_eq!(
        ci_merged_failure(&events),
        Some((pushed, vec!["a::t".to_string()]))
    );

    let mut green = events.clone();
    green.push(Event::CiPassed {
        commit: sha("m1"),
        checks: Vec::new(),
    });
    assert_eq!(ci_merged_failure(&green), None);

    let fix = |node: Option<&str>| Event::Fixed {
        job: JobId(9),
        commit: sha("f1"),
        round: 1,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: node.map(str::to_string),
    };
    let mut fix_ci = events.clone();
    fix_ci.push(fix(Some("fix_ci")));
    assert_eq!(ci_merged_failure(&fix_ci), None);
    let mut legacy = events.clone();
    legacy.push(fix(None));
    assert_eq!(ci_merged_failure(&legacy), None);

    let mut built = events;
    built.push(Event::Built {
        job: JobId(10),
        commit: sha("b1"),
        node: None,
    });
    assert_eq!(ci_merged_failure(&built), None);
}

#[test]
fn a_merge_repaired_for_a_ci_failure_keeps_the_failure_and_one_for_no_failure_has_none() {
    let started = |failed: &[&str]| {
        let mut events = waiting_for_ci();
        events.push(Event::MergeRepairStarted {
            main: sha("main1"),
            files: vec!["src/lib.rs".to_string()],
            after_job: None,
            failed: failed.iter().map(|test| test.to_string()).collect(),
            check_failed: vec!["scan:hermetic".to_string()],
        });
        events.push(Event::MergeRepaired {
            job: JobId(8),
            commit: sha("r1"),
            main: sha("main1"),
            files: vec!["src/lib.rs".to_string()],
        });
        events
    };
    let events = started(&["a::t"]);
    assert_eq!(
        Facts::fold(&events).check_merged_failure,
        Some((sha("r1"), vec!["scan:hermetic".to_string()]))
    );
    let pushed = Facts::fold(&events).pushed.expect("a pushed head");
    assert_eq!(
        ci_merged_failure(&events),
        Some((pushed, vec!["a::t".to_string()]))
    );
    assert_eq!(ci_merged_failure(&started(&[])), None);
    let mut green = events;
    green.push(Event::CiPassed {
        commit: sha("r1"),
        checks: Vec::new(),
    });
    assert_eq!(ci_merged_failure(&green), None);
}

#[test]
fn a_repaired_merge_naming_no_failure_keeps_the_earlier_ci_failure() {
    let mut events = merged_after_a_failure(&["a::t"]);
    let recorded = ci_merged_failure(&events);
    events.push(Event::MergeRepairStarted {
        main: sha("main1"),
        files: vec!["docs/contracts.md".to_string()],
        after_job: None,
        failed: Vec::new(),
        check_failed: Vec::new(),
    });
    events.push(Event::MergeRepaired {
        job: JobId(8),
        commit: sha("r1"),
        main: sha("main1"),
        files: vec!["docs/contracts.md".to_string()],
    });
    assert_eq!(ci_merged_failure(&events), recorded);
}
