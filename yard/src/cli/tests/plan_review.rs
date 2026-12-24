//! A ticket through a `plan_review` park node on the fakes: the role's
//! review of a needs-plan ticket's plan, between `plan_verify` and `build`
//! (pipeline.md, "Planning", t-1260).

use super::*;

/// The planned pipeline with a `plan_review` park after `plan_verify`, for
/// tickets labelled `needs-plan` only.
fn reviewed_pipeline() -> String {
    crate::conductor::pipeline_load::plan::PLANNED
        .replace("pipeline.p", "pipeline.default")
        .replace(
            "limit = { park = 3, reason = \"round_limit\" }\ndone = \"build\"",
            "limit = { park = 3, reason = \"round_limit\" }\ndone = \"plan_review\"",
        )
        .replace(
            "[pipeline.default.build]",
            "[pipeline.default.plan_review]\ntype = \"park\"\nreason = \"plan_review\"\n\
             when = { label = \"needs-plan\" }\nreleased = \"build\"\n\n[pipeline.default.build]",
        )
}

/// A world on that pipeline whose t-1 carries `labels`, with `plans`
/// scripted for the planner and a passing plan verify for each.
fn reviewed(name: &str, labels: &[&str], plans: &[&str]) -> World {
    let mut world = World::new(name);
    world.config.pipelines = crate::conductor::pipeline_load::load(&reviewed_pipeline()).unwrap();
    for plan in plans {
        let output = JobOutput::Plan {
            plan: plan.to_string(),
        };
        world
            .jobs
            .script(JobKind::Plan, JobState::Succeeded, output);
        let pass = JobOutput::PlanVerify {
            findings: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::PlanVerify, JobState::Succeeded, pass);
    }
    let more: Vec<&str> = labels.iter().flat_map(|label| ["--label", label]).collect();
    world.new_ticket("Work", &more);
    world
}

fn kinds(world: &World) -> Vec<JobKind> {
    world.jobs.started().iter().map(|spec| spec.kind).collect()
}

/// The `parked` events on t-1.
fn parks(world: &World) -> Vec<Value> {
    world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .filter(|e| e.name == "parked")
        .map(|e| e.payload)
        .collect()
}

/// The open park's taker.
fn taker(world: &World) -> String {
    world
        .store
        .open_park(TicketId(1))
        .unwrap()
        .expect("an open park")
        .addressee
}

/// A needs-plan ticket parked at its plan review.
fn parked_for_review(name: &str, plans: &[&str]) -> World {
    let world = reviewed(name, &["needs-plan"], plans);
    let stopped = drive(&world);
    assert_eq!(stopped.code, EXIT_PARK, "{}", stopped.text);
    world
}

/// A needs-plan ticket parks `plan_review` once its plan verify passes; the
/// park's `seen` holds the plan and the verify's result, and its taker is
/// the repo's role.
#[test]
fn a_needs_plan_ticket_parks_for_plan_review_after_plan_verify_passes() {
    let world = parked_for_review("plan-review-parks", &["PLAN-ONE"]);
    assert_eq!(kinds(&world), [JobKind::Plan, JobKind::PlanVerify]);
    let parked = parks(&world);
    assert_eq!(parked.len(), 1, "{parked:?}");
    assert_eq!(parked[0]["reason"], "plan_review");
    let seen = parked[0]["seen"].as_str().unwrap();
    assert!(seen.contains("PLAN-ONE"), "{seen}");
    assert!(seen.contains("plan_verify passed"), "{seen}");
    let repo_role =
        world
            .config
            .park_routing()
            .taker_in("plan_review", None, Some("example/widgets"));
    assert_eq!(taker(&world), repo_role);
}

/// The park node's `when` does not match an unlabelled ticket: it passes
/// along `released` to the build with no park.
#[test]
fn an_unlabelled_ticket_passes_the_plan_review_node() {
    let world = reviewed("plan-review-passes", &[], &["PLAN-ONE"]);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert_eq!(
        kinds(&world)[..3],
        [JobKind::Plan, JobKind::PlanVerify, JobKind::Build]
    );
    assert!(parks(&world).is_empty(), "{:?}", parks(&world));
}

/// A plain unpark accepts the plan: the build runs on it, and the ticket
/// merges unassisted (D-1260-1).
#[test]
fn a_plain_unpark_at_plan_review_reaches_the_build() {
    let world = parked_for_review("plan-review-accept", &["PLAN-ONE"]);
    let by = taker(&world);
    world.yard(&["unpark", "t-1", "--by", &by]).unwrap();
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert_eq!(
        kinds(&world)[..3],
        [JobKind::Plan, JobKind::PlanVerify, JobKind::Build]
    );
    let build = &world.jobs.started()[2].brief;
    assert!(build.contains("PLAN-ONE"), "{build}");
    assert_eq!(parks(&world).len(), 1);
    assert_eq!(world.store.unassisted(Timestamp(0)).unwrap(), (1, 1));
}

/// A ruling at the review is carried in the build's brief, and counts as a
/// hand.
#[test]
fn a_ruling_at_plan_review_is_in_the_build_brief() {
    const RULING: &str = "Keep the cache out of this ticket; build the rest as planned.";
    let world = parked_for_review("plan-review-ruling", &["PLAN-ONE"]);
    let by = taker(&world);
    world
        .yard(&["unpark", "t-1", "--by", &by, "--ruling", RULING])
        .unwrap();
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let specs = world.jobs.started();
    let build = specs
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .expect("a build");
    assert!(build.brief.contains(RULING), "{}", build.brief);
    assert_eq!(world.store.unassisted(Timestamp(0)).unwrap(), (0, 1));
}

/// The park's taker splits the ticket by hand at the review, as at a
/// `too_big` park; another role is refused.
#[test]
fn a_split_at_plan_review_files_the_slices() {
    let world = parked_for_review("plan-review-split", &["PLAN-ONE"]);
    let by = taker(&world);
    let other = if by == "switchyard" {
        "surveyor"
    } else {
        "switchyard"
    };
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let slices = json!([slice("a"), slice("b")]).to_string();
    let split = |caller: &str| {
        world.yard_as(
            caller,
            &[
                "ticket", "close", "t-1", "--note", "split", "--split", &slices, "--by", caller,
            ],
        )
    };
    let refused = split(other);
    assert!(
        format!("{refused:?}").contains("parked plan_review: only"),
        "{refused:?}"
    );
    let filed = split(&by).unwrap();
    assert_eq!(filed.value["slices"].as_array().unwrap().len(), 2);
    assert!(filed.text.contains("t-1 split into"), "{}", filed.text);
    let record = world.store.events(TicketId(1)).unwrap();
    let close = record
        .iter()
        .find(|row| row.name == "close.requested")
        .expect("the parent's close");
    assert!(
        close.payload["reason"]
            .as_str()
            .unwrap()
            .starts_with("split into"),
        "{close:?}"
    );
}

/// A split by hand files every slice as written and warns, by slice, about
/// the opening parts; a plain slice gets no warning.
#[test]
fn a_split_by_hand_warns_about_each_slices_opening_parts() {
    let world = parked_for_review("plan-review-split-warns", &["PLAN-ONE"]);
    let by = taker(&world);
    let plain = "## Problem\n\nIt breaks.\n\n## After this\n\nIt works.";
    let coded = plain.replace("It breaks.", "See src/main.c.");
    let bodies = ["Do part.", plain, &coded];
    let slices = bodies.map(|body| json!({"title": "a", "body": body, "leaves": "main green"}));
    let slices = json!(slices).to_string();
    let filed = world
        .yard_as(
            &by,
            &[
                "ticket", "close", "t-1", "--note", "split", "--split", &slices, "--by", &by,
            ],
        )
        .unwrap();
    let ids: Vec<&str> = filed.value["slices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), bodies.len());
    for (id, body) in ids.iter().zip(bodies) {
        let stored = world.store.ticket(id.parse().unwrap()).unwrap().body;
        assert!(stored.starts_with(body), "{id}: {stored}");
    }
    let expected = [
        format!("{}: `## Problem` is missing", ids[0]),
        format!("{}: `## After this` is missing", ids[0]),
        format!("{}: `## Problem` holds code (src/main.c)", ids[2]),
    ];
    assert_eq!(filed.notes.len(), expected.len(), "{:?}", filed.notes);
    for (note, text) in filed.notes.iter().zip(expected) {
        assert!(note.contains(&text), "{note}");
    }
}

/// A placement at `plan` under a decision releases the review park and
/// reruns the planner with the decision in its brief; the new plan comes
/// back to the review.
#[test]
fn a_placement_at_plan_reruns_the_planner_with_the_decision() {
    const WHY: &str = "Plan it without the migration; that is its own ticket.";
    let world = parked_for_review("plan-review-replan", &["PLAN-ONE", "PLAN-TWO"]);
    let by = taker(&world);
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            crate::store::DecisionKind::Role,
            WHY,
            None,
            Some(&by),
            None,
        )
        .unwrap()
        .name();
    let placed = world.yard_as(
        &by,
        &[
            "ticket",
            "place",
            "t-1",
            "plan",
            "--decision",
            &decision,
            "--by",
            &by,
        ],
    );
    assert!(placed.is_ok(), "{placed:?}");
    let names: Vec<String> = world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names[names.len() - 2..], ["ticket.placed", "unparked"]);
    let stopped = drive(&world);
    assert_eq!(stopped.code, EXIT_PARK, "{}", stopped.text);
    assert_eq!(
        kinds(&world),
        [
            JobKind::Plan,
            JobKind::PlanVerify,
            JobKind::Plan,
            JobKind::PlanVerify
        ]
    );
    let replan = &world.jobs.started()[2].brief;
    assert!(
        replan.contains("## The placement this job answers"),
        "{replan}"
    );
    assert!(replan.contains(WHY), "{replan}");
    let parked = parks(&world);
    assert_eq!(parked.len(), 2, "{parked:?}");
    assert_eq!(parked[1]["reason"], "plan_review");
    assert!(
        parked[1]["seen"].as_str().unwrap().contains("PLAN-TWO"),
        "{parked:?}"
    );
}

/// A replan placement is a hand (D-1260-1), even under a decision recorded
/// before the claim: the placement's own unpark carries no ruling, but it is
/// not the plain accept of the plan.
#[test]
fn a_replan_placement_under_an_earlier_decision_makes_the_ticket_assisted() {
    let world = reviewed(
        "plan-review-replan-assisted",
        &["needs-plan"],
        &["PLAN-ONE", "PLAN-TWO"],
    );
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            crate::store::DecisionKind::Role,
            "Plan it without the migration.",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap()
        .name();
    // The claim is later than the decision: the decision is not a hand
    // inside the claim-to-merge window.
    world.clock.advance(std::time::Duration::from_secs(10));
    let stopped = drive(&world);
    assert_eq!(stopped.code, EXIT_PARK, "{}", stopped.text);
    let by = taker(&world);
    let placed = world.yard_as(
        &by,
        &[
            "ticket",
            "place",
            "t-1",
            "plan",
            "--decision",
            &decision,
            "--by",
            &by,
        ],
    );
    assert!(placed.is_ok(), "{placed:?}");
    let stopped = drive(&world);
    assert_eq!(stopped.code, EXIT_PARK, "{}", stopped.text);
    world.yard(&["unpark", "t-1", "--by", &by]).unwrap();
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert_eq!(world.store.unassisted(Timestamp(0)).unwrap(), (0, 1));
}
