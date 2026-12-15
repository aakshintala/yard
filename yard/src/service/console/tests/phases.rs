//! A ticket's `phases[]` (`docs/design/console-api.md`, "The ticket page"):
//! a stage entered twice is two phases, and the four kinds of step that
//! stand out carry what the page draws them with.

use std::time::Duration;

use super::tickets::{LEASE, append, json_of, sha, ticket, to_ci};
use super::*;
use crate::conductor::Event;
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
            },
            fixed(2),
            Event::TicketPlaced {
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
