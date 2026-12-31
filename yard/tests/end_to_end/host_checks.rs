//! A repo's `host_checks`: a check that runs on a named host before the
//! merge, for a ticket built elsewhere whose diff touches given paths
//! (repos.md section 2, t-917).

use super::check_failures::local_failure;
use super::receipts::jobs_of;
use super::*;
use crate::hermetic;
use yard::StoreConfig;
use yard::conductor::OtherHosts;
use yard::config::HostCheck;
use yard::store::StoreError;

/// The mac host, as the pass reaches it: its own git and job runner, or a
/// host that does not answer, or one whose build slot is taken.
struct Mac {
    git: FakeGit,
    jobs: FakeJobRunner,
    down: Cell<bool>,
    out_of_fleet: Cell<bool>,
    queued: Cell<bool>,
    reached: Cell<u32>,
}

impl Mac {
    fn new() -> Mac {
        Mac {
            git: FakeGit::new(),
            jobs: FakeJobRunner::new(),
            down: Cell::new(false),
            out_of_fleet: Cell::new(false),
            queued: Cell::new(false),
            reached: Cell::new(0),
        }
    }

    /// The host check jobs that ran on the mac.
    fn checks(&self) -> Vec<JobSpec> {
        self.jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Check)
            .collect()
    }
}

impl OtherHosts for Mac {
    fn on_host(
        &self,
        host: &str,
        check: &str,
        run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError> {
        assert_eq!(host, "mac");
        assert!(matches!(check, "macos" | "ios" | ""), "{check}");
        self.reached.set(self.reached.get() + 1);
        if self.down.get() || self.out_of_fleet.get() {
            return Err(PortError::HostDown {
                host: host.to_string(),
            });
        }
        if self.queued.get() {
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: Duration::from_secs(30),
                message: "queued: 1 of 1 job slots are taken".to_string(),
                held_by: yard::ports::HeldBy::Port,
            });
        }
        run(&self.git, &self.jobs);
        Ok(())
    }

    fn in_fleet(&self, _host: &str) -> bool {
        !self.out_of_fleet.get()
    }
}

fn macos() -> HostCheck {
    HostCheck {
        name: "macos".to_string(),
        host: "mac".to_string(),
        paths: vec![
            Glob::parse("app/**").unwrap(),
            Glob::parse("Cargo.lock").unwrap(),
        ],
        command: "cd app && cargo test".to_string(),
        after: None,
    }
}

/// The world's conductor, built on `host`, with the macOS host check and
/// the mac reached through `mac`.
fn checked_on<'a>(world: &'a World, mac: &'a Mac, host: &str) -> Conductor<'a> {
    let mut conductor = world.conductor("lane-a");
    conductor.host = host.to_string();
    conductor.repo_mut().host_checks = vec![macos()];
    conductor.others = Some(mac);
    conductor
}

/// A ticket built on a Linux host that changes `app/` runs the check on
/// the mac, in a checkout of the pushed head there, before its merge; its
/// receipt keys on the head and base, so a later pass does not run it
/// again.
#[test]
fn an_app_change_built_on_linux_runs_the_host_check_on_the_mac_before_the_merge() {
    let world = World::new();
    let mac = Mac::new();
    world
        .git
        .set_changed_paths(&["app/Sources/View.swift", "yard/src/lib.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    assert_eq!(outcome, Outcome::Done);
    let checks = mac.checks();
    assert_eq!(checks.len(), 1, "{checks:?}");
    let command = checks[0].command.as_ref().unwrap();
    assert!(
        format!("{command:?}").contains("cd app && cargo test"),
        "{command:?}"
    );
    // The check ran on a scratch checkout of the pushed head on the mac, and
    // not among the ticket's own host's jobs.
    let pushed = world.git.pushed().last().unwrap().clone();
    assert_eq!(mac.git.scratched(), [pushed]);
    assert!(
        jobs_of(&world, JobKind::Check)
            .iter()
            .all(|spec| spec.command.is_none()),
        "{:?}",
        jobs_of(&world, JobKind::Check)
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// The check runs beside the CI wait, not after it: a head whose CI is
/// still pending has its host check run, and the merge once CI passes
/// takes its receipt and does not run it again.
#[test]
fn the_host_check_runs_during_the_ci_wait_and_the_merge_takes_its_receipt() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");

    let outcome = conductor.run(ticket).unwrap().outcome;
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(mac.checks().len(), 1);

    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1, "run again at the merge");
}

/// Queue tracking reuses a recent read, but refreshes after a long host check.
#[test]
fn ci_wait_refreshes_only_after_a_long_host_check() {
    struct TimedMac<'a> {
        mac: &'a Mac,
        clock: &'a FakeClock,
        duration: Duration,
    }
    impl OtherHosts for TimedMac<'_> {
        fn on_host(
            &self,
            host: &str,
            check: &str,
            run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
        ) -> Result<(), PortError> {
            self.mac.on_host(host, check, run)?;
            self.clock.advance(self.duration);
            Ok(())
        }
    }
    for (duration, expected_reads) in [
        (Duration::ZERO, 1),
        (Duration::from_millis(9_999), 1),
        (Duration::from_secs(10), 2),
    ] {
        let world = World::new();
        let mac = Mac::new();
        world.git.set_changed_paths(&["app/Sources/View.swift"]);
        world.code_host.open_with(CheckState::Pending);
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.run(ticket);
        let timed = TimedMac {
            mac: &mac,
            clock: &world.clock,
            duration,
        };
        let mut conductor = checked_on(&world, &mac, "test-host");
        conductor.others = Some(&timed);
        let before = world.code_host.pr_reads();
        assert_eq!(
            conductor.run(ticket).unwrap().outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending,
            }
        );
        assert_eq!(mac.checks().len(), 1);
        assert_eq!(
            world.code_host.pr_reads() - before,
            expected_reads,
            "{duration:?}"
        );
    }
}

/// A reload while a host check runs must stop further PR reads.
#[test]
fn enabling_access_only_during_host_check_stops_further_pr_reads() {
    struct ReloadDuringCheck<'a> {
        mac: &'a Mac,
        github: &'a FakeCodeHost,
        clock: &'a FakeClock,
        access: &'a Cell<bool>,
        reads_at_reload: &'a Cell<u32>,
    }
    impl OtherHosts for ReloadDuringCheck<'_> {
        fn on_host(
            &self,
            host: &str,
            check: &str,
            run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
        ) -> Result<(), PortError> {
            self.mac.on_host(host, check, run)?;
            self.clock.advance(Duration::from_secs(10));
            self.reads_at_reload.set(self.github.pr_reads());
            self.access.set(true);
            Ok(())
        }
    }
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let access = Cell::new(false);
    let reads = Cell::new(0);
    let reload = ReloadDuringCheck {
        mac: &mac,
        github: &world.code_host,
        clock: &world.clock,
        access: &access,
        reads_at_reload: &reads,
    };
    let mut conductor = checked_on(&world, &mac, "test-host");
    let initial = conductor.config.clone();
    let fresh = || {
        let mut config = (*initial).clone();
        if access.get() {
            let repo: yard::config::Repo =
                toml::from_str("base_branch = 'main'\naccess_only = true\n").unwrap();
            config.repos.insert("example/widgets".to_string(), repo);
        }
        Arc::new(config)
    };
    conductor.fresh = Some(&fresh);
    conductor.others = Some(&reload);
    conductor.run(ticket).unwrap();
    assert_eq!(mac.checks().len(), 1);
    assert!(access.get());
    assert_eq!(
        world.code_host.pr_reads(),
        reads.get(),
        "no PR read after access_only takes effect"
    );
}

/// A ticket that is to move reaches no other host for a check that is due:
/// its pass stops there for `yardd` to move it (parks.md section 3).
#[test]
fn a_yielding_ticket_starts_no_host_check() {
    struct Moving;
    impl OtherHosts for Moving {
        fn on_host(
            &self,
            _host: &str,
            _check: &str,
            _run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
        ) -> Result<(), PortError> {
            panic!("the host check was started");
        }

        fn yields(&self, _ticket: TicketId) -> Result<bool, StoreError> {
            Ok(true)
        }
    }
    let world = World::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    // To the CI wait with no host check, so the next pass has only that due.
    world.run(ticket);
    let mac = Mac::new();
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.others = Some(&Moving);

    let outcome = conductor.run(ticket).unwrap().outcome;

    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::Moving
        }
    );
}

/// Checks starting while a long host check runs end the queue stretch in that
/// same pass, before the fix can cancel another ticket's runs.
#[test]
fn a_host_check_does_not_leave_a_started_ci_check_queued() {
    struct Starting<'a> {
        mac: &'a Mac,
        github: &'a FakeCodeHost,
        clock: &'a FakeClock,
    }
    impl OtherHosts for Starting<'_> {
        fn on_host(
            &self,
            host: &str,
            check: &str,
            run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
        ) -> Result<(), PortError> {
            let mut running = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
            running.checks[0].queued = false;
            self.github.set_pr(PrNumber(1), running).unwrap();
            self.mac.on_host(host, check, run)?;
            self.clock.advance(Duration::from_secs(10));
            Ok(())
        }
    }
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let mut queued = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    queued.checks[0].queued = true;
    world.code_host.set_pr(PrNumber(1), queued).unwrap();
    world.run(ticket);
    assert!(yard::conductor::checks_queued(&world.store, ticket).unwrap());

    let starting = Starting {
        mac: &mac,
        github: &world.code_host,
        clock: &world.clock,
    };
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.others = Some(&starting);
    conductor.run(ticket).unwrap();
    assert_eq!(mac.checks().len(), 1);
    assert!(!yard::conductor::checks_queued(&world.store, ticket).unwrap());
}

/// A CI dependency avoids spending the Mac slot while the named check is
/// pending, but does not wait for unrelated CI to finish.
#[test]
fn a_host_check_waits_for_its_named_ci_check() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.repo_mut().host_checks[0].after = Some("ci".into());
    let retakes = Cell::new(0);
    let retake = || {
        retakes.set(retakes.get() + 1);
        Ok(true)
    };
    conductor.retake = Some(&retake);
    assert_eq!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert!(mac.checks().is_empty());
    assert!(mac.git.scratched().is_empty());
    assert!(
        !world
            .record(ticket)
            .contains(&"host_check.worktree_made".to_string())
    );
    let before = retakes.get();
    assert_eq!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(retakes.get(), before, "waiting on CI retook the lane");
    let pushed = world.git.pushed().last().unwrap().clone();
    // A newer rerun still pending must not inherit an older pass.
    let mut rerun = FakeCodeHost::snapshot(&pushed, CheckState::Pending);
    rerun.checks.push(
        FakeCodeHost::snapshot(&pushed, CheckState::Passed)
            .checks
            .remove(0),
    );
    world.code_host.set_pr(PrNumber(1), rerun).unwrap();
    conductor.run(ticket).unwrap();
    assert!(mac.checks().is_empty());
    assert_eq!(retakes.get(), before);
    // GitHub can return matching entries in either order.
    let mut reverse = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
    reverse.checks.push(
        FakeCodeHost::snapshot(&pushed, CheckState::Pending)
            .checks
            .remove(0),
    );
    world.code_host.set_pr(PrNumber(1), reverse).unwrap();
    conductor.run(ticket).unwrap();
    assert!(mac.checks().is_empty());
    assert_eq!(retakes.get(), before);
    let mut snapshot = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
    let mut other = snapshot.checks[0].clone();
    other.name = "other".into();
    other.state = CheckState::Pending;
    other.conclusion = None;
    snapshot.checks.push(other);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    assert_eq!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(mac.checks().len(), 1);
    assert!(retakes.get() > before);
    // Changing the dependency does not invalidate the existing receipt.
    conductor.repo_mut().host_checks[0].after = Some("not-reported".into());
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1);
}

/// A missing dependency cannot bypass the merge check or hold a green PR.
#[test]
fn a_missing_named_check_still_runs_the_host_check_at_merge() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.repo_mut().host_checks[0].after = Some("not-reported".into());
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// Skipped CI is sufficient; a stale head or failed CI is not.
#[test]
fn dependency_uses_the_pushed_head_and_accepts_skipped_ci() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.repo_mut().host_checks[0].after = Some("ci".into());
    conductor.run(ticket).unwrap();
    let pushed = world.git.pushed().last().unwrap().clone();
    let mut stale = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
    stale.head.0 = "old-head".into();
    world.code_host.set_pr(PrNumber(1), stale).unwrap();
    conductor.run(ticket).unwrap();
    assert!(mac.checks().is_empty());
    let mut skipped = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
    skipped.checks[0].conclusion = Some("skipped".into());
    let mut pending = skipped.checks[0].clone();
    pending.name = "other".into();
    pending.state = CheckState::Pending;
    pending.conclusion = None;
    skipped.checks.push(pending);
    world.code_host.set_pr(PrNumber(1), skipped).unwrap();
    conductor.run(ticket).unwrap();
    assert_eq!(mac.checks().len(), 1);
}

/// Failed CI goes through the ordinary repair path without using the Mac.
#[test]
fn a_failed_dependency_leaves_ci_repair_on_the_ticket_host() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.repo_mut().host_checks[0].after = Some("ci".into());
    conductor.run(ticket).unwrap();
    let pushed = world.git.pushed().last().unwrap().clone();
    for attempt in [1, 2] {
        world
            .code_host
            .set_pr(
                PrNumber(1),
                FakeCodeHost::snapshot_at(&pushed, CheckState::Failed, attempt),
            )
            .unwrap();
        conductor.run(ticket).unwrap();
    }
    assert!(mac.checks().is_empty());
    assert!(world.store.made_hosts(ticket).unwrap().is_empty());
    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
}

/// A queued host check cannot hide red CI, even when another ticket blocks
/// the eventual merge.
#[test]
fn red_ci_reaches_repair_with_an_unplaced_host_check_and_open_blocker() {
    let world = World::new();
    let mac = Mac::new();
    mac.queued.set(true);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let blocker = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");
    let _ = conductor.run(ticket).unwrap();
    world.store.block(ticket, blocker).unwrap();
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&pushed, CheckState::Failed, 1),
        )
        .unwrap();
    let _ = conductor.run(ticket).unwrap();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&pushed, CheckState::Failed, 2),
        )
        .unwrap();
    let _ = conductor.run(ticket).unwrap();
    let record = world.record(ticket);
    assert!(record.contains(&"wait_ci.failed".to_string()), "{record:?}");
    assert!(record.contains(&"fix.done".to_string()), "{record:?}");
    assert!(!record.contains(&"merge.done".to_string()), "{record:?}");
}

/// A pass that only reads pending checks never takes the ticket's lane back;
/// one with a host check due does before the mac is reached, and one whose
/// checks failed before its fix job starts (worker.md section 6a, t-1808).
#[test]
fn a_pass_takes_its_lane_back_before_work_and_not_to_read_pending_checks() {
    let world = World::new();
    let mac = Mac::new();
    mac.queued.set(true);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let _ = checked_on(&world, &mac, "test-host").run(ticket).unwrap();
    mac.queued.set(false);

    // Each call: how often the mac had been reached and how many fix jobs
    // had started by then.
    let fixes = || jobs_of(&world, JobKind::Fix).len();
    let calls = std::cell::RefCell::new(Vec::new());
    let retake = || {
        calls.borrow_mut().push((mac.reached.get(), fixes()));
        Ok(true)
    };
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.retake = Some(&retake);

    let reached = mac.reached.get();
    let _ = conductor.run(ticket).unwrap();
    assert_eq!(calls.take().first(), Some(&(reached, 0)));
    assert_eq!(mac.checks().len(), 1);

    // The check has its receipt: the pass reads GitHub and nothing else.
    let outcome = conductor.run(ticket).unwrap().outcome;
    let on = Wait::ChecksPending;
    let step = Step::WaitCi;
    assert_eq!(outcome, Outcome::Wait { step, on });
    assert_eq!(calls.take(), []);

    let pushed = world.git.pushed().last().unwrap().clone();
    for attempt in [1, 2] {
        let failed = FakeCodeHost::snapshot_at(&pushed, CheckState::Failed, attempt);
        world.code_host.set_pr(PrNumber(1), failed).unwrap();
        let _ = conductor.run(ticket).unwrap();
    }
    assert_eq!(calls.take().first().map(|call| call.1), Some(0));
    assert!(fixes() > 0);
}

/// A blocker added after the PR was opened holds its merge until removed.
#[test]
fn a_blocker_added_after_the_pr_holds_only_its_merge() {
    let world = World::new();
    let mac = Mac::new();
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let blocker = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");
    let _ = conductor.run(ticket).unwrap();
    world.store.block(ticket, blocker).unwrap();
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Merge,
                on: Wait::Blockers(_)
            }
        ),
        "{outcome:?}"
    );
    assert!(world.record(ticket).contains(&"wait_ci.done".to_string()));
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    world.store.unblock(ticket, blocker).unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// What the check applies to is the pushed head's own diff, not the worktree's:
/// a worktree that has moved off the push, with no app change at its head,
/// still gets the check for a push that changed `app/` (F-4594).
#[test]
fn the_host_check_is_due_by_the_pushed_heads_diff_not_the_worktrees() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["yard/src/lib.rs"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    // Driven to the CI wait by a conductor that names no host check.
    world.run(ticket);
    assert_eq!(mac.reached.get(), 0);
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .git
        .set_pushed_paths_of(&pushed, &["app/Sources/View.swift"]);
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(mac.checks().len(), 1);
}

/// A pass that finds its host check still running on the mac adopts it: the
/// scratch checkout it uses is not put at the commit and cleaned again
/// (F-4595).
#[test]
fn a_host_check_still_running_is_adopted_without_a_new_checkout() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");
    mac.jobs.fail_next_wait(|| {});

    assert!(conductor.run(ticket).is_err());
    assert_eq!(mac.git.scratched().len(), 1);

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.git.scratched().len(), 1, "checked out again");
    assert_eq!(mac.checks().len(), 1, "started again");
}

/// A started check is adopted even if its CI dependency becomes pending.
#[test]
fn a_running_gated_check_is_adopted_when_ci_is_pending() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.repo_mut().host_checks[0].after = Some("ci".into());
    conductor.run(ticket).unwrap();
    let pushed = world.git.pushed().last().unwrap().clone();
    let mut snapshot = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
    let mut other = FakeCodeHost::snapshot(&pushed, CheckState::Pending)
        .checks
        .remove(0);
    other.name = "other".into();
    snapshot.checks.push(other);
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    mac.jobs.fail_next_wait(|| {});
    assert!(conductor.run(ticket).is_err());
    assert_eq!(mac.checks().len(), 1);
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Pending),
        )
        .unwrap();
    assert_eq!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(mac.checks().len(), 1, "started again");
    assert_eq!(mac.git.scratched().len(), 1, "checked out again");
    assert!(
        world
            .store
            .unfinished_job(ticket, JobKind::Check)
            .unwrap()
            .is_none(),
        "the running job was not adopted while CI was pending"
    );
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        mac.checks().len(),
        1,
        "the adopted result did not leave a receipt"
    );
}

/// A running check must never supply a receipt for another check on its host.
#[test]
fn two_checks_on_one_host_adopt_only_the_running_check() {
    for gated_first in [true, false] {
        let world = World::new();
        let mac = Mac::new();
        world.git.set_changed_paths(&["app/Sources/View.swift"]);
        world.code_host.open_with(CheckState::Pending);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let mut conductor = checked_on(&world, &mac, "test-host");
        let gated = HostCheck {
            name: "ios".into(),
            command: "gated command".into(),
            after: Some("ci".into()),
            ..macos()
        };
        conductor.repo_mut().host_checks = if gated_first {
            vec![gated, macos()]
        } else {
            vec![macos(), gated]
        };
        mac.jobs.fail_next_wait(|| {});
        assert!(conductor.run(ticket).is_err());
        assert_eq!(mac.checks().len(), 1);
        assert_eq!(
            conductor.run(ticket).unwrap().outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::ChecksPending
            }
        );
        assert_eq!(
            mac.checks().len(),
            1,
            "gated check started or running check restarted"
        );
        let pushed = world.git.pushed().last().unwrap().clone();
        world
            .code_host
            .set_pr(
                PrNumber(1),
                FakeCodeHost::snapshot(&pushed, CheckState::Passed),
            )
            .unwrap();
        assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
        let checks = mac.checks();
        assert_eq!(checks.len(), 2, "both distinct checks must run");
        assert!(format!("{:?}", checks[1].command).contains("gated command"));
    }
}

/// A pre-upgrade job with no identity cannot be credited to an arbitrary
/// one of two checks on the same host.
#[test]
fn an_ambiguous_legacy_host_check_is_stopped_and_checked_again() {
    let (world, path) = world_on_file("ambiguous-host-check");
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = checked_on(&world, &mac, "test-host");
    let gated = HostCheck {
        name: "ios".into(),
        command: "gated command".into(),
        after: Some("ci".into()),
        ..macos()
    };
    conductor.repo_mut().host_checks = vec![gated, macos()];
    mac.jobs.fail_next_wait(|| {});
    assert!(conductor.run(ticket).is_err());
    let job = world
        .store
        .unfinished_job(ticket, JobKind::Check)
        .unwrap()
        .unwrap();
    rusqlite::Connection::open(path)
        .unwrap()
        .execute("UPDATE jobs SET producer = NULL WHERE id = ?1", [job.id.0])
        .unwrap();
    assert_eq!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(mac.checks().len(), 2, "the ungated check must run afresh");
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        mac.checks().len(),
        3,
        "the gated check still needs its own run"
    );
}

/// A host check still running on an earlier head is stopped before the
/// scratch tree is put at the new head, never cleaned under it (F-4595).
#[test]
fn a_host_check_of_an_older_head_is_stopped_before_the_scratch_tree_moves() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");
    mac.jobs.fail_next_wait(|| {});
    assert!(conductor.run(ticket).is_err());
    let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (a, b) = (order.clone(), order.clone());
    mac.jobs.on_stop(move || a.lock().unwrap().push("stop"));
    mac.git
        .on_scratch(move || b.lock().unwrap().push("checkout"));
    let old = world
        .store
        .unfinished_job(ticket, JobKind::Check)
        .unwrap()
        .unwrap();
    let first = mac.git.scratched()[0].clone();
    // The check's unfinished job is of a head the push no longer holds.
    world
        .store
        .set_job_commit(old.id, &CommitSha("0ld0ld0ld0ld".to_string()))
        .unwrap();

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    assert!(
        mac.jobs.stopped().contains(&old.key),
        "{:?}",
        mac.jobs.stopped()
    );
    assert_eq!(mac.git.scratched(), [first.clone(), first]);
    // The old job ends before the tree moves, never after (D-917-6).
    assert_eq!(*order.lock().unwrap(), ["stop", "checkout"]);
}

/// The mac as `[hosts]` lists it, so a ticket can be marked for it.
fn mac_facts(why: Option<&str>) -> yard::conductor::HostFacts {
    yard::conductor::HostFacts {
        marks: [("mac".to_string(), why.map(str::to_string))].into(),
        kinds: Default::default(),
        only_marked: Default::default(),
    }
}

fn failing_mac() -> Mac {
    let mac = Mac::new();
    mac.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["app::opens_the_board"], &[]),
        "error[E0425]: cannot find value `board` in this scope",
    );
    mac
}

/// A mac whose host check also fails on the head with the first fix, which
/// is what marks the ticket for it.
fn failing_twice_mac() -> Mac {
    let mac = failing_mac();
    mac.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["app::another"], &[]),
        "error[E0425]: cannot find value `board` in this scope",
    );
    mac
}

/// The jobs that write the branch and were sent a failed check.
fn fixes_of(world: &World) -> Vec<JobSpec> {
    let mut jobs = jobs_of(world, JobKind::Fix);
    jobs.extend(jobs_of(world, JobKind::Build));
    jobs.retain(|spec| spec.brief.contains("ran on another host"));
    jobs
}

/// The first failure of a host check is fixed on the ticket's own host, from
/// the mac's output, and a fixed head that passes there merges unmarked.
#[test]
fn a_first_host_check_failure_is_fixed_where_the_ticket_is() {
    let world = World::new();
    let mac = Mac::new();
    mac.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["app::opens_the_board"], &[]),
        "error[E0425]: cannot find value `board` in this scope",
    );
    mac.jobs
        .script(JobKind::Check, JobState::Succeeded, local_failure(&[], &[]));
    world.git.set_changed_paths(&["Cargo.lock"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let facts = mac_facts(None);
    let read = || facts.clone();
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.hosts = Some(&read);

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    let fixes = fixes_of(&world);
    assert_eq!(fixes.len(), 1, "{:?}", world.record(ticket));
    let brief = &fixes[0].brief;
    for text in ["host check `macos`", "host `mac`", "may not reproduce"] {
        assert!(brief.contains(text), "{text}: {brief}");
    }
    let output = match &fixes[0].repair {
        Some(repair) => std::fs::read_to_string(&repair.log).unwrap(),
        None => brief.clone(),
    };
    assert!(output.contains("cannot find value `board`"), "{output}");
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
    assert_eq!(mac.checks().len(), 2);
}

/// The same check failing again after that fix marks the ticket for the mac,
/// whatever tests fail, and the next fix runs there. A pass stopped before
/// the first fix does not count the failure twice.
#[test]
fn a_second_host_check_failure_after_a_fix_moves_the_fix_round_to_the_mac() {
    let world = World::new();
    let mac = failing_twice_mac();
    world.git.set_changed_paths(&["Cargo.lock"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let facts = mac_facts(None);
    let read = || facts.clone();
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.hosts = Some(&read);
    // The pass stops at the fix job's start, after the failure is recorded.
    let stopped = Cell::new(false);
    let retake = || {
        let failed = world.record(ticket).contains(&"check.failed".to_string());
        if failed && !stopped.replace(true) {
            return Err(StoreError::NoTicket(ticket));
        }
        Ok(true)
    };
    conductor.retake = Some(&retake);
    assert!(conductor.run(ticket).is_err());
    assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);
    assert!(fixes_of(&world).is_empty());
    // The Linux CI routing already moved this unmarked ticket off the Mac.
    // A later failure of the same host check must still mark it back there.
    world
        .store
        .append_event(
            ticket,
            "placement.moved",
            &serde_json::json!({
                "from": "mac", "to": "test-host", "by": "yardd", "saved": "none", "why": "linux_ci"
            }),
        )
        .unwrap();
    conductor.retake = None;

    let outcome = drive_with(&world, &conductor, ticket);

    assert_eq!(fixes_of(&world).len(), 1);
    assert_eq!(mac.checks().len(), 2);
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::Build,
            on: Wait::Marked("mac".to_string()),
        }
    );
    let record = world.record(ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    assert!(!record.contains(&"merge.done".to_string()));
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().rfind(|e| e.name == "check.failed").unwrap();
    let pushed = world.git.pushed().last().unwrap().clone();
    assert_eq!(failed.payload["commit"], pushed.to_string());
    assert_eq!(yard::dispatcher::placed(&events), Some("mac"));
    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("mac")
    );
    assert!(world.code_host.squashes().is_empty());
}

/// A failed host check followed by a host-fit park can be rechecked on
/// that host without starting a model job; failure goes to repair.
#[test]
fn host_fit_recheck_runs_the_local_check_on_the_failed_host() {
    for fails_again in [false, true] {
        let world = World::new();
        let mac = failing_twice_mac();
        world.git.set_changed_paths(&["Cargo.lock"]);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let facts = mac_facts(None);
        let read = || facts.clone();
        let mut linux = checked_on(&world, &mac, "test-host");
        linux.hosts = Some(&read);
        assert!(matches!(
            drive_with(&world, &linux, ticket),
            Outcome::Wait {
                on: Wait::Marked(_),
                ..
            }
        ));

        let mut model = super::models_and_titles::entry("a-1", "a");
        model.harness = Some("claude".into());
        world
            .jobs
            .use_list(JobKind::Build, Tier::Normal, vec![model]);
        world.jobs.refuse_harness(&["claude"]);
        let mut on_mac = world.conductor("run@mac");
        on_mac.host = "mac".to_string();
        on_mac.repo_mut().host_checks = vec![macos()];
        on_mac.others = Some(&mac);
        let Outcome::Park(park) = on_mac.run(ticket).unwrap().outcome else {
            panic!("expected a host-fit park");
        };
        assert_eq!(park.reason, ParkReason::HostFit);
        assert_eq!(park.step, Step::Check);
        let builds = jobs_of(&world, JobKind::Build).len();
        let checks = jobs_of(&world, JobKind::Check).len();
        world
            .store
            .unpark_rechecking(ticket, "role", true, || Ok(()))
            .unwrap();
        if fails_again {
            world.jobs.script(
                JobKind::Check,
                JobState::Failed,
                local_failure(&["app::opens_the_board"], &[]),
            );
            world.jobs.refuse_harness(&[]);
        }
        let outcome = on_mac.run(ticket).unwrap().outcome;
        let record = world.record(ticket);
        let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
        if fails_again {
            assert_eq!(record[unparked + 1], "check.failed", "{record:?}");
            let repairs = jobs_of(&world, JobKind::Build);
            assert!(repairs.len() > builds);
            assert!(repairs[builds].repair.is_some());
        } else {
            assert_eq!(record[unparked + 1], "check.done", "{record:?}");
            assert!(!matches!(outcome, Outcome::Park(_)), "{outcome:?}");
            assert_eq!(jobs_of(&world, JobKind::Build).len(), builds);
            assert!(jobs_of(&world, JobKind::Fix).is_empty());
        }
        assert!(jobs_of(&world, JobKind::Check).len() > checks);
        assert_eq!(mac.checks().len(), 2, "no further remote host check");
    }
}

/// A ticket that cannot be marked for the host parks `ci_failed`, naming the
/// check, the host, its output and why it was not marked.
#[test]
fn a_failed_host_check_that_cannot_mark_the_mac_parks_ci_failed() {
    let world = World::new();
    let mac = failing_twice_mac();
    world.git.set_changed_paths(&["Cargo.lock"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let facts = mac_facts(Some("it is draining"));
    let read = || facts.clone();
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.hosts = Some(&read);

    let outcome = drive_with(&world, &conductor, ticket);

    let Outcome::Park(report) = outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    for text in [
        "the host check macos failed on mac",
        "cannot find value `board`",
        "it is draining",
    ] {
        assert!(report.seen.contains(text), "{text}: {}", report.seen);
    }
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert!(world.code_host.squashes().is_empty());
}

/// A ticket built on the mac does not run the check twice, and one whose
/// diff touches none of its paths does not run it at all.
#[test]
fn a_ticket_built_on_the_mac_or_off_its_paths_skips_the_host_check() {
    for (host, changed) in [
        ("mac", "app/Sources/View.swift"),
        ("test-host", "yard/src/lib.rs"),
    ] {
        let world = World::new();
        let mac = Mac::new();
        world.git.set_changed_paths(&[changed]);
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .store
            .append_event(ticket, "placed", &serde_json::json!({"host": host}))
            .unwrap();

        let outcome = drive_with(&world, &checked_on(&world, &mac, host), ticket);

        assert_eq!(outcome, Outcome::Done, "{host} {changed}");
        assert_eq!(mac.reached.get(), 0, "{host} {changed}");
    }
}

/// A mac that is not in the fleet parks `environment` at once, naming the
/// host and the check; the unpark runs the check again.
#[test]
fn a_mac_out_of_the_fleet_parks_environment_and_the_unpark_reruns_the_check() {
    let world = World::new();
    let mac = Mac::new();
    mac.out_of_fleet.set(true);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");

    let Outcome::Park(report) = drive_with(&world, &conductor, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(
        report
            .seen
            .contains("the host check macos cannot run on mac: it is not in the fleet"),
        "{}",
        report.seen
    );
    assert!(mac.checks().is_empty());

    mac.out_of_fleet.set(false);
    world
        .store
        .unpark(ticket, "coordinator", || Ok(()))
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1);
}

#[test]
fn host_check_slot_timeouts_wait_on_the_check_host() {
    struct SlotMac<'a> {
        world: &'a World,
        mac: &'a Mac,
        ticket: TicketId,
    }
    impl OtherHosts for SlotMac<'_> {
        fn on_host(
            &self,
            host: &str,
            _check: &str,
            run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
        ) -> Result<(), PortError> {
            assert_eq!(host, "mac");
            let started = |kind| {
                if kind == JobKind::Check {
                    let job = self.world.store.jobs(self.ticket).unwrap().pop().unwrap();
                    self.world
                        .store
                        .record_slot_wait(self.ticket, &job.key, "full")
                        .unwrap();
                }
                Ok(())
            };
            let jobs = Hooked {
                inner: &self.mac.jobs,
                started: &started,
                wait: &|| Ok(()),
            };
            run(&self.mac.git, &jobs);
            Ok(())
        }
        fn in_fleet(&self, _host: &str) -> bool {
            true
        }
    }
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["Cargo.lock"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_caps(
            "mac",
            yard::store::Caps {
                lanes: 4,
                builds: 1,
            },
        )
        .unwrap();
    let other = SlotMac {
        world: &world,
        mac: &mac,
        ticket,
    };
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().host_checks = vec![macos()];
    conductor.others = Some(&other);
    for count in 1..=3 {
        mac.jobs.script(
            JobKind::Check,
            JobState::Failed,
            super::check_failures::check_ended("exit 75"),
        );
        let outcome = conductor.run(ticket).unwrap().outcome;
        assert!(
            matches!(outcome, Outcome::Wait { on: Wait::BuildSlot(ref host), .. } if host == "mac"),
            "{outcome:?}"
        );
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, count);
        assert!(
            !world
                .record(ticket)
                .iter()
                .any(|name| name == "check.lost" || name == "parked")
        );
    }
    let conductor = checked_on(&world, &mac, "test-host");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// No free build slot on the mac is a wait on the host check, with no
/// limit and no park; the merge goes on once the check has run.
#[test]
fn a_refused_host_check_quotes_the_refusal() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let line = "scripts/check: FAIL (exit 75): not started: no room";
    mac.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        super::check_failures::check_ended("exit 75"),
        &format!("{line}\ncp: failed\n"),
    );
    let Outcome::Park(report) = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket)
    else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains(line), "{}", report.seen);
    assert_eq!(mac.checks().len(), 1);
}

#[test]
fn a_taken_build_slot_on_the_mac_is_a_wait_on_the_host_check() {
    let world = World::new();
    let mac = Mac::new();
    mac.queued.set(true);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        step: Step::Merge,
        on: Wait::HostCheck {
            check,
            host,
            detail,
        },
    } = outcome
    else {
        panic!("expected a wait on the host check, got {outcome:?}");
    };
    assert_eq!((check.as_str(), host.as_str()), ("macos", "mac"));
    assert!(detail.contains("job slots are taken"), "{detail}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    mac.queued.set(false);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1);
}

/// A pass that reaches no other host does not merge past a host check it
/// owes: the ticket waits for yardd.
#[test]
fn a_pass_with_no_other_hosts_does_not_merge_past_a_host_check() {
    let world = World::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().host_checks = vec![macos()];

    let error = conductor.run(ticket).unwrap_err();
    assert!(
        matches!(error, ConductorError::NeedsYardd { .. }),
        "{error}"
    );
    assert!(world.code_host.squashes().is_empty());
}

/// The check runs in a scratch checkout of the pushed head: the mac's
/// worktree of the ticket, with whatever an earlier job left in it, is not
/// used, saved, cleaned or reset.
#[test]
fn the_host_check_leaves_the_mac_worktree_of_the_ticket_alone() {
    let world = World::new();
    let mac = Mac::new();
    mac.git.track_changes();
    mac.git.touch();
    mac.git.set_strays(&["app/stale.txt"]);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(mac.git.scratched().len(), 1);
    assert!(mac.git.started_on().is_empty());
    // No wip save follows the check: a save resolves the ticket's own
    // worktree and ref, which the scratch checkout is not (F-4591).
    assert!(mac.git.wip_saves().is_empty());
    assert!(mac.git.discards().is_empty());
    assert_eq!(mac.checks().len(), 1);
}

/// A mac that does not have the pushed head cannot check it: `environment`.
#[test]
fn a_mac_without_the_pushed_head_parks_environment() {
    let world = World::new();
    let mac = Mac::new();
    mac.git.lose_scratch();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    let Outcome::Park(report) = outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(mac.checks().is_empty());
}

/// The receipt keys on the base: a new base runs the check again, and one
/// whose diff no longer matches the paths does not. (The head is covered by
/// the unit test of the key.)
#[test]
fn a_new_base_or_head_runs_the_host_check_again_unless_the_paths_no_longer_match() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };

    assert_eq!(conductor.run(ticket).unwrap().outcome, pending);
    assert_eq!(mac.checks().len(), 1);
    assert_eq!(conductor.run(ticket).unwrap().outcome, pending);
    assert_eq!(mac.checks().len(), 1, "same head and base: the receipt");

    world.git.set_merge_base(Some("c9"));
    assert_eq!(conductor.run(ticket).unwrap().outcome, pending);
    assert_eq!(mac.checks().len(), 2, "a new base runs it again");

    world.git.set_changed_paths(&["yard/src/lib.rs"]);
    world.git.set_merge_base(Some("c10"));
    let _ = conductor.run(ticket).unwrap();
    assert_eq!(mac.checks().len(), 2, "off the paths it does not run");
}

/// A ticket moved to this host while its CI is pending has its worktree
/// made here before the host check runs git on it: the check must not be
/// handed the old host's recorded path (t-1039).
#[test]
fn a_moved_ticket_at_the_ci_wait_makes_its_worktree_before_the_host_check_runs_git() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let host = world
        .store
        .events(ticket)
        .unwrap()
        .iter()
        .find(|event| event.name == "placed")
        .map(|event| event.payload["host"].as_str().unwrap().to_string())
        .unwrap();
    let payload =
        serde_json::json!({ "from": "gone", "to": host, "by": "yardd", "saved": "abc123" });
    world
        .store
        .append_event(ticket, "placement.moved", &payload)
        .unwrap();
    // The new host's worktree is another path; the old one is not a worktree
    // here, as git on the Mac finds it.
    let new = Worktree {
        path: std::path::PathBuf::from("destination/worktrees/moved"),
        branch: recorded.branch.clone(),
    };
    world.git.bar_path(&recorded.path);
    world.git.locate_next(Located::Rerooted {
        worktree: new.clone(),
        commit: sha("c1"),
    });
    let before = world.git.read_paths().len();
    let started = world.jobs.started().len();

    // An error here is what yardd counts toward a `pass_failed` park.
    let conductor = checked_on(&world, &mac, "test-host");
    let report = conductor.run(ticket);
    assert!(report.is_ok(), "the pass after the move erred: {report:?}");
    // The ticket goes on to its next job on the new worktree.
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Failed),
        )
        .unwrap();
    // CI is rerun once; its second failure starts a fix round.
    conductor.run(ticket).unwrap();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot_at(&pushed, CheckState::Failed, 2),
        )
        .unwrap();
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert!(!matches!(outcome, Outcome::Park(_)), "{outcome:?}");

    // The jobs after the move run in the new host's worktree.
    let next = &world.jobs.started()[started..];
    assert!(!next.is_empty(), "no job started after the move");
    assert!(
        next.iter().all(|job| job.worktree == new.path),
        "{:?}",
        next.iter()
            .map(|job| (job.kind, &job.worktree))
            .collect::<Vec<_>>()
    );

    let paths = world.git.read_paths();
    assert!(
        paths[before..].iter().all(|path| *path == new.path),
        "a host-check read used the old path: {paths:?}"
    );
    let record = world.record(ticket);
    let rerooted = record.iter().position(|n| n == "worktree.rerooted");
    assert!(rerooted.is_some(), "{record:?}");
    assert!(
        !record.iter().any(|name| name.contains("pass_failed")),
        "{record:?}"
    );
}

/// A pass at the CI wait for a ticket just moved to this host asks git
/// nothing of the old host's recorded worktree, the already-on-main look
/// included (t-1192): the worktree is made here first.
#[test]
fn a_moved_ticket_at_the_ci_wait_is_not_looked_at_on_the_old_path_for_main() {
    let world = World::new();
    let mac = failing_twice_mac();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let facts = mac_facts(None);
    let read = || facts.clone();
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.hosts = Some(&read);

    // The host check fails and marks the ticket for the mac, as yardd sees it.
    // The first failure is fixed here; CI is pending on the fixed head when
    // the second one marks the ticket.
    let fixed = conductor.run(ticket).unwrap().outcome;
    let Outcome::Wait {
        on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
        ..
    } = fixed
    else {
        panic!(
            "{fixed:?} {:?} {}",
            world.record(ticket),
            mac.checks().len()
        );
    };
    let pending = FakeCodeHost::snapshot(&pushed, CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    let first = conductor.run(ticket).unwrap().outcome;
    assert_eq!(
        first,
        Outcome::Wait {
            step: Step::Build,
            on: Wait::Marked("mac".to_string()),
        }
    );
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let payload =
        serde_json::json!({ "from": "test-host", "to": "mac", "by": "yardd", "saved": "abc123" });
    world
        .store
        .append_event(ticket, "placement.moved", &payload)
        .unwrap();
    let new = Worktree {
        path: std::path::PathBuf::from("destination/worktrees/moved"),
        branch: recorded.branch.clone(),
    };
    world.git.bar_path(&recorded.path);
    world.git.locate_next(Located::Rerooted {
        worktree: new.clone(),
        commit: sha("c1"),
    });
    // Main carries the change: a look on the old path would close the ticket.
    world
        .git
        .set_already_on_main(Some(yard::ports::git::OnMain { commit: None }));

    // The marked ticket is claimed only on the mac: the next pass runs there.
    world.store.release_claim(ticket, "lane-a").unwrap();
    let mut conductor = world.conductor("run@mac");
    conductor.host = "mac".to_string();
    conductor.repo_mut().host_checks = vec![macos()];
    conductor.others = Some(&mac);
    conductor.hosts = Some(&read);
    let report = conductor.run(ticket);

    // An error here is what yardd counts toward a `pass_failed` park.
    let report = report.expect("the pass after the move erred");
    assert!(
        !matches!(report.outcome, Outcome::Park(_)),
        "{:?}",
        report.outcome
    );
    let record = world.record(ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    let close = record.iter().position(|name| name == "close.requested");
    let rerooted = record.iter().position(|name| name == "worktree.rerooted");
    assert!(
        close.is_none() || rerooted.is_some_and(|at| close.unwrap() > at),
        "the old path was read before the reroot: {record:?}"
    );
}

/// A ticket that ran a host check on the mac has its check worktree there
/// removed when it closes (t-1065): the close removes only the ticket's own
/// host's worktree, so the mac keeps the `t-N-check` checkout.
#[test]
fn a_closed_ticket_that_ran_a_host_check_has_its_check_worktree_on_the_mac_removed() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(mac.git.scratched().len(), 1);
    assert!(
        world
            .record(ticket)
            .contains(&"host_check.worktree_made".to_string())
    );
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.worktree_removed".to_string())
    );
    assert!(
        !mac.git.scratch_stands(ticket),
        "the mac's check worktree of {ticket} still stands"
    );
}

/// The close records the mac's removal, and a mac that does not answer at
/// the close does not hold it: the close ends with nothing recorded for the
/// mac, which the sweep at the mac's next registration then removes
/// (repos.md section 2, t-1065).
#[test]
fn a_mac_that_does_not_answer_at_the_close_leaves_its_check_worktree_to_the_sweep() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(mac.checks().len(), 1);

    mac.down.set(true);
    let pushed = world.git.pushed().last().unwrap().clone();
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert!(mac.git.removed().is_empty());
    let record = world.record(ticket);
    assert!(
        !record.contains(&"after_merge.check_worktree_removed".to_string()),
        "{record:?}"
    );

    // With the mac answering, the close records the removal.
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(mac.git.removed().len(), 1);
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.check_worktree_removed".to_string())
    );
}

/// A host check that made its scratch checkout and never passed leaves no
/// receipt, and the repo's config may no longer name its host: the close
/// still removes the checkout there, as the event recorded before the check
/// ran says where it is (t-1065).
#[test]
fn a_close_removes_the_check_worktree_of_a_check_that_never_passed_on_a_host_no_check_names() {
    let world = World::new();
    let mac = Mac::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .append_event(
            ticket,
            "host_check.worktree_made",
            &serde_json::json!({"host": "mac"}),
        )
        .unwrap();
    let mut conductor = world.conductor("lane-a");
    conductor.host = "test-host".to_string();
    assert!(conductor.repo_mut().host_checks.is_empty());
    conductor.others = Some(&mac);

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    assert_eq!(mac.git.removed().len(), 1);
    assert!(
        world
            .record(ticket)
            .contains(&"after_merge.check_worktree_removed".to_string())
    );
}

/// A ticket from before `host_check.worktree_made` that has a receipt on the
/// mac still gets the event when a check of it makes a checkout there: the
/// record does not lean on the receipt, which the operator can forget
/// (t-1065).
#[test]
fn a_ticket_with_an_old_receipt_on_the_mac_still_records_its_new_check_worktree() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Check).unwrap().id;
    let old = yard::store::ReceiptKey {
        repo: "example/widgets".to_string(),
        tree: "an-older-tree".to_string(),
        command_hash: yard::store::command_hash(&["true".to_string()]),
        tools: String::new(),
        host: "mac".to_string(),
    };
    world.store.write_receipt(&old, job).unwrap();
    assert!(world.store.made_hosts(ticket).unwrap().is_empty());
    assert_eq!(world.store.check_hosts(ticket).unwrap(), ["mac"]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(mac.git.scratched().len(), 1);
    assert_eq!(world.store.made_hosts(ticket).unwrap(), ["mac"]);
}

/// The mac with real git: a clone, a worktree root and the check job runner
/// of a fake, so a close reaches a real check worktree.
struct RealMac {
    git: yard::ports::git::live::LiveGit,
    jobs: FakeJobRunner,
}

impl OtherHosts for RealMac {
    fn on_host(
        &self,
        _host: &str,
        _check: &str,
        run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError> {
        run(&self.git, &self.jobs);
        Ok(())
    }
}

/// A closed ticket that ran a host check has its real check worktree gone
/// from the disk and from `git worktree list` of the clone (t-1065): the
/// close reaches live git on the mac, not a fake's record of a call.
#[test]
fn a_close_removes_a_real_check_worktree_from_the_disk_and_the_clones_worktree_list() {
    use std::path::Path;
    let root = hermetic::temp_path("host-check-close-real");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let run = |dir: &Path, args: &[&str]| -> String {
        let output = hermetic::command("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    run(
        &root,
        &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
    );
    let seed = root.join("seed");
    let remote = root.join("remote.git");
    run(
        &root,
        &["clone", "--quiet", remote.to_str().unwrap(), "seed"],
    );
    for (key, value) in [
        ("user.name", "yard test"),
        ("user.email", "yard-test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        run(&seed, &["config", key, value]);
    }
    std::fs::write(seed.join("README"), "widgets\n").unwrap();
    run(&seed, &["add", "README"]);
    run(&seed, &["commit", "--quiet", "-m", "first"]);
    run(&seed, &["push", "--quiet", "origin", "main"]);
    let clone = root.join("clones").join(REPO);
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    run(
        &root,
        &[
            "clone",
            "--quiet",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let head = CommitSha(run(&seed, &["rev-parse", "HEAD"]));
    let mac = RealMac {
        git: yard::ports::git::live::LiveGit::new(root.join("clones"), root.join("worktrees")),
        jobs: FakeJobRunner::new(),
    };

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The host check's checkout on the mac, made the way the check makes it.
    let scratch = mac
        .git
        .scratch_checkout(REPO, ticket, &head)
        .unwrap()
        .expect("the remote holds the commit");
    world
        .store
        .append_event(
            ticket,
            "host_check.worktree_made",
            &serde_json::json!({"host": "mac"}),
        )
        .unwrap();
    let listed = run(&clone, &["worktree", "list", "--porcelain"]);
    assert!(scratch.path.exists());
    assert!(
        listed.contains(&*scratch.path.to_string_lossy()),
        "{listed}"
    );

    let mut conductor = world.conductor("lane-a");
    conductor.host = "test-host".to_string();
    conductor.others = Some(&mac);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    assert!(!scratch.path.exists(), "{} stands", scratch.path.display());
    let listed = run(&clone, &["worktree", "list", "--porcelain"]);
    assert!(
        !listed.contains(&*scratch.path.to_string_lossy()),
        "{listed}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The mac as the service reaches it: its jobs behind the gate and its own
/// build slots, kept from one pass to the next.
struct GatedMac<'a> {
    mac: &'a Mac,
    store: &'a Store,
    slots: yard::service::gate::BuildSlots,
    starts: yard::service::gate::Starts,
}

impl OtherHosts for GatedMac<'_> {
    fn on_host(
        &self,
        host: &str,
        check: &str,
        run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError> {
        self.mac.on_host(host, check, &mut |git, jobs| {
            let gate = yard::service::gate::Gated {
                jobs,
                slots: &self.slots,
                review_slots: None,
                starts: &self.starts,
                apply_caps: &|| Ok(()),
                clear: &|| {},
                store: self.store,
                holder: "lane-a",
                lease: LEASE,
                queue: LEASE / 2,
                retry: LEASE,
                spend_factor: yard::config::Limits::DEFAULT.spend_factor,
                paused: &|| None,
                remote: None,
                host_check: Some((check, host)),
                need: &|_| yard::service::gate::Need::default(),
            };
            run(git, &gate);
        })
    }
}

/// A host check started on the mac and left running by an interrupted pass,
/// its ticket then merged by hand: the unfinished check and the mac's
/// build slot it holds.
fn check_left_running_on_the_mac<'a>(
    world: &'a World,
    gated: &'a GatedMac<'a>,
) -> (TicketId, yard::store::Job) {
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    gated.mac.jobs.fail_next_wait(|| {});
    let mut conductor = checked_on(world, gated.mac, "test-host");
    conductor.others = Some(gated);
    assert!(conductor.run(ticket).is_err());

    let check = world
        .store
        .unfinished_job(ticket, JobKind::Check)
        .unwrap()
        .expect("the interrupted check");
    assert_eq!(gated.slots.in_use(), 1, "the check holds the mac's slot");
    // The job's own run is the lane's, and its host is the mac's.
    let (_, _, host) = world.store.job_placed(check.id).unwrap().unwrap();
    assert_eq!(host, "mac");
    // Someone merges the PR as it stands.
    let pushed = world.git.pushed().last().unwrap().clone();
    let mut merged = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
    merged.state = PrState::Merged;
    merged.merge_commit = Some(sha("m1"));
    world.code_host.set_pr(PrNumber(1), merged).unwrap();
    (ticket, check)
}

/// t-1221: a host check still running on the mac when its ticket merges is
/// stopped there, through the mac's runner behind the mac's gate, and its
/// slot on the mac is freed; the lane's own runner is never asked.
#[test]
fn a_merge_stops_a_running_host_check_on_the_mac_and_frees_its_slot() {
    let world = World::new();
    let mac = Mac::new();
    let gated = GatedMac {
        mac: &mac,
        store: &world.store,
        slots: yard::service::gate::BuildSlots::new(1),
        starts: Default::default(),
    };
    let (ticket, check) = check_left_running_on_the_mac(&world, &gated);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.others = Some(&gated);

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    assert_eq!(world.store.unfinished_jobs(ticket).unwrap(), []);
    assert_eq!(mac.jobs.stopped(), [check.key]);
    assert_eq!(gated.slots.in_use(), 0, "the mac's slot is still held");
    assert_eq!(world.jobs.stopped(), Vec::<String>::new());
    let stopped: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.stopped")
        .collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0].payload["job"], check.id.0);
}

/// t-1221: a mac that does not answer leaves the check running and the
/// close waiting on the host; the next pass, once it answers, stops the
/// check and frees its slot.
#[test]
fn a_merge_waits_to_stop_a_running_host_check_on_a_mac_that_does_not_answer() {
    let world = World::new();
    let mac = Mac::new();
    let gated = GatedMac {
        mac: &mac,
        store: &world.store,
        slots: yard::service::gate::BuildSlots::new(1),
        starts: Default::default(),
    };
    let (ticket, check) = check_left_running_on_the_mac(&world, &gated);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.others = Some(&gated);
    mac.down.set(true);

    let outcome = drive_with(&world, &conductor, ticket);
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::AfterMerge,
            on: Wait::HostDown("mac".to_string()),
        }
    );
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    assert_eq!(gated.slots.in_use(), 1);
    assert_eq!(mac.jobs.stopped(), Vec::<String>::new());
    assert_eq!(world.jobs.stopped(), Vec::<String>::new());

    mac.down.set(false);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap(), []);
    assert_eq!(mac.jobs.stopped(), [check.key]);
    assert_eq!(gated.slots.in_use(), 0);
}

/// t-1471: a mac whose worker is refused for its build is a host outage, so
/// the pass that runs the host check during the CI wait waits on the host
/// and does not park.
#[test]
fn a_mac_refused_during_the_ci_wait_is_a_wait_on_the_host() {
    let world = World::new();
    let mac = Mac::new();
    mac.down.set(true);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = checked_on(&world, &mac, "test-host");

    let outcome = conductor.run(ticket).unwrap().outcome;
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::HostDown("mac".to_string())
        }
    );
}

/// The mac beside a second host, `linux`, that is always there.
struct TwoHosts<'a> {
    mac: &'a Mac,
    linux: FakeJobRunner,
    linux_git: FakeGit,
}

impl OtherHosts for TwoHosts<'_> {
    fn on_host(
        &self,
        host: &str,
        check: &str,
        run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError> {
        if host == "linux" {
            run(&self.linux_git, &self.linux);
            return Ok(());
        }
        self.mac.on_host(host, check, run)
    }
}

fn lost_mac() -> Wait {
    Wait::HostDown("mac".to_string())
}

fn waits_on_the_mac(conductor: &Conductor<'_>, ticket: TicketId) {
    let outcome = conductor.run(ticket).unwrap().outcome;
    let Outcome::Wait { on, .. } = &outcome else {
        panic!("expected a wait on the mac, got {outcome:?}");
    };
    assert_eq!(*on, lost_mac());
}

fn parks_as_lost_twice(conductor: &Conductor<'_>, ticket: TicketId) {
    let outcome = conductor.run(ticket).unwrap().outcome;
    let Outcome::Park(report) = &outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(
        report.seen.contains("lost twice in a row"),
        "{}",
        report.seen
    );
}

/// The next wait on a job on the mac finds the worker registered again
/// without it, as `yardd` leaves such a job: ended as lost.
fn mac_registers_without_its_job(path: &std::path::Path, mac: &Mac, ticket: TicketId) {
    let path = path.to_path_buf();
    mac.jobs.fail_next_wait(move || {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock).unwrap();
        for job in store.unfinished_jobs(ticket).unwrap() {
            let spent = (None, yard::ports::job_runner::Usage::default());
            store
                .end_job_unfenced(&job.key, yard::service::LOST_ON_REGISTER, spent)
                .unwrap();
        }
    });
}

/// A world whose store is a file, and the file.
fn world_on_file(name: &str) -> (World, std::path::PathBuf) {
    let mut world = World::new();
    world.passes = passes_dir(name);
    std::fs::create_dir_all(&world.passes).unwrap();
    let path = world.passes.join("yard.db");
    world.store = Store::open(&path, world.clock.clone()).unwrap();
    (world, path)
}

fn count(world: &World, ticket: TicketId, name: &str) -> usize {
    let record = world.record(ticket);
    record.iter().filter(|event| *event == name).count()
}

fn app_ticket(world: &World) -> TicketId {
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.code_host.open_with(CheckState::Pending);
    world.ticket(TicketKind::Task, &[])
}

/// t-1471: a ticket waiting on a refused mac parks nothing however often it
/// is looked at, keeps waiting after a `yardd` restart, and runs its check
/// once the mac is accepted.
#[test]
fn a_ticket_waiting_on_a_refused_mac_goes_on_when_it_is_accepted() {
    let world = World::new();
    let mac = Mac::new();
    mac.down.set(true);
    let ticket = app_ticket(&world);
    waits_on_the_mac(&checked_on(&world, &mac, "test-host"), ticket);
    waits_on_the_mac(&checked_on(&world, &mac, "test-host"), ticket);

    world.store.start_yardd_run().unwrap();
    let conductor = checked_on(&world, &mac, "test-host");
    waits_on_the_mac(&conductor, ticket);
    assert!(mac.checks().is_empty());
    let record = world.record(ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    assert!(
        !record.contains(&"host_check.lost".to_string()),
        "{record:?}"
    );

    mac.down.set(false);
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    );
    assert_eq!(mac.checks().len(), 1);
}

/// t-1471: a mac lost while the check ran is a wait the first time and a
/// park the second time in a row, a `yardd` restart and a refusal between
/// them clearing nothing. The unpark clears the count.
#[test]
fn a_second_loss_of_a_connected_mac_in_a_row_parks() {
    let world = World::new();
    let mac = Mac::new();
    let ticket = app_ticket(&world);
    let conductor = checked_on(&world, &mac, "test-host");
    mac.jobs.drop_host_after_waits(0);
    waits_on_the_mac(&conductor, ticket);
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    mac.down.set(true);
    waits_on_the_mac(&conductor, ticket);
    mac.down.set(false);
    world.store.start_yardd_run().unwrap();
    let conductor = checked_on(&world, &mac, "test-host");
    mac.jobs.drop_host_after_waits(0);
    parks_as_lost_twice(&conductor, ticket);

    world
        .store
        .unpark(ticket, "coordinator", || Ok(()))
        .unwrap();
    mac.jobs.drop_host_after_waits(0);
    waits_on_the_mac(&conductor, ticket);
}

#[test]
fn a_recovered_second_host_check_loss_parks_before_another_check() {
    for (name, log) in [
        ("check-recovered-loss", yard::store::LOST_UNREAD),
        ("check-registered-loss", yard::store::LOST_ON_REGISTER),
    ] {
        let (world, path) = world_on_file(name);
        let mac = Mac::new();
        let ticket = app_ticket(&world);
        let conductor = checked_on(&world, &mac, "test-host");
        mac_registers_without_its_job(&path, &mac, ticket);
        waits_on_the_mac(&conductor, ticket);
        mac.jobs.fail_next_wait(|| {});
        assert!(conductor.run(ticket).is_err());
        let job = world
            .store
            .unfinished_job(ticket, JobKind::Check)
            .unwrap()
            .unwrap();
        world
            .store
            .end_job_unfenced(&job.key, log, (None, Default::default()))
            .unwrap();
        world.store.start_yardd_run().unwrap();
        let started = mac.checks().len();
        parks_as_lost_twice(&conductor, ticket);
        assert_eq!(mac.checks().len(), started, "a third check started");
    }
}

#[test]
fn a_recovered_loss_after_a_loss_without_a_job_parks() {
    for (name, log) in [
        ("check-no-job-recovered", yard::store::LOST_UNREAD),
        ("check-no-job-registered", yard::store::LOST_ON_REGISTER),
    ] {
        let (world, path) = world_on_file(name);
        let mac = Mac::new();
        let ticket = app_ticket(&world);
        let conductor = checked_on(&world, &mac, "test-host");
        mac_registers_without_its_job(&path, &mac, ticket);
        waits_on_the_mac(&conductor, ticket);
        // Model a loss during checkout before any check job existed. The
        // standard pipeline fixture runs a local check first, so replace the
        // latest loss identity with the job-free event that checkout records.
        let prior = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .rev()
            .find_map(|row| match Event::from_row(&row).unwrap() {
                Event::HostCheckLost {
                    step, commit, host, ..
                } => Some(Event::HostCheckLost {
                    step,
                    commit,
                    host,
                    job: None,
                }),
                _ => None,
            })
            .unwrap();
        mac.jobs.fail_next_wait(|| {});
        assert!(conductor.run(ticket).is_err());
        let job = world
            .store
            .unfinished_job(ticket, JobKind::Check)
            .unwrap()
            .unwrap();
        world
            .store
            .end_job_unfenced(&job.key, log, (None, Default::default()))
            .unwrap();
        super::receipts::append(&world, ticket, &prior);
        world.store.start_yardd_run().unwrap();
        let started = mac.checks().len();
        parks_as_lost_twice(&conductor, ticket);
        assert_eq!(mac.checks().len(), started, "a third check started");
    }
}

/// t-1471: a host check of the step that completes between two losses
/// clears the count.
#[test]
fn a_completed_host_check_between_two_losses_parks_nothing() {
    let world = World::new();
    let mac = Mac::new();
    let ticket = app_ticket(&world);
    let mut conductor = checked_on(&world, &mac, "test-host");
    let second = HostCheck {
        name: "ios".to_string(),
        ..macos()
    };
    conductor.repo_mut().host_checks = vec![macos(), second];
    mac.jobs.drop_host_after_waits(0);
    waits_on_the_mac(&conductor, ticket);

    // The first check completes and the second is lost.
    mac.jobs.drop_host_after_waits(1);
    waits_on_the_mac(&conductor, ticket);
    let record = world.record(ticket);
    assert!(
        record.contains(&"host_check.completed".to_string()),
        "{record:?}"
    );
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
}

/// D-1471-1: a check that completes on another host says nothing of the
/// mac, so the mac's second loss in a row still parks.
#[test]
fn a_check_completed_on_another_host_does_not_forgive_the_macs_loss() {
    let (world, path) = world_on_file("check-two-hosts");
    let mac = Mac::new();
    let two = TwoHosts {
        mac: &mac,
        linux: FakeJobRunner::new(),
        linux_git: FakeGit::new(),
    };
    let ticket = app_ticket(&world);
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.others = Some(&two);
    mac_registers_without_its_job(&path, &mac, ticket);
    waits_on_the_mac(&conductor, ticket);

    // The config is loaded again with a check on `linux` ahead of the mac's.
    let linux = HostCheck {
        name: "linux".to_string(),
        host: "linux".to_string(),
        ..macos()
    };
    conductor.repo_mut().host_checks = vec![linux, macos()];
    mac.jobs.drop_host_after_waits(0);
    parks_as_lost_twice(&conductor, ticket);
    assert_eq!(two.linux.started().len(), 1);
}

/// t-1471: a pass stopped at any write a passed check makes leaves the
/// mac's earlier loss cleared once the check is not run again, so the next
/// check's first loss is not taken for a second in a row.
#[test]
fn a_pass_stopped_as_its_host_check_passes_still_clears_the_loss() {
    for (n, write) in [
        "INSERT ON events WHEN NEW.name = 'host_check.completed'",
        "INSERT ON check_receipts",
    ]
    .into_iter()
    .enumerate()
    {
        let (world, path) = world_on_file(&format!("check-stop-{n}"));
        let mac = Mac::new();
        let ticket = app_ticket(&world);
        let mut conductor = checked_on(&world, &mac, "test-host");
        let second = HostCheck {
            name: "ios".to_string(),
            ..macos()
        };
        conductor.repo_mut().host_checks = vec![macos(), second];
        mac.jobs.drop_host_after_waits(0);
        waits_on_the_mac(&conductor, ticket);

        let other = rusqlite::Connection::open(&path).unwrap();
        other
            .execute_batch(&format!(
                "CREATE TRIGGER stop BEFORE {write}
                 BEGIN SELECT RAISE(ABORT, 'stopped'); END;"
            ))
            .unwrap();
        let error = conductor.run(ticket).unwrap_err();
        assert!(error.to_string().contains("stopped"), "{error}");
        other.execute_batch("DROP TRIGGER stop;").unwrap();

        // The next pass is done with the first check and loses the second.
        world.store.start_yardd_run().unwrap();
        let first = "cd app && cargo test";
        assert!(format!("{:?}", mac.checks()[0].command).contains(first));
        mac.jobs.drop_host_after_waits(1);
        waits_on_the_mac(&conductor, ticket);
        assert_eq!(count(&world, ticket, "host_check.completed"), 1, "{write}");
        assert_eq!(count(&world, ticket, "host_check.lost"), 2, "{write}");
    }
}

/// D-1471-1: a mac that is there without the check's job has lost it as
/// much as one that went away: the second in a row parks.
#[test]
fn a_mac_that_registers_twice_without_the_checks_job_parks() {
    let (world, path) = world_on_file("check-gone");
    let mac = Mac::new();
    let ticket = app_ticket(&world);
    let conductor = checked_on(&world, &mac, "test-host");
    mac_registers_without_its_job(&path, &mac, ticket);
    waits_on_the_mac(&conductor, ticket);
    assert_eq!(count(&world, ticket, "host_check.lost"), 1);

    mac_registers_without_its_job(&path, &mac, ticket);
    parks_as_lost_twice(&conductor, ticket);
    assert_eq!(mac.checks().len(), 2);
}

/// t-1471: one reboot of the mac is one loss: the worker that went away
/// under the check, and the check's job found gone once it is back, count
/// once. The loss of the next job is the second.
#[test]
fn a_job_found_gone_after_its_macs_loss_counts_once() {
    let (world, path) = world_on_file("check-reboot");
    let mac = Mac::new();
    let ticket = app_ticket(&world);
    let conductor = checked_on(&world, &mac, "test-host");
    mac.jobs.drop_host_after_waits(0);
    waits_on_the_mac(&conductor, ticket);
    mac_registers_without_its_job(&path, &mac, ticket);
    waits_on_the_mac(&conductor, ticket);
    assert_eq!(count(&world, ticket, "host_check.lost"), 1);
    assert_eq!(mac.checks().len(), 1);

    mac_registers_without_its_job(&path, &mac, ticket);
    parks_as_lost_twice(&conductor, ticket);
}

/// An unpark with a ruling starts the count again: the next failure is fixed
/// on the ticket's own host once more, and only the one after it marks.
#[test]
fn a_ruling_allows_one_more_fix_before_the_move_to_the_mac() {
    let world = World::new();
    let mac = failing_mac();
    // The check of the fixed head gives no result, which parks.
    mac.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        JobOutput::None,
        "no result",
    );
    for _ in 0..2 {
        mac.jobs.script(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["app::opens_the_board"], &[]),
        );
    }
    world.git.set_changed_paths(&["Cargo.lock"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let facts = mac_facts(None);
    let read = || facts.clone();
    let mut conductor = checked_on(&world, &mac, "test-host");
    conductor.hosts = Some(&read);
    let parked = drive_with(&world, &conductor, ticket);
    assert!(matches!(parked, Outcome::Park(_)), "{parked:?}");
    world
        .store
        .unpark_with_ruling(
            ticket,
            yard::store::DecisionKind::Role,
            "coordinator",
            "run it again",
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();

    let outcome = drive_with(&world, &conductor, ticket);

    assert_eq!(mac.checks().len(), 4, "{:?}", world.record(ticket));
    assert_eq!(
        outcome,
        Outcome::Wait {
            step: Step::Build,
            on: Wait::Marked("mac".to_string()),
        }
    );
}
