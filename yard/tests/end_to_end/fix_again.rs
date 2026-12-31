//! Which fixes are told to question the earlier one (t-1816): those sent a
//! finding that an earlier fix was sent and a later verify left open.

use super::*;

fn verify(
    open: &[FindingId],
    quotes: Vec<(FindingId, yard::ports::job_runner::Quote)>,
    new: &[&str],
) -> JobOutput {
    JobOutput::Verify {
        quotes,
        reading: None,
        open: open.to_vec(),
        blocks_main: Vec::new(),
        new: new.iter().map(|text| text.to_string()).collect(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    }
}

/// A ticket whose review finds one defect, and whose verifies are
/// `verifies`, in order.
fn reviewed(world: &World, verifies: Vec<JobOutput>) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("FIRST defect".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for output in verifies {
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, output);
    }
    ticket
}

/// Each fix the ticket ran, as whether it reads the method and what its
/// findings said.
fn fixes(world: &World) -> Vec<(bool, Vec<String>)> {
    world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .map(|spec| {
            let bodies = spec.findings.into_iter().map(|finding| finding.body);
            (spec.lane.fix_again, bodies.collect())
        })
        .collect()
}

/// Drives `ticket`, with its first verify's form quoting the finding it
/// keeps open, as `yard job end` stores it; no later verify leaves a form.
fn drive_quoted(world: &World, ticket: TicketId) -> Outcome {
    let started = |kind| {
        let verifies: Vec<_> = world
            .store
            .jobs(ticket)
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == JobKind::Verify)
            .collect();
        if kind == JobKind::Verify && verifies.len() == 1 {
            let form = serde_json::json!({"findings": {"1": "open"}, "quotes": {"1": {
                "file": "src/lib.rs", "line": "still broken 1", "why": "no test reaches it",
            }}});
            world
                .store
                .insert_handoff(verifies[0].id, ticket, "verify", "done", &form)
                .unwrap();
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
    drive_with(world, &conductor, ticket)
}

/// A first fix reads nothing new, and nor does the first fix of a finding a
/// verify added; a fix of one that survived a fix reads the method, with the
/// finding marked whether or not a verify quoted it.
#[test]
fn only_a_fix_of_a_finding_that_survived_a_fix_reads_the_method() {
    let world = World::new();
    // Only the first verify leaves a form, so the brief of the last fix has
    // no quote to show for the second finding.
    let ticket = reviewed(
        &world,
        vec![
            verify(&[FindingId(1)], quoted(&[FindingId(1)]), &[]),
            verify(&[], Vec::new(), &["SECOND defect"]),
            verify(&[FindingId(2)], quoted(&[FindingId(2)]), &[]),
            verify(&[], Vec::new(), &[]),
        ],
    );
    // Open after two verifies in a row, the second finding parks for a role.
    let Outcome::Park(report) = drive_quoted(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::FindingStuck);
    unpark_ruling(&world, ticket, "try it once more");
    assert_eq!(drive(&world, ticket), Outcome::Done);

    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 4, "{fixes:?}");
    let again: Vec<bool> = fixes.iter().map(|(again, _)| *again).collect();
    assert_eq!(again, [false, true, false, true], "{fixes:?}");
    assert_eq!(fixes[0].1, ["FIRST defect"]);
    assert!(
        fixes[1].1[0].contains("kept it open, quoting this line of `src/lib.rs`"),
        "{fixes:?}"
    );
    assert_eq!(fixes[2].1, ["SECOND defect"]);
    assert_eq!(fixes[3].1, ["SECOND defect\n  - A verify kept it open."]);
}

/// A CI fix after a fix that did not hold is sent no finding and reads none
/// of the method.
#[test]
fn a_ci_fix_after_a_repeat_fix_reads_none_of_the_method() {
    let world = World::new();
    let ticket = reviewed(
        &world,
        vec![
            verify(&[FindingId(1)], quoted(&[FindingId(1)]), &[]),
            verify(&[], Vec::new(), &[]),
        ],
    );
    world.code_host.open_with(CheckState::Failed);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(drive(&world, ticket), rerun);
    let failed = FakeCodeHost::snapshot_at(&sha("c3"), CheckState::Failed, 2);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    world.run(ticket);

    let fixes = fixes(&world);
    assert_eq!(fixes.len(), 3, "{fixes:?}");
    // No verify left a form, so the repeat fix's finding has no quote.
    assert_eq!(
        fixes[1],
        (
            true,
            vec!["FIRST defect\n  - A verify kept it open.".to_string()]
        )
    );
    assert_eq!(fixes[2], (false, Vec::new()));
}

/// A pass of a ticket with a long record must not load that record: it would
/// slow every step of a busy ticket until the lane stops. This one runs from
/// the claim to the merge, through a fix that did not hold.
#[test]
fn a_whole_run_loads_no_more_events_of_a_longer_history() {
    let loaded = |size: usize| {
        let mut world = World::new();
        let ticket = reviewed(
            &world,
            vec![
                verify(&[FindingId(1)], quoted(&[FindingId(1)]), &[]),
                verify(&[], Vec::new(), &[]),
            ],
        );
        for n in 0..size {
            let head = format!("old{n}");
            for (name, payload) in [
                (
                    "ticket.edited",
                    serde_json::json!({"by": format!("role {n}")}),
                ),
                (
                    "verdict.posted",
                    serde_json::json!({"head": head, "state": "failure"}),
                ),
                (
                    "flake.seen",
                    serde_json::json!({"test": "widget::holds_three", "commit": head,
                                       "host": "ci"}),
                ),
                ("worktree.moved", serde_json::json!({"commit": head})),
            ] {
                world.store.append_event(ticket, name, &payload).unwrap();
            }
        }
        let operation = yard::store::testing::count_operation(&mut world.store);
        assert_eq!(drive_quoted(&world, ticket), Outcome::Done);
        let rows = operation.taken().event_rows;
        let again: Vec<bool> = fixes(&world).iter().map(|(again, _)| *again).collect();
        assert_eq!(again, [false, true], "{size}");
        rows
    };
    assert_eq!(loaded(3), loaded(30));
}
