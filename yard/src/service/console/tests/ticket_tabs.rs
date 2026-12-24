//! What the ticket page's tabs read (console-api.md, `GET
//! /api/tickets/{id}` and its sessions): the body's other sections, the
//! filer, the priority's reason, each decision's question, each run's host
//! and cost, and the jobs with no session run, each present and absent.

use super::tickets::{LEASE, append, json_of, ticket};
use super::*;
use crate::conductor::{Event, ParkReason, ParkReport, Step};
use crate::ports::job_runner::{JobKind, JobState, Usage};
use crate::store::{DecisionKind, OwnerSaid, Terms};
use crate::types::{Priority, TicketId};

fn read(world: &World, id: TicketId) -> Value {
    json_of(world, &format!("/api/tickets/{id}"))
}

fn park(world: &World, id: TicketId, reason: ParkReason, seen: &str) {
    append(
        world,
        id,
        &[Event::Parked(ParkReport {
            step: Step::Build,
            reason,
            seen: seen.to_string(),
            logs: Vec::new(),
        })],
    );
}

/// `yard answer`: the decision, the answering event and the unpark at once.
fn answer(world: &World, id: TicketId, answered: &Event) {
    let answered = answered.to_row().unwrap();
    let unparked = ("unparked".to_string(), json!({"by": "surveyor"}));
    world
        .store
        .record_answer(
            id,
            DecisionKind::Role,
            "surveyor",
            "Keep both.",
            |_| Ok(Vec::new()),
            |_| vec![answered, unparked],
        )
        .unwrap();
}

fn decide(world: &World, id: TicketId, text: &str) {
    world
        .store
        .record_decision(id, DecisionKind::Role, text, None, Some("surveyor"), None)
        .unwrap();
}

#[test]
fn a_ticket_gives_its_other_sections_in_order() {
    let world = world("tabs-sections", Duration::from_secs(5));
    let body = "Lead.\n\n## Notes\n\nFirst.\n\n### Deeper\n\nStill notes.\n\n\
                ## Problem\n\nIt breaks.\n\n## For the builder\n\n```sh\n# a comment\n\
                ## another\n```\n\nLast line.\n\n## after THIS\n\nIt works.\n\n\
                ## Done when\n\n- It works\n\n## Empty\n";
    let id = ticket(&world, "example/yard", "Sections", body, None);
    assert_eq!(
        read(&world, id)["sections"],
        json!([
            {"title": "Notes", "text": "First.\n\n### Deeper\n\nStill notes."},
            {"title": "For the builder",
             "text": "```sh\n# a comment\n## another\n```\n\nLast line."},
            {"title": "Empty", "text": ""},
        ])
    );
    let named = "Lead.\n\n## Problem\n\nIt breaks.\n\n## Done when\n\n- It works\n";
    for body in ["", "Only a lead.", named] {
        let id = ticket(&world, "example/yard", "None", body, None);
        assert_eq!(read(&world, id)["sections"], json!([]), "{body}");
    }
}

#[test]
fn a_fence_ends_only_at_its_own_closing_line() {
    let world = world("tabs-fences", Duration::from_secs(5));
    // Each block holds a line that looks like its end and is not: a shorter
    // fence, one with text after it, the other character, one indented as
    // code. A longer fence does end a block.
    for block in [
        "````markdown\n```\n## Example\n```\n````",
        "```\n```sh\n## Example\n```",
        "~~~\n```\n## Example\n~~~",
        "```\n    ```\n## Example\n```",
        "```\n## Example\n`````  ",
        "```not a fence``` is inline code",
    ] {
        let body = format!("## Notes\n\n{block}\n\nStill notes.\n\n## Next\n\nMore.\n");
        let id = ticket(&world, "example/yard", "Fences", &body, None);
        assert_eq!(
            read(&world, id)["sections"],
            json!([
                {"title": "Notes", "text": format!("{block}\n\nStill notes.")},
                {"title": "Next", "text": "More."},
            ]),
            "{block}"
        );
    }
}

#[test]
fn a_ticket_gives_its_filer_and_its_prioritys_reason() {
    let world = world("tabs-filer", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Filed", "", None);
    let one = read(&world, id);
    assert_eq!(one["filed_by"], Value::Null);
    assert_eq!(one["priority_why"], Value::Null);

    let new = NewTicket {
        github_issue: None,
        repo: "example/yard".to_string(),
        title: "By a role".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let id = world
        .store
        .new_ticket_by(Some("flywheel"), &new)
        .unwrap()
        .id;
    world
        .store
        .set_priority(id, Priority::Urgent, "surveyor", Some("checks fail"))
        .unwrap();
    let one = read(&world, id);
    assert_eq!(one["filed_by"], "flywheel");
    assert_eq!(one["priority_why"], "checks fail");
}

#[test]
fn a_decision_gives_the_question_it_answered() {
    let world = world("tabs-asked", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Asked", "", None);
    // 1: no park at all.
    decide(&world, id, "Unasked.");
    // 2: recorded while the questions are open, and not their answer.
    park(&world, id, ParkReason::Questions, "which name wins?");
    decide(&world, id, "Beside the question.");
    // 3: the answer to the question pass.
    let by = "surveyor".to_string();
    answer(&world, id, &Event::QuestionsAnswered { by: by.clone() });
    // 4: the answer to a builder's question.
    park(&world, id, ParkReason::Question, "keep one or both?");
    answer(&world, id, &Event::QuestionAnswered { by, then: None });
    // 5: a builder's question released by a ruling.
    park(&world, id, ParkReason::Question, "and the old file?");
    let rule = |ruling: &str| {
        world
            .store
            .unpark_with_ruling(
                id,
                DecisionKind::Role,
                "surveyor",
                ruling,
                None,
                None,
                false,
                None,
                || Ok(()),
            )
            .unwrap();
    };
    rule("Delete it.");
    // 6: a ruling on a park that asked nothing.
    park(&world, id, ParkReason::JobFailed, "the job died");
    rule("Run it again.");
    // 7: an owner's answer keeps the words stored with it.
    let said = OwnerSaid {
        ticket: Some(id),
        topic: None,
        text: "Yes.",
        recorded_by: "surveyor",
        said_at: world.store.now(),
    };
    let terms = Terms {
        asked: Some("May I push it?"),
        covers: Some("the one push"),
        ..Terms::default()
    };
    world.store.record_owner_said_with(&said, &terms).unwrap();

    let asked: Vec<Value> = read(&world, id)["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|decision| decision["asked"].clone())
        .collect();
    assert_eq!(
        asked,
        [
            Value::Null,
            Value::Null,
            json!("which name wins?"),
            json!("keep one or both?"),
            json!("and the old file?"),
            Value::Null,
            json!("May I push it?"),
        ]
    );
}

#[test]
fn runs_give_host_and_cost_and_the_ticket_counts_jobs_without_one() {
    let world = world("tabs-runs", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Runs", "", None);
    assert_eq!(read(&world, id)["jobs_without_session"], 0);

    world.store.claim(id, &holder("box"), LEASE).unwrap();
    let run = world.store.start_run(id, "box").unwrap();
    let logged = |kind: JobKind, at: i64| {
        let job = world.store.new_job(run, id, kind).unwrap();
        let said = json!({"kind": "said", "at": at, "text": "on it"});
        world.store.log_append(&job.key, 0, &[said]).unwrap();
        job.id
    };
    let end = |job, log: &str, cost_usd| {
        let usage = Usage {
            cost_usd,
            ..Usage::default()
        };
        world
            .store
            .finish_job_using(job, JobState::Succeeded, log, None, &usage)
            .unwrap();
    };
    // The build ran elsewhere than the run and gave a cost; the review gave
    // none.
    let build = logged(JobKind::Build, 1);
    world.store.set_job_host(build, "mac").unwrap();
    end(build, "", Some(1.25));
    end(logged(JobKind::Review, 2), "", None);
    // Two checks ran; a third never started and a fourth still runs.
    for log in ["ok", "ok", "not started: no room"] {
        let check = world.store.new_job(run, id, JobKind::Check).unwrap();
        end(check.id, log, None);
    }
    world.store.new_job(run, id, JobKind::Check).unwrap();

    let ticket = read(&world, id);
    assert_eq!(ticket["jobs_without_session"], 2);
    assert_eq!(ticket["checks_without_session"], 2);
    // A build from before the session log is a job without one, not a check.
    let old = world.store.new_job(run, id, JobKind::Build).unwrap();
    end(old.id, "ok", None);
    let ticket = read(&world, id);
    assert_eq!(ticket["jobs_without_session"], 3);
    assert_eq!(ticket["checks_without_session"], 2);
    let runs = json_of(&world, &format!("/api/tickets/{id}/sessions"))["runs"].clone();
    let seen: Vec<_> = runs
        .as_array()
        .unwrap()
        .iter()
        .map(|run| (&run["kind"], &run["host"], &run["cost_usd"]))
        .collect();
    assert_eq!(
        seen,
        [
            (&json!("review"), &json!("box"), &Value::Null),
            (&json!("build"), &json!("mac"), &json!(1.25)),
        ]
    );
    let build = json_of(&world, &format!("/api/sessions/{}/events", runs[1]["id"]));
    // The run's own read adds its ticket's repo (D-1570-1), and nothing else.
    let mut whole = runs[1].clone();
    whole["repo"] = json!("example/yard");
    assert_eq!(build["run"], whole);

    // An activation's run has no job row: neither is known.
    let said = json!({"kind": "said", "at": 3, "text": "on it"});
    world.store.log_append("A-31", 0, &[said]).unwrap();
    let run = world.store.session_run("A-31").unwrap().unwrap();
    assert_eq!((run.host, run.cost_usd), (None, None));
}

#[test]
fn a_run_says_how_its_job_ended_and_spend_counts_the_ended_jobs_with_no_cost() {
    let world = world("tabs-outcome", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Outcomes", "", None);
    world.store.claim(id, &holder("box"), LEASE).unwrap();
    let run = world.store.start_run(id, "box").unwrap();
    // Each ended with no cost but the first, whose cost is a recorded zero.
    let ends = [
        (Some((JobState::Succeeded, "log")), None, Some("done")),
        (
            Some((JobState::Failed, "log")),
            Some("findings"),
            Some("done"),
        ),
        (Some((JobState::Failed, "log")), None, Some("failed")),
        (
            Some((JobState::Failed, "stopped: by the owner")),
            None,
            Some("stopped"),
        ),
        (None, None, None),
    ];
    let mut wanted = Vec::new();
    for (n, (end, form, outcome)) in ends.into_iter().enumerate() {
        let job = world.store.new_job(run, id, JobKind::Review).unwrap();
        let said = json!({"kind": "said", "at": n + 1, "text": "on it"});
        world.store.log_append(&job.key, 0, &[said]).unwrap();
        if let Some(form) = form {
            world
                .store
                .insert_handoff(job.id, id, "review", form, &json!({}))
                .unwrap();
        }
        if let Some((state, log)) = end {
            let usage = Usage {
                cost_usd: (n == 0).then_some(0.0),
                ..Usage::default()
            };
            world
                .store
                .finish_job_using(job.id, state, log, None, &usage)
                .unwrap();
        }
        wanted.insert(0, json!(outcome));
    }
    // One that never started ran nothing, so it misses no cost.
    let never = world.store.new_job(run, id, JobKind::Fix).unwrap();
    world
        .store
        .finish_job(never.id, JobState::Failed, "not started: no room", None)
        .unwrap();

    let runs = json_of(&world, &format!("/api/tickets/{id}/sessions"))["runs"].clone();
    let seen: Vec<_> = runs
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["outcome"].clone())
        .collect();
    assert_eq!(seen, wanted);
    let one = json_of(&world, &format!("/api/sessions/{}/events", runs[1]["id"]));
    assert_eq!(one["run"]["outcome"], "stopped");
    let spend = &read(&world, id)["spend"];
    assert_eq!(
        (&spend["cost_jobs"], &spend["no_cost_jobs"]),
        (&json!(1), &json!(3))
    );
}
