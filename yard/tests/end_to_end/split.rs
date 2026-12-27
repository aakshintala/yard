//! t-955: a ticket expected to be big is split into ordered slices at its
//! questions step, and a built branch over twice `split_lines` parks
//! `too_big` until its park's taker splits it or rules it whole.

use super::*;
use yard::ports::job_runner::Slice;
use yard::types::Priority;

/// A slice titled `title`.
fn slice(title: &str) -> Slice {
    Slice {
        title: title.to_string(),
        body: format!("## Problem\n\n{title} is missing.\n\n## After this\n\n{title} is there."),
        leaves: "main green, the widget as before".to_string(),
    }
}

/// A rule from `by` that the parked ticket stays whole.
fn rule_whole(world: &World, ticket: TicketId, by: &str) -> Result<(), StoreError> {
    let ruling = "One schema change: it cannot land in halves.";
    let kind = yard::store::DecisionKind::Role;
    world
        .store
        .unpark_with_ruling(ticket, kind, by, ruling, None, None, false, None, || Ok(()))
        .map(|_| ())
}

#[test]
fn an_estimate_of_1200_lines_files_three_slices_in_order_and_closes_the_parent() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_priority(
            ticket,
            Priority::Urgent,
            "flywheel",
            Some("blocks the release"),
        )
        .unwrap();
    world.store.set_milestone(ticket, Some("m1")).unwrap();
    world
        .store
        .set_tier(ticket, Tier::Deep, "flywheel")
        .unwrap();
    let output = JobOutput::Questions {
        questions: Vec::new(),
        description: yard::ports::job_runner::Description::Ok,
        warning: None,
        estimate: Some(1_200),
        split: vec![slice("the store"), slice("the step"), slice("the console")],
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);

    world.run(ticket);

    let rows = world.store.events(ticket).unwrap();
    let split = rows.iter().find(|row| row.name == "ticket.split").unwrap();
    let slices: Vec<TicketId> = serde_json::from_value(split.payload["slices"].clone()).unwrap();
    assert_eq!(slices.len(), 3, "{split:?}");
    assert_eq!(split.payload["estimate"], 1_200);
    let mut before: Vec<TicketId> = Vec::new();
    for (id, title) in slices.iter().zip(["the store", "the step", "the console"]) {
        let filed = world.store.ticket(*id).unwrap();
        assert_eq!(filed.title, title);
        assert_eq!(world.store.blocked_by(*id).unwrap(), before);
        assert_eq!(filed.priority, Priority::Urgent);
        assert_eq!(filed.milestone.as_deref(), Some("m1"));
        assert_eq!(filed.tier, Tier::Deep);
        assert!(world.store.is_slice(*id).unwrap());
        before = vec![*id];
    }
    assert!(!world.store.is_slice(ticket).unwrap());
    let close = rows
        .iter()
        .find(|row| row.name == "close.requested")
        .unwrap();
    let named: Vec<String> = slices.iter().map(ToString::to_string).collect();
    let reason = format!("split into {}", named.join(", "));
    assert_eq!(close.payload["reason"], reason.as_str());
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed,
        "{:?}",
        world.record(ticket)
    );
    assert!(!world.job_kinds().contains(&JobKind::Build));
}

#[test]
fn questions_split_copies_merge_holds_and_handles_triggers() {
    for case in ["none", "plain", "other", "parent"] {
        let world = World::new();
        let parent = world.ticket(TicketKind::Task, &[]);
        let other = world.ticket(TicketKind::Task, &[]);
        let trigger = match case {
            "other" => Some(format!("ticket:{other}:closed")),
            "parent" => Some(format!("ticket:{parent}:parked")),
            _ => None,
        };
        if let Some(trigger) = &trigger {
            world
                .store
                .set_merge_hold_until(parent, "admin", Some("migration pending"), trigger, &[])
                .unwrap();
        } else if case == "plain" {
            world
                .store
                .set_merge_hold(parent, true, "admin", Some("migration pending"))
                .unwrap();
        }
        world.jobs.script(
            JobKind::Questions,
            JobState::Succeeded,
            JobOutput::Questions {
                questions: Vec::new(),
                description: yard::ports::job_runner::Description::Ok,
                warning: None,
                estimate: Some(1_200),
                split: vec![slice("first"), slice("second")],
            },
        );
        world.run(parent);
        let rows = world.store.events(parent).unwrap();
        let split = rows.iter().find(|row| row.name == "ticket.split").unwrap();
        let slices: Vec<TicketId> =
            serde_json::from_value(split.payload["slices"].clone()).unwrap();
        assert_eq!(slices.len(), 2);
        world.store.settle_merge_holds(&[]).unwrap();
        for id in slices {
            let hold = world.store.merge_hold(id).unwrap();
            let events = world.store.events(id).unwrap();
            let events: Vec<_> = events
                .iter()
                .filter(|event| event.name == "ticket.merge_hold")
                .collect();
            if case == "none" {
                assert!(hold.is_none());
                assert!(events.is_empty());
            } else {
                let hold = hold.unwrap();
                assert_eq!(
                    (hold.by.as_str(), hold.why.as_str()),
                    ("admin", "migration pending")
                );
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].payload["by"], "admin");
                assert_eq!(events[0].payload["why"], "migration pending");
                assert_eq!(events[0].payload["set"], true);
                let expected = if case == "other" {
                    trigger.as_deref()
                } else {
                    None
                };
                assert_eq!(
                    world
                        .store
                        .merge_hold_until(id)
                        .unwrap()
                        .map(|(value, _)| value),
                    expected.map(str::to_string)
                );
                assert_eq!(
                    events[0].payload.get("until").and_then(|v| v.as_str()),
                    expected
                );
            }
        }
    }
}

#[test]
fn a_2000_line_branch_parks_too_big_and_a_whole_ruling_lets_it_go_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // A lockfile and a snapshot are not counted.
    world.git.set_branch_lines(&[
        ("src/widget.rs", 1_500, 500),
        ("Cargo.lock", 900, 0),
        ("tests/snapshots/widget.snap", 900, 0),
    ]);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park: {:?}", world.record(ticket));
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::OpenPr, ParkReason::TooBig)
    );
    assert_eq!(
        report.seen,
        "the branch changes 2000 lines, over 1600 (twice split_lines), \
         counting 0 moved lines once\n\
         paths: src/widget.rs (2000)"
    );
    // Only the park's taker, the repo's role, rules it whole.
    let refused = rule_whole(&world, ticket, "flywheel").unwrap_err();
    assert!(
        refused.to_string().contains("its park's taker"),
        "{refused}"
    );
    assert!(!world.store.is_whole(ticket).unwrap());
    let triage = world.store.park_taker("too_big", ticket).unwrap();
    rule_whole(&world, ticket, &triage).unwrap();
    assert!(world.store.is_whole(ticket).unwrap());

    assert_eq!(world.run(ticket), done(), "{:?}", world.record(ticket));
    assert!(world.record(ticket).contains(&"open_pr.done".to_string()));
}

#[test]
fn a_branch_within_twice_split_lines_opens_its_pr() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_branch_lines(&[("src/widget.rs", 1_000, 600)]);
    assert_eq!(world.run(ticket), done(), "{:?}", world.record(ticket));
}

/// t-1151: a line moved between files counts once. A branch that moves 1000
/// lines and adds 500 is 1500, within 1600 (2500 if the move counted twice);
/// one that adds 700 is 1700, parks, and says how many lines moved.
#[test]
fn a_moved_line_counts_once_and_the_park_says_how_many_moved() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_branch_lines(&[
        ("src/old.rs", 0, 1_000),
        ("src/new.rs", 1_000, 0),
        ("src/widget.rs", 500, 0),
    ]);
    world
        .git
        .set_moved_lines(&[("src/old.rs", 1_000, 0), ("src/new.rs", 0, 1_000)]);
    assert_eq!(world.run(ticket), done(), "{:?}", world.record(ticket));

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_branch_lines(&[
        ("src/old.rs", 0, 1_000),
        ("src/new.rs", 1_000, 0),
        ("src/widget.rs", 700, 0),
    ]);
    world
        .git
        .set_moved_lines(&[("src/old.rs", 1_000, 0), ("src/new.rs", 0, 1_000)]);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park: {:?}", world.record(ticket));
    };
    assert_eq!(report.reason, ParkReason::TooBig);
    assert_eq!(
        report.seen,
        "the branch changes 1700 lines, over 1600 (twice split_lines), \
         counting 1000 moved lines once\n\
         paths: src/new.rs (1000), src/old.rs (1000), src/widget.rs (700)"
    );
}

#[test]
fn a_ticket_blocked_by_the_split_parent_waits_for_the_last_slice() {
    let world = World::new();
    let parent = world.ticket(TicketKind::Task, &[]);
    let dependent = world.ticket(TicketKind::Task, &[parent]);
    let output = JobOutput::Questions {
        questions: Vec::new(),
        description: yard::ports::job_runner::Description::Ok,
        warning: None,
        estimate: Some(1_200),
        split: vec![slice("the store"), slice("the step")],
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);

    world.run(parent);

    let rows = world.store.events(parent).unwrap();
    let split = rows.iter().find(|row| row.name == "ticket.split").unwrap();
    let slices: Vec<TicketId> = serde_json::from_value(split.payload["slices"].clone()).unwrap();
    assert_eq!(
        world.store.ticket(parent).unwrap().state,
        TicketState::Closed
    );
    assert!(
        world
            .store
            .blocked_by(dependent)
            .unwrap()
            .contains(slices.last().unwrap()),
        "{:?}",
        world.store.blocked_by(dependent)
    );
}

#[test]
fn the_questions_job_is_told_the_repos_split_lines() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = JobOutput::Questions {
        questions: Vec::new(),
        description: yard::ports::job_runner::Description::Ok,
        warning: None,
        estimate: Some(100),
        split: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);
    let mut conductor = world.conductor("lane-a");
    conductor
        .config_mut()
        .repos
        .get_mut(crate::end_to_end::REPO)
        .unwrap()
        .generated = toml::from_str::<GeneratedList>(
        "generated = [{ paths = \"gen/**\", regenerate = \"make gen\" }]",
    )
    .unwrap()
    .generated;
    conductor.run(ticket).unwrap();
    let started = world.jobs.started();
    let spec = started
        .iter()
        .find(|spec| spec.kind == JobKind::Questions)
        .unwrap();
    assert!(spec.docs.contains("- `gen/**`"), "{:?}", spec.docs);
    assert!(
        spec.docs.contains("This repo's `split_lines` is 800."),
        "{:?}",
        spec.docs
    );
}

#[derive(serde::Deserialize)]
struct GeneratedList {
    generated: Vec<yard::config::Generated>,
}

#[test]
fn a_hand_split_at_the_too_big_park_files_slices_that_stay_slices_and_keeps_dependents() {
    let world = World::new();
    let parent = world.ticket(TicketKind::Task, &[]);
    let dependent = world.ticket(TicketKind::Task, &[parent]);
    world.git.set_branch_lines(&[("src/widget.rs", 1_500, 500)]);
    let Outcome::Park(report) = world.run(parent).outcome else {
        panic!("expected a park: {:?}", world.record(parent));
    };
    assert_eq!(report.reason, ParkReason::TooBig);
    let slices = serde_json::json!([
        {"title": "the store", "body": "Build it.", "leaves": "main green"},
        {"title": "the step", "body": "Use it.", "leaves": "main green"},
    ]);
    // Only the park's taker, the repo's role, splits.
    let refused = world
        .store
        .split_by_hand(parent, "flywheel", &slices)
        .unwrap_err();
    assert!(
        refused.to_string().contains("its park's taker"),
        "{refused}"
    );
    let triage = world.store.park_taker("too_big", parent).unwrap();
    let filed = world.store.split_by_hand(parent, &triage, &slices).unwrap();

    assert_eq!(filed.len(), 2);
    // The slices are slices, so the questions step never splits them again.
    assert!(filed.iter().all(|id| world.store.is_slice(*id).unwrap()));
    assert!(
        world
            .store
            .blocked_by(filed[1])
            .unwrap()
            .contains(&filed[0])
    );
    assert!(
        world
            .store
            .blocked_by(dependent)
            .unwrap()
            .contains(&filed[1])
    );
    assert!(
        world
            .record(parent)
            .contains(&"close.requested".to_string())
    );
    // Not at any other time.
    let other = world.ticket(TicketKind::Task, &[]);
    let refused = world
        .store
        .split_by_hand(other, &triage, &slices)
        .unwrap_err();
    assert!(
        refused.to_string().contains("not parked too_big"),
        "{refused}"
    );
}

/// t-1250: a slice a split filed opens with its own two parts and carries
/// the parent's problem under its own heading, the question pass on it is briefed with that text, and a
/// pass that finds the problem raises no note.
#[test]
fn a_slice_of_a_split_is_briefed_with_the_parents_problem_and_raises_no_note() {
    let world = World::new();
    let parent = world.ticket(TicketKind::Task, &[]);
    let problem = "The test file is 2430 lines and every ticket conflicts in it.";
    let body = format!("## Problem\n\n{problem}\n\n## Done when\n\n- [ ] split\n");
    let revision = world.store.ticket(parent).unwrap().revision;
    world
        .store
        .edit_ticket(
            parent,
            &yard::store::TicketEdit {
                at: Some(revision),
                title: None,
                body: Some(&body),
                by: "admin",
                running: false,
            },
        )
        .unwrap();
    let output = JobOutput::Questions {
        questions: Vec::new(),
        description: yard::ports::job_runner::Description::Ok,
        warning: None,
        estimate: Some(1_200),
        split: vec![slice("the store"), slice("the step")],
    };
    world
        .jobs
        .script(JobKind::Questions, JobState::Succeeded, output);
    world.run(parent);
    let split = world
        .store
        .events(parent)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "ticket.split")
        .unwrap();
    let slices: Vec<TicketId> = serde_json::from_value(split.payload["slices"].clone()).unwrap();

    for (id, title) in slices.iter().zip(["the store", "the step"]) {
        let body = world.store.ticket(*id).unwrap().body;
        let opening =
            format!("## Problem\n\n{title} is missing.\n\n## After this\n\n{title} is there.");
        assert!(body.starts_with(&opening), "{body}");
    }
    description_is(&world, yard::ports::job_runner::Description::Ok, None);
    world.run(slices[0]);
    let started = world.jobs.started();
    let spec = started
        .iter()
        .rfind(|spec| spec.kind == JobKind::Questions && spec.ticket == slices[0])
        .unwrap();
    assert!(
        spec.brief.contains(&format!(
            "## The problem of the ticket this was split from\n\n{problem}"
        )),
        "{}",
        spec.brief
    );
    assert_eq!(posts_on(&world, slices[0]), []);
}
