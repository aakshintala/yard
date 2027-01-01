use super::*;
use yard::StoreConfig;

// Holes H4: a conflict with main is repaired every time.

/// A conductor whose jobs set PR 1 conflicting at its `head` when a review
/// job starts, so the merge step after the reviews reads a conflict.
fn conflicting_after_review(world: &World, ticket: TicketId) -> Report {
    conflicting_after_review_skipping(world, ticket, false)
}

/// `conflicting_after_review` with the repo's `merge_skip_repeat` as `skip`.
fn conflicting_after_review_skipping(world: &World, ticket: TicketId, skip: bool) -> Report {
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let green = FakeCodeHost::snapshot(&head, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green.clone()).unwrap();
    let started = |kind| {
        if kind == JobKind::Review {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.code_host.set_pr(PrNumber(1), conflicting)?;
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().merge_skip_repeat = skip;
    conductor.run(ticket).unwrap()
}

#[test]
fn a_conflict_at_the_merge_step_three_times_gets_three_repairs_and_no_park() {
    let world = World::publish_first();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    for n in 2..=3 {
        conflict_against(&world, n);
        let report = conflicting_after_review(&world, ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    }
    assert_eq!(times(&world, ticket, "merge.repaired"), 3);
    assert_eq!(times(&world, ticket, "parked"), 0);
    // Each later repair started at the merge step, right after a review.
    let record = world.record(ticket);
    let starts: Vec<_> = record
        .iter()
        .enumerate()
        .filter(|(_, name)| *name == "merge.repair_started")
        .map(|(at, _)| record[at - 1].as_str())
        .collect();
    assert_eq!(starts[1..], ["review.done", "review.done"]);
    let fixes = jobs_of(&world, JobKind::Fix);
    let first_repair = fixes.iter().find(|job| job.conflict.is_some()).unwrap();
    assert!(
        first_repair
            .brief
            .contains("The pre-merge head passed yard's check.")
    );
    assert!(first_repair.brief.contains("Reviews are recorded since the last review reset; do not use the unfinished-work exception."));
    let mains: Vec<_> = fixes
        .iter()
        .filter_map(|job| job.conflict.as_ref().map(|c| c.main.clone()))
        .collect();
    assert_eq!(mains, [sha("main1"), sha("main2"), sha("main3")]);
}

#[test]
fn a_repair_that_fails_in_each_way_parks_naming_it_and_the_next_conflict_is_repaired_again() {
    type Setup = fn(&World);
    let ways: [(&str, Setup); 6] = [
        (
            "the repair job failed: cannot connect to hub socket: connection refused",
            |world| {
                world.jobs.use_usage(yard::ports::job_runner::Usage {
                    failure: Some(
                        "helper connection: cannot connect to hub socket: connection refused"
                            .to_string(),
                    ),
                    ..Default::default()
                });
                world
                    .jobs
                    .script(JobKind::Fix, JobState::Failed, JobOutput::None);
            },
        ),
        ("the repair job failed", |world| {
            world
                .jobs
                .script(JobKind::Fix, JobState::Failed, JobOutput::None)
        }),
        ("the repair left uncommitted changes", |world| {
            world.git.set_repair(FakeRepair::NoCommit)
        }),
        ("the repair made no merge commit", |world| {
            world.git.set_repair(FakeRepair::Plain)
        }),
        (
            "the repair left conflict markers in src/widget.rs",
            |world| world.git.set_repair(FakeRepair::Markers),
        ),
        ("the repaired merge fails the local check", |world| {
            // The first failure spends the merge's grant to the build.
            for _ in 0..2 {
                let output = local_failure(&["widgets::holds_three"], &[]);
                world.jobs.script(JobKind::Check, JobState::Failed, output);
            }
        }),
    ];
    for (way, setup) in ways {
        let world = World::new();
        let ticket = conflicting_at_ci_wait(&world);
        conflict_in_widget(&world);
        setup(&world);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("{way}: expected a park");
        };
        assert_eq!(report.reason, ParkReason::MergeConflict, "{way}");
        assert!(
            report.seen.starts_with(&format!(
                "merging main main1 conflicts in src/widget.rs, and {way}"
            )),
            "{way}: {}",
            report.seen
        );

        // After the unpark, the next conflict, against a newer main, is
        // repaired again.
        world.git.set_repair(FakeRepair::Merged);
        unpark(&world, ticket);
        conflict_against(&world, 2);
        let repaired = times(&world, ticket, "merge.repaired");
        for _ in 0..3 {
            if times(&world, ticket, "merge.repaired") == repaired + 1 {
                break;
            }
            // GitHub shows the last head pushed, conflicting.
            let pushed = world.git.pushed().last().unwrap().clone();
            conflict_on(&world, &pushed.0);
            let report = world.run(ticket);
            assert!(
                !matches!(report.outcome, Outcome::Park(_)),
                "{way}: {report:?}"
            );
        }
        let fixes = jobs_of(&world, JobKind::Fix);
        let last = fixes.iter().rev().find_map(|job| job.conflict.clone());
        assert_eq!(last.map(|c| c.main), Some(sha("main2")), "{way}");
        assert_eq!(times(&world, ticket, "parked"), 1, "{way}");
    }
}

/// The payload of the ticket's last `merge.resolved`.
fn last_resolved(world: &World, ticket: TicketId) -> serde_json::Value {
    let events = world.store.events(ticket).unwrap();
    let resolved = events.iter().rev().find(|e| e.name == "merge.resolved");
    resolved.expect("a merge.resolved").payload.clone()
}

/// A ticket whose code and behaviour reviews ran, then a conflict in
/// `src/widget.rs` at the merge step, repaired under `measure` with `remerge`
/// as the resolution's shape, then CI green on the repaired head and the
/// ticket run to done.
fn repaired_to_done(
    world: &World,
    measure: MergeMeasure,
    remerge: (Vec<Remerged>, &[&str], Vec<Undone>),
) -> TicketId {
    let (remerged, binary, undone) = remerge;
    world.git.set_remerge(remerged, binary, undone);
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(world);
    world.run(ticket);
    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green.clone()).unwrap();
    conflict_in_widget(world);
    let started = |kind| {
        if kind == JobKind::Verify {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.code_host.set_pr(PrNumber(1), conflicting)?;
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let repo = conductor.repo_mut();
    repo.merge_full_review_lines = measure.limit;
    repo.merge_uncounted = measure.uncounted;
    repo.merge_always_full = measure.always_full;
    let report = conductor.run(ticket).unwrap();
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(times(world, ticket, "merge.repaired"), 1);
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let green = FakeCodeHost::snapshot(&head, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    ticket
}

fn widget(added: u32, removed: u32) -> Remerged {
    Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: true,
        added,
        removed,
    }
}

/// The reviews that ran: code reviews, behaviour reviews and `merge`
/// reviews.
fn reviews_run(world: &World) -> (usize, usize, usize) {
    let reviews = jobs_of(world, JobKind::Review);
    let merge = reviews.iter().filter(|r| r.merge_review.is_some()).count();
    let behaviour = jobs_of(world, JobKind::Behaviour).len();
    (reviews.len() - merge, behaviour, merge)
}

#[test]
fn a_resolution_that_keeps_both_sides_records_nothing_added_or_dropped_and_gets_the_merge_review() {
    let world = World::publish_first();
    let ticket = repaired_to_done(
        &world,
        MergeMeasure::default(),
        (vec![widget(0, 0)], &[], vec![]),
    );
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["added"], 0);
    assert_eq!(resolved["dropped"], 0);
    assert!(resolved["full"].is_null(), "{resolved}");
    assert_eq!(reviews_run(&world), (1, 1, 1));
}

#[test]
fn a_resolution_past_a_measure_gets_the_code_and_behaviour_reviews_and_no_merge_review() {
    let other = Remerged {
        path: "src/other.rs".to_string(),
        conflicted: false,
        added: 1,
        removed: 0,
    };
    // The measure, the resolution's shape, and the counts it records.
    type Case = (
        &'static str,
        Vec<Remerged>,
        &'static [&'static str],
        u64,
        u64,
    );
    let cases: [Case; 4] = [
        ("added", vec![widget(101, 0)], &[], 101, 0),
        ("dropped", vec![widget(0, 101)], &[], 0, 101),
        ("unconflicted", vec![widget(0, 0), other], &[], 1, 0),
        ("binary", vec![], &["src/widget.rs"], 0, 0),
    ];
    for (full, remerged, binary, added, dropped) in cases {
        let world = World::publish_first();
        let ticket = repaired_to_done(&world, MergeMeasure::default(), (remerged, binary, vec![]));
        let resolved = last_resolved(&world, ticket);
        assert_eq!(resolved["full"], full, "{resolved}");
        assert_eq!(resolved["added"], added, "{full}: {resolved}");
        assert_eq!(resolved["dropped"], dropped, "{full}: {resolved}");
        assert_eq!(reviews_run(&world), (2, 2, 0), "{full}");
    }
}

#[test]
fn the_repo_s_globs_leave_a_file_out_of_the_counts_or_make_any_change_to_it_full() {
    let measure = MergeMeasure {
        limit: 30,
        uncounted: vec![Glob::parse("Cargo.lock").unwrap()],
        always_full: vec![Glob::parse("docs/*.md").unwrap()],
    };
    let lock = Remerged {
        path: "yard/Cargo.lock".to_string(),
        conflicted: true,
        added: 500,
        removed: 500,
    };
    let world = World::publish_first();
    let ticket = repaired_to_done(&world, measure.clone(), (vec![lock], &[], vec![]));
    let resolved = last_resolved(&world, ticket);
    assert_eq!(
        (&resolved["added"], &resolved["dropped"]),
        (&0.into(), &0.into())
    );
    assert!(resolved["full"].is_null(), "{resolved}");

    let doc = Remerged {
        path: "docs/contracts.md".to_string(),
        conflicted: true,
        added: 1,
        removed: 0,
    };
    let world = World::publish_first();
    let ticket = repaired_to_done(&world, measure, (vec![doc], &[], vec![]));
    assert_eq!(last_resolved(&world, ticket)["full"], "always_full");
    assert_eq!(reviews_run(&world), (2, 2, 0));
}

#[test]
fn the_merge_review_lists_what_the_resolution_undid_under_who_made_it() {
    let world = World::publish_first();
    let undone = vec![
        Undone {
            file: "src/widget.rs".to_string(),
            restored: false,
            main: Some("Widgets hold four".to_string()),
            line: "pub const HOLDS: u32 = 4;".to_string(),
        },
        Undone {
            file: "src/widget.rs".to_string(),
            restored: true,
            main: None,
            line: "fn old_helper() {}".to_string(),
        },
    ];
    let ticket = repaired_to_done(
        &world,
        MergeMeasure::default(),
        (vec![widget(1, 1)], &[], undone),
    );
    let reviews = jobs_of(&world, JobKind::Review);
    let section = reviews
        .iter()
        .find_map(|review| review.merge_review.as_deref())
        .expect("a merge review");
    assert!(
        section.contains(
            "dropped, a line added by main's commit \"Widgets hold four\": \
             `pub const HOLDS: u32 = 4;`"
        ),
        "{section}"
    );
    assert!(
        section.contains(&format!(
            "restored, a line deleted by this ticket ({ticket}): `fn old_helper() {{}}`"
        )),
        "{section}"
    );
}

#[test]
fn after_a_clean_repeat_a_large_repair_gets_the_merge_review_only_with_the_setting_on() {
    for skip in [false, true] {
        let world = World::publish_first();
        world.git.set_remerge(vec![widget(0, 101)], &[], vec![]);
        let conflict = MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/widget.rs".to_string()],
        };
        let (ticket, _) = conflicting_at_merge(&world, conflict);
        // The first repeat is full and clean; the next repair is the case.
        conflict_against(&world, 2);
        conflicting_after_review_skipping(&world, ticket, skip);

        assert_eq!(times(&world, ticket, "merge.repaired"), 2);
        let events = world.store.events(ticket).unwrap();
        let resolved: Vec<_> = events
            .iter()
            .filter(|e| e.name == "merge.resolved")
            .map(|e| (e.payload["full"].clone(), e.payload["skipped"].clone()))
            .collect();
        let full = (serde_json::json!("dropped"), serde_json::Value::Null);
        let skipped = (serde_json::Value::Null, serde_json::json!("dropped"));
        let second = if skip { skipped } else { full.clone() };
        assert_eq!(resolved, [full, second], "{skip}");
        let (_, body) = world.code_host.bodies().pop().expect("a PR body");
        assert_eq!(
            body.contains("was skipped after a clean repeat"),
            skip,
            "{body}"
        );
        // The reviews of the second repair run on the next pass.
        green_to_done(&world, ticket);
        let reviews = if skip { (2, 2, 1) } else { (3, 3, 0) };
        assert_eq!(reviews_run(&world), reviews, "{skip}");
    }
}

/// CI green on the ticket's head, and the ticket run to done.
fn green_to_done(world: &World, ticket: TicketId) {
    let head = world.git.current_head(&world.worktree(ticket)).unwrap();
    let green = FakeCodeHost::snapshot(&head, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn the_pr_body_lists_each_repaired_merge_and_the_review_it_had() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_against(&world, 1);
    world.run(ticket);
    let first = world.git.current_head(&world.worktree(ticket)).unwrap();
    conflict_on(&world, &first.0);
    conflict_against(&world, 2);
    world.git.set_remerge(vec![widget(101, 0)], &[], vec![]);
    world.run(ticket);
    let second = world.git.current_head(&world.worktree(ticket)).unwrap();

    let (_, body) = world.code_host.bodies().pop().expect("a PR body");
    let one = format!(
        "- main main1, conflicted in src/widget.rs, repaired as {first}: one review of the \
         resolution reads it on {first}"
    );
    assert!(body.contains(&one), "{body}");
    let two = format!(
        "- main main2, conflicted in src/widget.rs, repaired as {second}: the code and \
         behaviour reviews ran again on {second}"
    );
    assert!(body.contains(&two), "{body}");
}

#[test]
fn the_third_and_sixth_repair_on_a_ticket_each_report_to_the_taker_of_merge_conflicts() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    world
        .git
        .set_diff_stat("4 files changed, 90 insertions(+), 7 deletions(-)");
    let reports = || {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(PostKind::Post),
                open_questions: false,
            })
            .unwrap()
    };
    let mut seen = Vec::new();
    for n in 1..=6 {
        conflict_against(&world, n);
        world.run(ticket);
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        conflict_on(&world, &head.0);
        seen.push(reports().len());
    }
    assert_eq!(seen, [0, 0, 1, 1, 1, 2]);
    let posts = reports();
    for (post, count) in posts.iter().zip([3, 6]) {
        assert_eq!(post.sender, "yardd");
        assert_eq!(post.ticket, Some(ticket));
        assert!(
            post.body
                .contains(&format!("has had {count} conflicts with main repaired")),
            "{}",
            post.body
        );
        assert!(
            post.body.contains("4 files changed, 90 insertions(+)"),
            "{}",
            post.body
        );
        assert!(
            post.body.contains("main main3: src/widget.rs"),
            "{}",
            post.body
        );
    }
}

#[test]
fn a_third_repair_whose_report_cannot_be_made_is_not_recorded_and_reports_once_retried() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let reports = || {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(PostKind::Post),
                open_questions: false,
            })
            .unwrap()
            .len()
    };
    for n in 1..=2 {
        conflict_against(&world, n);
        world.run(ticket);
        let head = world.git.current_head(&world.worktree(ticket)).unwrap();
        conflict_on(&world, &head.0);
    }
    conflict_against(&world, 3);
    world.git.fail_next_diff_stat();
    let _ = world.conductor("lane-a").run(ticket);
    assert_eq!(times(&world, ticket, "merge.repaired"), 2);
    assert_eq!(reports(), 0);
    // The worker is back, the job's commit is in the worktree: the repair is
    // judged again and reports with it.
    world.git.leave_unchanged();
    world.run(ticket);
    assert_eq!(times(&world, ticket, "merge.repaired"), 3);
    assert_eq!(reports(), 1);
}

#[test]
fn a_conflict_against_the_same_main_after_an_unpark_gets_a_new_repair_job() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_repair(FakeRepair::NoCommit);
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);

    unpark(&world, ticket);
    world.git.set_repair(FakeRepair::Merged);
    conflict_in_widget(&world);
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
    assert_eq!(times(&world, ticket, "merge.repaired"), 1);
}

/// parks.md section 2: a job that ends `STATUS: BLOCKED environment:` or
/// `denied:` parks with that reason for switchyard, with what it said in
/// `seen`, and no fix, check or second job starts.
#[test]
fn a_blocked_job_of_each_kind_parks_to_switchyard_and_starts_no_fix() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let cases = [
        (
            Blocked {
                kind: BlockedKind::Environment,
                text: "cargo test killed: signal 9".to_string(),
                command: None,
                cwd: None,
                refused: None,
                reading: Some("available memory 12 MB (read by the worker)".to_string()),
            },
            ParkReason::Environment,
            "environment",
            vec![
                "cargo test killed: signal 9",
                "host reading: available memory 12 MB (read by the worker)",
                "job: ",
                "model: ",
                "head: ",
                "log: ",
            ],
        ),
        (
            Blocked {
                kind: BlockedKind::Denied,
                text: "git push | cwd: /lane | refused by: no pushes".to_string(),
                command: Some("git push".to_string()),
                cwd: Some("/lane".to_string()),
                refused: Some("no pushes".to_string()),
                reading: None,
            },
            ParkReason::Denied,
            "denied",
            vec![
                "command: git push",
                "cwd: /lane",
                "refused: no pushes",
                "model: ",
                "head: ",
                "log: ",
            ],
        ),
    ];
    for (blocked, reason, name, wanted) in cases {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.jobs.script(
            JobKind::Build,
            JobState::Failed,
            JobOutput::Blocked(blocked),
        );
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!((report.step, report.reason), (Step::Build, reason));
        for part in wanted {
            assert!(report.seen.contains(part), "{part} not in {}", report.seen);
        }
        let parked = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .rfind(|row| row.name == "parked")
            .unwrap();
        assert_eq!(parked.payload["reason"], name);
        assert_eq!(parked.payload["for"], "switchyard");
        // The build was the last job: no retry, no check, no fix.
        let kinds = world.job_kinds();
        assert_eq!(kinds.last(), Some(&JobKind::Build), "{kinds:?}");
        assert_eq!(
            kinds.iter().filter(|kind| **kind == JobKind::Build).count(),
            1
        );
        assert!(!kinds.contains(&JobKind::Fix) && !kinds.contains(&JobKind::Check));
    }
}

/// D-304-5: the park alert's Cause of a stop the conductor wrote: the
/// stopping job's stored summary, else the per-reason cause, else the
/// reason's headline. The stops here are the conductor's own `parked` rows;
/// none has a `summary` property.
#[test]
fn a_park_names_the_cause_of_the_stopping_job_then_of_the_reason_then_its_headline() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Environment,
            text: "cargo test killed: signal 9".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    let cause = |ticket| {
        let parks = world.store.parks().unwrap();
        parks
            .into_iter()
            .find(|park| park.ticket == ticket)
            .unwrap()
            .cause
    };
    // The job wrote no summary: the reason's headline.
    assert_eq!(
        cause(ticket),
        "The machine or a tool failed, not the change"
    );
    // A job that ended through `yard job end` with a summary, then a stop: the
    // notice and the row name that summary.
    let said = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(said, "lane-host").unwrap();
    let job = world.store.new_job(run, said, JobKind::Build).unwrap();
    let form = serde_json::json!({
        "blocked": {"kind": "environment", "details": "cargo was killed."},
        "summary": "the box was overloaded"});
    world
        .store
        .end_job_with_form(said, Some(&job.key), &job.key, "blocked", &form.to_string())
        .unwrap();
    world
        .store
        .append_event(
            said,
            "parked",
            &serde_json::json!({"step": "build", "reason": "environment", "seen": "x", "logs": []}),
        )
        .unwrap();
    assert_eq!(cause(said), "the box was overloaded");

    // A park no job wrote names what the stop recorded: the short commit.
    let waiting = no_checks_at_the_pushed_head(&world);
    world.clock.advance(CI_START + Duration::from_secs(90));
    let Outcome::Park(report) = world.run(waiting).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert_eq!(cause(waiting), "no check started on c1");
}

/// parks.md section 3: after every job but a review or verify the worktree
/// is saved to the wip ref and the save is recorded (a reviewer's strays are
/// discarded, never saved: pipeline.md, D-640-1); the branch itself is
/// pushed only at the push step.
#[test]
fn every_job_is_followed_by_a_wip_save_and_the_branch_is_pushed_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let saves: Vec<_> = events.iter().filter(|e| e.name == "wip.saved").collect();
    let kinds = world.job_kinds();
    let authors: Vec<_> = (1..=kinds.len() as i64)
        .zip(&kinds)
        .filter(|(_, kind)| !matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify))
        .map(|(job, _)| Some(job))
        .collect();
    assert!(authors.len() < kinds.len(), "{kinds:?}");
    assert_eq!(saves.len(), authors.len());
    assert_eq!(world.git.wip_saves().len(), authors.len());
    let after: Vec<_> = saves
        .iter()
        .map(|e| e.payload["after_job"].as_i64())
        .collect();
    assert_eq!(after, authors);
    assert!(saves.iter().all(|e| e.payload["commit"].is_string()));
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A build that succeeded is saved after the conductor commits what it left,
/// so the saved commit is the one `build.done` records, not the head before.
#[test]
fn a_successful_builds_save_is_the_commit_build_done_records() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    let build = built.payload["job"].as_i64().unwrap();
    let saved = events
        .iter()
        .find(|e| e.name == "wip.saved" && e.payload["after_job"].as_i64() == Some(build))
        .unwrap();
    assert_eq!(saved.payload["commit"], built.payload["commit"]);
}

/// A save that fails is recorded as `wip.failed` with its error and fails
/// no job: the ticket goes on as it would have.
#[test]
fn a_failed_wip_save_is_recorded_and_the_ticket_goes_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.fail_next_wip_save();

    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let names: Vec<_> = events.iter().map(|e| e.name.as_str()).collect();
    let failed = names.iter().position(|name| *name == "wip.failed").unwrap();
    assert_eq!(names[failed + 1], "questions.done");
    let payload = &events[failed].payload;
    assert_eq!(payload["after_job"], 1);
    assert!(
        payload["error"].as_str().unwrap().contains("workflow"),
        "{payload}"
    );
    assert_eq!(
        names.iter().filter(|name| **name == "wip.failed").count(),
        1
    );
}

/// A world whose record is a file, so a second connection can add a trigger.
pub(super) fn file_world(name: &str) -> (World, rusqlite::Connection) {
    let dir = passes_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let world = World {
        passes: dir,
        store: Store::open(&path, clock.clone()).unwrap(),
        clock,
        code_host: FakeCodeHost::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
        pipelines: Default::default(),
    };
    (world, rusqlite::Connection::open(&path).unwrap())
}

/// contracts.md, Conductor rule 11: a fix job's end and its `fix.done` are one
/// write, the wip save's record included. When `fix.done` cannot be written,
/// the job stays unfinished and the next pass adopts it: no second fix job.
#[test]
fn a_fix_whose_done_write_fails_is_adopted_not_started_again() {
    let (world, other) = file_world("wip-atomic");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON events WHEN NEW.name = 'fix.done'
             BEGIN SELECT RAISE(ABORT, 'stopped'); END;",
        )
        .unwrap();
    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("stopped"), "{error}");
    let fix = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Fix)
        .unwrap();
    assert_eq!(fix.state, None, "the fix's end went in without fix.done");
    let saved_for_fix = |name: &str| {
        let events = world.store.events(ticket).unwrap();
        events
            .iter()
            .filter(|e| e.name == name && e.payload["after_job"].as_i64() == Some(fix.id.0))
            .count()
    };
    assert_eq!(saved_for_fix("wip.saved"), 0);

    other.execute_batch("DROP TRIGGER stop;").unwrap();
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
    assert_eq!(saved_for_fix("wip.saved"), 1);
}

/// A build or fix that succeeded but whose commit fails is still saved: its
/// dirty worktree goes to the wip ref and the record says so, and the job
/// stays unfinished for the next pass to commit.
#[test]
fn a_commit_that_fails_after_a_build_still_saves_the_work() {
    let (world, _other) = file_world("wip-commit");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.fail_next_commit();
    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("pre-commit hook"), "{error}");
    let build = (world.store.jobs(ticket).unwrap().into_iter())
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    let events = world.store.events(ticket).unwrap();
    let saved: Vec<_> = events
        .iter()
        .filter(|e| e.name == "wip.saved" && e.payload["after_job"] == build.id.0)
        .collect();
    assert_eq!(saved.len(), 1, "{events:?}");
    assert_eq!(build.state, None);
}

/// parks.md section 2: a blocked merge repair parks to switchyard, and the
/// plain unpark merges main again and sends a new job, not the failed one.
#[test]
fn a_blocked_merge_repair_gets_a_new_job_after_the_unpark() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    for (kind, reason) in [
        (BlockedKind::Environment, ParkReason::Environment),
        (BlockedKind::Denied, ParkReason::Denied),
    ] {
        let world = World::new();
        let ticket = ci_failed_after_main_moved(&world);
        conflict_against(&world, 1);
        let blocked = Blocked {
            kind,
            text: "stopped by the host".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        };
        world
            .jobs
            .script(JobKind::Fix, JobState::Failed, JobOutput::Blocked(blocked));
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, reason);
        assert!(!world.git.merging());
        assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);

        world.append(
            ticket,
            &Event::Unparked {
                by: "switchyard".to_string(),
                ruling: None,
                findings: Vec::new(),
                not_a_gap: false,
                causes: Default::default(),
                ci_job: None,
                waive_proof: false,
                recheck: false,
                why: None,
                pushed: None,
            },
        );
        conflict_against(&world, 1);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
        assert_eq!(times(&world, ticket, "merge.repaired"), 1);
    }
}

/// A repair blocked on a decision can have committed its merge first.
#[test]
fn a_blocked_merge_repair_with_a_committed_merge_recovers_without_a_conflict_park() {
    let mut world = World::new();
    let path = hermetic::temp_path("merge-repair-blocked-other").join("yard.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    world.store = yard::store::Store::open(&path, world.clock.clone()).unwrap();
    let ticket = ci_failed_after_main_moved(&world);
    conflict_against(&world, 1);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let clock = world.clock.clone();
    world.jobs.on_start(JobKind::Fix, move |key| {
        let form = serde_json::json!({
            "blocked": {"kind": "other", "details": "the repair needs a decision"},
            "summary": "the repair needs a decision"
        });
        yard::store::Store::open(&path, clock)
            .unwrap()
            .end_job_with_form(ticket, Some(key), key, "blocked", &form.to_string())
            .unwrap();
    });
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.reset(&world.worktree(ticket), &sha("c1"))?;
            world.git.resolve_merge_by_hand(sha("resolved"));
            world.git.set_parents("resolved", &["c1", "main1"]);
            world.git.track_changes();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(park) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park")
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
    world.git.set_merge_main(MergeMain::UpToDate);
    let report = world.run(ticket);
    assert!(
        !matches!(report.outcome, Outcome::Park(_)),
        "{report:?}: {:?}",
        world.record(ticket)
    );
    assert_eq!(times(&world, ticket, "wait_ci.merged_main"), 1);
    assert_eq!(times(&world, ticket, "merge.repaired"), 1);
}

/// A blocked merge repair whose work could not be saved to the wip ref is not
/// reset: `reset --hard` would discard it with no copy.
#[test]
fn a_blocked_merge_repair_whose_save_failed_is_not_reset() {
    use yard::ports::job_runner::{Blocked, BlockedKind};
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    conflict_against(&world, 1);
    let blocked = Blocked {
        kind: BlockedKind::Denied,
        text: "git push | cwd: /lane | refused by: no pushes".to_string(),
        command: Some("git push".to_string()),
        cwd: Some("/lane".to_string()),
        refused: Some("no pushes".to_string()),
        reading: None,
    };
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::Blocked(blocked));
    world.git.fail_next_wip_saves(2);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Denied);
    assert!(
        world.git.merging(),
        "the worktree was reset with no saved copy"
    );
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().filter(|e| e.name == "wip.failed").count();
    assert_eq!(failed, 1);

    unpark(&world, ticket);
    conflict_against(&world, 1);
    world.git.set_repair(FakeRepair::Markers);
    let report = world.run(ticket);
    let Outcome::Park(park) = &report.outcome else {
        panic!("a repair with markers must park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::MergeConflict);
    assert!(
        park.seen
            .contains("the repair left conflict markers in src/widget.rs"),
        "{park:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let resumed = events
        .iter()
        .rev()
        .find(|event| event.name == "merge.repair_started")
        .unwrap();
    assert_eq!(resumed.payload["files"], serde_json::json!([]));
    assert_eq!(times(&world, ticket, "merge.repaired"), 0);

    unpark(&world, ticket);
    world.git.set_repair(FakeRepair::Merged);
    conflict_against(&world, 1);
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 3);
    assert_eq!(times(&world, ticket, "merge.repaired"), 1);
}

/// The fake conductor sees the actual open merge left after a failed save.
/// A second merge must start a repair, not park on Git's MERGE_HEAD refusal.
#[test]
fn a_failed_save_unpark_reaches_a_repair_on_the_real_open_merge() {
    use super::merge_follow_ups::{git_in, real_worktree};
    use yard::ports::job_runner::{Blocked, BlockedKind};

    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);
    conflict_against(&world, 1);
    world.jobs.script(
        JobKind::Fix,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Denied,
            text: "workflow save push refused".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    world.git.fail_next_wip_saves(2);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    assert!(world.git.merging());

    let root = hermetic::temp_path("failed-save-open-merge");
    let (git, worktree) = real_worktree(&root, ticket);
    let path = worktree.path.join("app/Cargo.toml");
    std::fs::write(&path, "branch\n").unwrap();
    git.commit(&worktree, "branch change").unwrap();
    assert!(matches!(
        git.merge_main(&worktree),
        Ok(MergeMain::Conflict { .. })
    ));
    std::fs::write(&path, "unsaved resolution\n").unwrap();
    let workflow = worktree.path.join(".github/workflows/check.yml");
    std::fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    std::fs::write(&workflow, "name: unsaved workflow\n").unwrap();
    git_in(
        &worktree.path,
        &["add", "app/Cargo.toml", ".github/workflows/check.yml"],
    );
    world.git.merge_main_in(git, worktree.clone());
    unpark(&world, ticket);
    conflict_against(&world, 1);
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "unsaved resolution\n"
    );
    assert_eq!(
        git_in(&worktree.path, &["show", ":app/Cargo.toml"]),
        "unsaved resolution"
    );
    assert_eq!(
        std::fs::read_to_string(&workflow).unwrap(),
        "name: unsaved workflow\n"
    );
    assert_eq!(
        git_in(&worktree.path, &["show", ":.github/workflows/check.yml"]),
        "name: unsaved workflow"
    );
}

/// The fake job runner, with `pick` running `before` first: it runs after
/// the pass built the job's brief and before the job's start is recorded.
pub(super) struct EditAtPick<'a> {
    pub(super) inner: &'a FakeJobRunner,
    pub(super) before: &'a dyn Fn(JobKind),
    /// Fail the next start of this kind, as a pass that died after recording
    /// the start and before the job's supervisor took it.
    pub(super) die_at_start: &'a Cell<Option<JobKind>>,
}

impl JobRunner for EditAtPick<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        (self.before)(spec.kind);
        self.inner.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if self.die_at_start.get() == Some(spec.kind) {
            self.die_at_start.set(None);
            return Err(PortError::Failed {
                port: "job_runner",
                message: "the pass died".to_string(),
            });
        }
        self.inner.start(key, spec)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.inner.can_resume(job)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.inner.resume(key, from, spec, prompt)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.inner.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }
}

/// Descriptions D3: an edit that lands after the pass built the build's
/// brief and before the build's start is recorded reaches the build. The
/// brief begins with the new text and keeps what followed the old, and the
/// start event names the revision it was built from.
#[test]
fn an_edit_between_the_brief_and_the_start_reaches_the_job() {
    let world = World::new();
    world.jobs.use_model(JobKind::Questions, "q-1", "a");
    world.jobs.use_model(JobKind::Build, "b-1", "a");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let edited = Cell::new(false);
    let before = |kind: JobKind| {
        if kind == JobKind::Build && !edited.replace(true) {
            // The build's job row is reserved: a job of the ticket has not
            // ended, so the edit needs `running`.
            let edit = |running| yard::store::TicketEdit {
                at: Some(1),
                title: Some("The widget holds four items"),
                body: Some("It should hold four items."),
                by: "surveyor",
                running,
            };
            let refused = world.store.edit_ticket(ticket, &edit(false)).unwrap_err();
            assert!(refused.to_string().contains("--running"), "{refused}");
            world.store.edit_ticket(ticket, &edit(true)).unwrap();
        }
    };
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());
    assert!(edited.get());

    let started = world.jobs.started();
    let questions = started
        .iter()
        .find(|s| s.kind == JobKind::Questions)
        .unwrap();
    assert!(
        questions
            .brief
            .starts_with("Add the widget\n\nIt should hold three items.\n\n## Amendments"),
        "{}",
        questions.brief
    );
    assert_eq!(questions.revision, 1);
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build.brief.starts_with(
            "The widget holds four items\n\nIt should hold four items.\n\n## Amendments"
        ),
        "{}",
        build.brief
    );
    assert!(!build.brief.contains("three items"), "{}", build.brief);
    assert_eq!(build.revision, 2);
    // Every job after the build was built from the new text.
    for spec in &started {
        if spec.kind != JobKind::Questions && spec.kind != JobKind::Check {
            assert_eq!(spec.revision, 2, "{:?}", spec.kind);
        }
    }

    let revisions: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| event.payload["revision"].clone())
        .collect();
    assert_eq!(
        revisions[..2],
        [serde_json::json!(1), serde_json::json!(2)],
        "{revisions:?}"
    );
    // The checks have no model to pick: each records its start with the
    // revision its brief was built from, all after the edit.
    let checks: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.started")
        .map(|event| event.payload["revision"].clone())
        .collect();
    assert!(!checks.is_empty());
    assert!(
        checks.iter().all(|r| *r == serde_json::json!(2)),
        "{checks:?}"
    );
    // The PR opened later in the same pass carries the new title and body.
    let opened = world.code_host.opened();
    assert_eq!(opened[0].title, "The widget holds four items");
    assert!(
        opened[0].body.starts_with("It should hold four items."),
        "{}",
        opened[0].body
    );
    // The edit is in the record, with the text it replaced.
    let edit = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "ticket.edited")
        .unwrap();
    assert_eq!(edit.payload["title"], "Add the widget");
    assert_eq!(edit.payload["body"], "It should hold three items.");
    assert_eq!(edit.payload["revision"], 2);
}

/// An edit made at `kind`'s `n`th pick (from 1), with `--running`.
fn edit_at<'a>(
    world: &'a World,
    ticket: TicketId,
    kind: JobKind,
    n: usize,
) -> impl Fn(JobKind) + 'a {
    let seen = Cell::new(0);
    move |picked| {
        if picked == kind {
            seen.set(seen.get() + 1);
            if seen.get() == n {
                let edit = yard::store::TicketEdit {
                    at: Some(1),
                    title: Some("The widget holds four items"),
                    body: Some("It should hold four items."),
                    by: "surveyor",
                    running: true,
                };
                world.store.edit_ticket(ticket, &edit).unwrap();
            }
        }
    }
}

/// An edit that lands after a merge review's brief and section were built and
/// before its start leaves the reviewer one title: the section carries none,
/// and the brief holds the new one.
#[test]
fn an_edit_before_a_merge_review_starts_leaves_the_reviewer_one_title() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    world.run(ticket);
    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green.clone()).unwrap();
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });
    let edit = edit_at(&world, ticket, JobKind::Review, 1);
    let before = |kind: JobKind| {
        if kind == JobKind::Verify {
            let conflicting = PrSnapshot {
                mergeable: Mergeable::Conflicting,
                ..green.clone()
            };
            world.code_host.set_pr(PrNumber(1), conflicting).unwrap();
        }
        edit(kind);
    };
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    let green = FakeCodeHost::snapshot(&sha("c3"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    conductor.run(ticket).unwrap();

    let reviews = jobs_of(&world, JobKind::Review);
    let merge = &reviews[1];
    let section = merge.merge_review.as_deref().unwrap();
    assert_eq!(merge.revision, 2);
    assert!(merge.brief.starts_with("The widget holds four items"));
    assert!(!section.contains("Add the widget"), "{section}");
    assert!(
        !section.contains("The widget holds four items"),
        "{section}"
    );
}

/// A title edit that lands after the PR step read the ticket and before
/// GitHub opened the PR reaches the PR's title, not only its body.
#[test]
fn an_edit_while_the_pr_opens_reaches_its_title() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let edit = || {
        let edit = yard::store::TicketEdit {
            at: Some(1),
            title: Some("The widget holds four items"),
            body: None,
            by: "surveyor",
            running: true,
        };
        world.store.edit_ticket(ticket, &edit).unwrap();
    };
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &edit,
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        code_host: &github,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap();
    assert_eq!(world.code_host.opened()[0].title, "Add the widget");
    // The first write is the PR step's; the second is the merge step's,
    // which writes the PR's title again from the ticket (t-644).
    let edited = (PrNumber(1), "The widget holds four items".to_string());
    assert_eq!(world.code_host.titles(), [edited.clone(), edited]);
}

/// A title edit made while an earlier pass opened the PR, which died before
/// `open_pr.done`: the edit is the ticket's revision when the retry starts, and
/// `open_pr` sets only the body on the PR it finds. The title is set anyway.
#[test]
fn a_retry_of_the_pr_step_sets_the_edited_title_on_the_pr_it_finds() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.code_host.open_pr(&open_pr(&worktree, "c1")).unwrap();
    let edit = yard::store::TicketEdit {
        at: Some(1),
        title: Some("The widget holds four items"),
        body: None,
        by: "surveyor",
        running: true,
    };
    world.store.edit_ticket(ticket, &edit).unwrap();

    assert_eq!(world.run(ticket), done());
    // The first write is the retried PR step's; the second is the merge
    // step's, which writes the PR's title again from the ticket (t-644).
    let edited = (pr, "The widget holds four items".to_string());
    assert_eq!(world.code_host.titles(), [edited.clone(), edited]);
}

/// A check has no model to pick, so its start is `job.started`: the check's
/// brief is built again from an edit that landed before it.
#[test]
fn an_edit_before_a_check_starts_reaches_the_check_and_its_start_names_the_revision() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let before = edit_at(&world, ticket, JobKind::Check, 1);
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());
    let check = world
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Check)
        .unwrap();
    assert_eq!(check.revision, 2);
    assert!(
        check
            .brief
            .starts_with("The widget holds four items\n\nIt should hold four items."),
        "{}",
        check.brief
    );
    let job = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Check)
        .unwrap();
    let started: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.started" && event.payload["job"] == job.id.0)
        .map(|event| event.payload["revision"].clone())
        .collect();
    assert_eq!(started, [serde_json::json!(2)]);
}

/// The start of a build is recorded for revision 1 and the pass dies before
/// the job's supervisor takes it, leaving inputs for revision 1. An edit then
/// lands. The job is discarded and a new one starts on the new text, so no
/// start event names a revision the job's inputs do not hold.
#[test]
fn a_job_whose_inputs_were_written_for_an_older_revision_is_discarded_not_started() {
    let world = World::new();
    world.jobs.use_model(JobKind::Questions, "q-1", "a");
    world.jobs.use_model(JobKind::Build, "b-1", "a");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let die = Cell::new(Some(JobKind::Build));
    let nothing = |_: JobKind| {};
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &nothing,
        die_at_start: &die,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let died = conductor.run(ticket);
    assert!(
        died.is_err() || matches!(died.as_ref().unwrap().outcome, Outcome::Park(_)),
        "{died:?}"
    );
    let first = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Build)
        .unwrap();
    assert!(first.handle.is_none());
    let edit = yard::store::TicketEdit {
        at: Some(1),
        title: Some("The widget holds four items"),
        body: Some("It should hold four items."),
        by: "surveyor",
        running: true,
    };
    world.store.edit_ticket(ticket, &edit).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({ "by": "surveyor" }))
        .ok();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(!matches!(outcome, Outcome::Park(_)), "{outcome:?}");

    let builds: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Build)
        .collect();
    assert!(builds.len() >= 2, "{builds:?}");
    assert_eq!(builds[0].id, first.id);
    assert_eq!(builds[0].state, Some(JobState::Failed));
    assert!(world.jobs.stopped().contains(&first.key));
    let build = world
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert_eq!(build.revision, 2);
    // No job's start is recorded for two revisions.
    let mut seen = std::collections::HashMap::new();
    for event in world.store.events(ticket).unwrap() {
        if event.name == "job.model_picked" {
            let revision = event.payload["revision"].as_i64().unwrap();
            let job = event.payload["job"].as_i64().unwrap();
            assert_eq!(*seen.entry(job).or_insert(revision), revision);
        }
    }
}

/// A retry left unlaunched on old inputs must not carry the old revision's
/// baseline into the replacement build after the ticket is edited.
#[test]
fn discarded_old_revision_retry_does_not_count_earlier_work_as_a_new_build() {
    let world = World::new();
    world.jobs.use_model(JobKind::Questions, "q-1", "a");
    world.jobs.use_model(JobKind::Build, "b-1", "a");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .append_event(ticket, "build.baseline", &serde_json::json!({"head": "c0"}))
        .unwrap();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let failed = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(failed.id, JobState::Failed, &empty_report(&world), None)
        .unwrap();
    // The failed attempt committed its work before its retry was reserved.
    world.git.set_head(sha("earlier-work"));
    let die = Cell::new(Some(JobKind::Build));
    let nothing = |_: JobKind| {};
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &nothing,
        die_at_start: &die,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let died = conductor.run(ticket);
    assert!(died.is_err() || matches!(died.as_ref().unwrap().outcome, Outcome::Park(_)));
    let old = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == JobKind::Build && job.state.is_none())
        .unwrap();
    assert!(old.handle.is_none());
    // The reserved retry never launched and cannot own the edited revision.
    world.git.leave_unchanged();
    world
        .store
        .edit_ticket(
            ticket,
            &yard::store::TicketEdit {
                at: Some(1),
                title: Some("Updated widget"),
                body: None,
                by: "surveyor",
                running: true,
            },
        )
        .unwrap();
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "surveyor"}))
        .ok();

    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(
        matches!(outcome, Outcome::Park(ref park) if park.reason == ParkReason::NothingBuilt),
        "{outcome:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let baselines: Vec<_> = events
        .iter()
        .filter(|event| event.name == "build.baseline")
        .map(|event| event.payload["head"].as_str().unwrap())
        .collect();
    assert_eq!(baselines, ["c0", "earlier-work"]);
    assert!(!events.iter().any(|event| event.name == "build.done"));
    assert!(world.jobs.stopped().contains(&old.key));
}

/// Identities ticket 3: every job starts with a lane token of its own,
/// minted under the pass's claim, and every one dies with the claim at
/// `after_merge.done`.
#[test]
fn each_job_starts_with_its_own_lane_token_and_every_one_dies_at_after_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The gate mints the token, once a start is let through.
    let slots = yard::service::gate::BuildSlots::new(8);
    let starts = yard::service::gate::Starts::default();
    let gate = yard::service::gate::Gated {
        jobs: &world.jobs,
        slots: &slots,
        review_slots: None,
        starts: &starts,
        apply_caps: &|| Ok(()),
        clear: &|| {},
        store: &world.store,
        holder: "lane-a",
        lease: LEASE,
        queue: LEASE / 2,
        retry: LEASE,
        spend_factor: yard::config::Limits::DEFAULT.spend_factor,
        paused: &|| None,
        remote: None,
        host_check: None,
        need: &|_| yard::service::gate::Need::default(),
    };
    let conductor = world.conductor_over("lane-a", &gate);
    assert_eq!(conductor.run(ticket).unwrap(), done());

    let started = world.jobs.started();
    let tokens: Vec<String> = started
        .iter()
        .map(|spec| spec.token.clone().expect("a job with no token").0)
        .collect();
    let distinct: std::collections::HashSet<&String> = tokens.iter().collect();
    assert_eq!(distinct.len(), tokens.len());
    let mut gens = std::collections::HashSet::new();
    for (spec, token) in started.iter().zip(&tokens) {
        // A review or verify gets a reviewer job's token, good only for its
        // own `yard job end` (`docs/design/pipeline.md`, P4).
        let reviewer = matches!(
            spec.kind,
            JobKind::Review | JobKind::Behaviour | JobKind::Verify
        );
        let (prefix, identity) = match reviewer {
            true => ("yard_reviewer_", "reviewer:t-1"),
            false => ("yard_lane_", "lane:t-1"),
        };
        assert!(token.starts_with(prefix), "{token}");
        let row = world
            .store
            .token_by_hash(&yard::service::actor::hash(token))
            .unwrap()
            .expect("the token's row");
        assert_eq!(row.identity, identity);
        assert!(row.scope.get("job").is_some(), "{:?}", row.scope);
        assert_eq!(row.ticket, Some(ticket));
        gens.insert(row.claim_gen.expect("a gen"));
        assert!(!world.store.token_used(row.id, "socket:1").unwrap());
    }
    assert_eq!(gens.len(), 1);
    assert!(started.iter().any(|spec| spec.kind == JobKind::Review));
    assert!(world.store.live_tokens().unwrap().is_empty());
}

/// t-1510: a merge repair a role stopped is not a repair that failed: the
/// unpark starts a new one.
#[test]
fn a_stopped_merge_repair_gets_a_new_job_after_the_unpark() {
    stopped_merge_repair(None, None);
}

/// A stopped repair may already have committed its resolution before the stop.
#[test]
fn a_stopped_merge_repair_with_a_committed_merge_recovers_without_a_conflict_park() {
    for later_merge in [false, true] {
        let world = World::new();
        let ticket = stop_merge_repair(&world);
        world
            .git
            .reset(&world.worktree(ticket), &sha("c1"))
            .unwrap();
        world.git.resolve_merge_by_hand(sha("resolved"));
        world.git.set_parents("resolved", &["c1", "main1"]);
        if later_merge {
            world.git.merge_main_by_hand(sha("later"));
            world.git.set_parents("later", &["resolved", "main1"]);
            world.git.set_merge_base(Some("main1"));
        }
        world.git.set_merge_main(MergeMain::UpToDate);
        world.git.track_changes();
        let report = world.run(ticket);
        assert!(
            !matches!(report.outcome, Outcome::Park(_)),
            "later_merge={later_merge}: {report:?}: {:?}",
            world.record(ticket)
        );
        assert_eq!(
            times(
                &world,
                ticket,
                if later_merge {
                    "worktree.moved"
                } else {
                    "wait_ci.merged_main"
                }
            ),
            1
        );
        assert_eq!(times(&world, ticket, "merge.repaired"), 1);
    }
}

/// t-1510: the same, with the ticket placed at fix after the unpark.
#[test]
fn a_stopped_merge_repair_placed_at_fix_gets_a_new_job() {
    stopped_merge_repair(Some("fix"), None);
}

/// t-1510: the worktree made again after the unpark holds no merge in
/// progress: main is merged again, and the new job gets that merge.
#[test]
fn a_stopped_merge_repair_in_a_rerooted_worktree_merges_main_again() {
    stopped_merge_repair(None, Some("c1"));
    stopped_merge_repair(Some("fix"), Some("c1"));
}

/// t-1510: the merge made again in the new worktree may no longer conflict,
/// or be in the branch already: the repair is over and no new job starts.
#[test]
fn a_rerooted_merge_repair_with_no_conflict_left_ends_without_a_job() {
    for (merge, head) in [
        (MergeMain::Merged(sha("m1")), "m1"),
        (MergeMain::UpToDate, "c1"),
    ] {
        let world = World::new();
        let ticket = stop_merge_repair(&world);
        reroot(&world, ticket, "c1");
        world.git.set_merge_main(merge);
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        let events = world.store.events(ticket).unwrap();
        let merged = events
            .iter()
            .find(|event| event.name == "wait_ci.merged_main_before_rerun")
            .unwrap_or_else(|| panic!("no merge: {:?}", world.record(ticket)));
        assert_eq!(merged.payload["commit"], head);
        assert_eq!(times(&world, ticket, "merge.repair_started"), 1);
        assert_eq!(times(&world, ticket, "merge.repaired"), 0);
    }
}

/// A local check's failure survives every result of repeating the merge in a
/// newly created worktree, so a later repeat does not waste another check.
#[test]
fn a_rerooted_local_check_merge_keeps_its_failures() {
    for merge in [
        MergeMain::Conflict {
            main: sha("main1"),
            paths: vec!["src/widget.rs".into()],
        },
        MergeMain::Merged(sha("main1")),
        MergeMain::UpToDate,
    ] {
        let world = World::new();
        let ticket = stop_merge_repair_for(&world, true);
        reroot(&world, ticket, "c1");
        world.git.set_merge_main(merge.clone());
        let report = world.run(ticket);
        assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
        let events = world.store.events(ticket).unwrap();
        let name = if matches!(merge, MergeMain::Conflict { .. }) {
            "merge.repair_started"
        } else {
            "wait_ci.merged_main_before_rerun"
        };
        let event = events
            .iter()
            .rev()
            .find(|event| event.name == name)
            .unwrap();
        assert_eq!(
            event.payload["check_failed"],
            serde_json::json!(["scan:hermetic"])
        );
        if name == "merge.repair_started" {
            assert_eq!(events.iter().filter(|event| event.name == name).count(), 2);
        }
    }
}

/// The next pass finds the worktree gone and gets one at `commit`.
fn reroot(world: &World, ticket: TicketId, commit: &str) {
    let mut worktree = world.git.worktree(REPO, ticket).unwrap();
    worktree.path = "/elsewhere/worktrees/example/widgets/t-1".into();
    world.git.locate_next(Located::Rerooted {
        worktree,
        commit: sha(commit),
    });
}

/// Stop a merge repair, unpark, place the ticket at `node` if one is given,
/// make its worktree again at `rerooted` if that is given, and run it while
/// the conflict remains.
fn stopped_merge_repair(node: Option<&str>, rerooted: Option<&str>) {
    let world = World::new();
    let ticket = stop_merge_repair(&world);
    if let Some(node) = node {
        world
            .store
            .place_ticket(ticket, node, "flywheel", "D-1-1", |_| Ok(()))
            .unwrap();
    }
    if let Some(commit) = rerooted {
        reroot(&world, ticket, commit);
    }
    conflict_against(&world, 1);
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    // The stopped repair and the new one, then the placement's own fix.
    let jobs = 2 + usize::from(node.is_some());
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), jobs);
    assert_eq!(times(&world, ticket, "merge.repaired"), 1);
    let again = usize::from(rerooted.is_some());
    assert_eq!(times(&world, ticket, "worktree.rerooted"), again);
    assert_eq!(times(&world, ticket, "merge.repair_started"), 1 + again);
}

/// A ticket whose merge repair was stopped by a role and that is unparked.
fn stop_merge_repair(world: &World) -> TicketId {
    stop_merge_repair_for(world, false)
}

fn stop_merge_repair_for(world: &World, local: bool) -> TicketId {
    let ticket = if local {
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["scan:hermetic"], &[]),
            "repo-checks.sh: failed: scan:hermetic\n",
        );
        ticket
    } else {
        ci_failed_after_main_moved(world)
    };
    if !local {
        conflict_against(world, 1);
    }
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let repairing = std::cell::Cell::new(false);
    let started = |kind| {
        if local && kind == JobKind::Check {
            conflict_against(world, 1);
        }
        repairing.set(kind == JobKind::Fix);
        Ok(())
    };
    let wait = || {
        if repairing.replace(false) {
            let by = Some("admin".to_string());
            yard::cli::stop_jobs(
                &world.store,
                ticket,
                &by,
                "testing",
                Default::default(),
                None,
                &|_| Ok(yard::cli::JobStop::Stopped),
            )
            .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Stopped);

    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
    ticket
}
