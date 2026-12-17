//! t-948: a merge of main that conflicts in a file an open ticket ahead
//! changes waits for that ticket instead of repairing at once
//! (conductor-holes.md section 4, "Overlap waits for the ticket ahead").

use super::check_failures::times;
use super::*;
use yard::conductor::ParkReport;
use yard::config::Generated;

/// A ticket driven to the CI wait with PR 1 open, past its reviews, whose
/// branch changes `files` against main: ahead of any ticket whose PR opens
/// after it.
fn ahead(world: &World, files: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.set_changed_paths_of(&worktree.branch, files);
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
    world.github.open_with(CheckState::Pending);
    world.run(ticket);
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let mut snapshot = FakeGitHub::snapshot(&head, CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = Mergeable::Conflicting;
    world.github.set_pr(PrNumber(2), snapshot).unwrap();
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: paths.iter().map(|path| path.to_string()).collect(),
    });
    ticket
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

    // A merges: B's wait ends and B repairs, once.
    append(
        &world,
        a,
        &Event::Merged {
            pr: PrNumber(1),
            commit: sha("main1"),
        },
    );
    let report = world.run(b);
    assert!(overlap_detail(&report).is_none(), "{report:?}");
    assert_eq!(done_reasons(&world, b), ["merged"]);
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
