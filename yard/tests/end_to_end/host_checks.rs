//! A repo's `host_checks`: a check that runs on a named host before the
//! merge, for a ticket built elsewhere whose diff touches given paths
//! (repos.md section 2, t-917).

use super::check_failures::local_failure;
use super::receipts::jobs_of;
use super::*;
use yard::conductor::OtherHosts;
use yard::config::HostCheck;

/// The mac host, as the pass reaches it: its own git and job runner, or a
/// host that does not answer, or one whose build slot is taken.
struct Mac {
    git: FakeGit,
    jobs: FakeJobRunner,
    down: Cell<bool>,
    queued: Cell<bool>,
    reached: Cell<u32>,
}

impl Mac {
    fn new() -> Mac {
        Mac {
            git: FakeGit::new(),
            jobs: FakeJobRunner::new(),
            down: Cell::new(false),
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
        assert_eq!((host, check), ("mac", "macos"));
        self.reached.set(self.reached.get() + 1);
        if self.down.get() {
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
    }
}

/// The world's conductor, built on `host`, with the macOS host check and
/// the mac reached through `mac`.
fn checked_on<'a>(world: &'a World, mac: &'a Mac, host: &str) -> Conductor<'a> {
    let conductor = world.conductor("lane-a");
    Conductor {
        others: Some(mac),
        config: Config {
            host: host.to_string(),
            host_checks: vec![macos()],
            ..conductor.config.clone()
        },
        ..conductor
    }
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
    // The check ran on the mac's checkout of the ticket's branch, and not
    // among the ticket's own host's jobs.
    assert_eq!(mac.git.started_on().len(), 1);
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
    world.github.open_with(CheckState::Pending);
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
        .github
        .set_pr(
            PrNumber(1),
            FakeGitHub::snapshot(&pushed, CheckState::Passed),
        )
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1, "run again at the merge");
}

/// A failed host check stops the merge and parks `ci_failed`, as a failed
/// check reads, naming the check, the host and its output.
#[test]
fn a_failed_host_check_stops_the_merge_and_parks_ci_failed() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["Cargo.lock"]);
    mac.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["app::opens_the_board"], &[]),
        "error[E0425]: cannot find value `board` in this scope",
    );
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    let Outcome::Park(report) = outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::CiFailed);
    assert!(
        report.seen.contains("the host check macos failed on mac"),
        "{}",
        report.seen
    );
    assert!(
        report.seen.contains("cannot find value `board`"),
        "{}",
        report.seen
    );
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert!(world.github.squashes().is_empty());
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

/// A mac whose worker does not answer, or that is not in the fleet, parks
/// `environment` at once, naming the host and the check; the unpark runs
/// the check again.
#[test]
fn a_mac_that_does_not_answer_parks_environment_and_the_unpark_reruns_the_check() {
    let world = World::new();
    let mac = Mac::new();
    mac.down.set(true);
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
            .contains("the host check macos cannot run on mac"),
        "{}",
        report.seen
    );
    assert!(mac.checks().is_empty());

    mac.down.set(false);
    world
        .store
        .unpark(ticket, "coordinator", || Ok(()))
        .unwrap();
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(mac.checks().len(), 1);
}

/// No free build slot on the mac is a wait on the host check, with no
/// limit and no park; the merge goes on once the check has run.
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
    let conductor = world.conductor("lane-a");
    let conductor = Conductor {
        config: Config {
            host_checks: vec![macos()],
            ..conductor.config.clone()
        },
        ..conductor
    };

    let error = conductor.run(ticket).unwrap_err();
    assert!(
        matches!(error, ConductorError::NeedsYardd { .. }),
        "{error}"
    );
    assert!(world.github.squashes().is_empty());
}

/// The mac's worktree of the ticket may hold work an earlier stay left:
/// the check saves it to the wip ref and clears stray files before it
/// resets to the pushed head.
#[test]
fn the_host_check_saves_work_left_in_the_mac_worktree_before_it_resets() {
    let world = World::new();
    let mac = Mac::new();
    mac.git.track_changes();
    mac.git.touch();
    mac.git.set_strays(&["app/stale.txt"]);
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &checked_on(&world, &mac, "test-host"), ticket);

    assert_eq!(outcome, Outcome::Done);
    assert!(!mac.git.wip_saves().is_empty());
    assert_eq!(mac.git.discards().len(), 1);
    assert_eq!(mac.checks().len(), 1);
}

/// The receipt keys on the base: a new base runs the check again, and one
/// whose diff no longer matches the paths does not. (The head is covered by
/// the unit test of the key.)
#[test]
fn a_new_base_or_head_runs_the_host_check_again_unless_the_paths_no_longer_match() {
    let world = World::new();
    let mac = Mac::new();
    world.git.set_changed_paths(&["app/Sources/View.swift"]);
    world.github.open_with(CheckState::Pending);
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
