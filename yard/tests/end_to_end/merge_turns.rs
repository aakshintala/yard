use super::*;

/// Losing this result used to waste a completed check (or accept a check
/// against stale main). Stage a dead pass after the check finished on its
/// temporary merge, before its result was collected.
#[test]
fn a_temporary_merge_check_is_collected_without_remerging_unless_the_base_moved() {
    for moved in [false, true] {
        let world = World::new();
        let blocker = world.ticket(TicketKind::Task, &[]);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let repo = repo_of(&world, ticket);
        world
            .store
            .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
            .unwrap();
        let outcome = merge_checked(&world).run(ticket).unwrap().outcome;
        assert!(waits_on_merge_lock(&outcome, &repo, blocker), "{outcome:?}");
        world
            .store
            .release_merge_lock(&repo, blocker, "blocker")
            .unwrap();
        let pushed = pushed_head(&world, ticket);
        let worktree = world.worktree(ticket);
        // The serial turn can expire during git work, before there is an
        // unread check to recover. Queued tickets are not inputs to its tree.
        assert_eq!(
            world
                .store
                .take_merge_lock(&repo, ticket, "lane-a", MERGE_LOCK)
                .unwrap(),
            None
        );
        assert_eq!(
            world
                .store
                .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
                .unwrap(),
            Some(ticket)
        );
        let clock = world.clock.clone();
        world
            .git
            .on_merge_main(move || clock.advance(MERGE_LOCK + Duration::from_secs(1)));
        world
            .git
            .set_merge_main(MergeMain::Merged(sha("temporary-merge")));
        world
            .git
            .set_parents("temporary-merge", &[&pushed, "base-before"]);
        world.code_host.queue_base_heads(&["base-before"]);
        let jobs = Hooked {
            inner: &world.jobs,
            started: &|_| Ok(()),
            wait: &|| panic!("pass interrupted before collecting the merge check"),
        };
        let conductor = Conductor {
            jobs: &jobs,
            ..merge_checked(&world)
        };
        let interrupted =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| conductor.run(ticket)));
        assert!(interrupted.is_err());
        world.git.on_merge_main(|| {});
        let unread = world
            .store
            .unfinished_job(ticket, JobKind::Check)
            .unwrap()
            .unwrap();
        assert_eq!(unread.commit, Some(sha("temporary-merge")));
        // The fake's check is already finished; only the store has not read it.
        assert_eq!(
            world
                .jobs
                .wait(&JobHandle(unread.handle.clone().unwrap()))
                .unwrap(),
            JobState::Succeeded
        );
        assert_eq!(
            world.git.current_head(&worktree).unwrap(),
            sha("temporary-merge")
        );
        assert_eq!(merge_checks(&world).len(), 1);
        let inputs = world.store.events(ticket).unwrap();
        let input = inputs
            .iter()
            .rev()
            .find(|event| event.name == "merge_check.assumed")
            .unwrap();
        let input = Event::from_row(input).unwrap();
        assert!(
            matches!(input, Event::MergeCheckAssumed { head, main: Some(main), commit, tree, assumed_tree: Some(assumed), predecessors }
            if head == sha(&pushed) && main == sha("base-before")
                && commit == sha("temporary-merge") && tree == "tree-temporary-merge"
                && assumed == "tree-base-before" && predecessors.is_empty())
        );

        let base = if moved { "base-after" } else { "base-before" };
        world.code_host.queue_base_heads(&[base, base]);
        // Any re-merge, even with unchanged main, has another timestamp and
        // commit. This makes deleting `resuming` discard the original job.
        world
            .git
            .set_merge_main(MergeMain::Merged(sha("replacement-merge")));
        world.git.set_parents("replacement-merge", &[&pushed, base]);
        let observed = Cell::new(false);
        let read = || {
            assert_eq!(
                world.git.current_head(&worktree).unwrap(),
                sha(if moved {
                    "replacement-merge"
                } else {
                    "temporary-merge"
                })
            );
            observed.set(true);
            Ok(())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &|_| Ok(()),
            wait: &read,
        };
        let conductor = Conductor {
            jobs: &jobs,
            ..merge_checked(&world)
        };
        assert_eq!(conductor.run(ticket).unwrap().outcome, Outcome::Done);
        assert!(observed.get());
        let collected = world
            .store
            .jobs(ticket)
            .unwrap()
            .into_iter()
            .find(|job| job.id == unread.id)
            .unwrap();
        assert!(collected.ended_at.is_some());
        if moved {
            assert_eq!(collected.state, Some(JobState::Failed));
            assert!(
                collected
                    .log
                    .unwrap()
                    .contains("discarded: started on temporary-merge, not replacement-merge")
            );
            assert_eq!(merge_checks(&world).len(), 2);
        } else {
            assert_eq!(collected.state, Some(JobState::Succeeded));
            assert_eq!(merge_checks(&world).len(), 1);
        }
        assert_eq!(world.git.current_head(&worktree).unwrap(), sha(&pushed));
        assert!(world.record(ticket).contains(&"merge.done".to_string()));
    }
}

/// A pass on one assumed base must not answer another, even when the
/// checked commit, checked tree, pushed head and main commit are unchanged.
#[test]
fn a_merge_receipt_is_not_reused_on_a_different_assumed_tree() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_parents("m1", &["head", "main1"]);
    world.git.set_tree("main1", "assumed-before");
    world.code_host.queue_base_heads(&["b1", "b2"]);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let jobs = Hooked {
        inner: &world.jobs,
        started: &|kind| {
            if matches!(kind, JobKind::Build | JobKind::Fix) {
                world.git.touch();
            }
            Ok(())
        },
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        jobs: &jobs,
        ..merge_checked(&world)
    };
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait { .. }
    ));
    assert_eq!(merge_checks(&world).len(), 1);
    // Fake a different assumed tree under the same names to isolate this
    // receipt input: main's commit alone cannot distinguish these attempts.
    world.git.set_tree("main1", "assumed-after");
    world.code_host.queue_base_heads(&["b2", "b2"]);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(merge_checks(&world).len(), 2);
}

/// A local merge check on the pushed head is resumed, not mistaken for an
/// unrelated remote host check after the pass is interrupted.
#[test]
fn a_running_local_merge_check_is_not_discarded_as_a_host_check() {
    let world = World::new();
    let blocker = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.git.set_changed_paths(&["yard/src/lib.rs"]);
    let configure = |conductor: &mut Conductor<'_>| {
        conductor.repo_mut().host_checks = vec![yard::config::HostCheck {
            name: "macos".into(),
            host: "mac".into(),
            paths: vec![Glob::parse("app/**").unwrap()],
            command: "check-app".into(),
            after: None,
        }];
    };
    world
        .store
        .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
        .unwrap();
    let mut conductor = merge_checked(&world);
    configure(&mut conductor);
    assert!(waits_on_merge_lock(
        &conductor.run(ticket).unwrap().outcome,
        &repo,
        blocker
    ));
    world
        .store
        .release_merge_lock(&repo, blocker, "blocker")
        .unwrap();
    let pushed = sha(&pushed_head(&world, ticket));
    world.git.set_merge_main(MergeMain::UpToDate);
    let jobs = Hooked {
        inner: &world.jobs,
        started: &|_| Ok(()),
        wait: &|| panic!("pass interrupted before collecting the merge check"),
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..merge_checked(&world)
    };
    configure(&mut conductor);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| conductor.run(ticket))).is_err()
    );
    let unread = world
        .store
        .unfinished_job(ticket, JobKind::Check)
        .unwrap()
        .unwrap();
    assert_eq!(unread.commit, Some(pushed));
    assert_eq!(merge_checks(&world).len(), 1);
    let mut resumed = merge_checked(&world);
    configure(&mut resumed);
    assert_eq!(resumed.run(ticket).unwrap().outcome, Outcome::Done);
    let collected = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .find(|job| job.id == unread.id)
        .unwrap();
    assert_eq!(collected.state, Some(JobState::Succeeded));
    assert_eq!(
        merge_checks(&world).len(),
        1,
        "the local merge check ran again"
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// A full build slot on one host must not hold another host's merge turn.
#[test]
fn a_merge_check_waiting_for_a_build_slot_yields_to_another_host() {
    use yard::conductor::OtherHosts;
    use yard::ports::job_runner::{Fill, Pick};
    use yard::service::gate::{BuildSlots, Gated, Starts};

    struct Nonblocking<'a> {
        inner: &'a dyn JobRunner,
        asked: Cell<bool>,
    }
    impl JobRunner for Nonblocking<'_> {
        fn pick(&self, spec: &JobSpec) -> Option<Pick> {
            self.inner.pick(spec)
        }
        fn check_command(&self) -> Option<Vec<String>> {
            self.inner.check_command()
        }
        fn reads_result(&self, kind: JobKind) -> bool {
            self.inner.reads_result(kind)
        }
        fn start(&self, _key: &str, _spec: &JobSpec) -> Result<JobHandle, PortError> {
            panic!("merge checks must supply a nonblocking slot bound")
        }
        fn start_filled(
            &self,
            key: &str,
            spec: &JobSpec,
            bound: Option<Duration>,
            fill: &Fill,
        ) -> Result<JobHandle, PortError> {
            assert_eq!(bound, Some(Duration::ZERO));
            self.asked.set(true);
            self.inner.start_filled(key, spec, bound, fill)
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
        fn slot(&self, key: &str) -> Option<u32> {
            self.inner.slot(key)
        }
        fn keep_slot(&self, host: &str, spec: &JobSpec) -> Option<bool> {
            self.inner.keep_slot(host, spec)
        }
    }

    struct Host<'a> {
        git: &'a dyn Git,
        jobs: &'a dyn JobRunner,
    }
    impl OtherHosts for Host<'_> {
        fn on_host(
            &self,
            _host: &str,
            _check: &str,
            run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
        ) -> Result<(), PortError> {
            run(self.git, self.jobs);
            Ok(())
        }
    }

    for host_check in [false, true] {
        let world = World::new();
        let blocker = world.ticket(TicketKind::Task, &[]);
        let first = world.ticket(TicketKind::Task, &[]);
        let second = world.ticket(TicketKind::Task, &[]);
        let repo = repo_of(&world, first);
        world
            .store
            .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
            .unwrap();
        for id in [first, second] {
            let outcome = merge_checked(&world).run(id).unwrap().outcome;
            assert!(waits_on_merge_lock(&outcome, &repo, blocker), "{outcome:?}");
        }
        world
            .store
            .release_merge_lock(&repo, blocker, "blocker")
            .unwrap();
        let slots = BuildSlots::new(1);
        slots.reserve("another-build", None);
        let starts = Starts::default();
        let jobs = Gated {
            jobs: &world.jobs,
            slots: &slots,
            review_slots: None,
            starts: &starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| Default::default(),
            store: &world.store,
            holder: "lane-a",
            lease: LEASE,
            queue: Duration::from_secs(30),
            retry: LEASE,
            spend_factor: yard::config::Limits::DEFAULT.spend_factor,
            host_check: host_check.then_some(("platform", "check-host")),
            paused: &|| None,
        };
        checkout(&world, first);
        let host_git = FakeGit::new();
        let nonblocking = Nonblocking {
            inner: &jobs,
            asked: Cell::new(false),
        };
        let host = Host {
            git: &host_git,
            jobs: &nonblocking,
        };
        let mut conductor = merge_checked(&world);
        if host_check {
            world.git.set_changed_paths(&["platform/code"]);
            conductor.repo_mut().host_checks = vec![yard::config::HostCheck {
                name: "platform".into(),
                host: "check-host".into(),
                paths: vec![Glob::parse("platform/**").unwrap()],
                command: "check-platform".into(),
                after: None,
            }];
            conductor.others = Some(&host);
        } else {
            conductor.jobs = &nonblocking;
        }
        let outcome = conductor.run(first).unwrap().outcome;
        assert!(nonblocking.asked.get());
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    step: Step::Merge,
                    on: _
                }
            ),
            "{outcome:?}"
        );
        let reserved = world
            .store
            .unfinished_job(first, JobKind::Check)
            .unwrap()
            .unwrap();
        assert!(reserved.handle.is_none());
        checkout(&world, second);
        let mut other = merge_checked(&world);
        other.host = "other-host".to_string();
        assert_eq!(other.run(second).unwrap().outcome, Outcome::Done);
        assert_eq!(slots.in_use(), 1);
        slots.free_key("another-build");
        checkout(&world, first);
        assert_eq!(conductor.run(first).unwrap().outcome, Outcome::Done);
    }
}

// FakeGit has one checkout; restore each lane's head when switching tickets.
fn checkout(world: &World, id: TicketId) {
    let events = world.store.events(id).unwrap();
    if let Some(event) = events.iter().rev().find(|event| event.name == "push.done") {
        world
            .git
            .set_head(sha(event.payload["commit"].as_str().unwrap()));
    }
}

/// Later passes and a replacement claim must not starve an earlier ticket.
#[test]
fn merge_waiters_keep_their_order_across_passes_and_claim_changes() {
    let world = World::new();
    let blocker = world.ticket(TicketKind::Task, &[]);
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let third = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    world
        .store
        .take_merge_lock(&repo, blocker, "blocker", MERGE_LOCK)
        .unwrap();
    for id in [first, second, third] {
        let outcome = merge_checked(&world).run(id).unwrap().outcome;
        assert!(waits_on_merge_lock(&outcome, &repo, blocker), "{outcome:?}");
    }
    world.store.release_claim(first, "lane-a").unwrap();
    world.store.claim(first, "replacement", LEASE).unwrap();
    world
        .store
        .release_merge_lock(&repo, blocker, "blocker")
        .unwrap();
    for _ in 0..3 {
        for id in [third, second] {
            checkout(&world, id);
            let outcome = merge_checked(&world).run(id).unwrap().outcome;
            assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
        }
    }
    checkout(&world, first);
    assert_eq!(
        drive_with(&world, &merge_checked_as(&world, "replacement"), first),
        Outcome::Done
    );
    checkout(&world, third);
    let outcome = merge_checked(&world).run(third).unwrap().outcome;
    assert!(waits_on_merge_lock(&outcome, &repo, second), "{outcome:?}");
    checkout(&world, second);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), second),
        Outcome::Done
    );
    checkout(&world, third);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), third),
        Outcome::Done
    );
}

/// A check that finished as its pass lost the claim must be collected before
/// the next waiter starts another merge check: otherwise finished work stalls.
#[test]
fn an_unread_merge_check_keeps_its_turn_after_the_pass_loses_its_claim() {
    let world = World::new();
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    let started = |kind| {
        if kind == JobKind::Check && world.jobs.started().last().unwrap().command.is_some() {
            assert_eq!(
                world
                    .store
                    .take_merge_lock(&repo, second, "later", MERGE_LOCK)
                    .unwrap(),
                Some(first)
            );
            world.clock.advance(LEASE);
            world.store.claim(first, "replacement", LEASE).unwrap();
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
        ..merge_checked(&world)
    };
    let outcome = conductor.run(first).unwrap().outcome;
    assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
    let unread = world
        .store
        .unfinished_job(first, JobKind::Check)
        .unwrap()
        .unwrap();
    let checks = merge_checks(&world).len();
    let checked_head = world
        .git
        .current_head(&world.git.worktree(REPO, first).unwrap())
        .unwrap();
    let outcome = merge_checked(&world).run(second).unwrap().outcome;
    assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
    assert_eq!(merge_checks(&world).len(), checks);
    world.git.set_head(checked_head);
    let events = world.store.events(first).unwrap();
    let pr = events
        .iter()
        .find(|event| event.name == "open_pr.done")
        .unwrap();
    let pushed = events
        .iter()
        .rev()
        .find(|event| event.name == "push.done")
        .unwrap();
    world
        .code_host
        .set_pr(
            PrNumber(pr.payload["pr"].as_i64().unwrap()),
            FakeCodeHost::snapshot(
                &sha(pushed.payload["commit"].as_str().unwrap()),
                CheckState::Passed,
            ),
        )
        .unwrap();
    assert_eq!(
        merge_checked_as(&world, "replacement")
            .run(first)
            .unwrap()
            .outcome,
        Outcome::Done
    );
    let collected = world
        .store
        .jobs(first)
        .unwrap()
        .into_iter()
        .find(|job| job.id == unread.id)
        .unwrap();
    assert_eq!(collected.state, Some(JobState::Succeeded));
    assert!(collected.ended_at.is_some());
    assert_eq!(merge_checks(&world).len(), checks);
    checkout(&world, second);
    assert_eq!(
        merge_checked(&world).run(second).unwrap().outcome,
        Outcome::Done
    );
}
