//! t-838: a merge of main that conflicts in files the repo's `generated`
//! matches takes main's copy of them and writes them again with the entry's
//! command, instead of merging them as text (repos.md section 2).

use super::*;
use yard::config::{Generated, Glob};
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
    world.run_with(ticket, |config| config.generated = screens())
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
    conductor.config.generated = screens();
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
        messages
            .iter()
            .any(|message| message == "regenerate app/screens/*.txt after merging main"),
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
