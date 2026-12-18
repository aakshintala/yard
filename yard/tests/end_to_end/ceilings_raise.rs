//! Yard's own raise of the file-size ceilings (t-702; pipeline.md section 5,
//! "A check failed only on file size"): a local check whose named failure is
//! the file-size ratchet alone is answered by `file-size-raise.sh` and a
//! commit of the ceilings file, with no model job, and the check then runs
//! again in full; anything else takes the repair.

use super::*;

const CEILINGS: &str = "yard/scripts/file-size-ceilings.txt";

/// Scripts a failed check naming `tests`.
fn script_check(world: &World, tests: &[&str]) {
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, local_failure(tests, &[]));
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
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"]);
    let builds_before = model_jobs(&world);
    let commits_before = world.git.commit_messages().len();

    assert_eq!(drive_raising(&world, ticket, &[CEILINGS]), done().outcome);

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    let at = record
        .iter()
        .position(|name| name == "check.ceilings_raised")
        .expect("a check.ceilings_raised");
    // The raise is not a passed check: the check runs again in full on the
    // raised head, and only that pass goes on to the push.
    assert_eq!(record[at + 1], "check.done", "{record:?}");
    assert_eq!(record[at + 2], "push.done", "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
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
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"]);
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
    script_check(&world, &["this_tree_passes"]);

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
    let world = World::publish_first();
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

#[test]
fn a_failure_beside_the_ratchet_that_the_failed_list_does_not_name_goes_to_the_repair_after_the_raise()
 {
    // A check that stops at the ratchet's test binary, or fails a command
    // outside any test, names the ratchet alone. The raise runs, and the
    // full check on the raised head finds the rest: it fails and the build
    // is sent back, not pushed as passed.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"]);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::holds_three"], &[]),
    );

    assert_eq!(drive_raising(&world, ticket, &[CEILINGS]), done().outcome);

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "check.ceilings_raised")
        .expect("a check.ceilings_raised");
    assert_eq!(record[at + 1], "check.failed", "{record:?}");
    assert!(!record[..at + 2].contains(&"check.done".to_string()));
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert_eq!(
        builds[1].repair.as_ref().unwrap().tests,
        ["widgets::holds_three"]
    );
}

#[test]
fn a_raise_a_dead_pass_left_uncommitted_is_put_back_before_the_check_runs_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    script_check(&world, &["this_tree_passes"]);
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

/// t-723: a ticket parked `job_failed` at its check, placed at the repair
/// and then unparked, runs the repair once, passes the check once and goes
/// on to the push: the placement is not read again as a reason to run the
/// check.
#[test]
fn a_ticket_placed_at_repair_and_unparked_runs_it_checks_once_and_pushes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    let builds = jobs_of(&world, JobKind::Build).len();

    world.append(
        ticket,
        &Event::TicketPlaced {
            node: "repair".to_string(),
            by: "flywheel".to_string(),
            decision: "D-1-1".to_string(),
        },
    );
    job_retries::unpark(&world, ticket);
    // The rerun check fails on a test; the repair answers it; the check
    // after the repair passes.
    script_check(&world, &["widgets::a"]);
    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    let count = |name: &str| record.iter().filter(|n| *n == name).count();
    assert_eq!(count("check.repaired"), 1, "{record:?}");
    assert_eq!(count("check.done"), 1, "{record:?}");
    assert_eq!(count("push.done"), 1, "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), builds + 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// t-898: a ticket placed at the fix and unparked runs the fix once, checks
/// and pushes: once the fix has ended, the placement is not read again as
/// a reason to run it, so no second fix and no `no_progress` park on
/// identical `fix.done`.
#[test]
fn a_ticket_placed_at_fix_and_unparked_runs_it_once_checks_and_pushes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);

    world.append(
        ticket,
        &Event::TicketPlaced {
            node: "fix".to_string(),
            by: "flywheel".to_string(),
            decision: "D-1-1".to_string(),
        },
    );
    job_retries::unpark(&world, ticket);
    // The review raises a finding, which the fix's verify then judges.
    verify_and_close::one_finding(&world);
    let report = world.run(ticket);
    let record = world.record(ticket);
    assert_eq!(report, done(), "{record:?}");

    let count = |name: &str| record.iter().filter(|n| *n == name).count();
    assert_eq!(count("fix.done"), 1, "{record:?}");
    assert_eq!(count("check.done"), 1, "{record:?}");
    assert_eq!(count("push.done"), 1, "{record:?}");
    assert_eq!(count("verify.done"), 1, "{record:?}");
    assert_eq!(count("parked"), 1, "{record:?}");
}

const CEILING_FAIL: &str = "FAIL yard/src/a.rs: 1601 lines, past its ceiling of 1600 in \
    yard/scripts/file-size-ceilings.txt; raise the ceiling with a reason in this PR";

/// A check log of tests all ok, then `file-size.sh` as the last command.
fn log_ending_on_file_size(fails: &[&str]) -> String {
    format!(
        "test result: ok. 12 passed; 0 failed; 0 ignored\n{}\n\
         file-size.sh: 812 files counted, {} over 800 lines, {} failed\n",
        fails.join("\n"),
        fails.len(),
        fails.len()
    )
}

#[test]
fn a_check_with_no_failed_test_whose_log_ends_on_two_ceiling_fails_is_raised_and_checked_in_full() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let log = log_ending_on_file_size(&[CEILING_FAIL, CEILING_FAIL]);
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&[], &[]),
        &log,
    );
    let builds_before = model_jobs(&world);

    assert_eq!(drive_raising(&world, ticket, &[CEILINGS]), done().outcome);

    let record = world.record(ticket);
    assert!(!record.contains(&"check.failed".to_string()), "{record:?}");
    let at = record
        .iter()
        .position(|name| name == "check.ceilings_raised")
        .expect("a check.ceilings_raised");
    assert_eq!(record[at + 1], "check.done", "{record:?}");
    assert_eq!(raises(&world).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
    assert_eq!(model_jobs(&world), builds_before + 1);
    assert!(
        world
            .git
            .commit_messages()
            .last()
            .unwrap()
            .contains("raise the file-size ceilings")
    );
}

#[test]
fn a_check_with_no_failed_test_whose_log_has_another_failure_takes_the_repair() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let log = format!(
        "{}error: could not compile `yard`\n",
        log_ending_on_file_size(&[CEILING_FAIL])
    );
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&[], &[]),
        &log,
    );

    drive_raising(&world, ticket, &[]);

    let record = world.record(ticket);
    assert!(
        !record.contains(&"check.ceilings_raised".to_string()),
        "{record:?}"
    );
    assert!(raises(&world).is_empty());
}

/// t-1037: a ticket run to its push and its reviews passed, waiting on
/// CI, placed at `node` under a decision recorded on it, and run again.
/// The decision's words.
fn placed_after_push(world: &World, ticket: TicketId, node: &str) -> &'static str {
    placed_after_push_with(world, ticket, node, None)
}

/// As `placed_after_push`, with main moving on before the placement: the
/// merge of main the conductor owes first makes the head.
fn placed_after_push_with(
    world: &World,
    ticket: TicketId,
    node: &str,
    merged: Option<&str>,
) -> &'static str {
    use yard::store::DecisionKind;
    world.github.open_with(CheckState::Pending);
    let waits = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waits);
    let ruling = "Rename `count` to `total` everywhere it is read.";
    world
        .store
        .record_decision(
            ticket,
            DecisionKind::Role,
            ruling,
            None,
            Some("coordinator"),
            None,
        )
        .unwrap();
    world.append(
        ticket,
        &Event::TicketPlaced {
            node: node.to_string(),
            by: "coordinator".to_string(),
            decision: "D-1-1".to_string(),
        },
    );
    if let Some(merged) = merged {
        world.git.merge_main_by_hand(sha(merged));
        world.append(
            ticket,
            &Event::MainMerged {
                commit: sha(merged),
            },
        );
    }
    world.run(ticket);
    ruling
}

/// t-1037: a pushed ticket placed at the fix, with no open finding, runs
/// the fix job once, told the placing decision.
#[test]
fn a_pushed_ticket_placed_at_fix_runs_the_fix_with_the_decision() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let ruling = placed_after_push(&world, ticket, "fix");
    let record = world.record(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1, "{record:?}");
    assert!(fixes[0].brief.contains(ruling), "{}", fixes[0].brief);
    assert!(fixes[0].brief.contains("D-1-1"), "{}", fixes[0].brief);
}

/// t-1037: a pushed ticket placed at the build runs a second build job,
/// told the placing decision.
#[test]
fn a_pushed_ticket_placed_at_build_runs_the_build_with_the_decision() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let ruling = placed_after_push(&world, ticket, "build");
    let record = world.record(ticket);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2, "{record:?}");
    assert!(builds[1].brief.contains(ruling), "{}", builds[1].brief);
}

/// t-1037: a pushed ticket placed at the repair, with no failed check,
/// sends the head's job back once, told the placing decision.
#[test]
fn a_pushed_ticket_placed_at_repair_runs_the_repair_with_the_decision() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let ruling = placed_after_push(&world, ticket, "repair");
    let record = world.record(ticket);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2, "{record:?}");
    assert!(builds[1].brief.contains(ruling), "{}", builds[1].brief);
    assert!(builds[1].repair.is_some(), "{record:?}");
    let count = |name: &str| record.iter().filter(|n| *n == name).count();
    assert_eq!(
        count("check.repaired") + count("check.unchanged"),
        1,
        "{record:?}"
    );
}

/// t-1037: a pushed ticket placed at the repair, with main moved on, merges
/// main first; the head that merge made has no job, and the repair still
/// runs on the placing decision rather than parking.
#[test]
fn a_pushed_ticket_placed_at_repair_after_a_merge_of_main_runs_the_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let ruling = placed_after_push_with(&world, ticket, "repair", Some("m1"));
    let record = world.record(ticket);
    assert!(!record.contains(&"park.parked".to_string()), "{record:?}");
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1, "{record:?}");
    assert!(fixes[0].brief.contains(ruling), "{}", fixes[0].brief);
}
