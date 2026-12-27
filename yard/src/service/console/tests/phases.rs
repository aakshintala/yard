//! A ticket's `phases[]` (`docs/design/console-api.md`, "The ticket page"):
//! a stage entered twice is two phases, and the four kinds of step that
//! stand out carry what the page draws them with.

use std::time::Duration;

use super::tickets::{LEASE, append, json_of, sha, ticket, to_ci};
use super::*;
use crate::conductor::Event;
use crate::ports::git::Worktree;
use crate::ports::job_runner::JobKind;
use crate::store::{Cause, ReviewKind};

/// Each phase's name and state.
fn names(one: &Value) -> Vec<(String, String)> {
    one["phases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|phase| {
            let field = |name: &str| phase[name].as_str().unwrap().to_string();
            (field("name"), field("state"))
        })
        .collect()
}

/// The steps of `phase` that stand out, as `(stands_out, text)`.
fn standing(phase: &Value) -> Vec<(String, String)> {
    phase["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| !step["stands_out"].is_null())
        .map(|step| {
            let field = |name: &str| step[name].as_str().unwrap().to_string();
            (field("stands_out"), field("text"))
        })
        .collect()
}

#[test]
fn a_stage_entered_twice_is_two_phases_and_its_steps_stand_out() {
    let world = world("phases", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Twice", "", None);
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();

    // A failed command, on a job whose session run is logged.
    let build = world.store.new_job(run, id, JobKind::Build).unwrap();
    world
        .store
        .log_append(
            &build.key,
            0,
            &[json!({"kind": "said", "at": 1, "text": "ran it"})],
        )
        .unwrap();
    let session = world.store.session_run(&build.key).unwrap().unwrap().id;
    append(
        &world,
        id,
        &[Event::CommandFailed {
            job: build.id,
            commit: sha("a"),
            node: "lint".to_string(),
            files: Vec::new(),
            log: "lint.log".to_string(),
        }],
    );

    // Review round 1 raises two findings.
    let review = world.store.new_job(run, id, JobKind::Review).unwrap();
    let held = crate::store::Held {
        ticket: id,
        holder: &holder("box"),
        lease: LEASE,
    };
    let raised = [
        "`src/fade.rs:12`: the timer never restarts",
        "No test covers the fade",
    ]
    .map(|text| (text.to_string(), Cause::Implementation));
    let (_, ids) = world
        .store
        .record_review(
            held,
            ReviewKind::Code,
            &sha("a"),
            review.id,
            &raised,
            |review_id, ids| {
                Event::Reviewed {
                    node: None,
                    job: review.id,
                    review: review_id,
                    commit: sha("a"),
                    findings: ids.to_vec(),
                    kind: ReviewKind::Code,
                    causes: Vec::new(),
                }
                .to_row()
            },
        )
        .unwrap();

    // Fix, round 2's verify keeps the second open, and a second fix.
    let fixed = |round: u32| Event::Fixed {
        job: review.id,
        commit: sha("b"),
        round,
        report: None,
        findings: ids.clone(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    };
    let (name, payload) = fixed(1).to_row().unwrap();
    world
        .store
        .settle_findings(id, &ids[..1], &name, &payload)
        .unwrap();
    append(
        &world,
        id,
        &[
            Event::Verified {
                job: review.id,
                commit: sha("b"),
                open: ids[1..].to_vec(),
                surveyor: Vec::new(),
                causes: Default::default(),
                reading: None,
                unquoted: Vec::new(),
                node: None,
                warning: None,
                failed: Vec::new(),
                refused: Vec::new(),
                unsent: Vec::new(),
            },
            fixed(2),
            Event::TicketPlaced {
                after_job: None,
                node: "code_review".to_string(),
                by: "surveyor".to_string(),
                decision: "D-1-1".to_string(),
            },
        ],
    );

    let one = json_of(&world, &format!("/api/tickets/{id}"));
    let pair = |name: &str, state: &str| (name.to_string(), state.to_string());
    assert_eq!(
        names(&one),
        [
            pair("Filed", "done"),
            pair("Build", "done"),
            pair("Review round 1", "done"),
            pair("Fix", "done"),
            pair("Review round 2", "done"),
            pair("Fix", "done"),
            pair("Review round 3", "now"),
        ]
    );
    let phases = one["phases"].as_array().unwrap();
    let out = |kind: &str, text: &str| (kind.to_string(), text.to_string());

    // The failure links the run of the job that failed.
    assert_eq!(standing(&phases[1]), [out("failure", "lint failed")]);
    let failure = phases[1]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["stands_out"] == "failure")
        .unwrap();
    assert_eq!(failure["run"], session);
    assert_eq!(phases[1]["outcome"], "lint failed");

    // Each finding is a card, after the review that raised it.
    assert_eq!(
        standing(&phases[2]),
        [
            out("finding", "`src/fade.rs:12`: the timer never restarts"),
            out("finding", "No test covers the fade"),
        ]
    );
    let card = &phases[2]["steps"][1]["finding"];
    assert_eq!(
        *card,
        json!({
            "severity": "blocks",
            "file": "src/fade.rs",
            "text": "`src/fade.rs:12`: the timer never restarts",
            "resolution": "Closed",
        })
    );
    assert_eq!(phases[2]["steps"][2]["finding"]["file"], Value::Null);
    assert_eq!(phases[2]["steps"][2]["finding"]["resolution"], "Open");
    assert_eq!(phases[2]["steps"][0]["stands_out"], Value::Null);
    assert_eq!(phases[2]["steps"][0]["run"], Value::Null);

    // A verify that keeps a finding open raises no new card for it.
    assert_eq!(standing(&phases[4]), []);
    assert_eq!(phases[4]["outcome"], "Verified: 1 finding open");

    // A role's act stands out, with the role and its reason.
    assert_eq!(
        standing(&phases[5]),
        [out("action", "Placed at code_review by surveyor")]
    );
    let act = phases[5]["steps"].as_array().unwrap().last().unwrap();
    assert_eq!(act["source"], "surveyor");
    assert_eq!(act["reason"], "D-1-1");

    // Spans meet: a phase ends where the next starts; the current one has
    // no end, and its one step is what the ticket is doing now.
    for pair in phases.windows(2) {
        assert_eq!(pair[0]["to"], pair[1]["from"]);
    }
    let now = &phases[6];
    assert_eq!(now["to"], Value::Null);
    assert_eq!(now["steps"][0]["kind"], "running");
    assert_eq!(now["outcome"], now["steps"][0]["text"]);
    assert_eq!(one["closed_at"], Value::Null);
}

/// Every step text of every phase, in order.
fn texts(one: &Value) -> Vec<String> {
    one["phases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|phase| phase["steps"].as_array().unwrap().iter())
        .map(|step| step["text"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_job_start_is_a_step_for_a_model_job_and_a_check_job() {
    let world = world("phases-starts", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Starts", "", None);
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();
    let build = world.store.new_job(run, id, JobKind::Build).unwrap();
    let check = world.store.new_job(run, id, JobKind::Check).unwrap();
    append(
        &world,
        id,
        &[
            Event::JobModelPicked {
                paces: Vec::new(),
                job: build.id,
                model: "model-a".to_string(),
                provider: "p".to_string(),
                skipped: Vec::new(),
                revision: None,
                list: Vec::new(),
                session: None,
                why: None,
                chosen_by: None,
                author_family: false,
            },
            Event::JobStarted {
                job: check.id,
                revision: 1,
            },
        ],
    );
    let all = texts(&json_of(&world, &format!("/api/tickets/{id}")));
    assert!(
        all.contains(&"Build job started on model-a".to_string()),
        "{all:?}"
    );
    assert!(all.contains(&"Check job started".to_string()), "{all:?}");
}

#[test]
fn closed_at_is_null_once_a_quiet_close_is_reopened() {
    let world = world("phases-reopen", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Reopen", "", None);
    let path = format!("/api/tickets/{id}");
    let close = json!({"reason": crate::store::QUIET, "by": "yardd"});
    world
        .store
        .append_event(id, "close.requested", &close)
        .unwrap();
    assert_eq!(
        json_of(&world, &path)["closed_at"],
        Value::Null,
        "in flight"
    );
    world.store.close_ticket(id).unwrap();
    assert_ne!(json_of(&world, &path)["closed_at"], Value::Null);
    assert!(world.store.reopen_quiet(id, "yardd").unwrap());
    assert_eq!(json_of(&world, &path)["closed_at"], Value::Null, "reopened");
}

#[test]
fn a_reopened_and_reclaimed_ticket_enters_build_again() {
    let world = world("phases-reclaim", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Reclaim", "", None);
    let close = json!({"reason": crate::store::QUIET, "by": "yardd"});
    world
        .store
        .append_event(id, "close.requested", &close)
        .unwrap();
    world.store.close_ticket(id).unwrap();
    assert!(world.store.reopen_quiet(id, "yardd").unwrap());
    world.store.claim(id, &holder("box"), LEASE).unwrap();
    append(
        &world,
        id,
        &[Event::Claimed {
            holder: holder("box"),
            worktree: Worktree {
                path: "wt".into(),
                branch: "lane".to_string(),
            },
        }],
    );
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    let all: Vec<String> = names(&one).into_iter().map(|(name, _)| name).collect();
    assert_eq!(all.last().map(String::as_str), Some("Build"), "{all:?}");
    assert_eq!(
        all.iter().filter(|name| *name == "Closed").count(),
        1,
        "{all:?}"
    );
}

#[test]
fn a_local_check_that_fails_on_file_size_alone_stands_out_as_a_failure() {
    let world = world("phases-size", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Size", "", None);
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();
    let check = world.store.new_job(run, id, JobKind::Check).unwrap();
    append(
        &world,
        id,
        &[Event::CheckFileSizeOnly {
            job: check.id,
            commit: sha("a"),
        }],
    );
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    let failures: Vec<&Value> = one["phases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|phase| phase["steps"].as_array().unwrap().iter())
        .filter(|step| step["stands_out"] == "failure")
        .collect();
    assert_eq!(failures.len(), 1, "{one}");
}

/// t-1036: the activity line of `park.moved`, `unparked` and
/// `findings.settled` shows the reason (console-api.md, "A ruling"). A
/// record from before keeps it as `why` and reads the same; a ruled unpark
/// shows its decision's text.
#[test]
fn a_moved_unparked_or_settled_line_shows_its_ruling() {
    use crate::store::{DecisionKind, PARK_MOVED};
    use crate::types::FindingId;
    let world = world("phases-rulings", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Ruled", "", None);
    world.store.claim(id, &holder("box"), LEASE).unwrap();
    let park = json!({"step": "build", "reason": "job_failed", "seen": "red", "logs": []});
    world.store.append_event(id, "parked", &park).unwrap();
    world
        .store
        .move_park(id, "surveyor", "flywheel", Some("yours now"), || Ok(()))
        .unwrap();
    let old = json!({"from": "surveyor", "to": "flywheel", "by": "surveyor", "why": "back"});
    world.store.append_event(id, PARK_MOVED, &old).unwrap();
    world
        .store
        .unpark_why(id, "flywheel", false, Some("CI was down"), || Ok(()))
        .unwrap();
    world.store.append_event(id, "parked", &park).unwrap();
    world
        .store
        .unpark_with_ruling(
            id,
            DecisionKind::Role,
            "surveyor",
            "the flake is known",
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();
    append(
        &world,
        id,
        &[Event::FindingsSettled {
            findings: vec![FindingId(1)],
            by: "surveyor".to_string(),
            cause: None,
            ruling: Some("not a defect".to_string()),
        }],
    );
    let texts = texts(&json_of(&world, &format!("/api/tickets/{id}")));
    for line in [
        "Park moved from flywheel to surveyor by flywheel: yours now",
        "Park moved from surveyor to flywheel by surveyor: back",
        "Unparked by flywheel: CI was down",
        "Unparked by surveyor: the flake is known (D-1-1)",
        "Findings settled by surveyor: not a defect",
    ] {
        assert!(texts.iter().any(|text| text == line), "{line}: {texts:?}");
    }
}

/// A job whose latest pick ran on an author's family says so on the step
/// where it ended (console-api.md, `phases[].steps[]`); another reads as
/// before.
#[test]
fn a_job_on_an_author_s_family_says_so_where_it_ended() {
    let world = world("phases-author-family", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "One family", "", None);
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();
    let new = |kind| world.store.new_job(run, id, kind).unwrap().id;
    let (review, plan, other) = (
        new(JobKind::Review),
        new(JobKind::PlanVerify),
        new(JobKind::Verify),
    );
    let picked = |job, author_family| Event::JobModelPicked {
        paces: Vec::new(),
        job,
        model: "model-a".to_string(),
        provider: "p".to_string(),
        skipped: Vec::new(),
        revision: None,
        list: Vec::new(),
        session: None,
        why: None,
        chosen_by: None,
        author_family,
    };
    let ended = |job| Event::JobEnded {
        job,
        outcome: "failed".to_string(),
        handoff: 0,
    };
    let verified = Event::PlanVerified {
        job: plan,
        findings: Vec::new(),
        node: None,
    };
    let events = [
        picked(review, true),
        picked(plan, true),
        picked(other, false),
        ended(review),
        verified,
        ended(other),
    ];
    append(&world, id, &events);
    let all = texts(&json_of(&world, &format!("/api/tickets/{id}")));
    let wrote: Vec<_> = all
        .iter()
        .filter(|text| text.contains("a family that wrote"))
        .collect();
    assert_eq!(wrote.len(), 2, "{all:?}");
    assert!(
        wrote[0].ends_with(", on a family that wrote the change"),
        "{wrote:?}"
    );
    assert!(
        wrote[1].ends_with(", on a family that wrote the plan"),
        "{wrote:?}"
    );
}
