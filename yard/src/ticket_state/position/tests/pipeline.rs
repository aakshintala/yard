//! The pipeline: the walk, its node events and its merge guard.

use super::*;

// The pipeline: the walk, its node events and its merge guard.

fn fix_only(number: u32) -> Event {
    round(number).remove(0)
}

/// The record as stored rows, each name and payload as `to_record` writes.
fn rows(events: &[Event]) -> Vec<crate::store::EventRow> {
    events
        .iter()
        .enumerate()
        .map(|(seq, event)| {
            let (name, payload) = event.to_record().unwrap();
            crate::store::EventRow {
                seq: seq as i64 + 1,
                ticket: TicketId(1),
                name,
                payload,
                at: crate::types::Timestamp(0),
            }
        })
        .collect()
}

fn read(rows: &[crate::store::EventRow]) -> Vec<Event> {
    rows.iter()
        .map(|row| Event::from_row(row).unwrap())
        .collect()
}

#[test]
fn a_record_written_before_node_events_folds_to_the_same_position() {
    use serde_json::json;
    // A ticket's record as stored before events carried `node` and
    // `outcome`: built, shipped, reviewed with a finding, fixed, and the
    // fix checked, pushed and green.
    let stored = [
        (
            "claim.done",
            json!({"holder": "run@m1", "worktree": {"path": "worktrees/t-1", "branch": "yard/t-1"}}),
        ),
        (
            "job.model_picked",
            json!({"job": 9, "model": "m", "provider": "p"}),
        ),
        ("questions.done", json!({"job": 9, "questions": []})),
        ("build.done", json!({"job": 1, "commit": "c1"})),
        ("check.done", json!({"job": 2, "commit": "c1"})),
        ("push.done", json!({"commit": "c1"})),
        ("open_pr.done", json!({"pr": 5})),
        ("wait_ci.done", json!({"commit": "c1"})),
        (
            "review.done",
            json!({"job": 3, "review": 1, "commit": "c1", "findings": [3], "kind": "code", "causes": ["implementation"]}),
        ),
        (
            "review.done",
            json!({"job": 4, "review": 2, "commit": "c1", "findings": [], "kind": "behaviour"}),
        ),
        (
            "fix.done",
            json!({"job": 5, "commit": "f1", "round": 1, "findings": [3]}),
        ),
        ("check.done", json!({"job": 6, "commit": "f1"})),
        ("push.done", json!({"commit": "f1"})),
        ("wait_ci.done", json!({"commit": "f1"})),
    ];
    let old: Vec<crate::store::EventRow> = stored
        .iter()
        .enumerate()
        .map(|(seq, (name, payload))| crate::store::EventRow {
            seq: seq as i64 + 1,
            ticket: TicketId(1),
            name: name.to_string(),
            payload: payload.clone(),
            at: crate::types::Timestamp(0),
        })
        .collect();
    let events = read(&old);
    let derived = position(
        Shape::from(TicketKind::Task).on(publish_first()),
        &events,
        None,
    );
    assert_eq!(derived.position, Position::Run(Step::Verify));
    assert_eq!(derived.rounds, Rounds::during(1));
    // Written now, with `node` and `outcome`, the record folds the same.
    let marked = rows(&events);
    assert!(marked.iter().all(|row| row.name == "job.model_picked"
        || row.name == "claim.done"
        || row.payload.get("node").is_some()));
    assert_eq!(read(&marked), events);
    // Each prefix of the old record is where today's order puts it.
    let steps: Vec<Step> = (1..=old.len())
        .map(|n| {
            next_step(
                Shape::from(TicketKind::Task).on(publish_first()),
                &Facts::fold(&read(&old[..n])),
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            Step::Questions,
            Step::Questions,
            Step::Build,
            Step::Check,
            Step::Push,
            Step::OpenPr,
            Step::WaitCi,
            Step::Review,
            Step::Review,
            Step::Fix,
            Step::Check,
            Step::Push,
            Step::WaitCi,
            Step::Verify,
        ]
    );
}

#[test]
fn a_fix_that_ended_question_is_not_a_round() {
    let mut events = up_to_review(&[1]);
    events.extend(round(1));
    let mut stored = rows(&events);
    let before = position(TicketKind::Task.into(), &read(&stored), None);
    assert_eq!(before.rounds, Rounds::starting(2, false));
    let mut asked = rows(&[fix_only(2)]).remove(0);
    asked.payload["outcome"] = serde_json::json!("question");
    stored.push(asked);
    let after = position(TicketKind::Task.into(), &read(&stored), None);
    assert_eq!(after.position, Position::Run(Step::Fix));
    assert_eq!(after.rounds, Rounds::starting(2, false));
}

#[test]
fn rounds_before_count_toward_the_rounds_node_s_limit() {
    let shape = Shape {
        kind: TicketKind::Task,
        diagnose_first: false,
        rounds_before: 3,
        labels: Default::default(),
        pipeline: Pipeline::default_pipeline(),
        limits: Limits::DEFAULT,
        review: Default::default(),
    };
    let derived = position(shape, &up_to_review(&[1]), None);
    assert_eq!(derived.position, Position::Run(Step::Fix));
    assert_eq!(derived.rounds, Rounds::starting(4, false));
    assert!(derived.rounds.alert);
    let shape = Shape {
        rounds_before: 5,
        ..shape
    };
    assert_eq!(
        reason(position(shape, &up_to_review(&[1]), None).position),
        Some(ParkReason::RoundLimit)
    );
}

fn walked(pipeline: &Pipeline, events: &[Event]) -> Step {
    pipeline.walk(TicketKind::Task.into(), &Facts::fold(events))
}

/// The default with `edit` applied to the node named `name`.
fn edited(name: &str, edges: &[(&str, &str)]) -> Pipeline {
    let mut pipeline = Pipeline::default_pipeline().clone();
    let node = pipeline.nodes.iter_mut().find(|n| n.name == name).unwrap();
    node.edges = edges
        .iter()
        .map(|(outcome, to)| (outcome.to_string(), to.to_string()))
        .collect();
    pipeline
}

#[test]
fn a_fix_round_reaches_the_verify_by_the_edges_of_the_first_review() {
    let default = Pipeline::default_pipeline();
    let mut events = up_to_review(&[3]);
    assert_eq!(walked(default, &events), Step::Fix);
    events.push(fix_only(1));
    // The fix's commit goes through check, push and CI by the same edges.
    assert_eq!(walked(default, &events), Step::Check);
    events.extend(shipped("f1"));
    // Then back at the review node, whose job after a fix is its verify.
    assert_eq!(walked(default, &events), Step::Verify);
    // The verify is the review node's: a pipeline with a second review
    // node in place of the first runs it there, by the same edges.
    let mut renamed = Pipeline::default_pipeline().clone();
    for node in &mut renamed.nodes {
        for (_, to) in &mut node.edges {
            if to == "code_review" {
                *to = "renamed_review".to_string();
            }
        }
        if node.name == "code_review" {
            node.name = "renamed_review".to_string();
        }
    }
    // A record of that pipeline names its node.
    let mut written = events.clone();
    for event in &mut written {
        if let Event::Reviewed {
            node,
            kind: ReviewKind::Code,
            ..
        } = event
        {
            *node = Some("renamed_review".to_string());
        }
    }
    assert_eq!(walked(&renamed, &written), Step::Verify);
}

#[test]
fn a_merge_is_not_made_with_an_open_finding_whatever_the_edges() {
    let to_merge = edited(
        "behaviour_review",
        &[("approved", "merge"), ("findings", "merge")],
    );
    let mut events = up_to_review(&[3]);
    assert_eq!(walked(&to_merge, &events), Step::Fix);
    events.extend(round_open(1, &[3], &[]));
    assert_eq!(walked(&to_merge, &events), Step::Fix);
    // A fix not yet verified does not merge either.
    events.push(fix_only(2));
    events.extend(shipped("f2"));
    assert_eq!(walked(&to_merge, &events), Step::Verify);
    // And a pipeline whose build leads straight to merge still checks,
    // ships and reviews first.
    let rushed = edited("build", &[("done", "merge")]);
    let built = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
    ];
    assert_eq!(walked(&rushed, &built), Step::Check);
    let mut green = up_to_review(&[]);
    green.truncate(green.len() - 2);
    assert_eq!(walked(&rushed, &green), Step::Review);
}

/// The default with a formatter's check, `format`, as a `command` node
/// between the build and the check, its `fail` to the repair.
fn with_format() -> Pipeline {
    use super::super::super::pipeline::{Command, Node, NodeType};
    let mut pipeline = edited("build", &[("done", "format")]);
    let mut format = Node::new(
        "format",
        NodeType::Command,
        &[("pass", "check"), ("fail", "repair")],
    );
    format.command = Some(Command {
        run: "cargo fmt --check".to_string(),
        timeout_secs: None,
        receipt: false,
    });
    let at = pipeline
        .nodes
        .iter()
        .position(|n| n.name == "check")
        .unwrap();
    pipeline.nodes.insert(at, format);
    pipeline
}

fn built_to(commit: &str) -> Vec<Event> {
    vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha(commit),
            node: None,
        },
    ]
}

/// A `command` node runs on each new head, before the check; its
/// failure goes to the repair (the check step runs it), and a pass on
/// an older head is not one on this.
#[test]
fn a_command_node_runs_on_the_head_and_its_failure_goes_to_the_repair() {
    let pipeline = with_format();
    let mut events = built_to("c1");
    assert_eq!(walked(&pipeline, &events), Step::Command);
    let task: Shape = TicketKind::Task.into();
    let due = pipeline.command_due(task, &Facts::fold(&events)).unwrap();
    assert_eq!(due.name, "format");
    let failed = Event::CommandFailed {
        job: JobId(2),
        commit: sha("c1"),
        node: "format".to_string(),
        files: vec!["src/lib.rs".to_string()],
        log: "Diff in src/lib.rs".to_string(),
    };
    events.push(failed.clone());
    // The repair is the check step's job, sent the command's log.
    assert_eq!(walked(&pipeline, &events), Step::Check);
    let facts = Facts::fold(&events);
    let failure = facts.check_failed.as_ref().unwrap();
    assert!(failure.log.contains("src/lib.rs"), "{}", failure.log);
    // A command's failure is not the check's: on the default, which
    // has no such node, the check still runs.
    assert!(!facts.failed_here(None));
    events.push(Event::CheckRepaired {
        job: JobId(3),
        commit: sha("c2"),
        node: None,
    });
    assert_eq!(walked(&pipeline, &events), Step::Command);
    events.push(Event::CommandPassed {
        job: JobId(4),
        commit: sha("c2"),
        node: "format".to_string(),
        receipt: None,
    });
    assert_eq!(walked(&pipeline, &events), Step::Check);
    // The events keep their node through the store.
    assert_eq!(read(&rows(std::slice::from_ref(&failed))), vec![failed]);
}

/// A failed command is not a failed check: the last failed check stays the
/// one a repair placed on a later head is told of, and there is none when only
/// a command failed (t-1534).
#[test]
fn a_failed_command_is_not_the_last_failed_check() {
    let command = Event::CommandFailed {
        job: JobId(4),
        commit: sha("c2"),
        node: "format".to_string(),
        files: Vec::new(),
        log: "Diff in src/lib.rs".to_string(),
    };
    let merged = Event::MainMerged {
        commit: sha("m1"),
        carried: false,
    };
    let mut events = built_to("c1");
    events.extend([command.clone(), merged.clone()]);
    assert_eq!(Facts::fold(&events).last_check_failed, None);

    let mut events = built_to("c1");
    events.extend([
        Event::CheckFailed {
            job: JobId(2),
            commit: sha("c1"),
            tests: vec!["widgets::holds_three".to_string()],
            running: None,
            log: "check log".to_string(),
            named: true,
        },
        Event::CheckRepaired {
            job: JobId(3),
            commit: sha("c2"),
            node: None,
        },
        command,
        merged,
    ]);
    let last = Facts::fold(&events).last_check_failed.unwrap();
    assert_eq!((last.job, last.commit), (JobId(2), sha("c1")));
    assert_eq!(last.tests, ["widgets::holds_three"]);
}

/// A cycle through a `park` node released twice holds at the park on
/// the third lap: the walk goes round the cycle without a cap, each lap
/// using up one release.
#[test]
fn a_cycle_through_a_park_node_released_twice_holds_at_the_park_on_the_third_lap() {
    use super::super::super::pipeline::{Node, NodeType};
    let mut pipeline = edited("build", &[("done", "hold")]);
    let mut hold = Node::new("hold", NodeType::Park, &[("released", "hold_two")]);
    hold.reason = Some(ParkReason::Environment);
    let mut hold_two = Node::new("hold_two", NodeType::Park, &[("released", "hold")]);
    hold_two.reason = Some(ParkReason::Environment);
    pipeline.nodes.insert(3, hold);
    pipeline.nodes.insert(4, hold_two);
    let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
    let mut events = built_to("c1");
    let release = |events: &mut Vec<Event>| {
        events.push(Event::Parked(ParkReport {
            step: Step::Park,
            reason: ParkReason::Environment,
            seen: "hold".to_string(),
            logs: Vec::new(),
        }));
        events.push(unparked(None));
    };
    release(&mut events);
    // One release: the second park holds.
    assert_eq!(walked(pipeline, &events), Step::Park);
    release(&mut events);
    // Two: the first park, come to again on the next lap, does.
    assert_eq!(walked(pipeline, &events), Step::Park);
    let at = pipeline.park_due(TicketKind::Task.into(), &Facts::fold(&events));
    assert_eq!(at.map(|node| node.name.as_str()), Some("hold"));
}

/// With `limit = { park = 6 }` on the fix node, review and fix rounds 3
/// to 5 each run a configured command node in the cycle, round 6 parks
/// `round_limit`, and no head goes on to the merge without that
/// command's pass on it.
#[test]
fn a_command_in_a_review_and_fix_cycle_runs_each_round_and_the_limit_parks_round_six() {
    let mut pipeline = with_format();
    pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "fix")
        .unwrap()
        .edges = vec![("done".to_string(), "format".to_string())];
    let task: Shape = TicketKind::Task.into();
    let mut events = up_to_review(&[1]);
    events.insert(
        3,
        Event::CommandPassed {
            job: JobId(9),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        },
    );
    for n in 1..=5u32 {
        let mut next = round(n);
        let fixed = next.remove(0);
        events.push(fixed);
        // The new head has no pass of the command yet: it runs, and
        // nothing goes on to the check, the review or the merge.
        let facts = Facts::fold(&events);
        assert_eq!(pipeline.walk(task, &facts), Step::Command, "round {n}");
        assert_eq!(
            pipeline.command_due(task, &facts).map(|n| n.name.as_str()),
            Some("format"),
            "round {n}"
        );
        events.push(Event::CommandPassed {
            job: JobId(10 + i64::from(n)),
            commit: sha(&format!("f{n}")),
            node: "format".to_string(),
            receipt: None,
        });
        events.extend(next);
        let facts = Facts::fold(&events);
        assert_ne!(pipeline.walk(task, &facts), Step::Merge, "round {n}");
    }
    let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
    match position(task.on(pipeline), &events, None).position {
        Position::Park(report) => {
            assert_eq!(report.step, Step::Fix);
            assert_eq!(report.reason, ParkReason::RoundLimit);
        }
        other => panic!("expected the round limit's park, got {other:?}"),
    }
}

/// A `command` with no `receipt` runs each time the walk reaches it,
/// on a head it has passed too: by a loop back to it, or a placement.
#[test]
fn a_command_without_a_receipt_runs_again_when_reached_again_on_a_head_it_passed() {
    let mut pipeline = with_format();
    let check = pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "check")
        .unwrap();
    check.edges = vec![
        ("pass".to_string(), "publish".to_string()),
        ("fail".to_string(), "format".to_string()),
    ];
    let mut events = built_to("c1");
    events.push(Event::CommandPassed {
        job: JobId(4),
        commit: sha("c1"),
        node: "format".to_string(),
        receipt: None,
    });
    assert_eq!(walked(&pipeline, &events), Step::Check);
    // The check fails on that head and the loop comes back to the
    // command, which has not run since.
    events.push(Event::CheckFailed {
        job: JobId(5),
        commit: sha("c1"),
        tests: Vec::new(),
        running: None,
        log: "failed".to_string(),
        named: false,
    });
    assert_eq!(walked(&pipeline, &events), Step::Command);
    // Its second pass answers the second visit.
    events.push(Event::CommandPassed {
        job: JobId(6),
        commit: sha("c1"),
        node: "format".to_string(),
        receipt: None,
    });
    assert_ne!(walked(&pipeline, &events), Step::Command);
    // A placement at it runs it again.
    let mut placed = built_to("c1");
    placed.push(Event::CommandPassed {
        job: JobId(4),
        commit: sha("c1"),
        node: "format".to_string(),
        receipt: None,
    });
    placed.push(Event::TicketPlaced {
        after_job: None,
        node: "format".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    assert_eq!(walked(&pipeline, &placed), Step::Command);
    // With a receipt, a pass on the head answers any visit.
    pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "format")
        .unwrap()
        .command
        .as_mut()
        .unwrap()
        .receipt = true;
    assert_ne!(walked(&pipeline, &events[..4]), Step::Command);
}

/// A fix that changes no file leaves the head as it was; a command with
/// no `receipt` that the walk comes to after it runs again, and one
/// with a receipt does not.
#[test]
fn a_fix_that_changes_no_file_makes_a_command_without_a_receipt_run_again() {
    let mut pipeline = with_format();
    let mut events = built_to("c1");
    events.push(Event::CommandPassed {
        job: JobId(4),
        commit: sha("c1"),
        node: "format".to_string(),
        receipt: None,
    });
    assert_eq!(walked(&pipeline, &events), Step::Check);
    events.push(Event::Fixed {
        job: JobId(5),
        commit: sha("c1"),
        round: 1,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    assert_eq!(walked(&pipeline, &events), Step::Command);
    pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "format")
        .unwrap()
        .command
        .as_mut()
        .unwrap()
        .receipt = true;
    assert_ne!(walked(&pipeline, &events), Step::Command);
}

/// A `park` node parks the ticket with its reason; an unpark of that
/// park continues the walk by its `released` edge, and an unpark of
/// another park does not release it.
#[test]
fn a_park_node_parks_the_ticket_and_an_unpark_releases_it() {
    use super::super::super::pipeline::{Node, NodeType};
    let mut pipeline = edited("build", &[("done", "hold")]);
    let mut hold = Node::new("hold", NodeType::Park, &[("released", "check")]);
    hold.reason = Some(ParkReason::Environment);
    pipeline.nodes.insert(3, hold);
    let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
    let shape = Shape::from(TicketKind::Task).on(pipeline);
    let mut events = built_to("c1");
    match position(shape, &events, None).position {
        Position::Park(report) => {
            assert_eq!(report.reason, ParkReason::Environment);
            assert_eq!(report.step, Step::Park);
        }
        other => panic!("{other:?}"),
    }
    events.push(Event::Parked(ParkReport {
        step: Step::Park,
        reason: ParkReason::Environment,
        seen: "hold".to_string(),
        logs: Vec::new(),
    }));
    events.push(unparked(None));
    assert_eq!(walked(pipeline, &events), Step::Check);
}

/// A park visited a third time in a cycle still waits for its own
/// release: the walk does not leave it for the merge guard.
#[test]
fn a_park_node_on_a_third_visit_still_waits_for_its_release() {
    use super::super::super::pipeline::{Node, NodeType};
    let mut pipeline = edited("build", &[("done", "hold")]);
    let mut hold = Node::new("hold", NodeType::Park, &[("released", "hold")]);
    hold.reason = Some(ParkReason::Environment);
    pipeline.nodes.insert(3, hold);
    let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
    let mut events = built_to("c1");
    for _ in 0..2 {
        events.push(Event::Parked(ParkReport {
            step: Step::Park,
            reason: ParkReason::Environment,
            seen: "hold".to_string(),
            logs: Vec::new(),
        }));
        events.push(unparked(None));
    }
    assert_eq!(walked(pipeline, &events), Step::Park);
}

/// An unpark's release of a `park` node survives the results of the
/// nodes after it: the next walk passes the park again.
#[test]
fn a_park_release_is_kept_across_downstream_results() {
    use super::super::super::pipeline::{Node, NodeType};
    let mut pipeline = edited("build", &[("done", "hold")]);
    let mut hold = Node::new("hold", NodeType::Park, &[("released", "check")]);
    hold.reason = Some(ParkReason::Environment);
    pipeline.nodes.insert(3, hold);
    let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
    let mut events = built_to("c1");
    events.push(Event::Parked(ParkReport {
        step: Step::Park,
        reason: ParkReason::Environment,
        seen: "hold".to_string(),
        logs: Vec::new(),
    }));
    events.push(unparked(None));
    events.push(Event::Checked {
        job: JobId(2),
        commit: sha("c1"),
        receipt: None,
    });
    assert_ne!(walked(pipeline, &events), Step::Park);
}

/// A passed command run counts against the node's `limit`, as a
/// failed one does.
#[test]
fn a_passed_command_run_counts_against_its_limit() {
    let mut events = built_to("c1");
    for job in [4, 5] {
        events.push(Event::CommandPassed {
            job: JobId(job),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
    }
    assert_eq!(Facts::fold(&events).node_runs.get("format"), Some(&2));
}

/// A command with a pass edge to itself and a park limit: two passes
/// are two runs against the limit, and the walk stays at the node so the
/// limit is enforced, not left through the merge guard.
#[test]
fn a_command_cycle_on_pass_reaches_its_limit() {
    use super::super::super::rounds::Limit;
    let mut pipeline = with_format();
    let format = pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "format")
        .unwrap();
    format.edges = vec![
        ("pass".to_string(), "format".to_string()),
        ("fail".to_string(), "repair".to_string()),
    ];
    format.limit = Some(Limit {
        alert: None,
        park: 3,
        reason: ParkReason::RoundLimit,
        per_unpark: None,
        max_round: None,
    });
    let mut events = built_to("c1");
    for job in [4, 5] {
        events.push(Event::CommandPassed {
            job: JobId(job),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: None,
        });
    }
    assert_eq!(walked(&pipeline, &events), Step::Command);
    let facts = Facts::fold(&events);
    let hit = pipeline.limit_hit(TicketKind::Task.into(), &facts, Step::Command);
    assert_eq!(hit.map(|(reason, _)| reason), Some(ParkReason::RoundLimit));
}

/// A receipted command in a cycle still uses up one record per visit:
/// its first pass does not answer the later laps, so the walk comes to
/// it again and its limit is enforced; no walk leaves the graph.
#[test]
fn a_receipted_command_cycle_on_pass_reaches_its_limit() {
    use super::super::super::rounds::Limit;
    let mut pipeline = with_format();
    let format = pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "format")
        .unwrap();
    format.edges = vec![
        ("pass".to_string(), "format".to_string()),
        ("fail".to_string(), "repair".to_string()),
    ];
    format.command.as_mut().unwrap().receipt = true;
    format.limit = Some(Limit {
        alert: None,
        park: 3,
        reason: ParkReason::RoundLimit,
        per_unpark: None,
        max_round: None,
    });
    let mut events = built_to("c1");
    for job in [4, 5] {
        events.push(Event::CommandPassed {
            job: JobId(job),
            commit: sha("c1"),
            node: "format".to_string(),
            receipt: (job == 5).then_some(JobId(4)),
        });
    }
    assert_eq!(walked(&pipeline, &events), Step::Command);
    let facts = Facts::fold(&events);
    let hit = pipeline.limit_hit(TicketKind::Task.into(), &facts, Step::Command);
    assert_eq!(hit.map(|(reason, _)| reason), Some(ParkReason::RoundLimit));
}

/// Two checks on one head, a failure and then a pass, are two visits of
/// the `check` node: the first follows its `fail` edge, so the command
/// it leads to runs again before the pass is reached.
#[test]
fn a_check_visit_follows_its_own_result_when_a_head_was_checked_twice() {
    let mut pipeline = with_format();
    pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "check")
        .unwrap()
        .edges = vec![
        ("pass".to_string(), "publish".to_string()),
        ("fail".to_string(), "format".to_string()),
    ];
    let mut events = built_to("c1");
    events.push(Event::CommandPassed {
        job: JobId(4),
        commit: sha("c1"),
        node: "format".to_string(),
        receipt: None,
    });
    events.push(Event::CheckFailed {
        job: JobId(5),
        commit: sha("c1"),
        tests: Vec::new(),
        running: None,
        log: "failed".to_string(),
        named: false,
    });
    events.push(Event::Checked {
        job: JobId(6),
        commit: sha("c1"),
        receipt: None,
    });
    // The failure's edge leads back to the command, which has passed
    // once and is owed a second pass before the second check counts.
    assert_eq!(walked(&pipeline, &events), Step::Command);
}

/// `when = "bug"` runs a node for a bug only; the default's
/// `diagnose_first` for a bug or a ticket marked so.
#[test]
fn when_bug_runs_a_job_node_only_for_a_bug() {
    use super::super::super::pipeline::When;
    let mut pipeline = Pipeline::default_pipeline().clone();
    pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "diagnose")
        .unwrap()
        .when = Some(When::Bug);
    let events = vec![claimed(), asked(&[])];
    let facts = Facts::fold(&events);
    let marked = Shape {
        diagnose_first: true,
        ..Shape::from(TicketKind::Task)
    };
    assert_eq!(pipeline.walk(marked, &facts), Step::Build);
    assert_eq!(
        pipeline.walk(TicketKind::Bug.into(), &facts),
        Step::Diagnose
    );
    let default = Pipeline::default_pipeline();
    assert_eq!(default.walk(marked, &facts), Step::Diagnose);
}

/// `when = { label = "needs-plan" }` runs a job node only for a ticket
/// carrying the label; any other passes through on `done` (t-1150).
#[test]
fn a_label_gated_node_runs_only_for_a_ticket_carrying_the_label() {
    use super::super::super::pipeline::{Labels, When, gate_label};
    let mut pipeline = Pipeline::default_pipeline().clone();
    pipeline
        .nodes
        .iter_mut()
        .find(|n| n.name == "diagnose")
        .unwrap()
        .when = Some(When::Label(gate_label("t-1150-plan")));
    let pipeline = Pipeline::keep(pipeline);
    let events = vec![claimed(), asked(&[])];
    let facts = Facts::fold(&events);
    let labelled = Shape {
        labels: Labels::of(&["other".to_string(), "t-1150-plan".to_string()]),
        ..Shape::from(TicketKind::Task)
    };
    assert_eq!(pipeline.walk(labelled, &facts), Step::Diagnose);
    let unlabelled = Shape {
        labels: Labels::of(&["other".to_string()]),
        ..Shape::from(TicketKind::Task)
    };
    assert_eq!(pipeline.walk(unlabelled, &facts), Step::Build);
    // A bug without the label passes through too: the label alone decides.
    assert_eq!(pipeline.walk(TicketKind::Bug.into(), &facts), Step::Build);
}

/// `yard ticket place` at the merge: the walk starts there, and the
/// merge guard, which reads the head, sends a ticket with an open
/// finding to its fix.
#[test]
fn a_ticket_placed_at_merge_with_an_open_finding_does_not_merge() {
    let mut events = up_to_review(&[3]);
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "merge".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    let facts = Facts::fold(&events);
    assert_eq!(facts.placed.as_deref(), Some("merge"));
    let derived = position(TicketKind::Task.into(), &events, None);
    assert_eq!(derived.position, Position::Run(Step::Fix));
    // With nothing open and every review read, it merges.
    let mut clean = up_to_review(&[]);
    clean.push(events.last().unwrap().clone());
    assert_eq!(walked(Pipeline::default_pipeline(), &clean), Step::Merge);
}

/// t-1773: a role sends a reviewed ticket back to its code review: the
/// review runs again on the head before any merge.
#[test]
fn a_ticket_placed_at_a_review_it_passed_runs_the_review_again() {
    let mut events = up_to_review(&[]);
    let pipeline = Pipeline::default_pipeline();
    assert_eq!(walked(pipeline, &events), Step::Merge);
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "code_review".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    assert_eq!(walked(pipeline, &events), Step::Review);
}

/// A ticket whose last node done is gone from its pipeline parks
/// `pipeline_changed`, naming it; a placement is the remedy.
#[test]
fn a_ticket_whose_last_node_is_gone_parks_pipeline_changed() {
    let kept = edited("code_review", &[("approved", "merge"), ("findings", "fix")]);
    let mut pipeline = kept.clone();
    pipeline.nodes.retain(|n| n.name != "publish");
    let pipeline: &'static Pipeline = Pipeline::keep(pipeline);
    let shape = Shape::from(TicketKind::Task).on(pipeline);
    let mut events = up_to_review(&[]);
    events.push(Event::Pushed { commit: sha("c1") });
    match position(shape, &events, None).position {
        Position::Park(report) => {
            assert_eq!(report.reason, ParkReason::PipelineChanged);
            assert!(report.seen.contains("publish"), "{}", report.seen);
        }
        other => panic!("{other:?}"),
    }
    // On the default it is where it was.
    assert_eq!(
        position(TicketKind::Task.into(), &events, None).position,
        Position::Wait {
            step: Step::Merge,
            on: Wait::PrNotRead
        }
    );
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "code_review".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    assert!(pipeline.gone(&Facts::fold(&events)).is_none());
    assert!(!matches!(
        position(shape, &events, None).position,
        Position::Park(_)
    ));
    // A placement at a node the pipeline lost is gone too.
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "publish".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-2".to_string(),
    });
    assert_eq!(
        pipeline.gone(&Facts::fold(&events)).as_deref(),
        Some("publish")
    );
}

/// A job node renamed with its brief kept is gone for a ticket whose
/// last result is of it: the result names its node, and a record with
/// none is of the default's node by name, not by brief (t-530).
#[test]
fn a_job_node_renamed_with_its_brief_kept_is_gone() {
    let mut renamed = Pipeline::default_pipeline().clone();
    for node in &mut renamed.nodes {
        if node.name == "build" {
            node.name = "make".to_string();
        }
        for (_, to) in &mut node.edges {
            if to == "build" {
                *to = "make".to_string();
            }
        }
    }
    let built = |node: Option<&str>| {
        vec![
            claimed(),
            asked(&[]),
            Event::Built {
                job: JobId(2),
                commit: CommitSha("c1".to_string()),
                node: node.map(str::to_string),
            },
        ]
    };
    let default = Pipeline::default_pipeline();
    // A record from before results named a job node, or one of the
    // default's `build`.
    assert_eq!(
        renamed.gone(&Facts::fold(&built(None))).as_deref(),
        Some("build")
    );
    assert!(default.gone(&Facts::fold(&built(None))).is_none());
    // A result of `make` is of the renamed node, and gone from the
    // default.
    assert!(renamed.gone(&Facts::fold(&built(Some("make")))).is_none());
    assert_eq!(
        default.gone(&Facts::fold(&built(Some("make")))).as_deref(),
        Some("make")
    );
    // The name survives the record; the default's reads back as none.
    for node in [Some("make"), None] {
        let event = built(node).pop().unwrap();
        let (name, payload) = event.to_record().unwrap();
        let row = crate::store::EventRow {
            seq: 1,
            ticket: TicketId(1),
            name,
            payload,
            at: crate::types::Timestamp(0),
        };
        assert_eq!(Event::from_row(&row).unwrap(), event);
    }
    let stored = Event::Built {
        job: JobId(2),
        commit: CommitSha("c1".to_string()),
        node: Some("build".to_string()),
    };
    assert_eq!(stored.to_record().unwrap().1["node"], "build");
}

/// A ticket placed at the repair, whose repair job ended done and whose
/// check then passed, goes on to review (a ticket never pushed is reviewed
/// before its first push): the placement is not read again as a reason to
/// run the check.
#[test]
fn a_ticket_placed_at_repair_moves_on_to_review_once_its_check_passes() {
    let mut events = built_to("c1");
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "repair".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    events.push(Event::CheckRepaired {
        job: JobId(3),
        commit: sha("c2"),
        node: None,
    });
    events.push(Event::Checked {
        job: JobId(4),
        commit: sha("c2"),
        receipt: None,
    });
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Review);
}

/// t-898: a ticket placed at the fix, whose fix ended and was verified,
/// goes on past the fix: the placement is not read again as a reason to
/// run the fix.
#[test]
fn a_ticket_placed_at_fix_does_not_rerun_it_once_it_has_ended() {
    let mut events = built_to("c1");
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "fix".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    events.push(round(1).remove(0));
    events.push(Event::Checked {
        job: JobId(5),
        commit: sha("f1"),
        receipt: None,
    });
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(6),
        commit: sha("f1"),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    assert_ne!(walked(Pipeline::default_pipeline(), &events), Step::Fix);
}

/// t-898: a fix of another node that ends after the placement is not the
/// placed node's fix: the placed fix still runs.
#[test]
fn a_fix_of_another_node_does_not_finish_the_placed_fix() {
    let mut events = built_to("c1");
    events.push(Event::TicketPlaced {
        after_job: None,
        node: "fix".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    });
    let mut other = round(1).remove(0);
    if let Event::Fixed { node, .. } = &mut other {
        *node = Some("other_fix".to_string());
    }
    events.push(other);
    assert!(!Facts::fold(&events).placed_fixed);
    let mut own = round(2).remove(0);
    if let Event::Fixed { node, .. } = &mut own {
        *node = Some("fix".to_string());
    }
    events.push(own);
    assert!(Facts::fold(&events).placed_fixed);
}

/// t-898: a new placement at the fix clears the fix that ended before it:
/// the walk runs the fix again.
#[test]
fn a_new_placement_at_fix_runs_the_fix_again() {
    let mut events = built_to("c1");
    let placed = Event::TicketPlaced {
        after_job: None,
        node: "fix".to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    };
    events.push(placed.clone());
    events.push(round(1).remove(0));
    events.push(Event::Checked {
        job: JobId(5),
        commit: sha("f1"),
        receipt: None,
    });
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(6),
        commit: sha("f1"),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    events.push(placed);
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Fix);
}

/// t-1037: a ticket with a pushed head placed at a job node runs that
/// node's job next.
#[test]
fn a_pushed_ticket_placed_at_a_job_node_runs_that_job() {
    for (node, step) in [("build", Step::Build), ("fix", Step::Fix)] {
        let mut events = up_to_review(&[]);
        events.push(Event::TicketPlaced {
            after_job: None,
            node: node.to_string(),
            by: "coordinator".to_string(),
            decision: "D-1-1".to_string(),
        });
        let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
        assert_eq!(at(&events, Some(&green)), Position::Run(step), "{node}");
    }
}

#[test]
fn placement_after_answer_runs_the_placed_step() {
    let events = vec![
        claimed(),
        parked(Step::Questions, ParkReason::Question),
        Event::QuestionAnswered {
            by: "surveyor".to_string(),
            then: Some("questions".to_string()),
        },
        unparked(None),
        placed_at("build"),
    ];
    assert_eq!(at(&events, None), Position::Run(Step::Build));
}

#[test]
fn answer_after_placement_runs_questions_then_the_placed_step() {
    let mut events = vec![
        claimed(),
        parked(Step::Questions, ParkReason::Question),
        placed_at("build"),
        Event::QuestionAnswered {
            by: "surveyor".to_string(),
            then: Some("questions".to_string()),
        },
        unparked(None),
    ];
    assert_eq!(at(&events, None), Position::Run(Step::Questions));
    events.push(asked(&[]));
    assert_eq!(at(&events, None), Position::Run(Step::Build));
}

fn placed_at(node: &str) -> Event {
    Event::TicketPlaced {
        after_job: None,
        node: node.to_string(),
        by: "coordinator".to_string(),
        decision: "D-1-1".to_string(),
    }
}

/// The decision the job the walk stops at for `step` answers.
fn placing_decision(events: &[Event], step: Step) -> Option<String> {
    let facts = Facts::fold(events);
    Pipeline::default_pipeline()
        .placed_job_decision(TicketKind::Task.into(), &facts, step)
        .map(str::to_string)
}

/// t-1037: a pushed ticket placed at the build runs the build, told the
/// decision; once a build has ended the walk goes on.
#[test]
fn a_pushed_ticket_placed_at_build_runs_the_build_once() {
    let mut events = up_to_review(&[]);
    events.push(placed_at("build"));
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Build));
    assert_eq!(
        placing_decision(&events, Step::Build).as_deref(),
        Some("D-1-1")
    );
    events.push(Event::Built {
        job: JobId(7),
        commit: sha("b2"),
        node: Some("build".to_string()),
    });
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Check);
    assert_eq!(placing_decision(&events, Step::Check), None);
}

/// A rebuilt head must be reviewed even when the prior head was approved.
#[test]
fn a_placed_rebuild_cannot_merge_on_old_approvals() {
    let mut events = up_to_review(&[]);
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Merge);
    events.push(placed_at("build"));
    events.push(built("c2"));
    events.extend(shipped("c2"));
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Review);
}

/// An answered question sent back to build cannot reuse either old review.
#[test]
fn an_answered_rebuild_needs_both_reviews_again() {
    let mut events = up_to_review(&[]);
    events.push(parked(Step::Fix, ParkReason::Question));
    events.push(Event::QuestionAnswered {
        by: "coordinator".to_string(),
        then: Some("build".to_string()),
    });
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Build);
    events.push(built("c2"));
    events.extend(shipped("c2"));
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Review);
    for kind in [ReviewKind::Code, ReviewKind::Behaviour] {
        let mut result = review(kind, &[]);
        if let Event::Reviewed { commit, .. } = &mut result {
            *commit = sha("c2");
        }
        events.push(result);
        let expected = if kind == ReviewKind::Code {
            Step::Review
        } else {
            Step::Merge
        };
        assert_eq!(walked(Pipeline::default_pipeline(), &events), expected);
    }
}

/// t-1037: a pushed ticket whose reviews passed, placed at the fix with
/// no open finding, runs the fix, told the decision; once a fix has ended
/// the walk goes on.
#[test]
fn a_ticket_placed_at_fix_with_no_open_finding_runs_the_fix_with_the_decision() {
    let mut events = up_to_review(&[]);
    events.push(placed_at("fix"));
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert!(Facts::fold(&events).open_findings.is_empty());
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Fix));
    assert_eq!(
        placing_decision(&events, Step::Fix).as_deref(),
        Some("D-1-1")
    );
    events.push(fix_only(1));
    assert_eq!(walked(Pipeline::default_pipeline(), &events), Step::Check);
    assert_eq!(placing_decision(&events, Step::Check), None);
}

/// t-1037: a pushed ticket placed at the repair, with no failed check,
/// stops at the check step, which starts the repair on the placement's
/// decision; once a repair has ended the walk goes on to the check.
#[test]
fn a_pushed_ticket_placed_at_repair_runs_the_repair_once() {
    let mut events = up_to_review(&[]);
    events.push(placed_at("repair"));
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Check));
    assert_eq!(
        placing_decision(&events, Step::Check).as_deref(),
        Some("D-1-1")
    );
    events.push(Event::CheckUnchanged {
        job: JobId(7),
        commit: sha("c1"),
    });
    assert_eq!(placing_decision(&events, Step::Check), None);
}

#[test]
fn an_unchanged_placed_repair_runs_a_fresh_check() {
    for repair in ["repair", "custom_repair"] {
        let mut pipeline = Pipeline::default_pipeline().clone();
        for node in &mut pipeline.nodes {
            if node.name == "repair" {
                node.name = repair.to_string();
            }
            for (_, target) in &mut node.edges {
                if target == "repair" {
                    *target = repair.to_string();
                }
            }
        }
        let mut events = up_to_review(&[]);
        events.push(placed_at(repair));
        events.push(Event::CheckUnchanged {
            job: JobId(7),
            commit: sha("c1"),
        });
        assert_eq!(walked(&pipeline, &events), Step::Check, "{repair}");
    }
}

#[test]
fn a_later_ruling_reaches_the_repair_of_a_placed_check_failure() {
    let mut events = built_to("c1");
    events.extend([
        Event::WorktreeMoved { commit: sha("c2") },
        Event::CheckFailed {
            job: JobId(3),
            commit: sha("c2"),
            tests: vec![],
            running: None,
            log: "check.log".into(),
            named: true,
        },
        parked(Step::Check, ParkReason::JobFailed),
        unparked(Some("D-1-1")),
        parked(Step::Check, ParkReason::Stopped),
        placed_at("check"),
        unparked(Some("D-1-2")),
    ]);
    let facts = Facts::fold(&events);
    assert!(facts.check_failed.is_some());
    assert_eq!(facts.answering.as_deref(), Some("D-1-2"));
}

/// t-1037: a placement at the fix is honoured while an earlier fix's claims
/// are still to be verified: the placed fix runs, not the verify.
#[test]
fn a_placement_at_fix_runs_though_an_earlier_fix_is_unverified() {
    let mut events = up_to_review(&[]);
    events.push(fix_only(1));
    assert!(Facts::fold(&events).fix_unverified);
    events.push(placed_at("fix"));
    let green = pr_read("c1", PrState::Open, &[CheckState::Passed]);
    assert_eq!(at(&events, Some(&green)), Position::Run(Step::Fix));
    assert_eq!(
        placing_decision(&events, Step::Fix).as_deref(),
        Some("D-1-1")
    );
}
