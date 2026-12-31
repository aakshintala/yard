use super::*;

/// A pass by lane-a that loses its claim once its first `kind` job has
/// ended, then lane-b's claim running out.
fn lose_claim_after(world: &World, ticket: TicketId, kind: JobKind) {
    let jobs = LoseClaimOnResult {
        world,
        ticket,
        kind,
        fired: Cell::new(false),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert!(claim_lost(conductor.run(ticket)));
    world.clock.advance(LEASE + Duration::from_secs(1));
}

#[test]
fn a_build_whose_done_event_was_lost_after_its_commit_is_recorded_with_that_commit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    lose_claim_after(&world, ticket, JobKind::Build);
    assert!(!world.record(ticket).contains(&"build.done".to_string()));
    // The lost pass committed the build's work and stopped at its next write,
    // the wip save's event, before `build.done`.
    // The commit is in the worktree: the next build job has nothing to add.
    world.git.leave_unchanged();
    world.run(ticket);

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["commit"], "c1");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_review_whose_record_was_lost_is_not_run_a_second_time() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    lose_claim_after(&world, ticket, JobKind::Review);
    assert!(!world.record(ticket).contains(&"review.done".to_string()));
    world.run(ticket);

    assert!(world.record(ticket).contains(&"review.done".to_string()));
    assert_eq!(jobs_of(&world, JobKind::Review).len(), 1);
}

#[test]
fn a_failed_build_whose_park_was_lost_parks_after_its_one_more_turn() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.through_tool_for(&[JobKind::Build]);
    for _ in 0..2 {
        world
            .jobs
            .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
    }

    lose_claim_after(&world, ticket, JobKind::Build);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    // The next pass takes the lost build's end, which recorded no result:
    // one more turn, and no third.
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

#[test]
fn a_repair_that_changed_nothing_and_lost_its_park_parks_with_one_repair_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("A"));
    failed_check_awaiting_repair(&world, ticket);

    world.git.leave_unchanged();
    lose_claim_after(&world, ticket, JobKind::Build);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    world.git.leave_unchanged();
    // The check run again after the repair that changed nothing fails too.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
}

#[test]
fn a_build_job_that_ended_with_no_done_event_is_taken_and_not_run_again() {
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
    ] {
        append(&world, ticket, &event);
    }
    // The build ended and committed B, and the pass died before `build.done`.
    world
        .store
        .append_event(
            ticket,
            "build.baseline",
            &serde_json::json!({"head": "base"}),
        )
        .unwrap();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let state = JobState::Succeeded;
    let asked = world
        .store
        .new_job(run, ticket, JobKind::Questions)
        .unwrap();
    assert_eq!(asked.id, JobId(1));
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    for job in [asked.id, left.id] {
        world
            .store
            .finish_job(job, state, &empty_report(&world), None)
            .unwrap();
    }
    // A build job's start state names the job before it has ended.
    let start = serde_json::json!({"job": left.id, "head": "base", "clean": true});
    world
        .store
        .append_event(ticket, "build.start_state", &start)
        .unwrap();
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();

    world.run(ticket);

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["job"], left.id.0);
    assert_eq!(built.payload["commit"], "B");
}

struct QuestionsLeaveWork<'a>(&'a World, Option<&'a str>);

impl JobRunner for QuestionsLeaveWork<'_> {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if spec.kind == JobKind::Build {
            // The questions job already committed the file.
            self.0.git.track_changes();
        }
        self.0.jobs.start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.0.jobs.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.0.jobs.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.0.jobs.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let started = self.0.jobs.started();
        let index: usize = job.0.strip_prefix("job-").unwrap().parse().unwrap();
        if started[index - 1].kind == JobKind::Questions {
            self.0.git.set_head(sha("questions-work"));
            if let Some(edit) = self.1 {
                self.0
                    .store
                    .append_event(started[index - 1].ticket, edit, &serde_json::json!({}))
                    .unwrap();
            }
        }
        self.0.jobs.result(job)
    }
}

#[test]
fn questions_work_committed_before_an_empty_build_counts() {
    for edit in [None, Some("ticket.edited"), Some("ticket.body_changed")] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.track_changes();
        let runner = QuestionsLeaveWork(&world, edit);
        let report = world.conductor_over("lane-a", &runner).run(ticket).unwrap();

        assert!(
            !matches!(report.outcome, Outcome::Park(ref park) if park.reason == ParkReason::NothingBuilt),
            "{edit:?}: {report:?}"
        );
        assert!(world.record(ticket).contains(&"build.done".to_string()));
    }
}

#[test]
fn edited_running_build_keeps_its_baseline_when_reattached() {
    for (edit, has_start_state, baseline, head, built) in [
        ("ticket.edited", false, "before-build", "c0", true),
        ("ticket.edited", true, "before-build", "c0", true),
        ("ticket.body_changed", true, "before-build", "c0", true),
        ("ticket.edited", true, "B", "B", false),
    ] {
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
        ] {
            append(&world, ticket, &event);
        }
        let run = world.store.start_run(ticket, "test-host").unwrap();
        let asked = world
            .store
            .new_job(run, ticket, JobKind::Questions)
            .unwrap();
        world
            .store
            .finish_job(asked.id, JobState::Succeeded, &empty_report(&world), None)
            .unwrap();
        world
            .store
            .append_event(
                ticket,
                "build.baseline",
                &serde_json::json!({"head": baseline}),
            )
            .unwrap();
        let build = world.store.new_job(run, ticket, JobKind::Build).unwrap();
        if has_start_state {
            world
                .store
                .append_event(
                    ticket,
                    "build.start_state",
                    &serde_json::json!({"job": build.id, "head": baseline, "clean": true}),
                )
                .unwrap();
        }
        world
            .store
            .append_event(ticket, edit, &serde_json::json!({"by": "owner"}))
            .unwrap();
        // A committed head on main still counts, but an unchanged head
        // ahead of main does not count as this build's work.
        world.git.set_head(sha(head));
        world.git.leave_unchanged();

        let report = world.conductor("lane-a").run(ticket).unwrap();
        let recorded = world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .any(|event| event.name == "build.done" && event.payload["job"] == build.id.0);
        assert_eq!(
            recorded, built,
            "{edit}, start state {has_start_state}: {:?}",
            report.outcome
        );
        if !built {
            assert!(
                matches!(report.outcome, Outcome::Park(ref park) if park.reason == ParkReason::NothingBuilt)
            );
        }
    }
}

#[test]
fn a_build_that_changes_nothing_on_a_fresh_branch_parks_nothing_built() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text: Vec<String> = (1..=25).map(|n| format!("line {n}")).collect();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        &text.join("\n"),
    );
    world.git.leave_unchanged();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.step, Step::Build);
    assert_eq!(report.reason, ParkReason::NothingBuilt);
    assert_eq!(report.seen, text[5..].join("\n"));
    assert_eq!(report.logs.len(), 1);
    let record = world.record(ticket);
    assert!(!record.contains(&"build.done".to_string()), "{record:?}");
    assert_eq!(record.last().map(String::as_str), Some("parked"));
    assert!(world.git.pushed().is_empty());
}

#[test]
fn unparking_a_nothing_built_park_runs_a_new_build_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.leave_unchanged();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);

    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "surveyor"}))
        .unwrap();
    world.git.leave_unchanged();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::NothingBuilt);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

#[test]
fn an_unchanged_build_on_an_existing_branch_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected nothing_built park for an unchanged build");
    };
    assert_eq!(report.reason, ParkReason::NothingBuilt);
    assert!(!world.record(ticket).contains(&"build.done".to_string()));
}

#[test]
fn an_unchanged_build_still_parks_after_its_result_is_adopted() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();
    lose_claim_after(&world, ticket, JobKind::Build);
    world.git.leave_unchanged();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park after adoption");
    };
    assert_eq!(report.reason, ParkReason::NothingBuilt);
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 1);
    assert!(!world.record(ticket).contains(&"build.done".to_string()));
    let baselines: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "build.baseline")
        .collect();
    assert_eq!(baselines.len(), 1);
    assert_eq!(baselines[0].payload["head"], "B");
}

#[test]
fn a_build_that_commits_its_own_work_records_the_new_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();
    let started = |kind| {
        if kind == JobKind::Build {
            world.git.set_head(sha("C"));
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["commit"], "C");
}

/// A ticket waiting on CI at the pushed c1, whose PR then shows `head`, a
/// commit the record never pushed and not an ancestor of c1: the next pass
/// parks it `head_moved`. The worktree is clean.
fn parked_head_moved(world: &World, head: &CommitSha) -> TicketId {
    parked_on(world, |_| head.clone()).0
}

/// [`parked_head_moved`] on a commit pushed from another clone on top of the
/// pushed c1: the PR shows it, the worktree is still at c1.
fn parked_pushed_from_outside(world: &World) -> (TicketId, CommitSha) {
    parked_on(world, |world| world.git.commit_from_outside())
}

fn parked_on(world: &World, head: impl FnOnce(&World) -> CommitSha) -> (TicketId, CommitSha) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let head = &head(world);
    let shows = FakeCodeHost::snapshot(head, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), shows).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    world.git.leave_unchanged();
    (ticket, head.clone())
}

fn adopt(world: &World, ticket: TicketId) -> Result<Vec<String>, ConductorError> {
    rewritten::adopt_as(world, ticket, false)
}

/// The adoption is refused, saying `why`, and the record is as it was.
fn adoption_refused(world: &World, ticket: TicketId, why: &str) {
    let before = world.record(ticket);
    match adopt(world, ticket) {
        Err(ConductorError::Store(StoreError::Refused { reason, .. })) => {
            assert!(reason.contains(why), "{reason}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(world.record(ticket), before);
}

#[test]
fn an_adopted_hand_push_is_checked_waits_on_ci_is_reviewed_and_merges() {
    let world = World::publish_first();
    // A role commits c2 on top of the pushed c1 in the lane's worktree and
    // pushes it.
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    assert_eq!(by_hand, sha("c2"));
    let pending = FakeCodeHost::snapshot(&by_hand, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    // Every unpark parks again.
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "flywheel"}))
        .unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    world.git.leave_unchanged_for(2);
    assert_eq!(adopt(&world, ticket).unwrap(), ["head.adopted", "unparked"]);
    let adopted = world.store.events(ticket).unwrap();
    let adopted = &adopted[adopted.len() - 2].payload;
    assert_eq!(adopted["from"], "c1");
    assert_eq!(adopted["commit"], "c2");
    assert_eq!(adopted["by"], "flywheel");
    assert_eq!(adopted["note"], "repaired the lane by hand");

    // The local check runs on c2, then the ticket waits on CI there.
    let waiting = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(world.run(ticket).outcome, waiting);
    let record = world.record(ticket);
    let after = record
        .iter()
        .rposition(|name| name == "head.adopted")
        .unwrap();
    assert_eq!(record[after + 2..], ["check.done"]);

    let green = FakeCodeHost::snapshot(&by_hand, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    let tail: Vec<&str> = record[after + 3..].iter().map(String::as_str).collect();
    assert_eq!(
        tail[..4],
        ["wait_ci.done", "review.done", "review.done", "merge.done"]
    );
    // Yard pushed nothing over the hand push; the reviews' status is on c2.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert!(
        world
            .code_host
            .statuses()
            .iter()
            .any(|(commit, _)| *commit == by_hand)
    );
}

#[test]
fn an_adoption_is_refused_when_the_pr_head_does_not_descend_from_the_worktree_head() {
    let world = World::new();
    // GitHub shows x1, which does not descend from the worktree's c1.
    let elsewhere = sha("x1");
    let ticket = parked_head_moved(&world, &elsewhere);
    adoption_refused(&world, ticket, "does not descend from it");
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    assert_eq!(world.git.current_head(&worktree).unwrap(), sha("c1"));
}

#[test]
fn a_dirty_worktree_is_not_moved_to_a_head_pushed_from_another_clone() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    // `changed` answers true: the worktree holds an edit.
    world.git.leave_unchanged_for(0);
    adoption_refused(&world, ticket, "uncommitted changes");
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    assert_eq!(world.git.current_head(&worktree).unwrap(), sha("c1"));
}

#[test]
fn a_head_pushed_from_another_clone_is_adopted_and_the_worktree_follows() {
    let world = World::new();
    // A role pushes c2, a descendant of c1, from its own clone: the PR shows
    // it, the lane's worktree is still at c1.
    let (ticket, outside) = parked_pushed_from_outside(&world);
    assert_eq!(outside, sha("c2"));
    world.git.leave_unchanged_for(3);
    assert_eq!(adopt(&world, ticket).unwrap(), ["head.adopted", "unparked"]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    assert_eq!(world.git.current_head(&worktree).unwrap(), outside);
}

#[test]
fn an_adoption_is_refused_when_the_worktree_is_dirty() {
    let world = World::new();
    // The head c2 is the PR's and descends from c1; only the tree is dirty:
    // `changed` answers true.
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    adoption_refused(&world, ticket, "uncommitted changes");
}

#[test]
fn an_adoption_is_refused_when_the_head_does_not_descend_from_the_pushed_commit() {
    let world = World::new();
    let elsewhere = sha("x1");
    let ticket = parked_head_moved(&world, &elsewhere);
    world.git.set_head(elsewhere);
    adoption_refused(
        &world,
        ticket,
        "does not descend from the last pushed commit c1",
    );
}

#[test]
fn an_adoption_is_refused_unless_the_last_record_is_a_head_moved_park() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    world.git.leave_unchanged();
    adoption_refused(&world, ticket, "is not a head_moved park");

    // A head_moved park followed by an unpark is not one either.
    let world = World::new();
    let outside = world.git.commit_from_outside();
    let ticket = parked_head_moved(&world, &outside);
    world.git.set_head(outside);
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "flywheel"}))
        .unwrap();
    adoption_refused(&world, ticket, "is not a head_moved park");
}

/// A ticket waiting on CI at c1 whose lane a role repaired by hand: c2 sits on
/// the PR (checks `state`) and in the worktree, and the ticket is parked
/// `head_moved`.
pub(super) fn hand_pushed(world: &World, state: CheckState) -> (TicketId, CommitSha) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    let shows = FakeCodeHost::snapshot(&by_hand, state);
    world.code_host.set_pr(PrNumber(1), shows).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::HeadMoved);
    (ticket, by_hand)
}

#[test]
fn a_head_moved_park_handed_to_another_taker_is_still_adopted() {
    let world = World::new();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    world
        .store
        .move_park(ticket, "flywheel", "surveyor", Some("yours"), || Ok(()))
        .unwrap();
    assert_eq!(world.record(ticket).last().unwrap(), "park.moved");
    world.git.leave_unchanged_for(2);
    assert_eq!(adopt(&world, ticket).unwrap(), ["head.adopted", "unparked"]);
}

#[test]
fn a_review_left_behind_on_the_old_head_is_not_recorded_on_an_adopted_head() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // A review of c1 was started, and yardd died before it recorded one.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    world.store.set_job_commit(left.id, &sha("c1")).unwrap();
    // A role then repairs the lane by hand, and the ticket is adopted on c2.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    let pending = FakeCodeHost::snapshot(&by_hand, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    world.git.leave_unchanged_for(2);
    adopt(&world, ticket).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    let green = FakeCodeHost::snapshot(&by_hand, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());

    let events = world.store.events(ticket).unwrap();
    let reviews: Vec<_> = events.iter().filter(|e| e.name == "review.done").collect();
    assert_eq!(reviews.len(), 2);
    for review in reviews {
        assert_ne!(review.payload["job"], left.id.0);
        assert_eq!(review.payload["commit"], by_hand.0);
    }
    assert!(
        world
            .store
            .unfinished_job(ticket, JobKind::Review)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_adoption_is_refused_when_the_worktree_changes_while_it_is_checked() {
    let world = World::new();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    // Clean at the first read, edited by the time the events are appended.
    world.git.leave_unchanged_for(1);
    adoption_refused(&world, ticket, "uncommitted changes");
}

/// Another role releases the park while GitHub is read: adopting then would
/// write over the lane's own work.
#[test]
fn an_adoption_is_refused_when_the_record_changes_while_it_is_checked() {
    let (world, path) = super::red_main::world_on_file();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    world.git.leave_unchanged();
    let released = std::sync::atomic::AtomicBool::new(false);
    world.code_host.on_read(move || {
        if !released.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
            let other = Store::open(&path, clock).unwrap();
            other
                .append_event(ticket, "unparked", &serde_json::json!({"by": "yard"}))
                .unwrap();
        }
    });
    match adopt(&world, ticket) {
        Err(ConductorError::Store(StoreError::Refused { reason, .. })) => {
            assert!(reason.contains("record changed"), "{reason}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    let record = world.record(ticket);
    assert_eq!(record.last().unwrap(), "unparked");
    assert!(!record.contains(&"head.adopted".to_string()));
}

#[test]
fn an_adoption_is_refused_when_the_head_moves_while_the_ancestry_is_fetched() {
    let world = World::new();
    let (ticket, _) = hand_pushed(&world, CheckState::Pending);
    world.git.leave_unchanged_for(2);
    // A commit lands while the recheck inside the transaction fetches.
    world.git.move_head_on_ancestor(2, sha("c9"));
    adoption_refused(&world, ticket, "moved from c2 to c9");
}

#[test]
fn a_commit_made_while_the_pr_head_is_fetched_is_not_reset_away() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.leave_unchanged_for(2);
    // A commit lands while the first check fetches.
    world.git.move_head_on_ancestor(1, sha("c9"));
    adoption_refused(&world, ticket, "moved from c1 to c9");
    assert_eq!(world.git.current_head(&worktree).unwrap(), sha("c9"));
}

/// The adoption is refused at the move, saying `why`: the worktree is at
/// `at`, nothing is recorded and the ticket is still parked.
fn adoption_refused_at_the_move(world: &World, ticket: TicketId, why: &str, at: &CommitSha) {
    adoption_refused(world, ticket, why);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    assert_eq!(&world.git.current_head(&worktree).unwrap(), at);
}

#[test]
fn a_head_that_moves_before_the_reset_is_not_reset_away() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    // A commit lands after the check read the head and before the move
    // reads it again.
    world.git.leave_unchanged_for(3);
    world.git.move_head_on_changed(1, sha("c9"));
    adoption_refused_at_the_move(&world, ticket, "moved from c1 to c9", &sha("c9"));
}

#[test]
fn a_head_that_cannot_be_read_after_the_move_puts_the_worktree_back() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    world.git.leave_unchanged_for(3);
    world.git.fail_head_after_reset_keep();
    adoption_refused_at_the_move(&world, ticket, "not read after the move", &sha("c1"));
}

#[test]
fn a_commit_made_between_the_move_and_its_check_is_kept() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    world.git.leave_unchanged_for(3);
    world.git.move_head_after_reset_keep(&sha("c9"));
    adoption_refused_at_the_move(&world, ticket, "is left there", &sha("c9"));
}

#[test]
fn a_failing_move_leaves_the_ticket_parked_and_a_second_adopt_succeeds() {
    let world = World::new();
    let (ticket, pushed) = parked_pushed_from_outside(&world);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    world.git.leave_unchanged_for(3);
    world.git.edit_before_reset_keep();
    adoption_refused_at_the_move(&world, ticket, "overwritten", &sha("c1"));
    assert!(
        !world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .any(|e| e.name == "head.adopted")
    );
    // The hook is spent: the same adopt, run again, moves and records.
    world.git.leave_unchanged_for(3);
    adopt(&world, ticket).unwrap();
    assert_eq!(world.git.current_head(&worktree).unwrap(), pushed);
}

#[test]
fn a_record_refused_after_the_move_puts_the_worktree_back() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    // Edited after the move, while the transaction checks: refused, and the
    // head is still the one the move made, so it goes back.
    world.git.leave_unchanged_for(2);
    adoption_refused_at_the_move(&world, ticket, "uncommitted changes", &sha("c1"));
}

#[test]
fn a_record_refused_after_a_commit_made_since_the_move_keeps_that_commit() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    // A commit lands after the move, while the transaction's check fetches:
    // the rollback must not reset it away.
    world.git.leave_unchanged_for(3);
    world.git.move_head_on_ancestor(3, sha("c9"));
    adoption_refused_at_the_move(&world, ticket, "moved from c2 to c9", &sha("c9"));
}

#[test]
fn a_worktree_edited_before_the_reset_is_not_moved() {
    let world = World::new();
    let (ticket, _) = parked_pushed_from_outside(&world);
    // Clean at the first check, dirty when the move reads it.
    world.git.leave_unchanged_for(1);
    adoption_refused_at_the_move(&world, ticket, "uncommitted changes", &sha("c1"));
}

#[test]
fn a_verify_left_behind_before_an_adoption_does_not_close_the_adopted_heads_findings() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    // The fix c2 is pushed; CI has not been read on it yet.
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    // A verify of the fix on c2 finished, closing every finding, and yardd
    // died before recording it.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Verify).unwrap();
    world.store.set_job_commit(left.id, &sha("c2")).unwrap();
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
        kind: JobKind::Verify,
        worktree: world.worktree(ticket).path,
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: world.store.open_findings(ticket).unwrap(),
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
    // A role repairs the lane by hand on c3, and the ticket is adopted there.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let by_hand = world.git.commit(&worktree, "repair by hand").unwrap();
    assert_eq!(by_hand, sha("c3"));
    let pending = FakeCodeHost::snapshot(&by_hand, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
    world.git.leave_unchanged_for(2);
    adopt(&world, ticket).unwrap();
    // The review of c3 finds a new blocking defect.
    let blocking = "src/widget.rs:4: the hand repair drops the fifth item";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(blocking.to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let green = FakeCodeHost::snapshot(&by_hand, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));

    // The new finding went to a fix, not to the verify left on c2.
    let fixes = jobs_of(&world, JobKind::Fix);
    let last_fix = fixes.last().unwrap();
    assert!(
        last_fix.findings.iter().any(|f| f.body == blocking),
        "{last_fix:?}"
    );
    assert!(
        world
            .store
            .open_findings(ticket)
            .unwrap()
            .iter()
            .any(|f| f.body == blocking)
    );

    // The fix c4 passes CI; a fresh verify on c4 runs, and the one left on c2
    // was discarded and recorded nothing.
    let fixed = FakeCodeHost::snapshot(&sha("c4"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), fixed).unwrap();
    assert_eq!(world.run(ticket), done());
    assert!(world.jobs.stopped().contains(&left.key));
    let events = world.store.events(ticket).unwrap();
    let verifies: Vec<_> = events.iter().filter(|e| e.name == "verify.done").collect();
    assert_eq!(verifies.len(), 1);
    assert_ne!(verifies[0].payload["job"], left.id.0);
    assert_eq!(verifies[0].payload["commit"], "c4");
}

#[test]
fn a_commit_made_just_after_an_adoption_is_moved_checked_and_reviewed_before_the_merge() {
    let world = World::new();
    let (ticket, by_hand) = hand_pushed(&world, CheckState::Pending);
    world.git.leave_unchanged_for(2);
    adopt(&world, ticket).unwrap();
    // A role commits c3 between adopt's last read of the worktree and its
    // append: nothing serializes yard with an editor.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let late = world.git.commit(&worktree, "late edit").unwrap();
    assert_ne!(late, by_hand);
    // Not pushed: GitHub still shows the adopted c2.
    let green = FakeCodeHost::snapshot(&by_hand, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    // Yard pushed c3 itself; GitHub catches up.
    assert_eq!(world.git.pushed().last(), Some(&late));
    let caught_up = FakeCodeHost::snapshot(&late, CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), caught_up).unwrap();
    let passes = (0..6).take_while(|_| world.run(ticket) != done()).count();
    assert!(passes < 6, "{:?}", world.record(ticket));

    let events = world.store.events(ticket).unwrap();
    let adopted = events
        .iter()
        .rposition(|e| e.name == "head.adopted")
        .unwrap();
    let after: Vec<_> = events[adopted..].iter().collect();
    let moved = after
        .iter()
        .position(|e| e.name == "worktree.moved")
        .unwrap();
    assert_eq!(after[moved].payload["commit"], late.0);
    let checked = after.iter().position(|e| e.name == "check.done").unwrap();
    assert!(moved < checked);
    assert_eq!(after[checked].payload["commit"], late.0);
    for review in after.iter().filter(|e| e.name == "review.done") {
        assert_eq!(review.payload["commit"], late.0);
    }
    let merged = after.iter().position(|e| e.name == "merge.done").unwrap();
    assert!(checked < merged);
}

/// A ticket whose CI failed on `c1` after its rerun, parked `ci_failed`.
fn parked_ci_failed(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    rerun_then(world, ticket, 1, "c1", CheckState::Pending);
    let failed = failed_not_actions("c1");
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    ticket
}

#[test]
fn an_unpark_after_a_commit_in_the_worktree_checks_and_pushes_the_new_head() {
    let world = World::publish_first();
    let ticket = parked_ci_failed(&world);
    // A role commits the repair in the lane's worktree and unparks.
    let worktree = world.worktree(ticket);
    let repair = world.git.commit(&worktree, "repair").unwrap();
    world.git.leave_unchanged();
    unpark(&world, ticket);
    let before = world.record(ticket).len();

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
        world.record(ticket)[before..],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), repair]);
}

#[test]
fn a_tier_set_after_the_unpark_does_not_park_ci_failed_on_the_old_head() {
    let world = World::publish_first();
    let ticket = parked_ci_failed(&world);
    let worktree = world.worktree(ticket);
    let repair = world.git.commit(&worktree, "repair").unwrap();
    world.git.leave_unchanged();
    unpark(&world, ticket);
    world
        .store
        .set_tier(ticket, Tier::Deep, "surveyor")
        .unwrap();
    let before = world.record(ticket).len();

    let report = world.run(ticket);

    assert!(matches!(report.outcome, Outcome::Wait { .. }), "{report:?}");
    assert_eq!(
        world.record(ticket)[before..],
        ["worktree.moved", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), repair]);
}

#[test]
fn a_rate_limited_pr_read_after_the_unpark_does_not_block_recording_the_new_head() {
    let world = World::new().parking_ci();
    let ticket = parked_ci_failed(&world);
    let worktree = world.worktree(ticket);
    world.git.commit(&worktree, "repair").unwrap();
    world.git.leave_unchanged();
    unpark(&world, ticket);
    let before = world.record(ticket).len();
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(true),
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &|| {},
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        code_host: &github,
        ..world.conductor("lane-a")
    };

    let report = conductor.run(ticket).unwrap();

    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::RateLimited(_),
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(world.record(ticket)[before..], ["worktree.moved"]);
}

#[test]
fn an_unpark_with_no_new_commit_parks_ci_failed_again() {
    let world = World::new().parking_ci();
    let ticket = parked_ci_failed(&world);
    world.git.leave_unchanged();
    unpark(&world, ticket);
    let before = world.record(ticket).len();

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::CiFailed);
    // The pipeline has no `fix_ci` job, so the failed tests are recorded for
    // the failure groups before the park.
    assert_eq!(
        world.record(ticket)[before..],
        ["ci.tests_failed", "parked"]
    );
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A ticket parked `merge_conflict` at the merge step, its reviews done,
/// then a merge of main in its worktree by hand as `r1`, clean, and
/// unparked: `resolve` makes the merge. Returns the review jobs started
/// after the unpark, and the event recorded first.
fn unparked_after_a_merge_by_hand(
    resolve: fn(&FakeGit, CommitSha),
    set_tier: bool,
) -> (usize, String) {
    let world = World::publish_first();
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    world.git.set_repair(FakeRepair::Markers);
    let (ticket, report) = conflicting_at_merge(&world, conflict);
    assert!(matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    let reviews = |world: &World| {
        let kinds = world.job_kinds();
        let reviews = [JobKind::Review, JobKind::Behaviour];
        kinds.iter().filter(|kind| reviews.contains(kind)).count()
    };
    let reviewed = reviews(&world);
    world.git.set_merge_main(MergeMain::UpToDate);
    resolve(&world.git, sha("r1"));
    world.git.leave_unchanged();
    unpark(&world, ticket);
    if set_tier {
        // Metadata recorded between the unpark and the next pass.
        world
            .store
            .set_tier(ticket, Tier::Deep, "surveyor")
            .unwrap();
    }
    let before = world.record(ticket).len();

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert!(world.git.pushed().contains(&sha("r1")));
    let first = world.record(ticket)[before].clone();
    (reviews(&world) - reviewed, first)
}

#[test]
fn an_unpark_after_a_merge_conflict_resolved_by_hand_runs_one_review_of_the_resolution() {
    let (reviews, first) = unparked_after_a_merge_by_hand(FakeGit::resolve_merge_by_hand, false);
    assert_eq!(first, "wait_ci.merged_main");
    assert_eq!(reviews, 1);
}

#[test]
fn a_tier_set_after_the_unpark_does_not_skip_the_look_at_a_hand_resolved_merge() {
    let (reviews, first) = unparked_after_a_merge_by_hand(FakeGit::resolve_merge_by_hand, true);
    assert_eq!(first, "wait_ci.merged_main");
    assert_eq!(reviews, 1);
}

#[test]
fn an_unpark_after_a_merge_git_reproduces_keeps_the_reviews() {
    let (reviews, first) = unparked_after_a_merge_by_hand(FakeGit::merge_main_by_hand, false);
    assert_eq!(first, "wait_ci.merged_main");
    assert_eq!(reviews, 0);
}

const EXISTING_WORK: &str = "Work on this ticket exists on this branch";

#[test]
fn a_ticket_on_a_branch_with_an_open_pr_is_built_checked_reviewed_and_merged_through_that_pr() {
    let world = World::new();
    let branch = "fix/widget-count";
    // The PR the old tools opened for the branch, at its last pushed head.
    let existing = world
        .code_host
        .open_pr(&OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: REPO.to_string(),
            branch: branch.to_string(),
            head: sha("c0"),
            title: "Add the widget".to_string(),
            body: String::new(),
        })
        .unwrap();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });

    // The push moves the branch on; GitHub shows the new head on the next read.
    let Outcome::Wait { step, .. } = world.run(ticket).outcome else {
        panic!("expected a wait for GitHub to show the pushed head");
    };
    assert_eq!(step, Step::WaitCi);
    let caught_up = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(existing, caught_up).unwrap();
    assert_eq!(world.run(ticket), done());

    // The worktree came from the branch, and the record holds the check,
    // both reviews and the merge, on the one PR.
    // Asked once, at the claim: the push itself guards the branch.
    assert_eq!(world.git.started_on(), [branch]);
    let record = world.record(ticket);
    for step in ["build.done", "check.done", "review.done", "merge.done"] {
        assert!(record.contains(&step.to_string()), "{step}: {record:?}");
    }
    assert_eq!(world.code_host.opened().len(), 1, "a second PR was opened");
    let pr = world.code_host.fetch_pr(REPO, existing).unwrap();
    assert_eq!(pr.state, PrState::Merged);
    assert_eq!(world.git.pushed(), [sha("c1")]);

    // The build is told of the work and its PR; the reviews are not.
    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    let told = format!("{EXISTING_WORK} (PR #{}).", existing.0);
    assert!(build.brief.contains(&told), "{}", build.brief);
    assert!(
        build.brief.find(&told) < build.brief.find("## Amendments"),
        "{}",
        build.brief
    );
    for spec in started.iter().filter(|spec| spec.kind != JobKind::Build) {
        assert!(!spec.brief.contains(EXISTING_WORK), "{}", spec.kind);
    }
}

#[test]
fn a_ticket_on_a_branch_with_no_pr_is_told_of_the_work_with_no_pr_number() {
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });

    assert_eq!(world.run(ticket), done());

    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    let told = format!("{EXISTING_WORK}. Read the diff");
    assert!(build.brief.contains(&told), "{}", build.brief);
    // The PR it opened is from the ticket's branch.
    assert_eq!(world.code_host.opened()[0].branch, "fix/widget-count");
}

#[test]
fn a_ticket_whose_branch_is_gone_from_the_remote_parks_and_never_starts_afresh() {
    let world = World::new();
    world.git.remove_remote_branch("fix/widget-count");
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Claim);
    assert_eq!(report.reason, ParkReason::BranchMissing);
    assert!(report.seen.contains("fix/widget-count"), "{}", report.seen);
    assert_eq!(world.record(ticket), ["parked"]);
    assert!(world.jobs.started().is_empty());
}

#[test]
fn a_branch_deleted_after_the_claim_parks_at_the_push_and_is_not_recreated() {
    let world = World::new();
    world
        .git
        .remove_remote_branch_after_claim("fix/widget-count");
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Push);
    assert_eq!(report.reason, ParkReason::BranchMissing);
    assert!(report.seen.contains("fix/widget-count"), "{}", report.seen);
    assert!(world.git.pushed().is_empty());
    assert!(world.code_host.opened().is_empty());
}

#[test]
fn a_ticket_imported_at_round_5_parks_round_limit_before_its_first_fix_on_yard() {
    let world = World::new();
    let ticket = world.moved(Moved {
        rounds_before: 5,
        ..Moved::default()
    });
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);

    let report = world.run(ticket);
    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.step, Step::Fix);
    assert_eq!(park.reason, ParkReason::RoundLimit);
    assert!(
        park.seen.starts_with("round 6 would start"),
        "{}",
        park.seen
    );
    assert_eq!(report.alerts, [6]);
    assert!(!world.job_kinds().contains(&JobKind::Fix));
}

#[test]
fn a_task_marked_diagnose_first_is_diagnosed_before_its_build() {
    let world = World::new();
    let ticket = world.moved(Moved {
        diagnose_first: true,
        ..Moved::default()
    });

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket)[..4],
        [
            "claim.done",
            "questions.done",
            "diagnose.done",
            "build.done"
        ]
    );
}

/// A ticket `filed_by` filed, with `body`.
fn filed(world: &World, filed_by: Option<&str>, body: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: "Add the widget".to_string(),
        body: body.to_string(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket_by(filed_by, &new).unwrap().id
}

/// Script the next question pass to give no questions and `description`.
pub(super) fn description_is(world: &World, description: Description, warning: Option<&str>) {
    let output = JobOutput::Questions {
        questions: Vec::new(),
        description,
        warning: warning.map(String::from),
        estimate: None,
        split: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);
}

/// Every post on `ticket`.
pub(super) fn posts_on(world: &World, ticket: TicketId) -> Vec<yard::store::Post> {
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts
        .into_iter()
        .filter(|post| post.ticket == Some(ticket))
        .collect()
}

/// The default roles, with `unknown_filer` taking notes no role filed.
fn unknown_filer_is(unknown_filer: &str) -> ParkRouting {
    ParkRouting {
        unknown_filer: unknown_filer.to_string(),
        ..crate::team::team()
    }
}

/// descriptions.md D1: a body that starts at `## Done when` gets its filer
/// one note naming both parts, and the ticket builds and merges: no park,
/// no question.
#[test]
fn a_body_that_starts_at_done_when_sends_its_filer_a_note_and_builds() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("flywheel"),
        "## Done when\n\n- [ ] It holds three items.",
    );
    description_is(&world, Description::Both, None);

    assert_eq!(world.run(ticket), done());

    let kinds = world.job_kinds();
    assert!(kinds.contains(&JobKind::Build), "{kinds:?}");
    let posts = posts_on(&world, ticket);
    assert_eq!(posts.len(), 1, "{posts:?}");
    let note = &posts[0];
    assert_eq!(note.kind, PostKind::Post);
    assert_eq!(
        (note.sender.as_str(), note.addressee.as_str()),
        ("yardd", "flywheel")
    );
    assert!(
        note.body.contains(&format!("{ticket} Add the widget")),
        "{}",
        note.body
    );
    assert!(
        note.body.contains("`## Problem` and `## After this`"),
        "{}",
        note.body
    );
    let names: Vec<String> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert!(!names.iter().any(|name| name == "parked"), "{names:?}");
    let asked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "questions.done")
        .unwrap();
    assert_eq!(asked.payload["description"], "problem,after");
    assert_eq!(
        world.store.description_notes(Timestamp(0)).unwrap(),
        [("flywheel".to_string(), 1)]
    );
}

/// A note names only the part that is missing.
#[test]
fn a_note_names_only_the_missing_part() {
    for (description, named, unnamed) in [
        (Description::Problem, "`## Problem`", "After this"),
        (Description::After, "`## After this`", "Problem"),
    ] {
        let world = World::new();
        let ticket = filed(
            &world,
            Some("surveyor"),
            "## Problem\n\nIt drops a fifth item.\n\n## Done when\n\n- [ ] Refused.",
        );
        description_is(&world, description, None);
        assert_eq!(world.run(ticket), done());
        let posts = posts_on(&world, ticket);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(posts[0].body.contains(named), "{}", posts[0].body);
        assert!(!posts[0].body.contains(unnamed), "{}", posts[0].body);
    }
}

/// A ticket with both parts, or with their meaning under other headings,
/// reads `ok` and gets no note.
#[test]
fn a_ticket_with_both_parts_or_their_meaning_elsewhere_gets_no_note() {
    let world = World::new();
    let both = filed(
        &world,
        Some("flywheel"),
        "## Problem\n\nA fifth item is dropped.\n\n## After this\n\nIt is refused.\n\n## Done when\n\n- [ ] Refused.",
    );
    let elsewhere = filed(
        &world,
        Some("flywheel"),
        "## What happens\n\nA fifth item is dropped.\n\n## Why\n\nAfter this it is refused.\n\n## Done when\n\n- [ ] Refused.",
    );
    for ticket in [both, elsewhere] {
        description_is(&world, Description::Ok, None);
        assert_eq!(world.run(ticket), done());
        assert_eq!(posts_on(&world, ticket), []);
    }
    assert_eq!(world.store.description_notes(Timestamp(0)).unwrap(), []);
}

/// A ticket yardd filed opens with its failure: it gets no note, and none
/// is counted.
#[test]
fn a_ticket_yardd_filed_gets_no_note() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("yardd"),
        "## Done when\n\n- [ ] The test passes.",
    );
    description_is(&world, Description::Both, None);
    assert_eq!(world.run(ticket), done());
    assert_eq!(posts_on(&world, ticket), []);
    assert_eq!(world.store.description_notes(Timestamp(0)).unwrap(), []);
}

/// D-86-1: a filer that is not a configured role (`unknown`, `owner`, a
/// role since removed) has its note sent to `[tickets] unknown_filer`, and
/// each note is counted under the filer stored on the ticket.
#[test]
fn a_filer_that_is_not_a_role_has_its_note_sent_to_the_unknown_filer() {
    let world = World::routed(unknown_filer_is("switchyard"));
    let unknown = filed(&world, None, "## Done when\n\n- [ ] Three items.");
    let owner = filed(&world, Some("owner"), "## Done when\n\n- [ ] Three items.");
    let removed = filed(
        &world,
        Some("designer"),
        "## Done when\n\n- [ ] Three items.",
    );
    assert_eq!(world.store.ticket(unknown).unwrap().filed_by, "unknown");
    for ticket in [unknown, owner, removed] {
        description_is(&world, Description::After, None);
        assert_eq!(world.run(ticket), done());
        let posts = posts_on(&world, ticket);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].addressee, "switchyard");
    }
    let mut counts = world.store.description_notes(Timestamp(0)).unwrap();
    counts.sort();
    assert_eq!(
        counts,
        [
            ("designer".to_string(), 1),
            ("owner".to_string(), 1),
            ("unknown".to_string(), 1)
        ]
    );
}

#[test]
fn the_repairs_of_a_failed_check_and_of_a_conflicting_merge_are_told_of_the_existing_work() {
    let branch = "fix/widget-count";
    // A failed local check sends the build back with the paragraph.
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(ticket), done());
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    assert!(builds[1].repair.is_some());
    for build in &builds {
        assert!(build.brief.contains(EXISTING_WORK), "{}", build.brief);
    }

    // A conflicting merge of main sends a fix job with it.
    let world = World::new();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    conflict_on(&world, "c1");
    conflict_in_widget(&world);
    world.run(ticket);
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].conflict.is_some());
    let told = format!("{EXISTING_WORK} (PR #1).");
    assert!(fixes[0].brief.contains(&told), "{}", fixes[0].brief);
}

/// An imported ticket's kept save is under its own branch, not the imported
/// one, and the close removes it all the same (parks.md section 3).
#[test]
fn closing_an_imported_ticket_removes_its_kept_save() {
    let world = World::new();
    world.git.fail_next_wip_saves(u32::MAX);
    world.git.keep_refused_saves();
    let ticket = world.moved(Moved {
        branch: Some("fix/widget-count".to_string()),
        ..Moved::default()
    });
    // A failed local check sends a build, whose job-end save is kept.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    assert_eq!(world.run(ticket), done());
    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().any(|event| event.payload["kept"] == true));
    assert_eq!(world.git.kept_saves(), []);
}

#[test]
fn a_moved_ticket_closed_before_its_first_claim_closes_the_pr_its_branch_already_has() {
    let world = World::new();
    let branch = "fix/widget-count";
    let existing = world
        .code_host
        .open_pr(&OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: REPO.to_string(),
            branch: branch.to_string(),
            head: sha("c0"),
            title: "Add the widget".to_string(),
            body: String::new(),
        })
        .unwrap();
    let ticket = world.moved(Moved {
        branch: Some(branch.to_string()),
        ..Moved::default()
    });
    world.append(
        ticket,
        &Event::CloseRequested {
            reason: "won't do.".to_string(),
            by: "surveyor".to_string(),
        },
    );

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.code_host.fetch_pr(REPO, existing).unwrap().state,
        PrState::Closed
    );
    // The imported branch is the one cleaned up, not yard/t-<n>.
    assert_eq!(world.git.deleted_branches(), [branch]);
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.pr_closed".to_string())
    );
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}

/// D-86-1 Q2: a missing or malformed `DESCRIPTION:` line reads as `ok`:
/// no note, and the warning is recorded on the pass's `questions.done`.
#[test]
fn a_description_line_that_does_not_read_sends_no_note_and_is_recorded() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("flywheel"),
        "## Done when\n\n- [ ] Three items.",
    );
    let warning = "no `DESCRIPTION:` line before the `yard-questions` block: read as ok";
    description_is(&world, Description::Ok, Some(warning));
    assert_eq!(world.run(ticket), done());
    assert_eq!(posts_on(&world, ticket), []);
    let asked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "questions.done")
        .unwrap();
    assert_eq!(asked.payload["description"], "ok");
    assert_eq!(asked.payload["warning"], warning);
}

/// A pass that asks questions parks on them as before, and its filer's
/// note goes in with the park.
#[test]
fn a_pass_with_questions_parks_and_still_sends_the_note() {
    let world = World::new();
    let ticket = filed(
        &world,
        Some("flywheel"),
        "## Done when\n\n- [ ] Three items.",
    );
    let output = JobOutput::Questions {
        questions: vec!["Refuse or drop a fifth item?".to_string()],
        description: Description::Problem,
        warning: None,
        estimate: None,
        split: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Questions);
    let notes: Vec<_> = posts_on(&world, ticket)
        .into_iter()
        .filter(|post| post.kind == PostKind::Post)
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
}

/// An owner answer recorded in a role's session reaches the brief while it
/// counts. Once the owner retracts it, the ticket is parked again on its
/// questions, and the brief of the build that runs after the next answer
/// does not carry it.
#[test]
fn a_retracted_owner_answer_is_absent_from_the_next_brief() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let questions = JobOutput::Questions {
        questions: vec!["Does the widget refuse a fifth item or drop it?".to_string()],
        description: Description::Ok,
        warning: None,
        estimate: None,
        split: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, questions);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    let said = "Drop it silently";
    let now = world.store.now();
    let unparked = |by: &str| {
        vec![
            Event::QuestionsAnswered { by: by.to_string() }
                .to_row()
                .unwrap(),
            ("unparked".to_string(), serde_json::json!({ "by": by })),
        ]
    };
    let decision = world
        .store
        .record_owner_answer(
            &yard::store::OwnerSaid {
                ticket: Some(ticket),
                topic: None,
                text: said,
                recorded_by: "surveyor",
                said_at: now,
            },
            |_| Ok(Vec::new()),
            |_| unparked("surveyor"),
        )
        .unwrap();
    let retraction = world
        .store
        .retract_decision(&decision.name(), "owner")
        .unwrap();
    assert_eq!(retraction.reparked, Some(ticket));
    // The park is the last record, so yardd launches nothing until a
    // role answers again.
    let rows = world.store.events(ticket).unwrap();
    let last = yard::store::last_record(&rows).unwrap();
    assert_eq!(
        (last.name.as_str(), &last.payload["reason"]),
        ("parked", &serde_json::json!("questions"))
    );

    let answer = "The widget refuses a fifth item with an error";
    world
        .store
        .record_answer(
            ticket,
            yard::store::DecisionKind::Role,
            "surveyor",
            answer,
            |_| Ok(Vec::new()),
            |_| unparked("surveyor"),
        )
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(build.brief.contains(answer));
    assert!(!build.brief.contains(said), "{}", build.brief);
}

/// A console answer the owner gave after an answer recorded in session
/// replaces it, and the brief carries the console answer in its place, not
/// neither.
#[test]
fn a_later_console_answer_is_carried_in_the_brief_in_place_of_the_session_answer() {
    use yard::store::{NewPost, PostKind};
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let questions = JobOutput::Questions {
        questions: vec!["Does the widget refuse a fifth item or drop it?".to_string()],
        description: Description::Ok,
        warning: None,
        estimate: None,
        split: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, questions);
    assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));

    let said = "Drop it silently";
    world
        .store
        .record_owner_said(&yard::store::OwnerSaid {
            ticket: Some(ticket),
            topic: None,
            text: said,
            recorded_by: "surveyor",
            said_at: world.store.now(),
        })
        .unwrap();
    world.clock.advance(std::time::Duration::from_millis(5));
    let body = r#"{"topic": "t", "keep_list": false, "title": "Refuse?", "context": [], "options": [{"key": "A", "label": "Refuse", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: body.into(),
        })
        .unwrap();
    world.clock.advance(std::time::Duration::from_millis(5));
    world
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A. Refuse it with an error".into(),
        })
        .unwrap();
    let by = "surveyor".to_string();
    append(&world, ticket, &Event::QuestionsAnswered { by });
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({ "by": "surveyor" }))
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build.brief.contains("A. Refuse it with an error"),
        "{}",
        build.brief
    );
    assert!(!build.brief.contains(said), "{}", build.brief);
}

/// t-1231: a running ticket at its CI wait, placed at the fix under the
/// `D-` id a decision post minted, runs a fix job whose brief carries the
/// post once.
#[test]
fn a_running_ticket_placed_at_fix_under_a_posted_decision_runs_a_fix_with_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    assert!(jobs_of(&world, JobKind::Fix).is_empty());

    use yard::store::NewPost;
    let text = "Run the fix job before the merge.";
    let post = world
        .store
        .new_post(&NewPost {
            sender: "flywheel".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Decision,
            ticket: Some(ticket),
            reply_to: None,
            body: text.into(),
        })
        .unwrap();
    let minted = world.store.mint_post_decision(&post).unwrap().name();
    assert_eq!(minted, format!("D-{}-1", ticket.0));
    append(
        &world,
        ticket,
        &Event::TicketPlaced {
            node: "fix".to_string(),
            by: "flywheel".to_string(),
            decision: minted,
            after_job: None,
        },
    );
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed),
        )
        .unwrap();
    world.run(ticket);

    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1, "{:?}", world.record(ticket));
    let brief = &fixes[0].brief;
    // The Amendments carry the post once, as its `P-` line; the placement's
    // section names the `D-` id and its text, and the minted row is not
    // carried a second time as an amendment.
    assert_eq!(
        brief
            .matches(&format!("- P-{} by flywheel: {text}", post.id))
            .count(),
        1,
        "{brief}"
    );
    assert!(!brief.contains("- D-1-1"), "{brief}");
    assert!(
        brief.contains(&format!("under decision D-1-1: {text}")),
        "{brief}"
    );
}
