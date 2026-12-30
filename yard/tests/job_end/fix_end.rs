//! A fix and a check repair ending through `yard job end`
//! (`docs/design/pipeline.md`, P3): the verify's `why` a fix is sent, a
//! fix's claims and evidence, a fix with no form claiming nothing, and a
//! check repair ending with the repair form.
//!
//! Edit it for: a test of a fix's or a check repair's form and claims.

use crate::StoreConfig;
use serde_json::json;
use yard::conductor::{Outcome, ParkReason, Wait};
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::github::{CheckState, PrWait};
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::store::StoreError;
use yard::types::TicketId;

use super::world::*;

/// A review that finds three findings, ids 1 to 3, through its form; the
/// behaviour review approves and the verify after the fix closes what it
/// was sent.
fn three_findings(world: &World, ticket: TicketId) {
    let findings = json!({"findings": [
        {"text": "a.rs:1: one", "cause": "implementation"},
        {"text": "b.rs:2: two", "cause": "implementation"},
        {"text": "c.rs:3: three", "cause": "implementation"},
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", findings.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    world.verify_closes(ticket);
}

/// t-292: a finding a verify kept open goes to the next fix with that
/// verify's file, line and `why` under it, as the verify wrote them; one no
/// verify has seen shows only its own text. A fix that answers the kept
/// finding as already fixed without quoting the `why` is recorded as a
/// `pipeline.smell`; one that quotes it is not.
#[test]
fn a_fix_is_sent_the_verify_s_why_and_an_answer_without_it_is_a_smell() {
    const WHY: &str = "The real-time smoke test's child (`sleep 30`) races the watchdog, \
                       and the test fails if it is descheduled for 32 s.";
    fix_why_round("fix-why", WHY, "round 3 already closes the finding", true);
}

/// t-292, D-292-1: a `why` the verify wrapped over lines is quoted by a
/// one-line claim that folds the wrap, and that is no smell.
#[test]
fn a_one_line_claim_quoting_a_wrapped_why_is_no_smell() {
    const WHY: &str = "The real-time smoke test's child (`sleep 30`) races\nthe watchdog, and the test fails\nif it is descheduled for 32 s.";
    let line = "already fixed: \"races the watchdog, and the test fails if it is descheduled\" no longer holds";
    fix_why_round("fix-why-wrap", WHY, line, false);
}

fn fix_why_round(name: &str, why: &str, answer: &str, smell: bool) {
    let world = World::new(name);
    let ticket = world.ticket();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let findings = json!({"findings": [
        {"text": "tests/smoke.rs:12: the smoke test races", "cause": "implementation"},
        {"text": "b.rs:2: two", "cause": "implementation"},
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", findings.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );
    let fix = |claims: serde_json::Value| {
        json!({
            "changed": "- The smoke test waits on a pipe.",
            "check": "- `cargo test smoke`: 1 test passes",
            "left_out": "",
            "weakened": "none",
            "claims": claims,
        })
        .to_string()
    };
    // Round 1 fixes 2 and claims 1 fixed; the verify keeps 1 open, quoted.
    world.ends_with(
        JobKind::Fix,
        ticket,
        "done",
        fix(json!({
            "F-1": {"claim": "fixed", "line": "tests/smoke.rs:12 smoke_waits"},
            "F-2": {"claim": "fixed", "line": "b.rs:2 two_is_kept"},
        })),
    );
    let kept = json!({
        "findings": {"1": "open", "2": "closed"},
        "quotes": {"1": {"file": "tests/smoke.rs", "line": "Command::new(\"sleep\").arg(\"30\")", "why": why}},
    });
    world.ends_with(JobKind::Verify, ticket, "findings", kept.to_string());
    // Round 2 answers it as already fixed, quoting none of the `why`.
    world.ends_with(
        JobKind::Fix,
        ticket,
        "done",
        fix(json!({"F-1": {"claim": "not_a_defect", "line": answer}})),
    );
    world.verify_closes(ticket);

    let mut report = world.run(ticket);
    for _ in 0..4 {
        let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = &report.outcome
        else {
            break;
        };
        let green = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PR, green).unwrap();
        report = world.run(ticket);
    }

    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2, "{report:?}");
    // Round 1: no verify has seen either finding.
    let first: Vec<&str> = fixes[0].findings.iter().map(|f| f.body.as_str()).collect();
    assert_eq!(
        first,
        ["tests/smoke.rs:12: the smoke test races", "b.rs:2: two"]
    );
    // Round 2: the kept finding carries the verify's file, line and why.
    let body = &fixes[1].findings[0].body;
    assert!(
        body.starts_with("tests/smoke.rs:12: the smoke test races\n"),
        "{body}"
    );
    assert!(body.contains("`tests/smoke.rs`"), "{body}");
    assert!(
        body.contains("    > Command::new(\"sleep\").arg(\"30\")"),
        "{body}"
    );
    for part in why.lines() {
        assert!(body.contains(&format!("> {part}")), "{body}");
    }

    let smells = world.named(ticket, "pipeline.smell");
    if !smell {
        assert!(smells.is_empty(), "{smells:?}");
        return;
    }
    assert_eq!(smells.len(), 1, "{smells:?}");
    assert_eq!(smells[0]["finding"], 1);
    assert_eq!(smells[0]["smell"], "why_not_quoted");
    assert_eq!(smells[0]["line"], answer);
    assert_eq!(smells[0]["why"], why);
}

/// P3: a fix ends through the tool. Its `claims` replace the finding lines:
/// a finding with no `fixed` claim is unclaimed and shown to the verify
/// first, with its claim beside it. Its `evidence` replaces the `EVIDENCE`
/// blocks: recorded on a finding it was sent, noted and left out for one it
/// was not, and listed in the PR's description.
#[test]
fn a_fix_ends_through_the_tool_with_its_claims_and_evidence() {
    let world = World::new("fix");
    let ticket = world.ticket();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    three_findings(&world, ticket);
    let form = json!({
        "changed": "- A full widget refuses a fourth item.",
        "check": "- `cargo test widget_full`: 1 test passes",
        "left_out": "",
        "weakened": "none",
        "claims": {
            "F-1": {"claim": "fixed", "line": "a.rs:1 one_is_kept"},
            "F-3": {"claim": "not_a_defect", "line": "c.rs:3 is right as it is"},
        },
        "evidence": {
            "F-2": "`cargo test two` run 10 times\n10 of 10 passed",
            "F-9": "not sent",
        },
    });
    world.ends_with(JobKind::Fix, ticket, "done", form.to_string());

    // The fix's commit is pushed: GitHub shows it green on the next pass.
    let mut report = world.run(ticket);
    if let Outcome::Wait {
        on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
        ..
    } = &report.outcome
    {
        let green = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PR, green).unwrap();
        report = world.run(ticket);
    }

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let fixed = &world.named(ticket, "fix.done")[0];
    assert_eq!(fixed["findings"], json!([1, 2, 3]));
    assert_eq!(fixed["unclaimed"], json!([2, 3]));
    assert_eq!(
        fixed["claims"],
        json!([
            [1, "fixed: a.rs:1 one_is_kept"],
            [3, "not_a_defect: c.rs:3 is right as it is"]
        ])
    );
    assert_eq!(
        fixed["evidence_notes"],
        json!([{"finding": 9, "case": "not_sent"}])
    );
    let evidence = world.named(ticket, "finding.evidence");
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0]["finding"], 2);
    assert_eq!(
        evidence[0]["text"],
        "`cargo test two` run 10 times\n10 of 10 passed"
    );

    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    let ids: Vec<i64> = verify.findings.iter().map(|f| f.id.0).collect();
    assert_eq!(ids, [2, 3, 1]);
    let bodies: Vec<&str> = verify.findings.iter().map(|f| f.body.as_str()).collect();
    assert!(
        bodies[0].contains("The fix's claim: unclaimed: the fix gave no claim for it"),
        "{}",
        bodies[0]
    );
    assert!(bodies[0].contains("    > 10 of 10 passed"), "{}", bodies[0]);
    assert!(
        bodies[1].ends_with("The fix's claim: unclaimed: not_a_defect: c.rs:3 is right as it is"),
        "{}",
        bodies[1]
    );
    assert!(
        bodies[2].ends_with("The fix's claim: fixed: a.rs:1 one_is_kept"),
        "{}",
        bodies[2]
    );
    assert!(
        verify.brief.contains("- F-1: fixed: a.rs:1 one_is_kept"),
        "{}",
        verify.brief
    );
    assert!(
        verify
            .brief
            .contains("- id 9: the fix gave evidence for it though it was not sent it"),
        "{}",
        verify.brief
    );
    let body = world.code_host.body(PR).unwrap();
    assert!(body.contains("## Evidence"), "{body}");
    assert!(body.contains("  > 10 of 10 passed"), "{body}");
    assert!(
        body.contains("## What changed\n\n- A full widget refuses a fourth item."),
        "{body}"
    );
}

/// P3: a fix whose text has the old finding lines and `EVIDENCE` blocks,
/// and no form, claims nothing: the text is not read.
#[test]
fn a_fix_whose_text_has_finding_lines_and_no_form_claims_nothing() {
    let world = World::new("fixtext");
    let ticket = world.ticket();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    three_findings(&world, ticket);
    let text = "F-1: FIXED a.rs:1 t\nF-2: FIXED b.rs:2 t\nF-3: FIXED c.rs:3 t\n\
                EVIDENCE F-2:\nmeasured\n\nSTATUS: DONE\n";
    for _ in 0..2 {
        world
            .jobs
            .script_text(JobKind::Fix, JobState::Succeeded, JobOutput::None, text);
    }

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    assert!(world.named(ticket, "fix.done").is_empty());
    assert!(world.named(ticket, "finding.evidence").is_empty());
}

/// P3: a check repair ends through the tool with the repair's form, not the
/// build's: a field only the build's form has is refused, naming it; and a
/// `blocked` of kind `main_red` stops the repair while main is red.
#[test]
fn a_check_repair_ends_with_the_repair_form() {
    let world = World::new("repairform");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The build's."));
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    let open = world.opener();
    let refusals = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen = refusals.clone();
    world.jobs.on_start(JobKind::Build, move |key| {
        let store = open();
        let form = json!({
            "changed": "- The repair's.", "check": "- `cargo test`: passes",
            "left_out": "", "weakened": "none", "approach": "a guess",
        });
        match store.end_job_with_form(ticket, Some(key), key, "done", &form.to_string()) {
            Err(StoreError::Refused { reason, .. }) => *seen.lock().unwrap() = reason,
            other => panic!("not refused: {other:?}"),
        }
        let mut form = form;
        form.as_object_mut().unwrap().remove("approach");
        store
            .end_job_with_form(ticket, Some(key), key, "done", &form.to_string())
            .unwrap();
    });

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(
        *refusals.lock().unwrap(),
        "`approach`: not a field of the repair form"
    );
    let newest = world.store.newest_author_handoff(ticket).unwrap().unwrap();
    assert_eq!(newest.node, "repair");
    let body = world.code_host.body(PR).unwrap();
    assert!(body.contains("- The repair's."), "{body}");
}
