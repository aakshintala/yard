//! t-948: a merge of main that conflicts in a file an open ticket ahead
//! changes waits for that ticket instead of repairing at once
//! (conductor-holes.md section 4, "Overlap waits for the ticket ahead").

use super::check_failures::times;
use super::*;
use yard::conductor::ParkReport;
use yard::config::Generated;
use yard::store::ReviewKind;
use yard::types::ReviewId;

/// The head the ticket last pushed.
fn pushed(world: &World, ticket: TicketId) -> CommitSha {
    let events: Vec<Event> = world
        .store
        .events(ticket)
        .unwrap()
        .iter()
        .map(|row| Event::from_row(row).unwrap())
        .collect();
    yard::conductor::Facts::fold(&events).pushed.unwrap()
}

/// A ticket driven to the CI wait with the next PR open, past its reviews,
/// whose pushed head changes `files` against main: ahead of any ticket whose
/// PR opens after it.
fn ahead(world: &World, files: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world.git.set_pushed_paths_of(&pushed(world, ticket), files);
    ticket
}

fn append(world: &World, ticket: TicketId, event: &Event) {
    let (name, payload) = event.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
}

/// A ticket at the CI wait whose PR, opened after `ahead`'s as PR 2,
/// conflicts with main; merging main conflicts in `paths`.
fn behind(world: &World, paths: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    conflicting(world, ticket, 2, paths);
    ticket
}

/// PR `pr` of `ticket` conflicts with main; merging main conflicts in
/// `paths`.
fn conflicting(world: &World, ticket: TicketId, pr: i64, paths: &[&str]) {
    let head = pushed(world, ticket);
    let mut snapshot = FakeCodeHost::snapshot(&head, CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = Mergeable::Conflicting;
    world.code_host.set_pr(PrNumber(pr), snapshot).unwrap();
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: paths.iter().map(|path| path.to_string()).collect(),
    });
}

fn overlap_detail(report: &Report) -> Option<&str> {
    match &report.outcome {
        Outcome::Wait {
            on: Wait::Overlap(detail),
            ..
        } => Some(detail),
        _ => None,
    }
}

/// The `reason` of each `merge.overlap_done` in the ticket's record.
fn done_reasons(world: &World, ticket: TicketId) -> Vec<String> {
    world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|row| row.name == "merge.overlap_done")
        .map(|row| row.payload["reason"].as_str().unwrap().to_string())
        .collect()
}

/// An overlap entered by the merge check must be settled before the next
/// lock request, or its own dormant turn prevents it from ever resuming.
#[test]
fn an_overlap_at_merge_yields_the_turn_and_resumes_after_the_ticket_ahead_stops() {
    use super::merge_lock::{MERGE_LOCK, merge_checked};

    for parked in [false, true] {
        let world = World::new();
        let a = ahead(&world, &["src/widget.rs"]);
        let blocker = world.ticket(TicketKind::Task, &[]);
        let b = world.ticket(TicketKind::Task, &[]);
        let repo = world.store.ticket(b).unwrap().repo;
        world
            .store
            .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
            .unwrap();
        world.code_host.open_with(CheckState::Passed);
        let report = merge_checked(&world).run(b).unwrap();
        assert!(
            matches!(
                report.outcome,
                Outcome::Wait {
                    step: Step::Merge,
                    on: Wait::Held(_, yard::ports::HeldBy::MergeLock { .. })
                }
            ),
            "{report:?}"
        );
        world
            .store
            .release_merge_lock(&repo, blocker, "blocker")
            .unwrap();
        let b_head = pushed(&world, b);
        world.git.set_head(b_head.clone());
        world.git.set_merge_main(MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/widget.rs".to_string()],
        });
        let expected = format!("waits for {a} (src/widget.rs)");
        for _ in 0..2 {
            let report = merge_checked(&world).run(b).unwrap();
            assert_eq!(
                overlap_detail(&report),
                Some(expected.as_str()),
                "{report:?}"
            );
            assert!(matches!(
                report.outcome,
                Outcome::Wait {
                    step: Step::Merge,
                    ..
                }
            ));
        }
        assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
        assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
        if parked {
            append(
                &world,
                a,
                &Event::Parked(ParkReport {
                    step: Step::WaitCi,
                    reason: ParkReason::CiFailed,
                    seen: "a check failed".to_string(),
                    logs: Vec::new(),
                }),
            );
        } else {
            let a_head = pushed(&world, a);
            world.git.set_head(a_head.clone());
            world.git.set_merge_main(MergeMain::UpToDate);
            world
                .code_host
                .set_pr(
                    PrNumber(1),
                    FakeCodeHost::snapshot(&a_head, CheckState::Passed),
                )
                .unwrap();
            assert_eq!(merge_checked(&world).run(a).unwrap().outcome, Outcome::Done);
        }
        world.git.set_head(b_head.clone());
        world.git.set_merge_main(MergeMain::UpToDate);
        // A green PR with unknown mergeability must resume too: no
        // conflicting/no-checks observation settles this wait for us.
        let mut snapshot = FakeCodeHost::snapshot(&b_head, CheckState::Passed);
        snapshot.mergeable = Mergeable::Unknown;
        world.code_host.set_pr(PrNumber(2), snapshot).unwrap();
        assert_eq!(merge_checked(&world).run(b).unwrap().outcome, Outcome::Done);
        assert_eq!(
            done_reasons(&world, b),
            [if parked { "parked" } else { "merged" }]
        );
    }
}

/// A build blocked by an overlapping ticket must keep waiting without
/// repeatedly recording its preflight or parking for lack of progress.
#[test]
fn build_preflight_overlap_wait_stays_open_until_the_ticket_ahead_closes() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main_after(
        1,
        MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/widget.rs".to_string()],
        },
    );

    let report = world.run(b);
    assert_eq!(
        overlap_detail(&report),
        Some(format!("waits for {a} (src/widget.rs)").as_str()),
        "{report:?}"
    );
    // A merge attempted during the wait would consume this failure.
    world.git.fail_next_merge_main();
    for _ in 0..4 {
        let report = world.run(b);
        assert_eq!(
            overlap_detail(&report),
            Some(format!("waits for {a} (src/widget.rs)").as_str()),
            "{report:?}"
        );
    }
    assert_eq!(times(&world, b, "build.main_refreshed"), 1);
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
    assert_eq!(times(&world, b, "merge.repair_started"), 0);
    assert!(
        !world
            .jobs
            .started()
            .iter()
            .any(|job| job.ticket == b && job.kind == JobKind::Build)
    );
    assert!(
        world.git.merge_main(&world.worktree(b)).is_err(),
        "the pending failure proves no merge was attempted while waiting"
    );

    world.store.close_ticket(a).unwrap();
    let report = world.run(b);
    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["closed"]);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
    assert_eq!(times(&world, b, "build.done"), 1);
}

/// B waits for A, holding its merge and CI, until A merges; then it repairs
/// once.
#[test]
fn a_conflict_in_a_file_the_ticket_ahead_changes_waits_for_it_then_repairs_once() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs", "src/other.rs"]);
    let b = behind(&world, &["src/widget.rs"]);

    let report = world.run(b);
    assert_eq!(
        overlap_detail(&report),
        Some(format!("waits for {a} (src/widget.rs)").as_str()),
        "{report:?}"
    );
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
    assert_eq!(times(&world, b, "merge.repair_started"), 0);
    assert!(!world.git.merging());
    let row = world.store.events(b).unwrap();
    let wait = row.iter().find(|r| r.name == "merge.overlap_wait").unwrap();
    assert_eq!(wait.payload["behind"], serde_json::json!(a.to_string()));
    assert_eq!(wait.payload["files"], serde_json::json!(["src/widget.rs"]));

    // A still open: the next pass waits again, with nothing new recorded.
    let before = world.record(b).len();
    let report = world.run(b);
    assert!(overlap_detail(&report).is_some(), "{report:?}");
    assert_eq!(world.record(b).len(), before);
    assert!(!world.git.merging());

    // A merges for real: green, main already in its branch.
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed(&world, a), CheckState::Passed),
        )
        .unwrap();
    world.git.set_merge_main(MergeMain::UpToDate);
    run_at(&world, a);
    assert!(
        world
            .store
            .events(a)
            .unwrap()
            .iter()
            .any(|row| row.name == "merge.done"),
        "A did not merge"
    );

    // B's wait ends and B repairs, once.
    conflicting(&world, b, 2, &["src/widget.rs"]);
    let report = run_at(&world, b);
    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["merged"]);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// t-1103: A merged main, where main changed `src/f.rs`; A's pushed paths
/// are its own (the live git's `pushed_paths` leaves a merge of main's
/// changes out, tested in `ports::git::live::tests::files`). B conflicts in
/// `src/f.rs`, which A never touched: B does not wait for A and repairs.
#[test]
fn a_conflict_in_a_file_only_a_merge_of_main_brought_to_the_ticket_ahead_takes_no_wait() {
    let world = World::new();
    let a = ahead(&world, &["src/a.rs"]);
    let b = behind(&world, &["src/f.rs"]);

    let report = world.run(b);
    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(times(&world, b, "merge.overlap_wait"), 0, "waited for {a}");
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

#[test]
fn a_conflict_only_in_generated_files_takes_no_overlap_wait() {
    let world = World::new();
    ahead(&world, &["app/screens/home.txt"]);
    let b = behind(&world, &["app/screens/home.txt"]);

    let report = world.run_with(b, |config| {
        config.generated = vec![Generated {
            paths: Glob::parse("app/screens/*.txt").unwrap(),
            regenerate: "true".to_string(),
        }]
    });

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(times(&world, b, "merge.overlap_wait"), 0);
}

#[test]
fn the_ticket_ahead_parking_ends_the_wait_and_the_ticket_behind_repairs() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());

    append(
        &world,
        a,
        &Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::CiFailed,
            seen: "a check failed".to_string(),
            logs: Vec::new(),
        }),
    );
    assert!(world.store.parked(a).unwrap());
    let report = world.run(b);

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["parked"]);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

#[test]
fn the_timeout_ends_the_wait_records_timeout_and_the_ticket_behind_repairs() {
    let world = World::new();
    ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());

    // Short of the repo's 240 minutes: still waiting.
    world.clock.advance(Duration::from_secs(239 * 60));
    assert!(overlap_detail(&world.run(b)).is_some());
    assert_eq!(times(&world, b, "merge.repair_started"), 0);

    world.clock.advance(Duration::from_secs(60));
    let report = world.run(b);

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["timeout"]);
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// A's PR opened first, so A is ahead of B; but A already waits for B, so B
/// does not wait for A, and B repairs.
#[test]
fn no_two_tickets_wait_on_each_other() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    append(
        &world,
        a,
        &Event::MergeOverlapWait {
            behind: b,
            files: vec!["src/widget.rs".to_string()],
        },
    );

    let report = world.run(b);

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(times(&world, b, "merge.overlap_wait"), 0);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// A's pushed head still changes the file, though A's worktree no longer
/// does (an unpushed commit removed it): B waits.
#[test]
fn the_overlap_is_read_from_the_pushed_head_not_the_worktree() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    // What A's worktree holds now does not touch the file.
    world.git.set_changed_paths(&["src/other.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());
    assert_eq!(times(&world, b, "merge.repair_started"), 0);

    // And the reverse: only the worktree has it, the pushed head does not.
    let world = World::new();
    let a2 = ahead(&world, &["src/other.rs"]);
    world.git.set_changed_paths(&["src/widget.rs"]);
    let b2 = behind(&world, &["src/widget.rs"]);
    let report = world.run(b2);
    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(times(&world, b2, "merge.overlap_wait"), 0);
    let _ = (a, a2);
}

/// The wait ends when A merges and the next merge of main is clean: the end
/// is recorded and no repair starts.
#[test]
fn a_wait_that_ends_before_a_clean_merge_is_recorded() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());

    append(
        &world,
        a,
        &Event::Merged {
            pr: PrNumber(1),
            commit: sha("main1"),
        },
    );
    world.git.set_merge_main(MergeMain::UpToDate);
    world.run(b);

    assert_eq!(done_reasons(&world, b), ["merged"]);
    assert_eq!(times(&world, b, "merge.repair_started"), 0);
}

/// Two stalled tickets ahead cannot hold B for ever: when the wait for the
/// first times out, B repairs and does not wait for the second.
#[test]
fn a_timed_out_wait_is_not_followed_by_a_wait_for_another_ticket() {
    let world = World::new();
    ahead(&world, &["src/widget.rs"]);
    ahead(&world, &["src/widget.rs"]);
    let b = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(b);
    conflicting(&world, b, 3, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());

    world.clock.advance(Duration::from_secs(240 * 60));
    let report = world.run(b);

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["timeout"]);
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// A's PR opened first, but A has a finding open and B has passed its
/// reviews: A is not ahead of B, so B repairs and does not wait.
#[test]
fn a_ticket_past_its_reviews_is_not_behind_one_whose_pr_opened_first() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    append(
        &world,
        a,
        &Event::Reviewed {
            job: JobId(900),
            review: ReviewId(900),
            commit: pushed(&world, a),
            findings: vec![FindingId(900)],
            kind: ReviewKind::Code,
            causes: Vec::new(),
            node: None,
        },
    );
    let b = behind(&world, &["src/widget.rs"]);

    let report = world.run(b);

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(times(&world, b, "merge.overlap_wait"), 0);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// Run `ticket` with the fake git's one head at the ticket's pushed head, as
/// its own worktree would have it.
fn run_at(world: &World, ticket: TicketId) -> Report {
    world.git.set_head(pushed(world, ticket));
    world.run(ticket)
}

/// A fixed set of three tickets that change one file, each past its
/// reviews. The first merges for real; the other two each wait for it, then
/// repair once, so the set repairs N-1 = 2 times, the first never.
#[test]
fn a_fixed_set_of_three_overlapping_tickets_repairs_at_most_twice() {
    let world = World::new();
    let files = ["src/widget.rs"];
    let t1 = ahead(&world, &files);
    let t2 = ahead(&world, &files);
    let t3 = ahead(&world, &files);
    let detail = |t| format!("waits for {t} (src/widget.rs)");

    // PRs 2 and 3 conflict with main; both wait for t1, the first in line.
    conflicting(&world, t2, 2, &files);
    let report = run_at(&world, t2);
    assert_eq!(
        overlap_detail(&report),
        Some(detail(t1).as_str()),
        "{report:?}"
    );
    conflicting(&world, t3, 3, &files);
    let report = run_at(&world, t3);
    assert_eq!(
        overlap_detail(&report),
        Some(detail(t1).as_str()),
        "{report:?}"
    );

    // t1 merges: green, main already in its branch.
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed(&world, t1), CheckState::Passed),
        )
        .unwrap();
    world.git.set_merge_main(MergeMain::UpToDate);
    run_at(&world, t1);
    let merged_t1 = world
        .store
        .events(t1)
        .unwrap()
        .iter()
        .any(|row| row.name == "merge.done");
    assert!(merged_t1, "t1 did not merge");

    // Both behind tickets' waits end and each repairs once.
    for (t, pr) in [(t2, 2), (t3, 3)] {
        conflicting(&world, t, pr, &files);
        let report = run_at(&world, t);
        assert!(overlap_detail(&report).is_none(), "{t}: {report:?}");
        assert_eq!(done_reasons(&world, t), ["merged"], "{t}");
        assert_eq!(times(&world, t, "merge.repair_started"), 1, "{t}");
        assert_eq!(times(&world, t, "merge.overlap_wait"), 1, "{t}");
    }
    assert_eq!(times(&world, t1, "merge.repair_started"), 0);
}

/// A wait that ends because the ticket ahead merged is followed by the
/// repair, even with another stalled ticket ahead: B does not start a new
/// wait for it.
#[test]
fn a_wait_that_ends_on_a_merge_is_followed_by_the_repair_not_another_wait() {
    let world = World::new();
    let t1 = ahead(&world, &["src/widget.rs"]);
    ahead(&world, &["src/widget.rs"]);
    let b = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(b);
    conflicting(&world, b, 3, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());

    append(
        &world,
        t1,
        &Event::Merged {
            pr: PrNumber(1),
            commit: sha("main1"),
        },
    );
    let report = world.run(b);

    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["merged"]);
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// t-987: A's own wait_ci merges main and pushes the merge commit, a commit
/// B's clone never fetched. B's pass reads it for the overlap and waits on
/// A, with no failed read.
#[test]
fn a_pass_over_b_reads_the_merge_of_main_a_pushed() {
    let world = World::new();
    // A reaches the CI wait, GitHub shows it conflicting, and its next pass
    // merges main: its pushed head becomes the merge commit.
    let a = ahead(&world, &["src/widget.rs"]);
    super::models_and_titles::conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.run(a);
    let merged = pushed(&world, a);
    assert_eq!(merged, sha("m1"), "A did not push its merge of main");
    assert_eq!(times(&world, a, "wait_ci.merged_main"), 1);
    world
        .git
        .set_pushed_paths_of(&merged, &["src/widget.rs", "src/main_file.rs"]);

    let b = behind(&world, &["src/widget.rs"]);
    let report = world.run(b);
    assert_eq!(
        overlap_detail(&report),
        Some(format!("waits for {a} (src/widget.rs)").as_str()),
        "{report:?}"
    );
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
}

/// t-991: a ticket in an overlap wait runs no CI-missing timer. GitHub has
/// no run for its conflicting PR and the ticket waits on purpose, so a read
/// of the PR as no checks with an unknown mergeable state, past the window,
/// stays the overlap wait; when the ticket ahead merges on that same read, the
/// ticket merges main and repairs instead of waiting out a new window.
#[test]
fn a_ticket_in_an_overlap_wait_does_not_park_ci_missing() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    let report = world.run(b);
    assert!(overlap_detail(&report).is_some(), "{report:?}");

    // GitHub shows the PR's mergeable state as unknown again, no checks.
    let mut snapshot = FakeCodeHost::snapshot(&pushed(&world, b), CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = Mergeable::Unknown;
    world.code_host.set_pr(PrNumber(2), snapshot).unwrap();

    world.clock.advance(Duration::from_secs(2 * 60 * 60));
    let report = world.run(b);
    assert_eq!(
        overlap_detail(&report),
        Some(format!("waits for {a} (src/widget.rs)").as_str()),
        "{report:?}"
    );
    assert!(done_reasons(&world, b).is_empty());

    // The ticket ahead merges; the read is still unknown with no checks.
    append(
        &world,
        a,
        &Event::Merged {
            pr: PrNumber(1),
            commit: sha("main1"),
        },
    );
    let report = world.run(b);
    assert!(
        !matches!(report.outcome, Outcome::Park(ref park) if park.reason == ParkReason::CiMissing),
        "{report:?}"
    );
    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["merged"]);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// A ticket waiting before its reviews does not gain the stale-failure shortcut.
#[test]
fn a_waiter_before_review_does_not_end_for_stale_failure() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main_after(
        1,
        MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/widget.rs".to_string()],
        },
    );
    append(
        &world,
        a,
        &Event::CiFailed {
            commit: pushed(&world, a),
            checks: vec!["ci".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        },
    );
    assert!(overlap_detail(&world.run(b)).is_some());
    world.clock.advance(Duration::from_secs(60 * 60));
    assert!(overlap_detail(&world.run(b)).is_some());
    assert!(done_reasons(&world, b).is_empty());
    world.clock.advance(Duration::from_secs(180 * 60));
    world.run(b);
    assert_eq!(done_reasons(&world, b), ["timeout"]);
}

/// A stale failure takes precedence over the timeout when both apply.
#[test]
fn failed_reason_precedes_timeout() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    assert!(overlap_detail(&world.run(b)).is_some());
    world.clock.advance(Duration::from_secs(180 * 60));
    append(
        &world,
        a,
        &Event::CiFailed {
            commit: pushed(&world, a),
            checks: vec!["ci".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        },
    );
    world.clock.advance(Duration::from_secs(60 * 60));
    assert!(overlap_detail(&world.run(b)).is_none());
    assert_eq!(done_reasons(&world, b), ["failed"]);
}

/// A stale failure must not hold reviewed work, but a fresh failure must.
#[test]
fn stale_failed_checks_end_a_reviewed_tickets_wait() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let b = behind(&world, &["src/widget.rs"]);
    append(
        &world,
        a,
        &Event::CiFailed {
            commit: pushed(&world, a),
            checks: vec!["ci".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        },
    );
    assert!(overlap_detail(&world.run(b)).is_some());
    world.clock.advance(Duration::from_secs(59 * 60));
    assert!(overlap_detail(&world.run(b)).is_some());
    world.clock.advance(Duration::from_secs(60));
    assert!(overlap_detail(&world.run(b)).is_none());
    assert_eq!(done_reasons(&world, b), ["failed"]);
    assert_eq!(times(&world, b, "merge.repair_started"), 1);
}

/// Before review B still waits on an already-stale ticket ahead.
#[test]
fn an_unreviewed_ticket_waits_on_an_already_stale_candidate() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    append(
        &world,
        a,
        &Event::CiFailed {
            commit: pushed(&world, a),
            checks: vec!["ci".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        },
    );
    world.clock.advance(Duration::from_secs(60 * 60));
    let b = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main_after(
        1,
        MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/widget.rs".to_string()],
        },
    );
    let report = world.run(b);
    assert_eq!(
        overlap_detail(&report),
        Some(format!("waits for {a} (src/widget.rs)").as_str())
    );
    assert_eq!(times(&world, b, "merge.overlap_wait"), 1);
    assert_eq!(times(&world, b, "merge.repair_started"), 0);
    assert_eq!(times(&world, b, "review.done"), 0);
}

/// After review a stale earlier ticket is skipped in favour of the next
/// live overlapping ticket.
#[test]
fn stale_candidates_obey_the_waiters_review_state() {
    let world = World::new();
    let a = ahead(&world, &["src/widget.rs"]);
    let next = ahead(&world, &["src/widget.rs"]);
    append(
        &world,
        a,
        &Event::CiFailed {
            commit: pushed(&world, a),
            checks: vec!["ci".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        },
    );
    world.clock.advance(Duration::from_secs(60 * 60));
    let b = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(b);
    conflicting(&world, b, 3, &["src/widget.rs"]);
    let report = world.run(b);
    assert_eq!(
        overlap_detail(&report),
        Some(format!("waits for {next} (src/widget.rs)").as_str())
    );
}

/// A later push, rerun, or CI pass clears the stale-failure clock.
#[test]
fn activity_after_a_failure_keeps_the_wait_open() {
    for clear in 0..3 {
        let world = World::new();
        let a = ahead(&world, &["src/widget.rs"]);
        let b = behind(&world, &["src/widget.rs"]);
        let head = pushed(&world, a);
        let failed = Event::CiFailed {
            commit: head.clone(),
            checks: vec!["ci".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        };
        append(&world, a, &failed);
        assert!(overlap_detail(&world.run(b)).is_some());
        world.clock.advance(Duration::from_secs(60 * 60));
        let event = match clear {
            0 => Event::Pushed {
                commit: head.clone(),
            },
            1 => Event::RerunRequested {
                commit: head.clone(),
                tests: vec![],
                checks: vec![],
                runs: vec![],
            },
            _ => Event::CiPassed {
                commit: head.clone(),
                checks: Vec::new(),
            },
        };
        append(&world, a, &event);
        assert!(overlap_detail(&world.run(b)).is_some());
        append(&world, a, &failed);
        world.clock.advance(Duration::from_secs(59 * 60));
        assert!(overlap_detail(&world.run(b)).is_some());
        world.clock.advance(Duration::from_secs(60));
        assert!(overlap_detail(&world.run(b)).is_none());
        assert_eq!(done_reasons(&world, b), ["failed"]);
    }
}
