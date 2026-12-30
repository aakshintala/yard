use super::*;

#[test]
fn build_starts_on_main_that_moved_after_claim() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_merge_main_after(1, MergeMain::Merged(sha("blocker-merge")));

    world.run(ticket);
    let baseline = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "build.baseline")
        .expect("build started and recorded its baseline");
    assert_eq!(
        baseline.payload["head"], "blocker-merge",
        "the build must start after merging the newly advanced main"
    );
}

#[test]
fn build_refresh_keeps_a_merge_when_workflow_save_is_refused() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.keep_refused_saves();
    world.git.fail_next_wip_saves(u32::MAX);
    world
        .git
        .set_merge_main_after(1, MergeMain::Merged(sha("blocker-merge")));
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.name == "build.main_refreshed"
                && event.payload["commit"] == "blocker-merge")
    );
    assert!(events.iter().any(|event| event.name == "wip.saved"
        && event.payload["kept"] == true
        && event.payload["commit"] == "blocker-merge"));
}

#[test]
fn build_refresh_resets_an_unsaved_merge_when_keeping_fails() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.fail_next_wip_saves(u32::MAX);
    world
        .git
        .set_merge_main_after(1, MergeMain::Merged(sha("blocker-merge")));
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let events = world.store.events(ticket).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| event.name == "build.main_refreshed")
    );
    assert!(
        !events
            .iter()
            .any(|event| event.name == "wip.saved" && event.payload["kept"] == true)
    );
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    assert_ne!(
        world.git.current_head(&worktree).unwrap(),
        sha("blocker-merge")
    );
}

#[test]
fn a_claimed_ticket_starts_its_build_on_the_merged_blocker() {
    let world = World::new();
    let blocker = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.store.claim(ticket, "lane-a", LEASE).unwrap();
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.merge_main(&worktree).unwrap();
    let claimed = Event::Claimed {
        holder: "lane-a".to_string(),
        worktree: worktree.clone(),
    };
    let (name, payload) = claimed.to_record().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    world.store.block(ticket, blocker).unwrap();
    world.store.close_ticket(blocker).unwrap();
    world
        .git
        .set_merge_main(MergeMain::Merged(sha("blocker-merge")));

    world.run(ticket);
    let events = world.store.events(ticket).unwrap();
    let baseline = events
        .iter()
        .find(|event| event.name == "build.baseline")
        .unwrap();
    let start = sha(baseline.payload["head"].as_str().unwrap());
    assert!(
        world
            .git
            .is_ancestor(&worktree, &sha("blocker-merge"), &start)
            .unwrap()
    );
}

#[test]
fn build_refresh_conflict_is_repaired_before_the_build() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main_after(
        1,
        MergeMain::Conflict {
            main: sha("blocker-merge"),
            paths: vec!["src/widget.rs".to_string()],
        },
    );

    // The first check actually fails a branch test, while main passes it.
    // The repair's merge must survive through the build and check repair.
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::holds_three"], &[]),
    );
    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let repair = events
        .iter()
        .position(|event| event.name == "merge.repaired")
        .unwrap();
    let baseline = events
        .iter()
        .position(|event| event.name == "build.baseline")
        .unwrap();
    assert!(repair < baseline);
    let start = sha(events[baseline].payload["head"].as_str().unwrap());
    let parents = world.git.parents(&world.worktree(ticket), &start).unwrap();
    assert!(parents.contains(&sha("blocker-merge")), "{parents:?}");
    let repair_job = jobs_of(&world, JobKind::Fix);
    assert!(
        repair_job[0]
            .brief
            .contains("The pre-merge head has not passed yard's check.")
    );
    assert!(
        repair_job[0]
            .brief
            .contains("No reviews are recorded since the last review reset.")
    );
    assert!(events.iter().any(|event| event.name == "check.failed"));
    assert!(events.iter().any(|event| event.name == "check.repaired"));
    assert_eq!(
        world
            .job_kinds()
            .iter()
            .filter(|kind| **kind == JobKind::Build)
            .count(),
        2
    );
}

#[test]
fn build_with_current_main_does_not_create_a_refresh_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let events = world.store.events(ticket).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| event.name == "build.main_refreshed")
    );
    let baseline = events
        .iter()
        .find(|event| event.name == "build.baseline")
        .unwrap();
    assert_eq!(baseline.payload["head"], "c0");
}

#[test]
fn a_check_recovered_after_a_restart_writes_no_receipt_for_the_command_now_configured() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let left = with_check_left_running(&world, ticket);
    world.git.track_changes();
    // `check_env` changed while yardd was down.
    world.jobs.use_check_command(Some(&CHECK));
    assert_eq!(world.run(ticket), done());
    let checked = checks_done(&world, ticket);
    assert_eq!(checked[0]["job"], left.id.0);
    let command = check_key_command();
    let key = ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: "test-host".to_string(),
    };
    assert_eq!(world.store.receipt(&key, RECEIPT_DAYS).unwrap(), None);
}

/// What the check's receipt key hashes: its command line and environment,
/// then where the head left main, the fake's base `c0`, and the head `c1`.
pub(super) fn check_key_command() -> Vec<String> {
    let mut command: Vec<String> = CHECK.iter().map(|part| part.to_string()).collect();
    command.push("base=c0".to_string());
    command.push("head=c1".to_string());
    command
}

/// A receipt for the tree the build makes, as a check of `other`, another
/// ticket, on `host` left it, and its key.
pub(super) fn earlier_receipt(world: &World, host: &str) -> (JobId, impl Fn(&str) -> ReceiptKey) {
    let other = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(other, host).unwrap();
    let job = world.store.new_job(run, other, JobKind::Check).unwrap().id;
    let command = check_key_command();
    let key = move |host: &str| ReceiptKey {
        repo: REPO.to_string(),
        tree: "tree-c1".to_string(),
        command_hash: command_hash(&command),
        tools: String::new(),
        host: host.to_string(),
    };
    world.store.write_receipt(&key(host), job).unwrap();
    (job, key)
}

#[test]
fn a_receipt_on_this_host_answers_another_ticket_s_check_of_the_same_tree() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (job, _) = earlier_receipt(&world, "test-host");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 0);
    assert_eq!(checks_done(&world, ticket)[0]["receipt"], job.0);
}

/// The check's tests are chosen from its diff against the base
/// (ci-throughput.md section 4), so the same tree checked against another
/// base is checked again.
#[test]
fn a_receipt_of_the_same_tree_on_another_base_is_not_used() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let _ = earlier_receipt(&world, "test-host");
    world.git.set_merge_base(Some("c9"));
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
}

#[test]
fn a_conductor_with_a_fresh_config_reads_it_and_not_the_one_the_pass_began_with() {
    // settings.md ticket 3: a reload during a pass is seen by what the
    // conductor does next, not only by the runner.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Passed);
    // The config in force now requires a check GitHub has not listed; the
    // one the pass began with requires none, so CI would be green.
    let mut now = world.conductor("lane-a");
    now.repo_mut().required_checks = vec!["ci".to_string(), "late".to_string()];
    let now = now.config.clone();
    let reads = Cell::new(0);
    let fresh = || {
        reads.set(reads.get() + 1);
        now.clone()
    };
    let mut conductor = world.conductor("lane-a");
    conductor.fresh = Some(&fresh);
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(reads.get() > 0);
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending,
        },
        "CI waits on the check the config in force now requires"
    );
}

#[test]
fn a_receipt_older_than_receipt_days_is_not_used() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let _ = earlier_receipt(&world, "test-host");
    world.clock.advance(RECEIPT_DAYS + Duration::from_secs(1));
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
}

#[test]
fn a_receipt_from_another_host_is_not_used() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (job, key) = earlier_receipt(&world, "other-host");
    assert_eq!(drive_receipts(&world, ticket, &|_| {}), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(checks_done(&world, ticket)[0].get("receipt").is_none());
    // The check that ran left this host's own.
    let own = world
        .store
        .receipt(&key("test-host"), RECEIPT_DAYS)
        .unwrap();
    assert!(own.is_some_and(|own| own != job), "{own:?}");
}

/// The specs of the jobs of `kind` started so far, oldest first.
pub(super) fn jobs_of(world: &World, kind: JobKind) -> Vec<JobSpec> {
    let started = world.jobs.started();
    started
        .into_iter()
        .filter(|spec| spec.kind == kind)
        .collect()
}

/// The names in `record` from the first `check.failed` on, `count` of them.
pub(super) fn from_failure(record: &[String], count: usize) -> Vec<String> {
    let at = record.iter().position(|name| name == "check.failed");
    record[at.expect("a check.failed")..][..count].to_vec()
}

#[test]
fn a_check_failed_on_the_branch_alone_or_by_a_compile_error_sends_the_build_back_once() {
    // A test the base passes, and a compile error that names no test.
    for failed in [&["widgets::holds_three"][..], &[][..]] {
        let world = World::publish_first();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let output = local_failure(failed, &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);

        assert_eq!(world.run(ticket), done());

        let record = world.record(ticket);
        assert_eq!(
            from_failure(&record, 4),
            ["check.failed", "check.repaired", "check.done", "push.done"]
        );
        // The branch holds main's head: no merge of main.
        assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
        let builds = jobs_of(&world, JobKind::Build);
        assert_eq!(builds.len(), 2);
        assert_eq!(builds[0].repair, None);
        assert_eq!(builds[1].brief, builds[0].brief);
        let repair = builds[1].repair.as_ref().unwrap();
        assert_eq!(repair.tests, failed);
        // The log of the failed check: the third job, after questions and build.
        assert_eq!(repair.log, "logs/job-3.log");
        // The repair's commit is the one checked and pushed.
        assert_eq!(checked(&world, ticket), ["c2"]);
        assert_eq!(world.git.pushed(), [sha("c2")]);
    }
}

/// Main moves after both the claim and the build's preflight, so later
/// checks and merges still exercise a branch that went stale after building.
pub(super) fn main_moves_after_the_claim(world: &World, merge: MergeMain) {
    world.git.set_merge_main_after(2, merge);
}

/// A branch behind main fails a test main has fixed: main is merged in and
/// the check runs again, once, before the failure is the branch's
/// (D-241-1).
#[test]
fn repro_stale_branch_check_failure_merges_main_first() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    // The failed check is recorded, just before the merge it made needed.
    let failed = record.iter().position(|name| name == "check.failed");
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
    assert_eq!(
        from_ci_merge(&record, 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(checked(&world, ticket), ["m1"]);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert_eq!(world.git.pushed(), [sha("m1")]);
}

/// A failure naming no format or lint, a compile error say, on a stale
/// branch merges main first (a format or lint failure goes straight to the
/// repair, t-1226); a conflict goes to the merge repair, and the check
/// runs once more on the repaired merge.
#[test]
fn a_stale_branch_whose_merge_of_main_conflicts_is_repaired_and_checked_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    main_moves_after_the_claim(&world, conflict);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, local_failure(&[], &[]));

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    // The failed check is recorded, just before the merge it made needed.
    let failed = record.iter().position(|name| name == "check.failed");
    let merged = record
        .iter()
        .position(|name| name == "merge.repair_started");
    assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
    assert_eq!(
        from_repair(&world, ticket)[..4],
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done"
        ]
    );
    assert_eq!(times(&world, ticket, "merge.repair_started"), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 1);
}

/// A check that fails again on the merged tree is the branch's own: the
/// build is sent back once, as for any failed check, and main is not merged
/// a second time.
#[test]
fn a_check_that_fails_after_main_is_merged_in_goes_to_the_check_repair() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 5),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(times(&world, ticket, "wait_ci.merged_main_before_rerun"), 1);
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert_eq!(
        builds[1].repair.as_ref().unwrap().tests,
        ["widgets::holds_three"]
    );
}

/// The merge's grant holds whatever the base shows: a failure on the merged
/// tree that main shows too still sends the build back, once.
#[test]
fn a_clean_merge_of_main_whose_check_fails_a_test_main_fails_too_sends_the_build_back() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_after_the_claim(&world, MergeMain::Merged(sha("m1")));
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 4),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    let tickets = world.store.list_tickets().unwrap();
    assert!(!tickets.iter().any(|t| t.title.starts_with("Host fails")));
}

/// A pass that merged main before the local check and died before recording
/// it leaves the merge in the worktree: it is recorded as a merge of main,
/// not as moved by hand, so its failed check still has the merge's repair.
#[test]
fn a_merge_of_main_the_pass_died_before_recording_keeps_its_repair_at_the_local_check() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    world.git.set_head(sha("A"));
    world.git.merge_main_by_hand(sha("m1"));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(
        !record.contains(&"worktree.moved".to_string()),
        "{record:?}"
    );
    assert_eq!(
        from_ci_merge(&record, 4),
        [
            "wait_ci.merged_main_before_rerun",
            "check.failed",
            "check.repaired",
            "check.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

/// A branch that holds main's head fails a test main fails too: a base
/// failure, as before, with no merge of main.
#[test]
fn a_check_that_fails_on_main_too_on_a_branch_holding_main_is_a_base_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::tmpdir"], &["widgets::tmpdir"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    // The failed check is recorded, just before the merge it made needed.
    let failed = record.iter().position(|name| name == "check.failed");
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    assert_eq!(failed.map(|at| at + 1), merged, "{record:?}");
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    let tickets = world.store.list_tickets().unwrap();
    assert!(tickets.iter().any(|t| t.title.starts_with("Host fails")));
}

#[test]
fn a_check_failed_after_a_fix_round_sends_the_fix_back_with_its_findings() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The build's check passes; the fix's fails on a test the base passes.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&["widgets::fourth_item"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let record = world.record(ticket);
    let fixed = record.iter().position(|name| name == "fix.done").unwrap();
    assert_eq!(
        record[fixed..fixed + 5],
        [
            "fix.done",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert_eq!(fixes[1].brief, fixes[0].brief);
    assert_eq!(fixes[1].findings, fixes[0].findings);
    assert_eq!(fixes[1].findings[0].body, finding);
    let repair = fixes[1].repair.as_ref().unwrap();
    assert_eq!(repair.tests, ["widgets::fourth_item"]);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c3")]);
}

#[test]
fn a_check_that_fails_again_after_its_repair_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.repaired", "parked"]
    );
    let failures = record.iter().filter(|name| *name == "check.failed");
    assert_eq!(failures.count(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// A check that fails after its repair with no test named, as a compile
/// error does, parks too: no named test means no host failure to blame.
#[test]
fn a_check_that_fails_with_no_test_named_after_its_repair_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let first = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, first);
    let second = local_failure(&[], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, second);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
    let tickets = world.store.list_tickets().unwrap();
    assert_eq!(tickets.len(), 1, "no ticket is filed");
}

/// A repair that leaves the worktree as it was says the check passes as it
/// stands: the check runs again on the same head, and when that fails too
/// the ticket parks, with no second repair (parks.md section 3a).
#[test]
fn a_repair_that_changes_nothing_parks_when_the_check_run_again_fails() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    // The repair build, the second, leaves the worktree as it was.
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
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

    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    assert_eq!(
        report.logs.len(),
        2,
        "the new check's log and the repaired one"
    );
    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 3),
        ["check.failed", "check.unchanged", "parked"]
    );
    assert!(!record.contains(&"check.repaired".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// The check that failed on the host passes when it runs again after a
/// repair that changed nothing: the ticket goes on to push, and does not
/// park.
#[test]
fn a_repair_that_changes_nothing_goes_on_when_the_check_run_again_passes() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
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

    conductor.run(ticket).unwrap();

    let record = world.record(ticket);
    assert_eq!(
        from_failure(&record, 4),
        ["check.failed", "check.unchanged", "check.done", "push.done"]
    );
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

/// A check that fails, then a repair build that leaves the worktree as it
/// was, then the park that follows and its unpark.
pub(super) fn unparked_after_a_repair_that_changed_nothing(world: &World) -> TicketId {
    let ticket = parked_after_a_repair_that_changed_nothing(world);
    unpark(world, ticket);
    ticket
}

/// A check that fails, then a repair build that leaves the worktree as it
/// was and a check run again that fails too, then the park that follows.
fn parked_after_a_repair_that_changed_nothing(world: &World) -> TicketId {
    let output = local_failure(&["widgets::holds_three"], &[]);
    parked_after_a_check_failed(world, JobState::Failed, output)
}

/// [`parked_after_a_repair_that_changed_nothing`] for a first check with
/// this result.
fn parked_after_a_check_failed(world: &World, state: JobState, output: JobOutput) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(JobKind::Check, state, output);
    // The check run after the repair fails too.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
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
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    ticket
}

/// `yard unpark --recheck`, by flywheel, with `ruling` when one is given.
fn unpark_recheck(world: &World, ticket: TicketId, ruling: Option<&str>) {
    match ruling {
        None => {
            world
                .store
                .unpark_rechecking(ticket, "flywheel", true, || Ok(()))
                .unwrap();
        }
        Some(ruling) => {
            let ruled = yard::store::Ruled {
                kind: yard::store::DecisionKind::Role,
                ruling,
                doc: None,
                body: None,
                not_a_gap: false,
                proof: None,
            };
            world
                .store
                .unpark_with_ruling_rechecking(ticket, "flywheel", ruled, true, || Ok(()))
                .unwrap();
        }
    }
}

/// t-335: the check failed on the host, not the change. `--recheck` runs it
/// again with no repair; it passes, and the ticket goes on to push with no
/// build job.
#[test]
fn a_recheck_whose_check_passes_goes_on_to_push_with_no_build_job() {
    let world = World::publish_first();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let builds = jobs_of(&world, JobKind::Build).len();
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.done", "push.done"],
        "{record:?}"
    );
    assert_eq!(
        jobs_of(&world, JobKind::Build).len(),
        builds,
        "no build job"
    );
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

/// The check `--recheck` runs fails: the build job goes back to repair it,
/// as after a first failure, and its repair is checked.
#[test]
fn a_recheck_whose_check_fails_sends_the_build_back_to_repair() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 4],
        ["check.failed", "check.repaired", "check.done"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3);
    assert!(
        builds[2].repair.is_some(),
        "the job repairs the failed check"
    );
}

/// `--recheck` with a ruling: the check runs first. A pass goes on and
/// leaves the ruling unused; a failure sends the build to repair with the
/// ruling in its brief.
#[test]
fn a_recheck_with_a_ruling_gives_the_ruling_to_the_repair_only_when_the_check_fails() {
    let ruling = "the host's cache server is restarted";

    let world = World::publish_first();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    unpark_recheck(&world, ticket, Some(ruling));
    world.run(ticket);
    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.done", "push.done"],
        "{record:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(world.store.decisions(ticket).unwrap().len(), 1, "recorded");

    let world = World::publish_first();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, Some(ruling));
    world.run(ticket);
    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3);
    assert!(builds[2].repair.is_some());
    assert!(builds[2].brief.contains(ruling), "{}", builds[2].brief);
}

/// A receipt for the same tree, left by another ticket's check, does not
/// answer the check `--recheck` asks for: it runs, and its failure goes to
/// the repair.
#[test]
fn a_receipt_does_not_answer_the_check_a_recheck_asks_for() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let _ = earlier_receipt(&world, "test-host");
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.failed", "{record:?}");
}

/// A `--recheck` check that fails only tests the base fails too still goes
/// to the repair.
#[test]
fn a_recheck_failing_only_base_tests_goes_to_repair() {
    let world = World::new();
    let ticket = parked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    unpark_recheck(&world, ticket, None);

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.failed", "check.repaired"],
        "{record:?}"
    );
}

#[test]
fn unparking_after_a_repair_that_changed_nothing_checks_the_same_head_again() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().find(|e| e.name == "check.failed").unwrap();
    let head = failed.payload["commit"].as_str().unwrap().to_string();

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1], "check.done", "{record:?}");
    assert!(
        !record.contains(&"check.repaired".to_string()),
        "{record:?}"
    );
    assert_eq!(checked(&world, ticket), [head]);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// A test that passed its rerun in two check jobs on one head is two
/// sightings, though another test fails both times.
#[test]
fn a_test_that_passes_its_rerun_in_two_checks_on_one_head_is_sighted_twice() {
    let world = World::new();
    let flaky = "widgets::other";
    let (state, output) = rerun_check(&["widgets::holds_three"], &[flaky]);
    let ticket = parked_after_a_check_failed(&world, state, output);
    unpark(&world, ticket);
    let (state, output) = rerun_check(&["widgets::holds_three"], &[flaky]);
    world.jobs.script(JobKind::Check, state, output);

    world.run(ticket);

    let seen = sightings(&world, ticket);
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_ne!(seen[0]["job"], seen[1]["job"]);
    assert_eq!(seen[0]["commit"], seen[1]["commit"]);
}

/// `yard unpark --ruling` with `ruling`, by flywheel.
pub(super) fn unpark_ruling(world: &World, ticket: TicketId, ruling: &str) -> String {
    let decision = world
        .store
        .unpark_with_ruling(
            ticket,
            yard::store::DecisionKind::Role,
            "flywheel",
            ruling,
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();
    decision.name()
}

/// The `seq` of the ticket's last `parked`.
pub(super) fn last_park_seq(world: &World, ticket: TicketId) -> i64 {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .rev()
        .find(|e| e.name == "parked")
        .unwrap()
        .seq
}

/// A ruling on the park of a check repair that changed nothing sends the
/// head's job back to repair the check, with the ruling and the park it
/// answers in its brief, not a bare rerun of the check (D-239-1).
#[test]
fn a_ruling_on_a_repair_that_changed_nothing_starts_the_check_repair_with_the_ruling() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The check fails, and fails again when it runs after the repair.
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 1 {
            world.git.leave_unchanged();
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
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    let park = last_park_seq(&world, ticket);
    let name = unpark_ruling(&world, ticket, "merge origin/main into the branch");

    world.run(ticket);

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 3],
        ["check.repaired", "check.done"],
        "{record:?}"
    );
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 3);
    let repair = &builds[2];
    assert!(repair.repair.is_some(), "the job repairs the failed check");
    assert!(
        repair.brief.contains("merge origin/main into the branch"),
        "{}",
        repair.brief
    );
    assert!(
        repair
            .brief
            .contains(&format!("Park {park}: the ticket parked `job_failed`")),
        "{}",
        repair.brief
    );
    assert!(repair.brief.contains(&name), "{}", repair.brief);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// t-276: the check fails on the host, not the change. The repair changes
/// nothing and the check fails again, so the ticket parks; a ruling sends
/// the build back to repair, and that repair changes nothing either. The
/// check runs again before any park, passes, and the ticket goes on to push.
#[test]
fn a_ruled_repair_that_changes_nothing_checks_again_and_goes_on_to_push() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    // Every repair build leaves the worktree as it was.
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) >= 1 {
            world.git.leave_unchanged();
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
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert!(report.seen.contains("changed nothing"), "{}", report.seen);
    unpark_ruling(&world, ticket, "the host is fixed: run the check again");

    conductor.run(ticket).unwrap();

    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(
        record[unparked + 1..unparked + 4],
        ["check.unchanged", "check.done", "push.done"],
        "{record:?}"
    );
    assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 3);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

#[test]
fn a_check_that_fails_again_after_that_unpark_parks_with_no_repair() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    let unparked = record.iter().position(|name| name == "unparked").unwrap();
    assert_eq!(record[unparked + 1..], ["parked"], "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 3);
}

/// The rerun after that unpark fails on tests the base fails too, with base
/// CI green: the ticket parks, as any failed rerun does, and files no host
/// ticket.
#[test]
fn a_rerun_after_that_unpark_that_fails_on_the_base_too_parks_and_files_no_host_ticket() {
    let world = World::new();
    let ticket = unparked_after_a_repair_that_changed_nothing(&world);
    world.code_host.set_base(BaseCi::Green);
    let output = local_failure(&["widgets::holds_three"], &["widgets::holds_three"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let record = world.record(ticket);
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
    assert!(!record.contains(&"host.filed".to_string()), "{record:?}");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
}

#[test]
fn a_failed_check_on_a_head_no_job_made_parks_with_no_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // Someone commits by hand; the check on that commit fails.
    world.git.set_head(sha("B"));
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    // The failure is recorded for a ruling to repair (t-711), and the
    // ticket parks on it with no repair job.
    let record = world.record(ticket);
    assert!(
        record.ends_with(&["check.failed".to_string(), "parked".to_string()]),
        "{record:?}"
    );
    assert_eq!(world.job_kinds(), [JobKind::Check]);
}

#[test]
fn a_pass_that_died_while_the_repair_ran_waits_on_that_job_and_starts_no_second() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
        Event::CheckFailed {
            job: JobId(3),
            commit: sha("A"),
            tests: vec!["widgets::holds_three".to_string()],
            log: "logs/check.log".to_string(),
            running: None,
            named: true,
        },
    ] {
        append(&world, ticket, &event);
    }
    // The repair build started, then the conductor died with it unfinished.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Build,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let handle = world.jobs.start(&left.key, &spec).unwrap();
    world.store.set_job_handle(left.id, &handle.0).unwrap();

    assert_eq!(world.run(ticket), done());

    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "check.repaired").unwrap();
    assert_eq!(repaired.payload["job"], left.id.0);
    assert_eq!(checked(&world, ticket), ["c1"]);
}

/// The path of an empty report file: a build's report is read for the PR body.
/// It is in the world's own dir, which goes when the world drops.
pub(super) fn empty_report(world: &World) -> String {
    std::fs::create_dir_all(&world.passes).unwrap();
    let path = world.passes.join("empty-report.log");
    std::fs::write(&path, "").unwrap();
    path.display().to_string()
}

/// The record of a build whose check failed with `widgets::holds_three`,
/// before any repair job: three jobs in the store, as the record names them.
pub(super) fn failed_check_awaiting_repair(world: &World, ticket: TicketId) -> yard::types::RunId {
    let run = world.store.start_run(ticket, "test-host").unwrap();
    for kind in [JobKind::Questions, JobKind::Build, JobKind::Check] {
        let job = world.store.new_job(run, ticket, kind).unwrap();
        let state = JobState::Succeeded;
        world
            .store
            .finish_job(job.id, state, &empty_report(world), None)
            .unwrap();
    }
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: sha("A"),
            node: None,
        },
        Event::CheckFailed {
            job: JobId(3),
            commit: sha("A"),
            tests: vec!["widgets::holds_three".to_string()],
            log: "logs/check.log".to_string(),
            running: None,
            named: true,
        },
    ] {
        append(world, ticket, &event);
    }
    run
}

#[test]
fn a_commit_made_by_hand_after_check_failed_is_not_sent_to_a_repair_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    failed_check_awaiting_repair(&world, ticket);
    // Someone commits by hand before the repair starts.
    world.git.set_head(sha("B"));

    assert_eq!(world.run(ticket), done());

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let record = world.record(ticket);
    assert!(record.contains(&"worktree.moved".to_string()));
    assert!(!record.contains(&"check.repaired".to_string()));
    assert_eq!(checked(&world, ticket), ["B"]);
}

#[test]
fn a_pass_that_died_after_the_repair_finished_takes_its_commit_and_starts_no_second() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    let run = failed_check_awaiting_repair(&world, ticket);
    // The repair build finished and committed C; the pass died before
    // `check.repaired`.
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let state = JobState::Succeeded;
    world
        .store
        .finish_job(left.id, state, &empty_report(&world), None)
        .unwrap();
    world.git.set_head(sha("C"));
    world.git.leave_unchanged();

    assert_eq!(world.run(ticket), done());

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "check.repaired").unwrap();
    assert_eq!(repaired.payload["job"], left.id.0);
    assert_eq!(repaired.payload["commit"], "C");
    assert_eq!(checked(&world, ticket), ["C"]);
}

/// Run passes until the ticket is done or stops, showing GitHub caught up
/// with each push: every pushed commit's checks are green.
pub(super) fn drive(world: &World, ticket: TicketId) -> Outcome {
    drive_with(world, &world.conductor("lane-a"), ticket)
}

/// [`drive`] with `conductor`'s passes.
pub(super) fn drive_with(world: &World, conductor: &Conductor<'_>, ticket: TicketId) -> Outcome {
    for _ in 0..10 {
        let outcome = conductor.run(ticket).unwrap().outcome;
        let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = &outcome
        else {
            return outcome;
        };
        let green = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), green).unwrap();
    }
    panic!("the ticket did not settle in ten passes");
}

pub(super) fn append(world: &World, ticket: TicketId, event: &Event) {
    let (name, payload) = event.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
}

#[test]
fn a_question_pass_with_questions_parks_and_the_answers_reach_the_build() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let questions = JobOutput::Questions {
        questions: vec!["Does the widget refuse a fifth item or drop it?".to_string()],
        description: Default::default(),
        warning: None,
        estimate: None,
        split: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, questions);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Questions);
    assert!(report.seen.contains("fifth item"));
    assert_eq!(world.job_kinds(), [JobKind::Questions]);
    // Parked again on the next pass, with no second question pass.
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    assert_eq!(world.job_kinds(), [JobKind::Questions]);

    // Surveyor answers with a decision and says so; the lane goes on.
    let answer = "The widget refuses a fifth item with an error";
    world
        .store
        .record_decision(
            ticket,
            yard::store::DecisionKind::Owner,
            answer,
            None,
            None,
            None,
        )
        .unwrap();
    let by = "surveyor".to_string();
    append(&world, ticket, &Event::QuestionsAnswered { by });
    assert_eq!(world.run(ticket), done());

    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build
            .brief
            .contains(&format!("## Amendments\n\n- D-1-1 (owner): {answer}"))
    );
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    assert!(review.brief.contains(answer));
}

#[test]
fn a_behaviour_finding_blocks_and_the_scoped_verify_may_add_one_from_the_fix_diff() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "src/widget.rs:9: a fifth item is dropped silently";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    // The first verify closes the finding and adds one the fix introduced;
    // the second closes that.
    let first = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: vec!["src/widget.rs:12: the fix leaks the handle".to_string()],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, first);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let kinds = world.job_kinds();
    let count = |kind| kinds.iter().filter(|k| **k == kind).count();
    assert_eq!((count(JobKind::Fix), count(JobKind::Verify)), (2, 2));
    let started = world.jobs.started();
    let verifies: Vec<_> = started
        .iter()
        .filter(|s| s.kind == JobKind::Verify)
        .collect();
    assert!(verifies[0].brief.contains("`git diff c1..c2`"));
    assert!(verifies[1].brief.contains("`git diff c2..c3`"));
    assert_eq!(verifies[1].findings.len(), 1);
    assert!(verifies[1].findings[0].body.contains("leaks the handle"));
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c3"), ReviewStatus::Approved)]
    );
}

#[test]
fn an_undecided_user_visible_finding_holds_the_merge_until_surveyor_settles_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "UNDECIDED: does a full widget refuse or drop a fifth item?";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The fix proposed a doc line; it changes what a user sees.
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Surveyor);
    assert!(report.seen.contains('1'));
    assert_eq!(world.code_host.statuses(), Vec::new());
    // Parked again on the next pass: no second fix starts.
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    let fixes = world.job_kinds().into_iter().filter(|k| *k == JobKind::Fix);
    assert_eq!(fixes.count(), 1);

    let settled = Event::FindingsSettled {
        findings: vec![FindingId(1)],
        by: "surveyor".to_string(),
        cause: Some(yard::store::Cause::Disputed),
        ruling: None,
    };
    let (name, payload) = settled.to_row().unwrap();
    world
        .store
        .settle_findings(ticket, &[FindingId(1)], &name, &payload)
        .unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
}

/// Finding A is held for surveyor and B stays open: the next fix is sent B
/// alone, since A waits on surveyor, not on a fix.
#[test]
fn a_finding_held_for_surveyor_is_not_sent_to_the_next_fix() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            (
                "UNDECIDED: does a full widget refuse or drop a fifth item?".to_string(),
                Cause::Implementation,
            ),
            (
                "src/widget.rs:9: the handle leaks".to_string(),
                Cause::Implementation,
            ),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1), FindingId(2)]),
        reading: None,
        open: vec![FindingId(1), FindingId(2)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);

    drive(&world, ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert!(fixes.len() >= 2, "{:?}", world.record(ticket));
    let sent: Vec<FindingId> = fixes[1].findings.iter().map(|f| f.id).collect();
    assert_eq!(sent, [FindingId(2)]);
}

/// t-912: a check that fails again after its repair parks with no failure
/// recorded; a ruling on that park must start a fix/build job with it.
#[test]
fn a_ruling_on_a_check_that_failed_after_its_repair_starts_a_job_with_the_ruling() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        let output = local_failure(&["widgets::holds_three"], &[]);
        world.jobs.script(JobKind::Check, JobState::Failed, output);
    }
    let Outcome::Park(report) = world.conductor("lane-a").run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    eprintln!("{}", report.seen);
    let started = world.jobs.started().len();
    unpark_ruling(&world, ticket, "t912 ruling text");
    world.run(ticket);
    let first = &world.jobs.started()[started];
    assert!(
        matches!(first.kind, JobKind::Build | JobKind::Fix)
            && first.brief.contains("t912 ruling text"),
        "the first job after the unpark was {:?}: {:?}",
        first.kind,
        world.record(ticket)
    );
}
