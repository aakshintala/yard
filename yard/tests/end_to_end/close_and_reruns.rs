use crate::StoreConfig;
use super::*;
use std::cell::RefCell;

#[test]
fn adopting_running_build_does_not_read_main_for_a_discarded_brief() {
    let world = World::new();
    let ticket = on_a_branch(&world);
    leave_a_build_running(&world, ticket);
    past_questions(&world, ticket);
    world.code_host.set_main_red("red", &["tests"]);
    assert_adopting_reads_nothing_for_a_brief(&world, ticket, "build");
}

/// The same for a fix job and for the repair of a failed local check: only a job about to start has its brief's texts read.
#[test]
fn adopting_a_running_fix_or_check_repair_does_not_read_main_for_a_brief() {
    for repair in [false, true] {
        let world = World::new();
        let ticket = on_a_branch(&world);
        if repair {
            let output = check_failures::local_failure(&["widgets::a"], &[]);
            world.jobs.script(JobKind::Check, JobState::Failed, output);
        } else {
            let review = JobOutput::Review {
                blocks_main: Vec::new(),
                findings: vec![("a defect".to_string(), Cause::Implementation)],
                notes: Vec::new(),
            };
            world
                .jobs
                .script(JobKind::Review, JobState::Succeeded, review);
        }
        let fixing = Cell::new(false);
        let started = |kind| {
            let repairs = world.jobs.started().pop().unwrap().repair.is_some();
            fixing.set(if repair {
                repairs
            } else {
                kind == JobKind::Fix
            });
            Ok(())
        };
        let wait = || match fixing.get() {
            true => Err(died()),
            false => Ok(()),
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &started,
            wait: &wait,
        };
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        assert!(fixing.get(), "{:?}", world.record(ticket));

        world.code_host.set_main_red("red", &["tests"]);
        let what = if repair { "repair" } else { "fix" };
        assert_adopting_reads_nothing_for_a_brief(&world, ticket, what);
    }
}

#[test]
fn an_adopted_repair_blocked_on_main_is_not_parked_after_main_turns_green() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.set_main_red("red", &["ci"]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        check_failures::local_failure(&["widgets::a"], &[]),
    );
    world
        .jobs
        .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::MainRed {
            what: "widgets::a fails on main".to_string(),
        },
    );
    let repairing = Cell::new(false);
    let started = |_| {
        repairing.set(world.jobs.started().last().unwrap().repair.is_some());
        Ok(())
    };
    let wait = || if repairing.get() { Err(died()) } else { Ok(()) };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    assert!(repairing.get());
    world.code_host.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let outcome = world.run(ticket).outcome;
    assert!(
        !matches!(outcome, Outcome::Park(ref park) if park.reason == ParkReason::JobFailed),
        "{outcome:?}"
    );
    assert!(world.record(ticket).contains(&"check.main_red".to_string()));
}

#[test]
fn a_fresh_repair_not_told_main_is_red_still_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.set_base(BaseCi::Green);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        check_failures::local_failure(&["widgets::a"], &[]),
    );
    world
        .jobs
        .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::MainRed {
            what: "widgets::a fails on main".to_string(),
        },
    );
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(outcome, Outcome::Park(ref park) if park.reason == ParkReason::JobFailed),
        "{outcome:?}"
    );
    assert!(!world.record(ticket).contains(&"check.main_red".to_string()));
}

/// Record the questions job as done, so that the next job of `ticket` writes to its branch.
fn past_questions(world: &World, ticket: TicketId) {
    world.append(
        ticket,
        &Event::QuestionsAsked {
            job: JobId(999),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
    );
}

/// A ticket whose work is on a branch of its own, so that a brief for it looks up that branch's PR as well as main.
fn on_a_branch(world: &World) -> TicketId {
    world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    })
}

/// Several passes that each adopt the running job of `ticket` make no read a brief's texts come from.
fn assert_adopting_reads_nothing_for_a_brief(world: &World, ticket: TicketId, what: &str) {
    let before = world.code_host.brief_reads().len();
    let started = world.jobs.started().len();
    for _ in 0..3 {
        let waited = Cell::new(false);
        let wait = || {
            waited.set(true);
            Err(died())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &|_| Ok(()),
            wait: &wait,
        };
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        assert!(waited.get(), "{what}: the running job should be adopted");
    }
    assert_eq!(world.jobs.started().len(), started, "{what}");
    let reads = world.code_host.brief_reads().split_off(before);
    assert_eq!(reads, Vec::<&str>::new(), "{what}");
}

/// Passes refused a job slot read nothing for a brief; the one that starts the job reads each text once.
#[test]
fn passes_refused_a_slot_read_nothing_for_a_brief_until_the_job_starts() {
    let world = World::new();
    let ticket = on_a_branch(&world);
    past_questions(&world, ticket);
    world.code_host.set_main_red("red", &["tests"]);
    let slots = yard::service::gate::BuildSlots::new(2);
    slots.set_job_caps(Some(1), Some(1));
    let other = yard::service::gate::JobAsk {
        ticket: None,
        repo: "example/other".to_string(),
        fix: false,
    };
    slots.reserve_job("other-ticket-job", None, other);
    let starts = yard::service::gate::Starts::default();
    let at_start = RefCell::new(Vec::new());
    let wait = || {
        *at_start.borrow_mut() = world.code_host.brief_reads();
        Err(died())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &|_| Ok(()),
        wait: &wait,
    };
    let gate = yard::service::gate::Gated {
        jobs: &jobs,
        slots: &slots,
        review_slots: None,
        starts: &starts,
        apply_caps: &|| Ok(()),
        clear: &|| {},
        store: &world.store,
        holder: "lane-a",
        lease: LEASE,
        queue: Duration::ZERO,
        retry: LEASE,
        spend_factor: yard::config::Limits::DEFAULT.spend_factor,
        paused: &|| None,
        remote: None,
        host_check: None,
        need: &|_| yard::service::gate::Need::default(),
    };
    for _ in 0..3 {
        let _ = world.conductor_over("lane-a", &gate).run(ticket);
    }
    assert_eq!(world.jobs.started(), []);
    let refused = world.code_host.brief_reads();
    slots.free_key("other-ticket-job");
    let _ = world.conductor_over("lane-a", &gate).run(ticket);
    let started: Vec<_> = world.jobs.started().iter().map(|job| job.kind).collect();
    assert_eq!(started, [JobKind::Build]);
    let made = at_start.borrow().clone().split_off(refused.len());
    assert_eq!(refused, Vec::<&str>::new());
    assert_eq!(made, ["find_pr", "base_ci", "base_failed", "base_head"]);
}
#[test]
fn a_pr_merged_by_hand_makes_a_close_request_a_merged_ticket() {
    let world = World::new();
    let ticket = asked_to_close_with_an_open_pr(&world, "duplicate of t-4.");
    let merged = PrSnapshot {
        state: PrState::Merged,
        ..FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed)
    };
    world.code_host.set_pr(PrNumber(1), merged).unwrap();

    assert_eq!(world.run(ticket), done());

    assert!(world.code_host.pr_comments().is_empty());
    assert!(
        !world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    let note = "<!-- yard:resolution t-1 -->\n\nResolved by #1.";
    assert_eq!(world.code_host.comments(), [(ISSUE, note.to_string())]);
    assert_eq!(
        world.code_host.closed_issues(),
        [(ISSUE, IssueClose::Completed)]
    );
    assert_eq!(world.git.deleted_branches(), ["yard/t-1"]);
}

#[test]
fn an_internal_ticket_publishes_nothing_and_still_cleans_up() {
    let world = World::new();
    let ticket = world.published(true);
    assert_eq!(world.run(ticket), done());
    assert!(world.code_host.comments().is_empty());
    assert!(world.code_host.closed_issues().is_empty());
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
    assert_eq!(
        after_merge(&world, ticket),
        [
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
}

/// A pass that dies between two sub-steps leaves the record at the first; the
/// next pass does only what is left, and posts no second note.
#[test]
fn a_pass_that_dies_between_sub_steps_resumes_at_the_one_not_done() {
    type Fail = fn(&World);
    let cases: [(Fail, usize); 2] = [
        // Dies after the note, closing the issue.
        (|world| world.code_host.fail_next_close_issue(), 1),
        // Dies after the issue closed, removing the worktree.
        (|world| world.git.fail_next_remove(), 2),
    ];
    for (fail, done_before) in cases {
        let world = World::new();
        let ticket = world.published(false);
        fail(&world);

        let died = world.conductor("lane-a").run(ticket);
        assert!(matches!(died, Err(ConductorError::Port(_))), "{died:?}");
        assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS[..done_before]);

        assert_eq!(world.run(ticket), done());
        assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);
        assert_eq!(world.code_host.comments().len(), 1);
        assert_eq!(world.code_host.closed_issues().len(), 1);
        assert_eq!(world.git.removed().len(), 1);
    }
}

/// The other gaps: a pass that died after its GitHub call or removal but
/// before that sub-step's event, and one that died after the last removal
/// before the ticket closed. Each is set up from the record and the fakes.
#[test]
fn a_pass_that_dies_after_the_work_but_before_its_event_does_not_repeat_it() {
    let marker = "<!-- yard:resolution t-1 -->";
    let merged = |world: &World, ticket| {
        world.append(
            ticket,
            &Event::Claimed {
                holder: "lane-a".to_string(),
                worktree: world.worktree(ticket),
            },
        );
        world.append(
            ticket,
            &Event::Merged {
                pr: PrNumber(1),
                commit: sha("m1"),
            },
        );
    };

    // The note was posted and the pass died before `after_merge.noted`.
    let world = World::new();
    let ticket = world.published(false);
    merged(&world, ticket);
    world
        .code_host
        .post_resolution(REPO, ISSUE, marker, "Resolved by #1, merged as m1.")
        .unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.code_host.comments().len(), 1);
    assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);

    // Every sub-step but the close was recorded: only the ticket closes.
    let world = World::new();
    let ticket = world.published(false);
    merged(&world, ticket);
    world.append(ticket, &Event::ResolutionNoted { issue: ISSUE });
    world.append(ticket, &Event::IssueClosed { issue: ISSUE });
    let path = world.worktree(ticket).path;
    world.append(ticket, &Event::WorktreeRemoved { path });
    assert_eq!(world.run(ticket), done());
    assert!(world.code_host.comments().is_empty());
    assert!(world.code_host.closed_issues().is_empty());
    assert!(world.git.removed().is_empty());
    assert_eq!(after_merge(&world, ticket), ALL_SUB_STEPS);
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// A ticket whose lane got to its worktree and left a build job running,
/// then was asked to close. Returns the ticket and the job's key.
fn abandoned_mid_build(world: &World) -> (TicketId, String) {
    let (ticket, key) = running_build(world);
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "Abandoned.".to_string(),
            by: "surveyor".to_string(),
        },
    );
    (ticket, key)
}

/// The spec of a build job of `ticket` in the world's worktree.
fn running_build_spec(world: &World, ticket: TicketId) -> JobSpec {
    JobSpec {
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
        brief: "Add the widget".to_string(),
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
    }
}

/// A ticket whose lane got to its worktree and left a build job running.
fn running_build(world: &World) -> (TicketId, String) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    (ticket, leave_a_build_running(world, ticket))
}

/// Claim `ticket` and leave its build job running; returns the job's key.
fn leave_a_build_running(world: &World, ticket: TicketId) -> String {
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    let spec = running_build_spec(world, ticket);
    let handle = world.jobs.start(&job.key, &spec).unwrap();
    world.store.set_job_handle(job.id, &handle.0).unwrap();
    job.key
}

/// `yardd` stopped after the worker started a job and the pass recorded its
/// handle, but before it recorded the job's tools version: the next pass
/// finds the job by its handle and reads the version from its host.
#[test]
fn a_job_with_a_handle_and_no_recorded_tools_version_gets_it_from_its_host() {
    let world = World::new();
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let (ticket, key) = running_build(&world);
    let job = world.store.jobs(ticket).unwrap().remove(0);
    assert_eq!(job.key, key);
    assert_eq!(world.store.job_tools(job.id).unwrap(), None);
    world.jobs.set_tools(
        job.handle.as_deref().expect("the job has a handle"),
        yard::worker::protocol::JobTools {
            version: "0123456789ab-89abcdef".to_string(),
            unpinned: vec!["codex".to_string()],
        },
    );

    world.run(ticket);

    assert_eq!(
        world.store.job_tools(job.id).unwrap(),
        Some((
            "0123456789ab-89abcdef".to_string(),
            vec!["codex".to_string()]
        ))
    );
}

/// A pass that finds its job still running after a restart, started before
/// it, ends the ticket's wait row before it waits on the job: a job that
/// runs is no wait (worker.md section 6b).
#[test]
fn a_pass_that_adopts_a_running_job_ends_the_tickets_wait_row() {
    let world = World::new();
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let (ticket, _) = running_build(&world);
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let waiting = yard::store::Waiting::new(yard::store::Reason::Tick).holding(true);
    assert!(world.store.wait_set(ticket, &waiting).unwrap());
    let open_while_it_runs = Cell::new(true);
    let started = |_: JobKind| Ok(());
    let wait = || {
        open_while_it_runs.set(world.store.open_wait(ticket).unwrap().is_some());
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };

    world.conductor_over("lane-a", &jobs).run(ticket).unwrap();

    assert!(!open_while_it_runs.get(), "the row ended before the wait");
}

#[test]
fn a_close_stops_the_tickets_running_job_and_records_it_ended_before_removing_the_worktree() {
    let world = World::new();
    let (ticket, key) = abandoned_mid_build(&world);

    assert_eq!(world.run(ticket), done());

    assert_eq!(world.jobs.stopped(), [key]);
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed));
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert_eq!(world.git.removed(), [world.worktree(ticket)]);
}

#[test]
fn a_close_keeps_the_usage_of_the_job_it_stops() {
    let world = World::new();
    let (ticket, _) = abandoned_mid_build(&world);
    let usage = yard::ports::job_runner::Usage {
        input_tokens: Some(144),
        output_tokens: Some(51_142),
        cache_read_tokens: Some(9_050_561),
        cache_write_tokens: Some(173_988),
        cost_usd: Some(4.23),
        cost_estimated: Some(false),
        ..Default::default()
    };
    world.jobs.use_usage(usage.clone());

    assert_eq!(world.run(ticket), done());

    let job = world.store.jobs(ticket).unwrap().remove(0);
    assert_eq!(job.state, Some(JobState::Failed));
    assert_eq!(job.usage, usage);
    assert_eq!(job.tokens, Some(100));
}

#[test]
fn a_job_that_cannot_be_stopped_leaves_the_worktree_in_place() {
    let world = World::new();
    let (ticket, _) = abandoned_mid_build(&world);
    world.jobs.fail_next_stop();

    let error = world.conductor("lane-a").run(ticket).unwrap_err();

    assert!(error.to_string().contains("still runs"), "{error}");
    assert!(world.git.removed().is_empty());
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.removed().len(), 1);
}

/// Run a ticket whose PR opens with `ci` failing, through the rerun, and set
/// `ci` to `after` on its PR.
pub(super) fn rerun_then(
    world: &World,
    ticket: TicketId,
    pr: i64,
    commit: &str,
    after: CheckState,
) {
    world.code_host.open_with(CheckState::Failed);
    let report = world.run(ticket);
    assert_eq!(
        report.outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::Rerun
        }
    );
    assert_eq!(world.record(ticket).last().unwrap(), "wait_ci.rerun");
    let snapshot = FakeCodeHost::snapshot(&sha(commit), after);
    world.code_host.set_pr(PrNumber(pr), snapshot).unwrap();
}

/// A PR at `commit` whose one check, `ci`, failed and is not an Actions
/// job: it has no log, so it parks `ci_failed` with no CI fix round (t-847).
pub(super) fn failed_not_actions(commit: &str) -> yard::ports::github::PrSnapshot {
    let mut snapshot = FakeCodeHost::snapshot(&sha(commit), CheckState::Failed);
    snapshot.checks[0].run = None;
    snapshot
}

/// yardd's alerts to the owner, oldest first.
pub(super) fn owner_alerts(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(yard::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd")
        .map(|post| post.body)
        .collect()
}

#[test]
fn a_failed_check_is_rerun_once_and_a_second_failure_after_the_ci_fix_round_parks_with_its_name() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    world.run(ticket);
    // The fake puts the rerun check back to pending.
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);

    // The rerun's own attempt fails: yardd sends its own CI fix round
    // instead of parking (t-847), and the round pushes c2.
    let snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.run(ticket);
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
    assert_eq!(world.git.pushed().last(), Some(&sha("c2")));

    // The round's head fails, and fails its own rerun too: that parks.
    let snapshot = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 1);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.run(ticket);
    let snapshot = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    for _ in 0..2 {
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::WaitCi);
        assert_eq!(report.reason, ParkReason::CiFailed);
        assert_eq!(report.seen, "failed checks after a rerun: ci");
    }
    assert_eq!(world.code_host.reruns(), [sha("c1"), sha("c2")]);
    // The park goes to the role that takes it, and to nobody else: the
    // owner gets no card, no entry under Needs you and no notification.
    let taker = world.store.park_taker("ci_failed", ticket).unwrap();
    assert_ne!(taker, "owner");
    let parks = world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: &taker,
            after: 0,
            kind: Some(yard::store::PostKind::Park),
            open_questions: false,
        })
        .unwrap();
    assert!(
        parks
            .iter()
            .any(|post| post.sender == "yardd" && post.ticket == Some(ticket)),
        "{parks:?}"
    );
    assert_eq!(owner_posts(&world), Vec::<String>::new());
    let reruns = world.record(ticket);
    // Main was in the branch already, so the rerun came with no merge.
    assert!(!reruns.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    assert_eq!(
        reruns
            .iter()
            .filter(|name| *name == "wait_ci.rerun")
            .count(),
        2
    );
}

#[test]
fn a_repo_with_reruns_off_sends_the_ci_fix_round_and_parks_its_failed_head_with_no_rerun() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().rerun_failed_checks = false;
    conductor.run(ticket).unwrap();
    // No rerun, but yardd's own CI fix round still runs (t-847).
    conductor.run(ticket).unwrap();
    assert!(world.record(ticket).contains(&"ci_fix.sent".to_string()));
    assert_eq!(world.git.pushed().last(), Some(&sha("c2")));
    let snapshot = FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Failed, 1);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    for _ in 0..2 {
        let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::WaitCi);
        assert_eq!(report.reason, ParkReason::CiFailed);
        assert_eq!(
            report.seen,
            "failed checks, not rerun (rerun_failed_checks is off): ci"
        );
    }
    assert_eq!(world.code_host.reruns(), Vec::<CommitSha>::new());
    assert!(!world.record(ticket).contains(&"wait_ci.rerun".to_string()));
}

#[test]
fn a_repo_with_reruns_off_merges_a_moved_main_before_sending_the_ci_fix_round() {
    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Failed);
    // Main moves on after claim and the build preflight.
    world
        .git
        .set_merge_main_after(2, MergeMain::Merged(sha("m1")));
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().rerun_failed_checks = false;
    let mut seen = Vec::new();
    for _ in 0..6 {
        let outcome = conductor.run(ticket).unwrap().outcome;
        seen.push(format!("{outcome:?}"));
        let record = world.record(ticket);
        if record.contains(&"ci_fix.sent".to_string()) {
            break;
        }
        // The merged head's own CI fails too.
        if record.contains(&"wait_ci.merged_main_before_rerun".to_string()) {
            let snapshot = FakeCodeHost::snapshot_at(&sha("m1"), CheckState::Failed, 1);
            world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
        }
    }
    let record = world.record(ticket);
    assert!(record.contains(&"ci_fix.sent".to_string()), "{seen:?}");
    let merged = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun")
        .expect("main merged");
    let sent = record
        .iter()
        .position(|name| name == "ci_fix.sent")
        .unwrap();
    assert!(merged < sent, "{record:?}");
    assert!(!record.contains(&"wait_ci.rerun".to_string()));
    assert_eq!(world.code_host.reruns(), Vec::<CommitSha>::new());
}

/// Every post addressed to the owner, of any kind and from anyone.
fn owner_posts(world: &World) -> Vec<String> {
    world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .map(|post| post.body)
        .collect()
}

/// The clearing lines `yardd` resolved the owner's alerts with: each
/// resolves the alert's topic (console-api.md, What `yardd` posts).
fn owner_notes(world: &World) -> Vec<String> {
    yardd_posts(world, "owner", yard::store::PostKind::Event)
}

/// A conductor whose repo requires `required` and waits `waits`.
fn conductor_with<'a>(
    world: &'a World,
    github: &'a dyn yard::ports::github::GitHub,
    required: &[&str],
) -> Conductor<'a> {
    let mut conductor = world.conductor("lane-a");
    conductor.code_host = github;
    conductor.repo_mut().required_checks = required.iter().map(|name| name.to_string()).collect();
    conductor
}

#[test]
fn an_optional_check_red_after_its_rerun_leaves_the_owner_no_alert() {
    use yard::ports::github::{Check, RunAttempt};

    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    conductor_with(&world, &world.code_host, &["ci"])
        .run(ticket)
        .unwrap();
    // `ci` is green; `lint` is not required, and red again after its rerun.
    // It is no Actions job, so yardd sends no CI fix round and it parks.
    let mut snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 1);
    snapshot.checks.push(Check {
        name: "lint".to_string(),
        state: CheckState::Failed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Failed.conclusion(),
    });
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.append(
        ticket,
        &Event::RerunRequested {
            checks: Vec::new(),
            commit: sha("c1"),
            tests: Vec::new(),
            runs: vec![RunAttempt { run: 7, attempt: 2 }],
        },
    );
    let Outcome::Park(report) = conductor_with(&world, &world.code_host, &["ci"])
        .run(ticket)
        .unwrap()
        .outcome
    else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

#[test]
fn a_ticket_waiting_an_hour_on_checks_alerts_the_owner_once_and_a_note_clears_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(world.run(ticket).outcome, pending);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].starts_with(&format!("{ticket}: CI has been queued for 1 hour")),
        "{alerts:?}"
    );
    assert_eq!(owner_notes(&world), Vec::<String>::new());

    // The job starts: checks pass, and the condition clears with one note.
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 1),
        )
        .unwrap();
    world.run(ticket);
    let notes = owner_notes(&world);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("no longer waiting on the queued CI"),
        "{notes:?}"
    );
    world.run(ticket);
    assert_eq!(owner_notes(&world).len(), 1);
}

#[test]
fn a_required_check_red_with_no_rerun_possible_parks_and_leaves_the_owner_no_alert() {
    use yard::ports::github::Check;

    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    conductor_with(&world, &world.code_host, &["ci"])
        .run(ticket)
        .unwrap();
    // `ci` is required and red, `lint` is not required: neither is an
    // Actions job, so nothing can rerun them, yardd sends no CI fix round
    // (t-847), and they park the ticket.
    let mut snapshot = failed_not_actions("c1");
    snapshot.checks.push(Check {
        name: "lint".to_string(),
        state: CheckState::Failed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Failed.conclusion(),
    });
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    // The park is its role's alone, however often it is read.
    for _ in 0..2 {
        let Outcome::Park(report) = conductor_with(&world, &world.code_host, &["ci"])
            .run(ticket)
            .unwrap()
            .outcome
        else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::CiFailed);
        assert_eq!(owner_alerts(&world), Vec::<String>::new());
    }
}

#[test]
fn a_check_running_for_an_hour_is_not_a_queued_job_and_alerts_no_one() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    // The job started: pending, but not queued.
    let mut snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    snapshot.checks[0].queued = false;
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    world.clock.advance(Duration::from_secs(90 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

#[test]
fn a_job_first_seen_queued_an_hour_after_the_push_alerts_once_it_has_stayed_queued() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    // The job runs for 90 minutes: no queue, no alert.
    let mut running = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.code_host.set_pr(PrNumber(1), running).unwrap();
    world.clock.advance(Duration::from_secs(90 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    // It is queued again (a rerun): this pass is the first sighting, 90
    // minutes after the push, and does not alert.
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1),
        )
        .unwrap();
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    // An hour after the sighting it alerts, once.
    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(world.run(ticket).outcome, pending);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].starts_with(&format!("{ticket}: CI has been queued for 1 hour")),
        "{alerts:?}"
    );
}

/// A required check's queue time is the ticket's own: a ticket whose job is
/// first seen queued while another ticket of the repo holds the condition
/// neither holds it nor alerts until its own clock has run.
#[test]
fn a_second_tickets_queue_clock_starts_at_its_own_first_sighting() {
    let world = World::new();
    let a = world.ticket(TicketKind::Task, &[]);
    let b = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(a);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.run(a);
    assert_eq!(owner_alerts(&world).len(), 1);

    // B's first pass: its job is queued now, while A holds the condition.
    world.run(b);
    world.clock.advance(Duration::from_secs(30 * 60));
    world.run(b);
    // A's job starts, so A lets go. B was no holder, so the condition closes
    // with its note.
    let mut running = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.code_host.set_pr(PrNumber(1), running).unwrap();
    world.run(a);
    assert_eq!(owner_notes(&world).len(), 1, "{:?}", owner_notes(&world));
    assert_eq!(owner_alerts(&world).len(), 1);

    // B's own hour runs from its first sighting: 59 minutes, then 61.
    world.clock.advance(Duration::from_secs(29 * 60));
    world.run(b);
    assert_eq!(owner_alerts(&world).len(), 1);
    world.clock.advance(Duration::from_secs(2 * 60));
    world.run(b);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 2, "{alerts:?}");
    assert!(
        alerts[1].starts_with(&format!("{b}: CI has been queued for 1 hour")),
        "{alerts:?}"
    );
}

#[test]
fn a_new_head_starts_the_queue_clock_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(59 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    // The lane's head moves: its job is queued, and its first sighting is
    // this pass, not the earlier head's.
    world.git.set_head(sha("c2"));
    world.append(ticket, &Event::WorktreeMoved { commit: sha("c2") });
    // GitHub still shows the old head until it catches up with the push.
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    ));
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c2"), CheckState::Pending, 1),
        )
        .unwrap();
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(owner_alerts(&world).len(), 1);
}

/// parks.md P2: the queue clock times a wait. A step of the ticket's own
/// after the sighting (here a rerun of the same head) ends the stretch even
/// when no pass saw the check leave the queue; a check queued after it is a
/// new wait, timed from its own first sighting, not from the earlier one.
#[test]
fn a_step_after_a_queue_sighting_starts_the_queue_clock_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.append(
        ticket,
        &Event::RerunRequested {
            checks: Vec::new(),
            commit: sha("c1"),
            tests: Vec::new(),
            runs: Vec::new(),
        },
    );
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(59 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(2 * 60));
    world.run(ticket);
    let alerts = owner_alerts(&world);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].starts_with(&format!("{ticket}: CI has been queued for 1 hour")),
        "{alerts:?}"
    );
}

/// parks.md P2: a record that is no step (a tier set) does not postpone the
/// head's checks alert: set at minute 59, it leaves the clock at the push.
#[test]
fn a_tier_set_during_the_checks_wait_does_not_postpone_its_alert() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    let mut running = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.run(ticket);
    world.code_host.set_pr(PrNumber(1), running).unwrap();
    world.clock.advance(Duration::from_secs(59 * 60));
    world.run(ticket);
    assert!(world.store.open_conditions().unwrap().is_empty());
    world
        .store
        .append_event(ticket, "tier.set", &serde_json::json!({"tier": "high"}))
        .unwrap();
    world.clock.advance(Duration::from_secs(2 * 60));
    world.run(ticket);
    let open = world.store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, format!("ci:{REPO}"));
}

/// parks.md P2: the one `ci:<repo>` alert names the stuck runs, so a read of
/// them that fails is tried again next pass, and the alert is posted once,
/// with them, when it works.
#[test]
fn a_failed_read_of_the_stuck_runs_delays_the_ci_alert_instead_of_posting_it_bare() {
    use yard::store::PostKind::Alert;

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        refusals: Cell::new(0),
        runs_down: Cell::new(true),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    world.clock.advance(Duration::from_secs(61 * 60));
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    assert_eq!(world.store.open_conditions().unwrap().len(), 2);
    assert_eq!(
        yardd_posts(&world, "switchyard", Alert),
        Vec::<String>::new()
    );
    limited.runs_down.set(false);
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    let alerts = yardd_posts(&world, "switchyard", Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("still to finish: ci"), "{alerts:?}");
}

/// The hold is the head's: a ticket that pushed a new head lets it go even
/// while GitHub still reports the old one and the pass reads no checks.
#[test]
fn a_push_releases_the_queued_hold_while_github_still_reports_the_old_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world).len(), 1);
    assert_eq!(owner_notes(&world), Vec::<String>::new());

    // The lane pushes head B; GitHub still reports A (StaleHead).
    world.git.set_head(sha("c2"));
    world.append(ticket, &Event::WorktreeMoved { commit: sha("c2") });
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    ));
    let notes = owner_notes(&world);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("no longer waiting on the queued CI"),
        "{notes:?}"
    );
    // No check was read on the new head: the note does not say CI started.
    assert!(!notes[0].contains("started"), "{notes:?}");
    // A second stale pass writes no second note.
    world.run(ticket);
    assert_eq!(owner_notes(&world).len(), 1);
}

#[test]
fn an_unread_pass_keeps_the_queued_condition_open_so_it_alerts_and_clears_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    world.clock.advance(Duration::from_secs(61 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world).len(), 1);

    // A pass GitHub rate limits shows nothing of the checks.
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    assert_eq!(owner_notes(&world), Vec::<String>::new());

    // The same pending read after it is the same condition: no second alert.
    world.run(ticket);
    assert_eq!(owner_alerts(&world).len(), 1);
    assert_eq!(owner_notes(&world), Vec::<String>::new());
}

#[test]
fn an_outage_alerts_the_owner_after_the_window_not_before_and_a_note_clears_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let down = || {
        conductor_with(&world, &limited, &[])
            .run(ticket)
            .unwrap()
            .outcome
    };
    assert!(matches!(
        down(),
        Outcome::Wait {
            on: Wait::RateLimited(_),
            ..
        }
    ));
    world.clock.advance(Duration::from_secs(29 * 60));
    down();
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(2 * 60));
    down();
    down();
    assert_eq!(owner_alerts(&world).len(), 1);

    // GitHub answers again: the condition closes, with one note.
    world.run(ticket);
    let notes = owner_notes(&world);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("GitHub answers again for"), "{notes:?}");
}

#[test]
fn an_outage_that_clears_inside_the_window_never_reaches_the_owner() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    world.clock.advance(Duration::from_secs(10 * 60));
    world.run(ticket);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
    assert_eq!(owner_notes(&world), Vec::<String>::new());
}

/// `yardd`'s posts of `kind` to `to`, oldest first. Of `Event`, only the
/// events that resolve a thread.
fn yardd_posts(world: &World, to: &str, kind: yard::store::PostKind) -> Vec<String> {
    // A resolution goes to `all`: it is `to`'s when its thread's root went to `to`.
    let posts = world.store.posts_since(yard::types::Timestamp(0)).unwrap();
    let roots: Vec<i64> = posts
        .iter()
        .filter(|p| p.addressee == to)
        .map(|p| p.id)
        .collect();
    posts
        .into_iter()
        .filter(|post| post.kind == kind && post.sender == "yardd")
        .filter(|post| kind != yard::store::PostKind::Event || yard::store::resolves(post))
        .filter(|post| post.addressee == to || post.topic.is_some_and(|t| roots.contains(&t)))
        .map(|post| post.body)
        .collect()
}

/// Every post `yardd` wrote to a role or the owner about a wait condition.
fn condition_posts(world: &World) -> Vec<String> {
    use yard::store::PostKind::{Alert, Event as Resolved, Post};
    ["switchyard", "flywheel", "owner"]
        .into_iter()
        .flat_map(|to| [Alert, Post, Resolved].map(|kind| yardd_posts(world, to, kind)))
        .flatten()
        .filter(|body| body.starts_with("Wait "))
        .collect()
}

/// parks.md P2: twenty tickets waiting on a GitHub outage for an hour give
/// one `github` alert (switchyard's, flywheel's as well) and the owner's
/// `github:<repo>` alert, and park none; the outage's end gives one note.
#[test]
fn twenty_tickets_on_an_hour_long_outage_give_one_alert_no_park_and_one_note() {
    use yard::store::PostKind::{Alert, Event as Resolved};

    let world = World::new();
    world.code_host.open_with(CheckState::Pending);
    let tickets: Vec<TicketId> = (0..20)
        .map(|_| world.ticket(TicketKind::Task, &[]))
        .collect();
    for ticket in &tickets {
        world.run(*ticket);
    }
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    for _ in 0..4 {
        for ticket in &tickets {
            let outcome = conductor_with(&world, &limited, &[])
                .run(*ticket)
                .unwrap()
                .outcome;
            assert!(
                matches!(
                    outcome,
                    Outcome::Wait {
                        on: Wait::RateLimited(_),
                        ..
                    }
                ),
                "{outcome:?}"
            );
        }
        world.clock.advance(Duration::from_secs(20 * 60));
    }
    for ticket in &tickets {
        assert!(!world.record(*ticket).contains(&"parked".to_string()));
    }
    let to = |role: &str, kind| yardd_posts(&world, role, kind);
    let alerts = to("switchyard", Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].starts_with("Wait github: "), "{alerts:?}");
    assert!(alerts[0].contains("20 tickets"), "{alerts:?}");
    assert_eq!(to("flywheel", Alert), alerts);
    let owner = to("owner", Alert);
    assert_eq!(owner.len(), 1, "{owner:?}");
    assert!(
        owner[0].starts_with(&format!("GitHub has not answered for {REPO} for ")),
        "{owner:?}"
    );
    let open = world.store.open_conditions().unwrap();
    let github = open.iter().find(|open| open.name == "github").unwrap();
    assert_eq!(github.tickets.len(), 20);

    // GitHub answers again. Checks still run, short of the CI limit.
    for ticket in &tickets {
        let mut conductor = world.conductor("lane-a");
        conductor.config_mut().waits.ci_minutes = 24 * 60;
        conductor.run(*ticket).unwrap();
    }
    for role in ["switchyard", "flywheel", "owner"] {
        let notes = to(role, Resolved);
        assert_eq!(notes.len(), 1, "{role}: {notes:?}");
        let cleared = match role {
            "owner" => "GitHub answers again for",
            _ => "GitHub outage",
        };
        assert!(notes[0].contains(cleared), "{notes:?}");
        assert_eq!(to(role, Alert).len(), 1, "{role}");
    }
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// parks.md section 1: a pass that waited on an outage and gets past it closes
/// the outage; the tickets still in backoff do not hold it open and delay its
/// clearing note.
#[test]
fn one_ticket_getting_past_an_outage_clears_it_for_the_others() {
    use yard::store::PostKind::Event as Resolved;

    let world = World::new();
    world.code_host.open_with(CheckState::Pending);
    let tickets: Vec<TicketId> = (0..2)
        .map(|_| world.ticket(TicketKind::Task, &[]))
        .collect();
    for ticket in &tickets {
        world.run(*ticket);
    }
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    for ticket in &tickets {
        conductor_with(&world, &limited, &[]).run(*ticket).unwrap();
    }
    world.clock.advance(Duration::from_secs(40 * 60));
    conductor_with(&world, &limited, &[])
        .run(tickets[0])
        .unwrap();
    assert_eq!(world.store.open_conditions().unwrap().len(), 2);
    // GitHub answers one ticket's pass; the other has not run again.
    let mut conductor = world.conductor("lane-a");
    conductor.config_mut().waits.ci_minutes = 24 * 60;
    conductor.run(tickets[0]).unwrap();
    assert!(world.store.open_conditions().unwrap().is_empty());
    for role in ["switchyard", "flywheel", "owner"] {
        assert_eq!(yardd_posts(&world, role, Resolved).len(), 1, "{role}");
    }
}

/// parks.md P2: an outage of ten minutes, inside `alert_after_minutes`,
/// writes no post to anyone, neither alert nor note.
#[test]
fn an_outage_of_ten_minutes_posts_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    let limited = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    world.clock.advance(Duration::from_secs(5 * 60));
    conductor_with(&world, &limited, &[]).run(ticket).unwrap();
    world.clock.advance(Duration::from_secs(5 * 60));
    world.run(ticket);
    assert_eq!(condition_posts(&world), Vec::<String>::new());
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// parks.md P2: a ticket that has waited 61 minutes on one head's checks
/// opens `ci:<repo>`, alerting switchyard as it opens with the runs still to
/// finish; at 59 minutes nothing is open. The checks passing closes it with
/// one note.
#[test]
fn a_ticket_waiting_61_minutes_on_its_heads_checks_opens_ci_repo_with_its_alert() {
    use yard::store::PostKind::{Alert, Event as Resolved};

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    // The job runs: pending, not queued, so no queued-job alert either way.
    let mut running = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    world.code_host.set_pr(PrNumber(1), running).unwrap();
    world.clock.advance(Duration::from_secs(59 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert!(world.store.open_conditions().unwrap().is_empty());
    assert_eq!(condition_posts(&world), Vec::<String>::new());

    world.clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(world.run(ticket).outcome, pending);
    assert_eq!(world.run(ticket).outcome, pending);
    let open = world.store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, format!("ci:{REPO}"));
    assert_eq!(open[0].role, "switchyard");
    assert_eq!(open[0].tickets, [ticket]);
    let alerts = yardd_posts(&world, "switchyard", Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("61 minutes"), "{alerts:?}");
    // The snapshot's pending check has no run, as on the live adapter: the
    // run and platform come from the extra read.
    assert!(
        alerts[0].contains("ci (run 1 on ubuntu-latest)"),
        "{alerts:?}"
    );
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 1),
        )
        .unwrap();
    world.run(ticket);
    let notes = yardd_posts(&world, "switchyard", Resolved);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("CI wait"), "{notes:?}");
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// A pass that stops writing a `ci_failed` park leaves none, and the pass
/// after a restart writes it, with no alert to the owner either time.
#[test]
fn a_pass_that_stops_writing_a_ci_failed_park_leaves_none_and_the_next_writes_it_with_no_alert() {
    let dir = passes_dir("crash");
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
        pipelines: parking_ci_pipelines(),
    };
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Pending);
    world
        .code_host
        .set_pr(PrNumber(1), failed_not_actions("c1"))
        .unwrap();
    // The process stops as the park is written.
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON events WHEN NEW.name = 'parked'
             BEGIN SELECT RAISE(ABORT, 'stopped'); END;",
        )
        .unwrap();
    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("stopped"), "{error}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    assert_eq!(owner_alerts(&world), Vec::<String>::new());

    // Restarted, the pass parks again; the owner hears nothing of it.
    other.execute_batch("DROP TRIGGER stop;").unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert_eq!(owner_alerts(&world), Vec::<String>::new());
}

/// An unpark with a ruling on a `ci_failed` park sends a fix, not a rerun:
/// its brief carries the failed job's log and the ruling, and it gets no
/// finding.
#[test]
fn a_ruling_on_a_ci_failed_park_sends_a_fix_with_the_ci_log() {
    use yard::store::DecisionKind;

    let world = World::new().parking_ci();
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(&world, ticket, 1, "c1", CheckState::Pending);
    world
        .code_host
        .set_pr(PrNumber(1), failed_not_actions("c1"))
        .unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    world.code_host.add_failed_log(
        &sha("c1"),
        "test (ubuntu)",
        "warming up\nerror[E0308]: mismatched types",
    );

    let ruling = "Make `count` a u32: the parser hands it one.";
    world
        .store
        .record_decision(
            ticket,
            DecisionKind::Role,
            ruling,
            None,
            Some("flywheel"),
            None,
        )
        .unwrap();
    world.append(
        ticket,
        &Event::Unparked {
            by: "flywheel".to_string(),
            ruling: Some("D-1-1".to_string()),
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
    world.run(ticket);
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("## CI failed"), "{brief}");
    assert!(brief.contains("### test (ubuntu)"), "{brief}");
    assert!(brief.contains("error[E0308]: mismatched types"), "{brief}");
    assert!(brief.contains(&format!("- D-1-1: {ruling}")), "{brief}");
    assert!(fixes[0].findings.is_empty());
    assert!(world.record(ticket).contains(&"fix.done".to_string()));
    // Only the rerun before the park: the ruling asks none.
    assert_eq!(world.code_host.reruns(), [sha("c1")]);
}

/// A ticket whose PR at `c1` waits on a pending `ci`, then shows it failed,
/// with main moved to `m1` since the branch was made.
pub(super) fn ci_failed_after_main_moved(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, pending);
    let failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    ticket
}

/// The names in `record` from the merge before a rerun on, `count` of them.
pub(super) fn from_ci_merge(record: &[String], count: usize) -> Vec<String> {
    let at = record
        .iter()
        .position(|name| name == "wait_ci.merged_main_before_rerun");
    record[at.expect("a merge before a rerun")..][..count].to_vec()
}

#[test]
fn a_ci_failure_after_main_moved_merges_main_and_a_failing_merged_tree_goes_to_the_build() {
    let world = World::publish_first();
    // The build's check passes; the merged tree's fails on a test the base
    // passes, as a new enum variant meeting a new exhaustive match would.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&[], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let ticket = ci_failed_after_main_moved(&world);

    assert_eq!(drive(&world, ticket), Outcome::Done);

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
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[1].brief, builds[0].brief);
    assert!(builds[1].repair.is_some());
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    assert!(world.code_host.reruns().is_empty());
    assert!(record.contains(&"merge.done".to_string()));
}

#[test]
fn a_ci_failure_after_main_moved_pushes_a_merged_tree_that_passes_and_asks_no_rerun() {
    let world = World::new();
    let ticket = ci_failed_after_main_moved(&world);

    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(world.code_host.reruns().is_empty());
    assert!(!world.record(ticket).contains(&"wait_ci.rerun".to_string()));

    // CI runs on the merge, and a new failure there, with main in the
    // branch, asks for a rerun of the merge (a repeat of `ci` would go to the
    // fix: t-1104).
    let mut failed = FakeCodeHost::snapshot(&sha("m1"), CheckState::Failed);
    failed.checks[0].name = "lint".to_string();
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(world.code_host.reruns(), [sha("m1")]);
}

/// t-1221: a job still open when its ticket merges is stopped and ended
/// with the merge, and the stop says why and by whom.
#[test]
fn a_merge_ends_a_job_of_the_ticket_still_open() {
    let world = World::new();
    let ticket = world.published(false);
    world.append(
        ticket,
        &Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
    );
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Diagnose).unwrap();

    assert_eq!(world.run(ticket), done());

    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(
        world.store.unfinished_jobs(ticket).unwrap(),
        [],
        "a job of the merged ticket is still open"
    );
    // The runner was told to stop it, so its slot is freed.
    assert_eq!(world.jobs.stopped(), [job.key]);
    let events = world.store.events(ticket).unwrap();
    let stopped: Vec<_> = events
        .iter()
        .filter(|event| event.name == "job.stopped")
        .collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0].payload["job"], job.id.0);
    assert_eq!(stopped[0].payload["why"], "ticket merged");
    assert_eq!(stopped[0].payload["by"], "yardd");
}

/// t-1221: a check job still open when the merge call is about to be made
/// (one no pass waits on) is stopped and ended first, so the PR does not
/// land over a running check and its build slot is freed; a job of another
/// kind is left to the close.
#[test]
fn the_merge_call_is_not_made_over_a_check_job_still_open() {
    let world = World::new();
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    // A check job started through the gate, which holds its build slot.
    let slots = yard::service::gate::BuildSlots::new(2);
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
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let check = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    let spec = JobSpec {
        kind: JobKind::Check,
        ..running_build_spec(&world, ticket)
    };
    let handle = gate.start(&check.key, &spec).unwrap();
    world.store.set_job_handle(check.id, &handle.0).unwrap();
    assert_eq!(slots.in_use(), 1, "the started check holds a slot");
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();

    assert_eq!(
        drive_with(&world, &world.conductor_over("lane-a", &gate), ticket),
        Outcome::Done
    );

    assert_eq!(world.store.unfinished_jobs(ticket).unwrap(), []);
    assert_eq!(world.jobs.stopped(), [check.key]);
    assert_eq!(slots.in_use(), 0, "the check's slot is still held");
    let events = world.store.events(ticket).unwrap();
    let at = |name: &str| events.iter().position(|event| event.name == name).unwrap();
    assert!(
        at("job.stopped") < at("merge.done"),
        "stopped after the merge"
    );
    assert_eq!(events[at("job.stopped")].payload["job"], check.id.0);
    assert_eq!(
        events[at("job.stopped")].payload["why"],
        "check still running at merge"
    );
    assert_eq!(events[at("job.stopped")].payload["by"], "yardd");
}

/// A blocker added while the build runs: the pass reads the job, starts no
/// other, and once the blocker closes goes on from the build's result
/// (worker.md section 6b).
#[test]
fn a_build_blocked_while_it_runs_is_read_and_waits_on_the_blocker() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let blocker = world.ticket(TicketKind::Task, &[]);
    let building = Cell::new(false);
    let started = |kind: JobKind| {
        building.set(kind == JobKind::Build);
        Ok(())
    };
    let wait = || {
        if building.get() {
            world.store.block(ticket, blocker).unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    world.conductor_over("lane-a", &jobs).run(ticket).unwrap();

    assert_eq!(world.job_kinds().last(), Some(&JobKind::Build));
    let before = world.job_kinds().len();
    let build = world.store.jobs(ticket).unwrap().pop().unwrap();
    assert_eq!(build.state, Some(JobState::Succeeded));
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert!(!world.record(ticket).contains(&"push.done".to_string()));

    world.store.close_ticket(blocker).unwrap();
    world.run(ticket);

    let builds = world.job_kinds();
    assert_eq!(builds.iter().filter(|k| **k == JobKind::Build).count(), 1);
    assert!(builds.len() > before, "the next step ran: {builds:?}");
}
