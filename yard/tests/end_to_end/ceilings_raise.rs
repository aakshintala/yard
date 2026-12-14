//! Yard's own raise of the file-size ceilings (t-702; pipeline.md section 5,
//! "A check failed only on file size"): a local check whose only failure is
//! the file-size ratchet is answered by `file-size-raise.sh` and a commit of
//! the ceilings file, with no model job; anything else takes the repair.

use super::*;

const CEILINGS: &str = "yard/scripts/file-size-ceilings.txt";

/// The log of a `cargo test --no-fail-fast` run whose one failure is the
/// ratchet's: it ran every target and says so last.
const RATCHET_LOG: &str = "test this_tree_passes ... FAILED\n\n\
    error: 1 target failed:\n    `--test file_size_script`\n";

/// Scripts a failed check with `log` as its log.
fn script_check(world: &World, tests: &[&str], log: &str) {
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(tests, &[]),
        log,
    );
}

/// Drives the ticket with the raise job, the second check job, leaving
/// `leaves` uncommitted when it starts, as the script's edit would.
fn drive_raising(world: &World, ticket: TicketId, leaves: &[&str]) -> Outcome {
    let conductor_run = |conductor: &Conductor<'_>| drive_with(world, conductor, ticket);
    with_raise_hook(world, leaves, false, conductor_run)
}

fn with_raise_hook<T>(
    world: &World,
    leaves: &[&str],
    dies: bool,
    then: impl FnOnce(&Conductor<'_>) -> T,
) -> T {
    let checks = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                world.git.set_uncommitted(leaves);
                if dies {
                    world.git.fail_next_commit();
                }
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    then(&conductor)
}

/// The check jobs that ran a command: the raise.
fn raises(world: &World) -> Vec<JobSpec> {
    jobs_of(world, JobKind::Check)
        .into_iter()
        .filter(|spec| spec.command.is_some())
        .collect()
}

fn model_jobs(world: &World) -> usize {
    world
        .jobs
        .started()
        .iter()
        .filter(|spec| matches!(spec.kind, JobKind::Build | JobKind::Fix))
        .count()
}

#[test]
fn a_check_failed_only_on_file_size_is_raised_committed_and_pushed_with_no_model_job() {
    // A file grown 1,600 -> 1,700 past its ceiling: the check's only failed
    // test is the ratchet's.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"], RATCHET_LOG);
    let builds_before = model_jobs(&world);
    let commits_before = world.git.commit_messages().len();

    assert_eq!(drive_raising(&world, ticket, &[CEILINGS]), done().outcome);

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    let at = record
        .iter()
        .position(|name| name == "check.ceilings_raised")
        .expect("a check.ceilings_raised");
    assert_eq!(record[at + 1], "push.done", "{record:?}");
    // No model job: the build that made the head is the only one.
    assert_eq!(model_jobs(&world), builds_before + 1);
    let raise = raises(&world);
    assert_eq!(raise.len(), 1);
    let run = &raise[0].command.as_ref().unwrap().run;
    assert!(
        run.contains("file-size-raise.sh") && run.contains(&ticket.to_string()),
        "{run}"
    );
    // One commit, of the ceilings file alone, and it is the head pushed.
    let messages = world.git.commit_messages();
    let raised_commits = messages[commits_before..]
        .iter()
        .filter(|message| message.contains("raise the file-size ceilings"))
        .count();
    assert_eq!(raised_commits, 1, "{messages:?}");
    assert!(
        messages
            .last()
            .unwrap()
            .contains("raise the file-size ceilings"),
        "{messages:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let raised = events
        .iter()
        .find(|e| e.name == "check.ceilings_raised")
        .unwrap();
    let commit = raised.payload["commit"].as_str().unwrap();
    assert_ne!(raised.payload["from"].as_str().unwrap(), commit);
    assert_eq!(world.git.pushed(), [sha(commit)]);
}

#[test]
fn a_raise_the_script_refuses_goes_to_the_repair() {
    // A file grown 2,900 -> 3,100: the script refuses (over 3,000 lines),
    // exits 1 and changes nothing; the failure goes to the build's repair.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"], RATCHET_LOG);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, local_failure(&[], &[]));

    assert_eq!(drive_raising(&world, ticket, &[]), done().outcome);

    let record = world.record(ticket);
    assert!(
        !record.contains(&"check.ceilings_raised".to_string()),
        "{record:?}"
    );
    assert_eq!(
        from_failure(&record, 4),
        ["check.failed", "check.repaired", "check.done", "push.done"]
    );
    assert_eq!(raises(&world).len(), 1);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert_eq!(
        builds[1].repair.as_ref().unwrap().tests,
        ["this_tree_passes"]
    );
}

#[test]
fn a_raise_that_changes_another_file_is_put_back_and_goes_to_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"], RATCHET_LOG);

    assert_eq!(
        drive_raising(&world, ticket, &[CEILINGS, "yard/src/lib.rs"]),
        done().outcome
    );

    let record = world.record(ticket);
    assert!(
        !record.contains(&"check.ceilings_raised".to_string()),
        "{record:?}"
    );
    assert_eq!(from_failure(&record, 2), ["check.failed", "check.repaired"]);
    assert!(
        !world
            .git
            .commit_messages()
            .iter()
            .any(|message| message.contains("raise the file-size ceilings")),
    );
}

#[test]
fn a_test_failure_beside_the_file_size_failure_goes_to_the_repair_with_both() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let failed = ["widgets::holds_three", "this_tree_passes"];
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&failed, &[]),
    );

    assert_eq!(drive_raising(&world, ticket, &[]), done().outcome);

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 4),
        ["check.failed", "check.repaired", "check.done", "push.done"]
    );
    // No raise ran.
    assert!(raises(&world).is_empty());
    let events = world.store.events(ticket).unwrap();
    let failure = events.iter().find(|e| e.name == "check.failed").unwrap();
    assert_eq!(failure.payload["tests"], serde_json::json!(failed));
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds[1].repair.as_ref().unwrap().tests, failed);
}

/// A check whose log shows cargo stopped at the ratchet's test binary, or
/// something after cargo's footer, does not show the rest passed: it goes to
/// the repair, and no raise runs.
fn goes_to_the_repair_unraised(log: &str) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"], log);

    assert_eq!(drive_raising(&world, ticket, &[CEILINGS]), done().outcome);

    let record = world.record(ticket);
    assert!(
        !record.contains(&"check.ceilings_raised".to_string()),
        "{record:?}"
    );
    assert!(record.contains(&"check.failed".to_string()), "{record:?}");
    assert!(raises(&world).is_empty());
}

#[test]
fn a_check_that_cargo_stopped_at_the_ratchet_goes_to_the_repair() {
    goes_to_the_repair_unraised(
        "test this_tree_passes ... FAILED\n\nerror: test failed, to rerun pass \
         `--test file_size_script`\n",
    );
}

#[test]
fn a_check_with_a_command_after_cargos_footer_goes_to_the_repair() {
    goes_to_the_repair_unraised(&format!("{RATCHET_LOG}lint: 3 warnings\n"));
}

#[test]
fn a_check_with_no_readable_log_goes_to_the_repair() {
    goes_to_the_repair_unraised("");
}

#[test]
fn a_raise_a_dead_pass_left_uncommitted_is_put_back_before_the_check_runs_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"], RATCHET_LOG);
    // The first pass dies in the raise, after the script wrote the ceilings
    // and before the commit: the commit fails.
    let repo = world.store.ticket(ticket).unwrap().repo;
    with_raise_hook(&world, &[CEILINGS], true, |c| {
        for _ in 0..6 {
            if let Err(error) = c.run(ticket) {
                eprintln!("pass: {error}");
                break;
            }
        }
    });
    let record = world.record(ticket);
    assert!(
        record.contains(&"check.file_size_only".to_string())
            && !record.contains(&"check.ceilings_raised".to_string()),
        "{record:?}"
    );
    assert_eq!(
        world.git.state(&repo, ticket).unwrap().unwrap().uncommitted,
        [CEILINGS]
    );

    // The next pass finds the tree as the check judged it, not dirty.
    let seen = Cell::new(None);
    let started = |kind| {
        if kind == JobKind::Check && seen.take().is_none() {
            let left = world.git.state(&repo, ticket).unwrap().unwrap().uncommitted;
            seen.set(Some(left));
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    let _ = conductor.run(ticket);
    assert_eq!(seen.take(), Some(Vec::<String>::new()));
}
