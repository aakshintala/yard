//! t-838: a merge of main that conflicts in files the repo's `generated`
//! matches takes main's copy of them and writes them again with the entry's
//! command, instead of merging them as text (repos.md section 2).

use super::*;
use crate::hermetic;
use yard::config::{Generated, Glob};
use yard::ports::git::live::LiveGit;
use yard::ports::job_runner::Regenerate;

const SCREENS: &str = "app/screens/*.txt";
const REGENERATE: &str = "cd app && UPDATE_SCREENS=1 cargo test -q";

fn screens() -> Vec<Generated> {
    vec![Generated {
        paths: Glob::parse(SCREENS).unwrap(),
        regenerate: REGENERATE.to_string(),
    }]
}

fn conflict_in(world: &World, paths: &[&str]) {
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: paths.iter().map(|path| path.to_string()).collect(),
    });
}

fn run_generated(world: &World, ticket: TicketId) -> Report {
    world.run_with(ticket, |repo| repo.generated = screens())
}

/// [`run_generated`] with the fake worktree tracking changes, as live git
/// does: the first check job, the regenerate command, writes the drawings.
fn run_regenerating(world: &World, ticket: TicketId) -> Report {
    world.git.track_changes();
    let written = Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Check && !written.replace(true) {
            world.git.touch();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().generated = screens();
    conductor.run(ticket).unwrap()
}

#[test]
fn a_merge_conflicting_only_in_generated_files_regenerates_them_with_no_repair_job() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let drawings = ["app/screens/home.txt", "app/screens/thread.txt"];
    conflict_in(&world, &drawings);

    let report = run_regenerating(&world, ticket);

    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    // Both drawings took main's copy, and no model merged them.
    assert_eq!(world.git.taken(), drawings);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    // The command ran as a check job in the lane's worktree.
    let checks = jobs_of(&world, JobKind::Check);
    let regenerate = checks
        .iter()
        .find(|spec| {
            spec.command
                .as_ref()
                .is_some_and(|run| run.run == REGENERATE)
        })
        .expect("a check job running the regenerate command");
    assert!(regenerate.conflict.is_none());
    let messages = world.git.commit_messages();
    assert!(
        messages.iter().any(|message| message.lines().next()
            == Some("regenerate app/screens/*.txt after merging main")),
        "{messages:?}"
    );
    assert_eq!(
        from_repair(&world, ticket)[..2],
        ["merge.repair_started", "merge.repaired"]
    );
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1");
    assert_eq!(repaired.payload["files"], serde_json::json!(drawings));
    // The head pushed is the regenerate commit on top of the merge.
    assert_eq!(world.git.pushed().last(), Some(&repaired_commit(&events)));
}

/// t-910 (D-910-1): the regenerate commit names each drawing it writes that
/// is not main's copy, as compared with main, so review sees what the
/// branch's code changed; one main's copy matches goes unnamed.
#[test]
fn the_regenerate_commit_names_the_drawings_that_differ_from_main() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["app/screens/home.txt", "app/screens/thread.txt"]);
    world.git.set_differ_from(&["app/screens/home.txt"]);

    run_regenerating(&world, ticket);

    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    let messages = world.git.commit_messages();
    assert!(
        messages.iter().any(|message| message
            == "regenerate app/screens/*.txt after merging main\n\n\
                These differ from main's copy: the branch's code draws them.\n\
                - app/screens/home.txt"),
        "{messages:?}"
    );
}

fn repaired_commit(events: &[yard::store::EventRow]) -> CommitSha {
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    sha(repaired.payload["commit"].as_str().unwrap())
}

#[test]
fn a_failing_regenerate_command_is_a_failed_repair() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["app/screens/home.txt"]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["ui_tests::home"], &[]),
    );

    let Outcome::Park(report) = run_generated(&world, ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert!(
        report
            .seen
            .contains(&format!("the regenerate command `{REGENERATE}` failed")),
        "{}",
        report.seen
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(!world.record(ticket).contains(&"merge.repaired".to_string()));
}

#[test]
fn a_mixed_conflict_hands_the_repair_job_the_generated_paths() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(
        &world,
        &[
            "src/widget.rs",
            "app/screens/home.txt",
            "app/screens/thread.txt",
        ],
    );

    let report = run_generated(&world, ticket);

    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        world.git.taken(),
        ["app/screens/home.txt", "app/screens/thread.txt"]
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert_eq!(
        fixes[0].conflict,
        Some(MergeConflict {
            main: sha("main1"),
            files: vec!["src/widget.rs".to_string()],
            generated: vec![Regenerate {
                glob: SCREENS.to_string(),
                paths: vec![
                    "app/screens/home.txt".to_string(),
                    "app/screens/thread.txt".to_string(),
                ],
                command: REGENERATE.to_string(),
            }],
        })
    );
    // yard runs no command of its own: the job regenerates before it commits.
    assert!(!jobs_of(&world, JobKind::Check).iter().any(|spec| {
        spec.command
            .as_ref()
            .is_some_and(|run| run.run == REGENERATE)
    }));
    assert!(from_repair(&world, ticket).contains(&"merge.repaired".to_string()));
}

#[test]
fn with_the_key_unset_generated_files_merge_as_text() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["src/widget.rs", "app/screens/home.txt"]);

    world.run(ticket);

    assert!(world.git.taken().is_empty());
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert_eq!(
        fixes[0].conflict,
        Some(MergeConflict {
            main: sha("main1"),
            files: vec![
                "src/widget.rs".to_string(),
                "app/screens/home.txt".to_string()
            ],
            generated: Vec::new(),
        })
    );
    let messages = world.git.commit_messages();
    assert!(
        !messages
            .iter()
            .any(|message| message.starts_with("regenerate")),
        "{messages:?}"
    );
}

#[test]
fn the_conflict_is_recorded_before_main_s_copy_is_taken() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["src/widget.rs", "app/screens/home.txt"]);
    world.git.fail_next_take_main();

    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().generated = screens();
    assert!(conductor.run(ticket).is_err());

    // The pass stopped at take_main, yet the row naming the generated path is
    // in the store, so the next pass knows what to regenerate.
    let events = world.store.events(ticket).unwrap();
    let started = events
        .iter()
        .find(|e| e.name == "merge.repair_started")
        .expect("merge.repair_started recorded before the index changed");
    assert!(
        started.payload["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file == "app/screens/home.txt")
    );
}

#[test]
fn two_entries_run_as_one_job_in_order_and_commit_once() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["app/screens/home.txt", "docs/api.md"]);
    world.git.track_changes();
    let started = |kind| {
        if kind == JobKind::Check {
            world.git.touch();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().generated = vec![
        Generated {
            paths: Glob::parse("app/screens/*.txt").unwrap(),
            regenerate: "first".to_string(),
        },
        Generated {
            paths: Glob::parse("docs/*.md").unwrap(),
            regenerate: "second".to_string(),
        },
    ];
    conductor.run(ticket).unwrap();

    let commands: Vec<String> = jobs_of(&world, JobKind::Check)
        .iter()
        .filter_map(|spec| spec.command.as_ref().map(|run| run.run.clone()))
        .filter(|run| run.contains("first") || run.contains("second"))
        .collect();
    assert_eq!(commands, ["first && second"]);
    assert!(
        world.git.commit_messages().iter().any(|m| m.lines().next()
            == Some("regenerate app/screens/*.txt, docs/*.md after merging main")),
        "{:?}",
        world.git.commit_messages()
    );
}

/// The regenerate command really runs, and the file it writes is what the
/// branch keeps: the hook runs the command a check job was given in a real
/// directory, where the stale copy main left is rewritten.
#[test]
fn the_regenerate_command_runs_and_rewrites_the_taken_file() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["app/screens/home.txt"]);
    let dir = hermetic::TempDir::new("merge-generated", "regenerate");
    std::fs::create_dir_all(dir.join("app/screens")).unwrap();
    std::fs::write(dir.join("app/screens/home.txt"), "main's stale copy").unwrap();
    world.git.track_changes();
    let command = "printf 'drawn from the merged code' > app/screens/home.txt";
    let started = |kind| {
        if kind == JobKind::Check {
            let spec = jobs_of(&world, JobKind::Check)
                .into_iter()
                .rev()
                .find(|spec| spec.command.as_ref().is_some_and(|run| run.run == command));
            if let Some(spec) = spec {
                let status = hermetic::command("sh")
                    .args(["-c", &spec.command.unwrap().run])
                    .current_dir(&dir)
                    .status()
                    .unwrap();
                assert!(status.success());
                world.git.touch();
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().generated = vec![Generated {
        paths: Glob::parse(SCREENS).unwrap(),
        regenerate: command.to_string(),
    }];
    conductor.run(ticket).unwrap();

    assert_eq!(
        std::fs::read_to_string(dir.join("app/screens/home.txt")).unwrap(),
        "drawn from the merged code"
    );
    assert!(
        world
            .git
            .commit_messages()
            .iter()
            .any(|m| m.lines().next() == Some("regenerate app/screens/*.txt after merging main"))
    );
}

/// t-910: the steps `regenerate_merge` takes, on live git and a real
/// generator: main and the branch both redraw a screen, the merge conflicts
/// in it alone, main's copy is taken, the generator runs, and what the branch
/// then keeps is what a fresh run draws, the one drawing the branch's code
/// changes named as differing from main's copy.
#[test]
fn a_screen_only_conflict_ends_on_the_drawings_a_fresh_run_makes() {
    use std::path::Path;
    let root = hermetic::temp_path("merge-generated-real");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let run = |dir: &Path, program: &str, args: &[&str]| -> String {
        let output = hermetic::command(program)
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{program} {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    // The generator: `home` shows the source and the style, `thread` the source.
    let generator = "mkdir -p screens\n\
        printf 'home: %s %s\\n' \"$(cat src.txt)\" \"$(cat style.txt)\" > screens/home.txt\n\
        printf 'thread: %s\\n' \"$(cat src.txt)\" > screens/thread.txt\n";
    run(
        &root,
        "git",
        &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
    );
    let remote = root.join("remote.git");
    let clone = |dir: &Path| {
        run(
            &root,
            "git",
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
            run(dir, "git", &["config", key, value]);
        }
    };
    let seed = root.join("seed");
    clone(&seed);
    std::fs::create_dir_all(seed.join("app")).unwrap();
    std::fs::write(seed.join("app/gen.sh"), generator).unwrap();
    std::fs::write(seed.join("app/src.txt"), "base\n").unwrap();
    std::fs::write(seed.join("app/style.txt"), "plain\n").unwrap();
    run(&seed.join("app"), "sh", &["gen.sh"]);
    run(&seed, "git", &["add", "app"]);
    run(&seed, "git", &["commit", "--quiet", "-m", "main"]);
    run(&seed, "git", &["push", "--quiet", "origin", "main"]);
    clone(&root.join("clones").join(REPO));
    let git = LiveGit::new(root.join("clones"), root.join("worktrees"));
    let worktree = git.worktree(REPO, TicketId(910)).unwrap();

    // The branch's code change: a new style, its drawings redrawn.
    std::fs::write(worktree.path.join("app/style.txt"), "bold\n").unwrap();
    run(&worktree.path.join("app"), "sh", &["gen.sh"]);
    git.commit(&worktree, "the branch restyles").unwrap();
    // Main moves: a new source, its drawings redrawn.
    std::fs::write(seed.join("app/src.txt"), "main\n").unwrap();
    run(&seed.join("app"), "sh", &["gen.sh"]);
    run(&seed, "git", &["commit", "--quiet", "-am", "main moves"]);
    run(&seed, "git", &["push", "--quiet", "origin", "main"]);

    let MergeMain::Conflict { main, paths } = git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    assert_eq!(paths, ["app/screens/home.txt"]);
    git.take_main(&worktree, &paths).unwrap();
    git.commit(&worktree, "merge main into the branch").unwrap();
    // Main's copy is stale for the branch's style.
    let home = worktree.path.join("app/screens/home.txt");
    assert_eq!(
        std::fs::read_to_string(&home).unwrap(),
        "home: main plain\n"
    );

    run(&worktree.path.join("app"), "sh", &["gen.sh"]);
    assert!(git.changed(&worktree).unwrap());
    let differ = git.differ_from(&worktree, &main).unwrap();
    assert_eq!(differ, ["app/screens/home.txt"]);
    git.commit(&worktree, "regenerate").unwrap();

    // What the branch keeps is what a fresh run draws.
    assert_eq!(std::fs::read_to_string(&home).unwrap(), "home: main bold\n");
    run(&worktree.path.join("app"), "sh", &["gen.sh"]);
    assert!(!git.changed(&worktree).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

/// t-912: a ruling on the park of a failed regenerate command reaches a fix
/// job, with the ruling, the generated paths and the park naming the
/// command's failure, not the regenerate command run again.
#[test]
fn a_ruling_on_a_failed_regenerate_starts_a_fix_job_with_the_ruling() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in(&world, &["app/screens/home.txt"]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["ui_tests::home"], &[]),
    );
    let Outcome::Park(report) = run_generated(&world, ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::MergeConflict);
    let regenerated = |world: &World| {
        jobs_of(world, JobKind::Check)
            .iter()
            .filter(|spec| {
                spec.command
                    .as_ref()
                    .is_some_and(|run| run.run == REGENERATE)
            })
            .count()
    };
    assert_eq!(regenerated(&world), 1);
    unpark_ruling(&world, ticket, "t912 regenerate ruling");

    run_generated(&world, ticket);

    assert_eq!(regenerated(&world), 1, "the command did not run again");
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1, "{:?}", world.record(ticket));
    let fix = &fixes[0];
    assert!(
        fix.brief.contains("t912 regenerate ruling"),
        "{}",
        fix.brief
    );
    assert!(
        fix.brief
            .contains(&format!("the regenerate command `{REGENERATE}` failed")),
        "{}",
        fix.brief
    );
    let conflict = fix.conflict.as_ref().expect("the fix repairs the merge");
    assert!(conflict.files.is_empty());
    assert_eq!(conflict.generated[0].command, REGENERATE);
}
