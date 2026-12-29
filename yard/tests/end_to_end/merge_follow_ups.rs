use super::*;
use yard::ports::git::live::LiveGit;

// t-802, D-802-1: a conflict repair whose job commits after its merge commit.

/// The last `merge.resolved` payload of `ticket`.
fn last_resolved(world: &World, ticket: TicketId) -> serde_json::Value {
    let events = world.store.events(ticket).unwrap();
    let resolved = events.iter().rev().find(|e| e.name == "merge.resolved");
    resolved.expect("a merge.resolved").payload.clone()
}

/// Runs the repair of the conflict at the CI wait under `migrations`, with
/// `after` run in the repair job once its merge commit is made. Only the
/// repair job's wait runs it: a later job's commit would move the head again.
fn repair_then(
    world: &World,
    ticket: TicketId,
    migrations: Option<Migrations>,
    after: &dyn Fn(),
) -> Report {
    repair_try(world, ticket, migrations, after).unwrap()
}

/// As [`repair_then`], with the pass's failure left to the caller.
fn repair_try(
    world: &World,
    ticket: TicketId,
    migrations: Option<Migrations>,
    after: &dyn Fn(),
) -> Result<Report, yard::conductor::ConductorError> {
    let worktree = world.worktree(ticket);
    let repairing = Cell::new(false);
    let started = |kind| {
        repairing.set(kind == JobKind::Fix);
        Ok(())
    };
    let wait = || {
        if repairing.replace(false) {
            world.git.changed(&worktree)?;
            after();
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().migrations = migrations;
    conductor.run(ticket)
}

/// One commit of the job's own on top of the head.
fn commit_on_top(world: &World) {
    let follow_up = world.git.commit_from_outside();
    world.git.set_head(follow_up);
}

fn waits_for_ci(report: &Report) -> bool {
    matches!(
        report.outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            ..
        }
    )
}

#[test]
fn a_merge_and_a_format_fix_push_the_fix_and_record_the_merge_commit() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_follow_up(vec![Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: false,
        added: 2,
        removed: 2,
    }]);

    let report = repair_then(&world, ticket, None, &|| commit_on_top(&world));

    assert!(waits_for_ci(&report), "{report:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c3")]);
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["commit"], "c3", "{resolved}");
    assert_eq!(resolved["merge_commit"], "c2", "{resolved}");
    assert_eq!(resolved["added"], 2, "{resolved}");
    assert_eq!(resolved["dropped"], 2, "{resolved}");
    assert!(resolved["full"].is_null(), "{resolved}");
}

#[test]
fn a_follow_up_over_the_line_limit_resets_the_reviews() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let limit = world.conductor("lane-a").settings().merge().limit;
    world.git.set_follow_up(vec![Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: false,
        added: limit + 1,
        removed: 0,
    }]);
    let reviews_before = jobs_of(&world, JobKind::Review).len();

    let report = repair_then(&world, ticket, None, &|| commit_on_top(&world));
    assert!(waits_for_ci(&report), "{report:?}");
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["full"], "added", "{resolved}");
    assert_eq!(resolved["merge_commit"], "c2", "{resolved}");

    let green = FakeCodeHost::snapshot(&sha("c3"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    let reviews = jobs_of(&world, JobKind::Review);
    assert!(reviews.len() > reviews_before, "{reviews:?}");
    assert!(
        reviews.iter().all(|review| review.merge_review.is_none()),
        "{reviews:?}"
    );
}

#[test]
fn a_repair_with_two_merges_of_main_is_checked_and_fully_reviewed() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_merge_base(Some("main2"));
    // Both merges have job-written resolution text. Main's own later
    // changes appear in the aggregate follow-up diff, not as repair text.
    world.git.set_remerge(
        vec![Remerged {
            path: "src/widget.rs".to_string(),
            conflicted: true,
            added: 1,
            removed: 1,
        }],
        &[],
        vec![],
    );
    world.git.set_follow_up(vec![Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: true,
        added: 40,
        removed: 2,
    }]);
    let reviews_before = jobs_of(&world, JobKind::Review).len();

    let report = repair_then(&world, ticket, None, &|| {
        world.git.set_parents("m2", &["c2", "main2"]);
        world.git.set_head(sha("m2"));
    });

    assert!(waits_for_ci(&report), "{report:?}");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m2")]);
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main2");
    assert!(
        events
            .iter()
            .any(|e| e.name == "check.done" && e.payload["commit"] == "m2")
    );
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["full"], "multiple_merges");
    assert_eq!(resolved["added"], 1);
    assert_eq!(resolved["dropped"], 1);

    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&sha("m2"), CheckState::Passed),
        )
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let reviews = jobs_of(&world, JobKind::Review);
    assert!(reviews.len() > reviews_before);
    assert!(
        reviews
            .iter()
            .skip(reviews_before)
            .all(|review| review.head == Some(sha("m2")) && review.merge_review.is_none())
    );
    assert!(
        jobs_of(&world, JobKind::Behaviour)
            .iter()
            .any(|review| review.head == Some(sha("m2")))
    );
}

#[test]
fn a_later_merge_of_another_branch_is_parked() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    let report = repair_then(&world, ticket, None, &|| {
        world.git.add_commit("other", "main1");
        world.git.set_parents("m2", &["c2", "other"]);
        world.git.set_head(sha("m2"));
    });

    let Outcome::Park(park) = &report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(park.reason, ParkReason::MergeConflict, "{park:?}");
    assert!(park.seen.contains("merges of current main"), "{park:?}");
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

#[test]
fn a_parked_multi_merge_repair_placed_at_check_checks_the_saved_head() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    // At judgment main has not yet advanced to main2, so the repair parks.
    let report = repair_then(&world, ticket, None, &|| {
        world.git.set_parents("m2", &["c2", "main2"]);
        world.git.set_head(sha("m2"));
    });
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    unpark(&world, ticket);
    world
        .store
        .place_ticket(ticket, "check", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    world.git.set_merge_base(Some("main2"));
    world.git.track_changes();
    // CI can still be waiting on the old head: recovery must precede the
    // PR read, not depend on a step being dispatched.
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending),
        )
        .unwrap();

    let report = world.run(ticket);
    assert!(waits_for_ci(&report), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.name == "check.done" && event.payload["commit"] == "m2"),
        "{events:#?} jobs={:#?}",
        world.store.jobs(ticket).unwrap()
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m2")]);
}

#[test]
fn a_placed_check_does_not_recover_a_resumed_merge_with_markers() {
    use yard::ports::job_runner::{Blocked, BlockedKind};

    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.jobs.script(
        JobKind::Fix,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Denied,
            text: "save refused".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    world.git.fail_next_wip_saves(2);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    unpark(&world, ticket);
    world.git.set_repair(FakeRepair::Markers);
    // The later main is not known at judgment, so the repair parks with no
    // merge commit and saves the multi-merge head, as the placement path needs.
    let report = repair_then(&world, ticket, None, &|| {
        world.git.set_parents("m2", &["c2", "main2"]);
        world.git.set_head(sha("m2"));
    });
    let Outcome::Park(park) = report.outcome else {
        panic!("{report:?}")
    };
    assert!(
        park.seen.contains("the repair made no merge commit"),
        "{park:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let started = events
        .iter()
        .rev()
        .find(|event| event.name == "merge.repair_started")
        .unwrap();
    assert_eq!(started.payload["files"], serde_json::json!([]));
    unpark(&world, ticket);
    world
        .store
        .place_ticket(ticket, "check", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    world.git.set_merge_base(Some("main2"));
    world.git.track_changes();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending),
        )
        .unwrap();
    world.run(ticket);
    let events = world.store.events(ticket).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| event.name == "check.done" && event.payload["commit"] == "m2"),
        "{events:#?}"
    );
    assert!(!world.git.pushed().contains(&sha("m2")));
}

#[test]
fn a_parked_repair_placed_at_check_does_not_replace_a_newer_head() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let report = repair_then(&world, ticket, None, &|| {
        world.git.set_parents("m2", &["c2", "main2"]);
        world.git.set_head(sha("m2"));
    });
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    unpark(&world, ticket);
    world
        .store
        .place_ticket(ticket, "check", "flywheel", "D-1-1", |_| Ok(()))
        .unwrap();
    world.git.set_merge_base(Some("main2"));
    world.git.track_changes();
    world.git.set_head(sha("new-work"));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending),
        )
        .unwrap();

    let _ = world.run(ticket);
    assert_eq!(
        world.git.current_head(&world.worktree(ticket)).unwrap(),
        sha("new-work")
    );
    assert!(
        !world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .any(|event| event.name == "worktree.moved" && event.payload["commit"] == "m2")
    );
}

#[test]
fn a_renumber_after_a_follow_up_lands_as_a_commit_on_top() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_renumber(vec![Renumber {
        from: "202612111000_widgets.sql".to_string(),
        to: "202612111101_widgets.sql".to_string(),
        files: Vec::new(),
    }]);
    let migrations = Migrations {
        dir: "src/store/migrations".to_string(),
        version: VersionFormat::Minute,
    };

    let report = repair_then(&world, ticket, Some(migrations), &|| commit_on_top(&world));

    assert!(waits_for_ci(&report), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let renumbered = events
        .iter()
        .find(|event| event.name == "migration.renumbered")
        .expect("a migration.renumbered");
    assert_eq!(renumbered.payload["commit"], "c4", "{renumbered:?}");
    // The job's commits stay as they are: the renumber is a commit on c3.
    assert_eq!(
        world
            .git
            .parents(&world.worktree(ticket), &sha("c4"))
            .unwrap(),
        [sha("c3")]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c4")]);
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["merge_commit"], "c2", "{resolved}");
}

/// The widget's file, the way the renumber tests name the migration.
fn renumbering() -> (Vec<Renumber>, Migrations) {
    let renumbers = vec![Renumber {
        from: "202612111000_widgets.sql".to_string(),
        to: "202612111101_widgets.sql".to_string(),
        files: Vec::new(),
    }];
    let migrations = Migrations {
        dir: "src/store/migrations".to_string(),
        version: VersionFormat::Minute,
    };
    (renumbers, migrations)
}

/// A merge git makes clean (a later main removed the conflict) and then the
/// job's own code: the follow-up is measured and recorded all the same.
#[test]
fn a_clean_merge_and_a_big_follow_up_reset_the_reviews() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let limit = world.conductor("lane-a").settings().merge().limit;
    world.git.set_follow_up(vec![Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: false,
        added: limit + 1,
        removed: 0,
    }]);

    let report = repair_then(&world, ticket, None, &|| {
        world.git.forget_conflict(&sha("c2"));
        commit_on_top(&world);
    });

    assert!(waits_for_ci(&report), "{report:?}");
    let resolved = last_resolved(&world, ticket);
    assert_eq!(resolved["full"], "added", "{resolved}");
    assert_eq!(resolved["merge_commit"], "c2", "{resolved}");
    assert_eq!(
        resolved["follow_ups"],
        serde_json::json!(["c3"]),
        "{resolved}"
    );

    let green = FakeCodeHost::snapshot(&sha("c3"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    let reviews = jobs_of(&world, JobKind::Review);
    assert!(
        reviews.iter().all(|review| review.merge_review.is_none()),
        "{reviews:?}"
    );
}

#[test]
fn a_clean_merge_and_a_small_follow_up_get_the_merge_review_of_the_follow_up() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    world.git.set_follow_up(vec![Remerged {
        path: "src/widget.rs".to_string(),
        conflicted: false,
        added: 1,
        removed: 1,
    }]);

    let report = repair_then(&world, ticket, None, &|| {
        world.git.forget_conflict(&sha("c2"));
        commit_on_top(&world);
    });

    assert!(waits_for_ci(&report), "{report:?}");
    let resolved = last_resolved(&world, ticket);
    assert!(resolved["full"].is_null(), "{resolved}");
    assert_eq!(
        resolved["follow_ups"],
        serde_json::json!(["c3"]),
        "{resolved}"
    );
    let green = FakeCodeHost::snapshot(&sha("c3"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    let reviews = jobs_of(&world, JobKind::Review);
    let section = reviews
        .iter()
        .find_map(|review| review.merge_review.as_deref())
        .expect("a merge review");
    assert!(
        section.contains("(the fake follow-up of c2..c3)"),
        "{section}"
    );
}

#[test]
fn the_merge_review_reads_the_follow_up_after_the_resolution_and_the_pr_note_names_it() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    let report = repair_then(&world, ticket, None, &|| commit_on_top(&world));
    assert!(waits_for_ci(&report), "{report:?}");
    let green = FakeCodeHost::snapshot(&sha("c3"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let reviews = jobs_of(&world, JobKind::Review);
    let section = reviews
        .iter()
        .find_map(|review| review.merge_review.as_deref())
        .expect("a merge review");
    let resolution = section.find("## The resolution").expect("the resolution");
    let after = section.find("## After the merge").expect("the follow-up");
    let diff = section
        .find("(the fake follow-up of c2..c3)")
        .expect("its diff");
    assert!(resolution < after && after < diff, "{section}");
    let bodies = world.code_host.bodies();
    let note = &bodies.last().expect("a body").1;
    assert!(note.contains("c2, with the commits after it: c3"), "{note}");
}

#[test]
fn the_pr_note_names_every_follow_up_commit_and_the_renumber() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let (renumbers, migrations) = renumbering();
    world.git.set_renumber(renumbers);

    let report = repair_then(&world, ticket, Some(migrations), &|| {
        commit_on_top(&world);
        commit_on_top(&world);
    });

    assert!(waits_for_ci(&report), "{report:?}");
    let bodies = world.code_host.bodies();
    let note = &bodies.last().expect("a body").1;
    assert!(
        note.contains("c2, with the commits after it: c3, c4, then yard's renumber c5"),
        "{note}"
    );
}

#[test]
fn a_repair_pass_that_fails_after_the_renumber_commit_renumbers_again() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let (renumbers, migrations) = renumbering();
    world.git.set_renumber(renumbers.clone());
    world.code_host.fail_next_set_pr_body();

    let first = repair_try(&world, ticket, Some(migrations.clone()), &|| {
        commit_on_top(&world)
    });

    assert!(first.is_err(), "{first:?}");
    let worktree = world.worktree(ticket);
    // The job's own head again, not yard's renumber commit.
    assert_eq!(world.git.current_head(&worktree).unwrap(), sha("c3"));
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "migration.renumbered")
    );

    world.git.set_renumber(renumbers);
    world.git.leave_unchanged();
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().migrations = Some(migrations);
    let report = conductor.run(ticket).unwrap();

    assert!(waits_for_ci(&report), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let renumbered = events
        .iter()
        .find(|event| event.name == "migration.renumbered")
        .expect("a migration.renumbered");
    // c4 was the discarded renumber of the pass that failed.
    assert_eq!(renumbered.payload["commit"], "c5", "{renumbered:?}");
    let resolved = last_resolved(&world, ticket);
    assert_eq!(
        resolved["follow_ups"],
        serde_json::json!(["c3"]),
        "{resolved}"
    );
}

#[test]
fn a_repair_that_died_after_the_renumber_commit_judges_the_jobs_head_and_renumbers() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);
    let (renumbers, migrations) = renumbering();
    world.git.set_renumber(renumbers.clone());
    world.code_host.fail_next_set_pr_body();

    let first = repair_try(&world, ticket, Some(migrations.clone()), &|| {
        commit_on_top(&world)
    });
    assert!(first.is_err(), "{first:?}");
    // yardd died where the pass failed, before it put the job's head back:
    // yard's renumber commit (c4) is the head and nothing records it.
    world.git.set_head(sha("c4"));

    world.git.set_renumber(renumbers);
    world.git.leave_unchanged();
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().migrations = Some(migrations);
    let report = conductor.run(ticket).unwrap();

    assert!(waits_for_ci(&report), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let renumbered = events
        .iter()
        .find(|event| event.name == "migration.renumbered")
        .expect("a migration.renumbered");
    assert_eq!(renumbered.payload["commit"], "c5", "{renumbered:?}");
    // Yard's commit is not listed as the job's.
    let resolved = last_resolved(&world, ticket);
    assert_eq!(
        resolved["follow_ups"],
        serde_json::json!(["c3"]),
        "{resolved}"
    );
}

// t-762, D-762-1: git refuses a merge of main for the worktree's own files.

/// Runs `git` in `dir` and gives its output; a failure fails the test.
pub(super) fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let output = hermetic::command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A bare remote whose main holds `app/Cargo.toml`, a clone of it where live
/// git makes worktrees, and the ticket's worktree on a branch at main.
pub(super) fn real_worktree(root: &std::path::Path, ticket: TicketId) -> (LiveGit, Worktree) {
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(root).unwrap();
    git_in(
        root,
        &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
    );
    let remote = root.join("remote.git");
    let clone = |dir: &std::path::Path| {
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        git_in(
            root,
            &[
                "clone",
                "--quiet",
                remote.to_str().unwrap(),
                dir.to_str().unwrap(),
            ],
        );
        for (key, value) in [
            ("user.name", "yard test"),
            ("user.email", "yard-test@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git_in(dir, &["config", key, value]);
        }
    };
    let main_sets = |name: &str, text: &str| {
        let dir = root.join(name);
        clone(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("app/Cargo.toml"), text).unwrap();
        git_in(&dir, &["add", "app/Cargo.toml"]);
        git_in(&dir, &["commit", "--quiet", "-m", "main moves"]);
        git_in(&dir, &["push", "--quiet", "origin", "main"]);
    };
    main_sets("seed", "one\n");
    clone(&root.join("clones").join(REPO));
    let git = LiveGit::new(root.join("clones"), root.join("worktrees"));
    let worktree = git.worktree(REPO, ticket).unwrap();
    main_sets("later", "two\n");
    (git, worktree)
}

/// The ticket's case: the worktree holds an uncommitted change to a tracked
/// file main also changed, and live git, not a scripted error, refuses.
#[test]
fn a_merge_of_main_git_refuses_for_local_changes_parks_once_naming_the_files() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let root = hermetic::temp_path("merge-blocked");
    let (git, worktree) = real_worktree(&root, ticket);
    let file = worktree.path.join("app/Cargo.toml");
    std::fs::write(&file, "local edit\n").unwrap();
    world.git.merge_main_in(git, worktree.clone());
    let before = world.record(ticket);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(
        report.seen.starts_with("git refused to merge main: "),
        "{}",
        report.seen
    );
    assert!(
        report.seen.contains("Your local changes"),
        "{}",
        report.seen
    );
    assert!(report.seen.contains("app/Cargo.toml"), "{}", report.seen);

    // One park, and no check or WIP save of the unchanged head after it; the
    // worktree is left as it was.
    let record = world.record(ticket);
    assert_eq!(record[before.len()..], ["parked"], "{record:?}");
    assert!(world.store.parked(ticket).unwrap());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local edit\n");
    let checks = jobs_of(&world, JobKind::Check).len();

    // Someone cleans the worktree: a plain unpark merges main.
    git_in(&worktree.path, &["checkout", "--", "app/Cargo.toml"]);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    unpark(&world, ticket);
    world.run(ticket);
    let record = world.record(ticket);
    assert!(
        record.contains(&"wait_ci.merged_main".to_string()),
        "{record:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), checks + 1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "two\n");
    let _ = std::fs::remove_dir_all(&root);
}

// t-909, D-909-1: GitHub refuses the App's merge of a PR that edits a
// workflow file. One pass parks `merge_workflow` with the hand merge; an
// unpark runs the merge pass again.

/// A published ticket whose merge GitHub refuses for a workflow change,
/// run once: it parks at once, with no retry and no `merge.refused`.
fn parked_on_a_workflow_merge(world: &World) -> TicketId {
    let ticket = world.published(false);
    world.code_host.refuse_workflow_merges(true);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeWorkflow);
    assert_eq!(report.step, Step::Merge);
    assert!(
        report.seen.contains("--match-head-commit c1"),
        "{}",
        report.seen
    );
    assert!(report.seen.contains("yard unpark"), "{}", report.seen);
    let record = world.record(ticket);
    assert_eq!(record.last().map(String::as_str), Some("parked"));
    assert!(!record.iter().any(|name| name == "merge.refused"));
    assert!(!record.iter().any(|name| name == "merge.done"));
    assert!(world.code_host.squashes().is_empty());
    ticket
}

#[test]
fn a_workflow_editing_merge_parks_for_a_hand_merge_after_one_pass() {
    let world = World::new();
    parked_on_a_workflow_merge(&world);
}

#[test]
fn an_unpark_after_a_hand_merge_of_a_workflow_change_closes_the_ticket() {
    let world = World::new();
    let ticket = parked_on_a_workflow_merge(&world);
    let mut merged = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    merged.state = PrState::Merged;
    merged.merge_commit = Some(sha("m1"));
    world.code_host.set_pr(PrNumber(1), merged).unwrap();
    job_retries::unpark(&world, ticket);

    assert_eq!(world.run(ticket), done());

    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn an_unpark_with_the_pr_still_open_parks_merge_workflow_again() {
    let world = World::new();
    let ticket = parked_on_a_workflow_merge(&world);
    job_retries::unpark(&world, ticket);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeWorkflow);
    let parks = world.record(ticket);
    assert_eq!(parks.iter().filter(|name| *name == "parked").count(), 2);
}
