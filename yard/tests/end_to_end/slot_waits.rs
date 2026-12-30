//! Full build-slot timeouts wait without consuming job retries. Other
//! environment failures retain their immediate park.

use super::*;
use yard::ports::job_runner::{Blocked, BlockedKind};

fn blocked(world: &World, ticket: TicketId, cause: Option<&str>) -> Report {
    blocked_after(world, ticket, cause, &|_| {})
}

fn blocked_after(
    world: &World,
    ticket: TicketId,
    cause: Option<&str>,
    before_timeout: &dyn Fn(&str),
) -> Report {
    blocked_kind(world, ticket, JobKind::Build, cause, before_timeout)
}

fn blocked_kind(
    world: &World,
    ticket: TicketId,
    job_kind: JobKind,
    cause: Option<&str>,
    before_timeout: &dyn Fn(&str),
) -> Report {
    world
        .store
        .set_caps(
            "test-host",
            yard::store::Caps {
                lanes: 4,
                builds: 1,
            },
        )
        .unwrap();
    world.jobs.script(
        job_kind,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Environment,
            text: "the same environment failure prose in every case".into(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        }),
    );
    let started = |kind| {
        if kind == job_kind
            && let Some(cause) = cause
        {
            let job = world.store.jobs(ticket).unwrap().pop().unwrap();
            before_timeout(&job.key);
            world
                .store
                .record_slot_wait(ticket, &job.key, cause)
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    }
    .run(ticket)
    .unwrap()
}

#[test]
fn verify_environment_with_full_slots_waits() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            blocks_main: vec![],
            findings: vec![("A defect".into(), Cause::Implementation)],
            notes: vec![],
        },
    );
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        JobOutput::Verify {
            quotes: vec![],
            reading: None,
            open: vec![FindingId(1)],
            blocks_main: vec![],
            new: vec![],
            surveyor: vec![],
            preexisting: vec![],
            causes: vec![(FindingId(1), Cause::Environment)],
            elsewhere: vec![],
            titles: Default::default(),
            failed: vec![(FindingId(1), "`cargo test`: no build slot".into())],
        },
    );
    let started = |kind| {
        if kind == JobKind::Verify {
            let job = world.store.jobs(ticket).unwrap().pop().unwrap();
            world
                .store
                .record_slot_wait(ticket, &job.key, "full")
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let report = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    }
    .run(ticket)
    .unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
}

fn verify_slot_case(world: &World, ticket: TicketId, timeout: bool, mixed: bool) -> Report {
    verify_slot_case_after(world, ticket, timeout, mixed, false, &|| {})
}

fn verify_slot_case_after(
    world: &World,
    ticket: TicketId,
    timeout: bool,
    mixed: bool,
    stored_cause: bool,
    during_verify: &dyn Fn(),
) -> Report {
    world
        .store
        .set_caps(
            "test-host",
            yard::store::Caps {
                lanes: 4,
                builds: 1,
            },
        )
        .unwrap();
    let mut findings = vec![("A defect".into(), Cause::Implementation)];
    if mixed {
        findings.push(("Another defect".into(), Cause::Implementation));
    }
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            blocks_main: vec![],
            findings,
            notes: vec![],
        },
    );
    let mut open = vec![FindingId(1)];
    if mixed {
        open.push(FindingId(2));
    }
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        JobOutput::Verify {
            quotes: if mixed {
                vec![(
                    FindingId(2),
                    yard::ports::job_runner::Quote {
                        file: "src/example.rs".into(),
                        line: "defect".into(),
                        why: "not fixed".into(),
                    },
                )]
            } else {
                vec![]
            },
            reading: None,
            open,
            blocks_main: vec![],
            new: vec![],
            surveyor: vec![],
            preexisting: vec![],
            causes: if stored_cause {
                vec![]
            } else {
                vec![(FindingId(1), Cause::Environment)]
            },
            elsewhere: vec![],
            titles: Default::default(),
            failed: vec![(FindingId(1), "`cargo test`: no build slot".into())],
        },
    );
    let cause_set = std::cell::Cell::new(false);
    let started = |kind| {
        if kind == JobKind::Fix && stored_cause && !cause_set.replace(true) {
            world
                .store
                .set_finding_causes(
                    &[FindingId(1)],
                    Cause::Environment,
                    yard::store::CauseReason::Text("the check needs a build slot"),
                    "role",
                )
                .unwrap();
        }
        if kind == JobKind::Verify && timeout {
            during_verify();
            let job = world.store.jobs(ticket).unwrap().pop().unwrap();
            world
                .store
                .record_slot_wait(ticket, &job.key, "full")
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    }
    .run(ticket)
    .unwrap()
}

#[test]
fn settlement_during_slot_timed_out_verify_does_not_wait_or_count() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = verify_slot_case_after(&world, ticket, true, false, false, &|| {
        let settled = Event::FindingsSettled {
            findings: vec![FindingId(1)],
            by: "role".into(),
            cause: Some(Cause::Disputed),
            ruling: None,
        };
        let (name, payload) = settled.to_row().unwrap();
        world
            .store
            .settle_findings(ticket, &[FindingId(1)], &name, &payload)
            .unwrap();
    });
    assert_eq!(report.outcome, Outcome::Done);
    assert!(world.store.open_findings(ticket).unwrap().is_empty());
    let wait = world.store.slot_wait(ticket).unwrap().unwrap();
    assert_eq!(wait.count, 0);
}

#[test]
fn cause_changed_during_slot_timed_out_verify_does_not_wait_or_count() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = verify_slot_case_after(&world, ticket, true, false, true, &|| {
        world
            .store
            .set_finding_causes(
                &[FindingId(1)],
                Cause::Implementation,
                yard::store::CauseReason::Text("the defect is in the implementation"),
                "role",
            )
            .unwrap();
        world.jobs.script(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::Blocked(Blocked {
                kind: BlockedKind::Environment,
                text: "stop after the verify".into(),
                command: None,
                cwd: None,
                refused: None,
                reading: None,
            }),
        );
    });
    assert!(!matches!(
        report.outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    let findings = world.store.open_findings(ticket).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].cause, Cause::Implementation);
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 0);
}

#[test]
fn verify_full_slot_wait_retries_on_the_same_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    assert!(matches!(
        verify_slot_case(&world, ticket, true, false).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    let first = world
        .jobs
        .started()
        .into_iter()
        .find(|s| s.kind == JobKind::Verify)
        .unwrap();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    world.store.drop_slot_hold("holder.slot.1").unwrap();
    world.run(ticket);
    let verifies: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|s| s.kind == JobKind::Verify)
        .collect();
    assert_eq!(verifies.len(), 2);
    assert_eq!(verifies[1].head, first.head);
    assert_eq!(
        world
            .job_kinds()
            .iter()
            .filter(|k| **k == JobKind::Fix)
            .count(),
        1
    );
}

#[test]
fn verify_environment_without_matching_timeout_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(
        matches!(verify_slot_case(&world, ticket, false, false).outcome, Outcome::Park(p) if p.reason == ParkReason::Environment)
    );
}

#[test]
fn verify_recorded_full_slot_wait_with_open_code_finding_waits() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = verify_slot_case(&world, ticket, true, true);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ),
        "expected build-slot wait with open code finding, got {:?}",
        report.outcome
    );
}

const NO_SLOT: &str = "`cargo test`: yard: no build slot within 540 s; run it again \
                       (still waiting: all build slots are taken)";

/// The t-2203 shape: four findings, and a verify that leaves all open, one
/// per entry of `failed` as `environment`, with `new` and `elsewhere`.
fn four_findings(
    world: &World,
    ticket: TicketId,
    failed: [&str; 2],
    new: &[&str],
    elsewhere: &[&str],
) -> Report {
    world
        .store
        .set_caps(
            "test-host",
            yard::store::Caps {
                lanes: 4,
                builds: 1,
            },
        )
        .unwrap();
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            blocks_main: vec![],
            findings: (1..=4)
                .map(|n| (format!("Defect {n}"), Cause::Implementation))
                .collect(),
            notes: vec![],
        },
    );
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        JobOutput::Verify {
            quotes: [2, 4]
                .map(|n| {
                    (
                        FindingId(n),
                        yard::ports::job_runner::Quote {
                            file: "src/example.rs".into(),
                            line: "defect".into(),
                            why: "not fixed".into(),
                        },
                    )
                })
                .into(),
            reading: None,
            open: (1..=4).map(FindingId).collect(),
            blocks_main: vec![],
            new: new.iter().map(|body| body.to_string()).collect(),
            surveyor: vec![],
            preexisting: vec![],
            causes: vec![
                (FindingId(1), Cause::Environment),
                (FindingId(3), Cause::Environment),
            ],
            elsewhere: elsewhere.iter().map(|text| text.to_string()).collect(),
            titles: Default::default(),
            failed: vec![
                (FindingId(1), failed[0].into()),
                (FindingId(3), failed[1].into()),
            ],
        },
    );
    let started = |kind| {
        if kind == JobKind::Verify {
            let job = world.store.jobs(ticket).unwrap().pop().unwrap();
            world
                .store
                .record_slot_wait(ticket, &job.key, "full")
                .unwrap();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    }
    .run(ticket)
    .unwrap()
}

fn assert_waits_without_a_second_fix(world: &World, report: &Report) {
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 1);
}

#[test]
fn verify_with_two_slot_findings_and_two_code_findings_waits() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = four_findings(&world, ticket, [NO_SLOT, NO_SLOT], &[], &[]);
    assert_waits_without_a_second_fix(&world, &report);
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 4);
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));
}

#[test]
fn verify_waiting_for_a_slot_keeps_its_new_findings() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    world.git.set_branch_adds(&["src/widget.rs:40"]);
    let on_branch = "src/widget.rs:40: the new loop never ends";
    let on_main = "src/widget.rs:4: crashes on an empty list";
    let report = four_findings(
        &world,
        ticket,
        [NO_SLOT, NO_SLOT],
        &["A new defect"],
        &[on_branch, on_main],
    );
    assert_waits_without_a_second_fix(&world, &report);
    let open = world.store.open_findings(ticket).unwrap();
    assert_eq!(open.len(), 6);
    assert_eq!(open[4].body, "A new defect");
    assert_eq!(open[4].cause, Cause::Regression);
    assert_eq!(open[5].body, on_branch);
    assert_eq!(open[5].cause, Cause::Branch);
    let filed = world.store.list_tickets().unwrap();
    assert!(
        filed.iter().any(|t| t.body.starts_with(on_main)),
        "{filed:?}"
    );

    world.store.drop_slot_hold("holder.slot.1").unwrap();
    world.run(ticket);
    let verifies: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Verify)
        .collect();
    assert_eq!(verifies.len(), 2);
    assert_eq!(verifies[1].head, verifies[0].head);
    for body in ["A new defect", on_branch] {
        assert!(
            verifies[1]
                .findings
                .iter()
                .any(|f| f.body.starts_with(body))
        );
    }
}

#[test]
fn verify_with_a_slot_wait_and_another_failure_parks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The command quotes the slot line; its failure is the disk.
    let other = "`cargo test 'no build slot'`: No space left on device";
    let report = four_findings(&world, ticket, [NO_SLOT, other], &[], &[]);
    assert!(
        matches!(&report.outcome, Outcome::Park(p) if p.reason == ParkReason::Environment),
        "{:?}",
        report.outcome
    );
}

#[test]
fn review_and_fix_blocked_on_a_slot_wait_wait() {
    for kind in [JobKind::Review, JobKind::Fix] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        if kind == JobKind::Fix {
            world.jobs.script(
                JobKind::Review,
                JobState::Succeeded,
                JobOutput::Review {
                    blocks_main: vec![],
                    findings: vec![("A defect".into(), Cause::Implementation)],
                    notes: vec![],
                },
            );
        }
        let report = blocked_kind(&world, ticket, kind, Some("full"), &|_| {});
        assert!(
            matches!(
                report.outcome,
                Outcome::Wait {
                    on: Wait::BuildSlot(_),
                    ..
                }
            ),
            "{kind:?}: {report:?}"
        );
    }
}

#[test]
fn repeated_full_slot_timeouts_keep_waiting() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        let outcome = blocked(&world, ticket, Some("full")).outcome;
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    on: Wait::BuildSlot(_),
                    ..
                }
            ),
            "{outcome:?}"
        );
    }
}

#[test]
fn every_transient_cause_keeps_waiting_after_three_timeouts() {
    for cause in [
        "full",
        "spacing",
        "queued",
        "repo_full",
        "main_fix",
        "marked",
        "prepare",
        "restoring",
    ] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.store.worker_registered("test-host", "test").unwrap();
        for _ in 0..4 {
            let report = blocked(&world, ticket, Some(cause));
            assert!(
                matches!(
                    report.outcome,
                    Outcome::Wait {
                        on: Wait::BuildSlot(_),
                        ..
                    }
                ),
                "{cause}: {report:?}"
            );
            assert!(report.alerts.is_empty(), "{cause}: {report:?}");
        }
        assert!(!world.record(ticket).iter().any(|name| name == "parked"));
    }
}

#[test]
fn check_slot_timeouts_wait_without_lost_checks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_caps(
            "test-host",
            yard::store::Caps {
                lanes: 4,
                builds: 1,
            },
        )
        .unwrap();
    for count in 1..=3 {
        world.jobs.script(
            JobKind::Check,
            JobState::Failed,
            super::check_failures::check_ended("exit 75"),
        );
        let started = |kind| {
            if kind == JobKind::Check {
                let job = world.store.jobs(ticket).unwrap().pop().unwrap();
                world
                    .store
                    .record_slot_wait(ticket, &job.key, "full")
                    .unwrap();
            }
            Ok(())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &started,
            wait: &|| Ok(()),
        };
        let outcome = Conductor {
            jobs: &jobs,
            ..world.conductor("lane-a")
        }
        .run(ticket)
        .unwrap()
        .outcome;
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    on: Wait::BuildSlot(_),
                    ..
                }
            ),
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
    assert_eq!(world.run(ticket), done());
}

#[test]
fn third_verify_full_slot_timeout_waits() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(matches!(
        verify_slot_case(&world, ticket, true, false).outcome,
        Outcome::Wait { .. }
    ));
    for count in 2..=3 {
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            JobOutput::Verify {
                quotes: vec![],
                reading: None,
                open: vec![FindingId(1)],
                blocks_main: vec![],
                new: vec![],
                surveyor: vec![],
                preexisting: vec![],
                causes: vec![(FindingId(1), Cause::Environment)],
                elsewhere: vec![],
                titles: Default::default(),
                failed: vec![(FindingId(1), "`cargo test`: no build slot".into())],
            },
        );
        let started = |kind| {
            if kind == JobKind::Verify {
                let job = world.store.jobs(ticket).unwrap().pop().unwrap();
                world
                    .store
                    .record_slot_wait(ticket, &job.key, "full")
                    .unwrap();
            }
            Ok(())
        };
        let jobs = Hooked {
            inner: &world.jobs,
            started: &started,
            wait: &|| Ok(()),
        };
        let outcome = Conductor {
            jobs: &jobs,
            ..world.conductor("lane-a")
        }
        .run(ticket)
        .unwrap()
        .outcome;
        assert!(matches!(
            outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ));
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, count);
    }
}

#[test]
fn spacing_slot_timeout_waits_instead_of_parking() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = blocked(&world, ticket, Some("spacing"));
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ),
        "{report:?}"
    );
}

#[test]
fn transient_queue_causes_wait_and_resume() {
    for cause in [
        "spacing",
        "queued",
        "repo_full",
        "main_fix",
        "marked",
        "prepare",
    ] {
        let world = World::new();
        world.jobs.resumable();
        let ticket = world.ticket(TicketKind::Task, &[]);
        occupy(&world);
        assert!(
            matches!(
                blocked(&world, ticket, Some(cause)).outcome,
                Outcome::Wait {
                    on: Wait::BuildSlot(_),
                    ..
                }
            ),
            "{cause}"
        );
        let first = world.store.jobs(ticket).unwrap().pop().unwrap();
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 1);
        world.store.drop_slot_hold("holder.slot.1").unwrap();
        assert_eq!(world.run(ticket), done(), "{cause}");
        assert!(
            world
                .jobs
                .resumed()
                .iter()
                .any(|(from, _)| Some(&from.0) == first.handle.as_ref())
        );
    }
}

#[test]
fn mixed_full_and_spacing_endings_wait_with_holders() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for cause in ["full", "spacing"] {
        assert!(matches!(
            blocked(&world, ticket, Some(cause)).outcome,
            Outcome::Wait { .. }
        ));
    }
    let outcome = blocked_after(&world, ticket, Some("spacing"), &|_| {
        occupy(&world);
    })
    .outcome;
    assert!(matches!(
        outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 3);
}

#[test]
fn restoring_waits_for_registration_then_resumes() {
    let world = World::new();
    world.jobs.resumable();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(matches!(
        blocked(&world, ticket, Some("restoring")).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    let first = world.store.jobs(ticket).unwrap().pop().unwrap();
    let before = world.job_kinds().len();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.job_kinds().len(), before);
    world.store.worker_registered("test-host", "test").unwrap();
    assert_eq!(world.run(ticket), done());
    assert!(
        world
            .jobs
            .resumed()
            .iter()
            .any(|(from, _)| Some(&from.0) == first.handle.as_ref())
    );
}

#[test]
fn restoring_endings_preserve_the_capacity_count() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.store.worker_registered("test-host", "test").unwrap();
    assert!(matches!(
        blocked(&world, ticket, Some("full")).outcome,
        Outcome::Wait { .. }
    ));
    for _ in 0..3 {
        assert!(matches!(
            blocked(&world, ticket, Some("restoring")).outcome,
            Outcome::Wait { .. }
        ));
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 1);
    }
}

#[test]
fn restoring_without_registration_waits_after_two_hours_even_if_empty() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(matches!(
        blocked(&world, ticket, Some("restoring")).outcome,
        Outcome::Wait { .. }
    ));
    world.clock.advance(Duration::from_secs(2 * 60 * 60 - 1));
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    world.clock.advance(Duration::from_secs(1));
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
}

#[test]
fn full_slots_wait_and_finish_the_job_without_a_retry() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(matches!(blocked(&world, ticket, Some("full")).outcome,
        Outcome::Wait { step: Step::Build, on: Wait::BuildSlot(host) } if host == "test-host"));
    let wait = world.store.slot_wait(ticket).unwrap().unwrap();
    assert_eq!(wait.count, 1);
    assert_eq!(wait.since_ms, Some(world.clock.now().0));
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert!(!yard::dispatcher::takes_lane(&world.store, ticket).unwrap());
    let events = world.record(ticket);
    assert!(
        world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .any(|row| row.name == "wip.saved")
    );
    assert!(
        !events
            .iter()
            .any(|name| name == "job.retried" || name == "pass_failed" || name == "parked")
    );
}

#[test]
fn full_slots_wait_then_resume_the_same_session_and_worktree() {
    let world = World::new();
    world.jobs.resumable();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let holder = occupy(&world);
    assert!(matches!(
        blocked(&world, ticket, Some("full")).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    let first = world.store.jobs(ticket).unwrap().pop().unwrap();
    let before = world.job_kinds().len();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.job_kinds().len(), before);
    world.store.drop_slot_hold("holder.slot.1").unwrap();
    assert_eq!(world.run(ticket), done());
    let resumed = world.jobs.resumed();
    assert!(
        resumed
            .iter()
            .any(|(from, _)| Some(&from.0) == first.handle.as_ref()),
        "{resumed:?}"
    );
    let specs = world.jobs.started();
    let builds: Vec<_> = specs
        .iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[0].worktree, builds[1].worktree);
    let wait = world.store.slot_wait(ticket).unwrap().unwrap();
    assert_eq!((wait.count, wait.since_ms), (1, None));
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "job.retried" || name == "pass_failed")
    );
    assert_ne!(holder, ticket);
}

#[test]
fn a_missing_session_starts_fresh_from_the_saved_work() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert!(matches!(
        blocked(&world, ticket, Some("full")).outcome,
        Outcome::Wait { .. }
    ));
    assert_eq!(world.run(ticket), done());
    assert!(world.jobs.resumed().is_empty());
    assert_eq!(
        world
            .job_kinds()
            .iter()
            .filter(|kind| **kind == JobKind::Build)
            .count(),
        2
    );
    assert!(
        world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .any(|row| row.name == "wip.saved")
    );
}

#[test]
fn a_third_full_wait_waits_even_across_heads() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for count in 1..=2 {
        world.git.set_head(sha(&format!("head-{count}")));
        assert!(matches!(
            blocked(&world, ticket, Some("full")).outcome,
            Outcome::Wait { .. }
        ));
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, count);
    }
    let outcome = blocked_after(&world, ticket, Some("full"), &|_| {
        occupy(&world);
    })
    .outcome;
    assert!(matches!(
        outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 3);
    assert!(
        !world
            .record(ticket)
            .iter()
            .any(|name| name == "job.retried")
    );
}

#[test]
fn two_hours_with_full_slots_waits_without_starting_another_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    blocked(&world, ticket, Some("full"));
    let before = world.job_kinds().len();
    world.clock.advance(Duration::from_secs(2 * 60 * 60 - 1));
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    world.clock.advance(Duration::from_secs(1));
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.job_kinds().len(), before);
}

#[test]
fn changing_steps_does_not_reset_the_consecutive_count() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    blocked(&world, ticket, Some("full"));
    blocked(&world, ticket, Some("full"));
    let outcome = blocked_kind(&world, ticket, JobKind::Review, Some("full"), &|_| {}).outcome;
    assert!(matches!(
        outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 3);
    assert!(world.record(ticket).iter().any(|name| name == "build.done"));
}

#[test]
fn a_slot_that_is_free_at_the_time_bound_resumes_instead_of_parking() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    blocked(&world, ticket, Some("full"));
    world.clock.advance(Duration::from_secs(2 * 60 * 60));
    world.store.drop_slot_hold("holder.slot.1").unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn a_build_cap_of_zero_waits_past_the_time_bound_and_resumes_when_it_returns() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    blocked(&world, ticket, Some("full"));
    world.store.note_build_cap("test-host", 0).unwrap();
    world.clock.advance(Duration::from_secs(2 * 60 * 60 + 1));
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ),
        "a closed host must only wait: {:?}",
        report.outcome
    );
    world.store.note_build_cap("test-host", 1).unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn a_build_cap_of_zero_with_a_slot_still_held_waits_and_keeps_the_waits_start() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    blocked(&world, ticket, Some("full"));
    let since = world.store.slot_wait(ticket).unwrap().unwrap().since_ms;
    assert!(since.is_some());
    world.store.note_build_cap("test-host", 0).unwrap();
    world.clock.advance(Duration::from_secs(2 * 60 * 60 + 1));
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::BuildSlot(_),
                ..
            }
        ),
        "a draining host must only wait: {:?}",
        report.outcome
    );
    assert_eq!(
        world.store.slot_wait(ticket).unwrap().unwrap().since_ms,
        since
    );
}

/// One slot, held, passes to another build while a ticket waits (t-2493).
#[test]
fn a_slot_that_passes_to_another_build_starts_no_job() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    blocked(&world, ticket, Some("full"));
    let before = world.job_kinds().len();
    world.clock.advance(Duration::from_secs(60));
    world.store.drop_slot_hold("holder.slot.1").unwrap();
    occupy(&world);
    world.store.claim_slot_hold("holder.slot.1", None).unwrap();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.job_kinds().len(), before);
    world.store.drop_slot_hold("holder.slot.1").unwrap();
    assert_eq!(world.run(ticket), done());
}

/// The slot order decides, whatever the stored holds show; the job that then
/// starts is told of the slot kept for it (t-2493).
#[test]
fn a_job_starts_only_with_a_slot_kept_and_is_told_so() {
    let world = World::new();
    world.jobs.resumable();
    let ticket = world.ticket(TicketKind::Task, &[]);
    blocked(&world, ticket, Some("full"));
    let before = world.job_kinds().len();
    world.jobs.keep_slots(false);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.job_kinds().len(), before);
    world.jobs.keep_slots(true);
    assert_eq!(world.run(ticket), done());
    let told: Vec<bool> = world.jobs.started()[before..]
        .iter()
        .map(|spec| spec.brief.contains("A build slot is kept for you"))
        .collect();
    assert!(told[0], "the job the slot is kept for");
    assert!(!told[1..].contains(&true), "no later job: {told:?}");
    // A resumed session is sent its news alone.
    let news: Vec<usize> = world
        .jobs
        .resumed_specs()
        .iter()
        .filter_map(|spec| spec.lane.news.as_deref())
        .map(|news| news.matches("A build slot is kept for you").count())
        .collect();
    assert_eq!(
        news.first(),
        Some(&1),
        "the resumed job is told once: {news:?}"
    );
    assert!(
        news[1..].iter().all(|told| *told == 0),
        "no later job: {news:?}"
    );
}

#[test]
fn a_host_with_no_known_cap_resumes_when_no_slot_is_held() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    blocked_kind(&world, ticket, JobKind::Review, Some("full"), &|job| {
        world.store.order_review(job, &sha("c1")).unwrap();
    });
    assert_eq!(world.run(ticket), done());
}

#[test]
fn an_unknown_cap_waits_until_no_slot_is_held() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let hold = |key: &str| yard::store::SlotHold {
        key: key.into(),
        host: yard::store::REVIEW_WORKER.into(),
        ticket: None,
        repo: REPO.into(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: None,
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    world.store.keep_slot_hold(&hold("old")).unwrap();
    blocked_kind(&world, ticket, JobKind::Review, Some("full"), &|job| {
        world.store.order_review(job, &sha("c1")).unwrap();
    });
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    world.clock.advance(Duration::from_secs(1));
    world.store.drop_slot_hold("old").unwrap();
    world.store.keep_slot_hold(&hold("new")).unwrap();
    world.store.claim_slot_hold("new", None).unwrap();
    assert!(matches!(world.run(ticket).outcome, Outcome::Wait { .. }));
    world.store.drop_slot_hold("new").unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn claiming_a_slot_resets_the_count_before_another_timeout() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    blocked(&world, ticket, Some("full"));
    blocked(&world, ticket, Some("full"));
    let report = blocked_after(&world, ticket, Some("full"), &|job| {
        let key = format!("{job}.slot.1");
        world
            .store
            .keep_slot_hold(&yard::store::SlotHold {
                key: key.clone(),
                host: "test-host".into(),
                ticket: Some(ticket.0),
                repo: REPO.into(),
                slot: 1,
                builds: None,
                mem_mb: 0,
                disk_gb: 0,
                until_ms: None,
                claim_by_ms: Some(world.clock.now().0 + 10_000),
                guard_pid: None,
                started_ms: None,
            })
            .unwrap();
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 2);
        world.store.claim_slot_hold(&key, None).unwrap();
        assert!(world.store.slot_wait(ticket).unwrap().is_none());
        world.store.drop_slot_hold(&key).unwrap();
    });
    assert!(matches!(
        report.outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 1);
}

#[test]
fn an_unpark_resets_the_consecutive_count() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    blocked(&world, ticket, Some("full"));
    blocked(&world, ticket, Some("full"));
    assert!(matches!(
        blocked(&world, ticket, Some("full")).outcome,
        Outcome::Wait { .. }
    ));
    world.store.append_event(ticket, "parked", &serde_json::json!({"step":"build", "reason":"environment", "seen":"other failure", "logs":[]})).unwrap();
    unpark(&world, ticket);
    assert!(world.store.slot_wait(ticket).unwrap().is_none());
    assert!(matches!(
        blocked(&world, ticket, Some("full")).outcome,
        Outcome::Wait { .. }
    ));
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 1);
}

#[test]
fn recovery_uses_the_workers_effective_cap_not_the_requested_cap() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    occupy(&world);
    blocked(&world, ticket, Some("full"));
    world
        .store
        .set_caps(
            "test-host",
            yard::store::Caps {
                lanes: 4,
                builds: 4,
            },
        )
        .unwrap();
    world.store.note_build_cap("test-host", 1).unwrap();
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::BuildSlot(_),
            ..
        }
    ));
    world.store.note_build_cap("test-host", 2).unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn a_review_waits_for_its_execution_pool_not_the_lanes_host() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let host = yard::store::REVIEW_WORKER;
    occupy_on(&world, host);
    world.store.note_build_cap(host, 1).unwrap();
    let first = blocked_kind(&world, ticket, JobKind::Review, Some("full"), &|job| {
        world.store.order_review(job, &sha("c1")).unwrap();
    });
    assert!(
        matches!(first.outcome, Outcome::Wait { on: Wait::BuildSlot(ref pool), .. } if pool == host)
    );
    let before = world.job_kinds().len();
    assert!(
        matches!(world.run(ticket).outcome, Outcome::Wait { on: Wait::BuildSlot(ref pool), .. } if pool == host)
    );
    assert_eq!(world.job_kinds().len(), before);
    world.store.drop_slot_hold("holder.slot.1").unwrap();
    assert_eq!(world.run(ticket), done());
}

/// A ticket moved since its job timed out waits for its new host's slots,
/// and starts its next job there (t-2804).
#[test]
fn a_moved_tickets_job_starts_by_its_new_hosts_slots() {
    for full in ["test-host", "other-host"] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        blocked(&world, ticket, Some("full"));
        occupy_on(&world, full);
        world
            .store
            .set_caps(
                "other-host",
                yard::store::Caps {
                    lanes: 4,
                    builds: 1,
                },
            )
            .unwrap();
        let payload = serde_json::json!(
            { "from": "test-host", "to": "other-host", "by": "yardd", "saved": "abc123" }
        );
        world
            .store
            .append_event(ticket, "placement.moved", &payload)
            .unwrap();
        world.store.release_claim(ticket, "lane-a").unwrap();
        let before = world.job_kinds().len();
        let mut conductor = world.conductor("run@other-host");
        conductor.host = "other-host".to_string();
        let outcome = conductor.run(ticket).unwrap().outcome;
        if full == "test-host" {
            assert!(world.job_kinds().len() > before, "{outcome:?}");
            assert_eq!(outcome, Outcome::Done);
        } else {
            assert!(
                matches!(outcome, Outcome::Wait { on: Wait::BuildSlot(ref host), .. } if host == full),
                "{outcome:?}"
            );
            assert_eq!(world.job_kinds().len(), before);
        }
    }
}

fn occupy(world: &World) -> TicketId {
    occupy_on(world, "test-host")
}

fn occupy_on(world: &World, host: &str) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .keep_slot_hold(&yard::store::SlotHold {
            key: "holder.slot.1".into(),
            host: host.into(),
            ticket: Some(ticket.0),
            repo: REPO.into(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    ticket
}

#[test]
fn disk_and_plain_environment_failures_park_immediately() {
    for cause in [Some("disk"), None] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let Outcome::Park(park) = blocked(&world, ticket, cause).outcome else {
            panic!("expected environment park");
        };
        assert_eq!(park.reason, ParkReason::Environment);
        assert!(
            world
                .store
                .slot_wait(ticket)
                .unwrap()
                .is_none_or(|wait| wait.count == 0 && wait.since_ms.is_none())
        );
    }
}

#[test]
fn a_timeout_from_another_job_does_not_classify_an_environment_failure() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .record_slot_wait(ticket, "an-old-job", "full")
        .unwrap();
    let Outcome::Park(park) = blocked(&world, ticket, None).outcome else {
        panic!("expected environment park");
    };
    assert_eq!(park.reason, ParkReason::Environment);
    assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, 0);
}
