//! The reviewers ending through `yard job end` (`docs/design/pipeline.md`,
//! P4): a review and a verify sent the author's claims and never its
//! reasoning, a review that records no result or is killed after its form,
//! and a reviewer's stray files discarded and named, whatever its end
//! (D-640-1).
//!
//! Edit it for: a test of how a review, behaviour review or verify ends.

use crate::StoreConfig;
use serde_json::json;
use yard::conductor::{Outcome, ParkReason, Report, Wait};
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::github::{CheckState, PrWait};
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::store::TicketKind;

use super::world::*;

/// The author's account of its own reasoning, each a value no other part of
/// a brief holds: a reviewer's brief must hold none of them.
const REASONING: [(&str, &str); 4] = [
    (
        "approach",
        "APPROACH-a1f3: the widget counts before it adds",
    ),
    (
        "rejected",
        "REJECTED-b2e4: a bounded queue, dropped as too slow",
    ),
    ("traps", "TRAPS-c3d5: the old test asserted the wrong order"),
    ("state", "STATE-d4c6: nothing left half done"),
];

/// `docs/design/pipeline.md`, P4: a review and a verify end through `yard
/// job end` with their findings in the form, and each is sent the author's
/// four PR fields as claims to check, never its reasoning.
#[test]
fn reviewers_end_through_the_tool_and_are_sent_the_claims_and_never_the_reasoning() {
    let world = World::new("reviewers");
    let ticket = world.ticket();
    let mut form = json!({
        "changed": "- CHANGED-9e1: a full widget refuses a fourth item.",
        "check": "- CHECK-9e2: `cargo test widget_full` passes 1 test",
        "left_out": "LEFT-9e3: the five-item case",
        "weakened": "WEAKENED-9e4: none",
    });
    for (field, value) in REASONING {
        form[field] = json!(value);
    }
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", form.to_string());
    // The code review finds one defect; the behaviour review approves; the
    // verify after the fix closes it.
    let finding = json!({"findings": [
        {"text": "src/widget.rs:4: the fourth item is still dropped", "cause": "implementation"}
    ]});
    world.ends_with(JobKind::Review, ticket, "findings", finding.to_string());
    world.verify_closes(ticket);
    // The newest author handoff is the fix's: its four fields reach the
    // verify, and its reasoning, like the build's, never.
    let fix = json!({
        "changed": "- CHANGED-9e1: a full widget refuses a fourth item.",
        "check": "- CHECK-9e2: `cargo test widget_full` passes 1 test",
        "left_out": "LEFT-9e3: the five-item case",
        "weakened": "WEAKENED-9e4: none",
        "approach": REASONING[0].1,
    });
    world.ends_with(JobKind::Fix, ticket, "done", fix.to_string());
    world.ends_with(
        JobKind::Behaviour,
        ticket,
        "approved",
        json!({"findings": []}).to_string(),
    );

    for _ in 0..12 {
        // CI passes on each head the fix pushes.
        if let Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
            ..
        } = world.run(ticket).outcome
        {
            let snapshot = FakeCodeHost::snapshot(&pushed, CheckState::Passed);
            world.code_host.set_pr(PR, snapshot).unwrap();
        }
        if world.started(JobKind::Verify) > 0 {
            break;
        }
    }

    // The finding came from the review's form, and the verify's form closed it.
    let findings = world.store.findings(ticket).unwrap();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0]
            .body
            .contains("the fourth item is still dropped")
    );
    assert!(world.store.open_findings(ticket).unwrap().is_empty());
    let reviewers: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| {
            matches!(
                spec.kind,
                JobKind::Review | JobKind::Behaviour | JobKind::Verify
            )
        })
        .collect();
    let kinds: Vec<JobKind> = reviewers.iter().map(|spec| spec.kind).collect();
    assert_eq!(
        kinds,
        [JobKind::Review, JobKind::Behaviour, JobKind::Verify],
        "{kinds:?}"
    );
    for spec in &reviewers {
        let brief = &spec.brief;
        assert!(brief.contains("## The author's claims"), "{}", spec.kind);
        assert!(brief.contains("claims to run and check"), "{}", spec.kind);
        for claim in ["CHANGED-9e1", "CHECK-9e2", "LEFT-9e3", "WEAKENED-9e4"] {
            assert!(brief.contains(claim), "{}: {claim}", spec.kind);
        }
        for (field, value) in REASONING {
            // Not a byte of it: neither the whole value nor its marker.
            let marker = value.split(':').next().unwrap();
            assert!(!brief.contains(marker), "{}: {field}", spec.kind);
        }
    }
}

/// A review that ends its turn with no `yard job end` gets one more turn,
/// told how to end, and then parks `job_failed`.
#[test]
fn a_review_that_records_no_result_gets_one_more_turn_then_fails() {
    let world = World::new("review-noresult");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    for _ in 0..2 {
        world.jobs.script_text(
            JobKind::Review,
            JobState::Succeeded,
            JobOutput::None,
            "Looks fine.\n",
        );
    }

    let mut parked = None;
    for _ in 0..12 {
        if let Outcome::Park(park) = world.run(ticket).outcome {
            parked = Some(park);
            break;
        }
    }

    let park = parked.expect("a park");
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("no result recorded"), "{}", park.seen);
    let reviews: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Review)
        .collect();
    assert_eq!(reviews.len(), 2);
    assert!(
        reviews[1].brief.contains("yard job end approved"),
        "{}",
        reviews[1].brief
    );
    assert!(world.store.findings(ticket).unwrap().is_empty());
}

/// A review that recorded `approved` and was then killed by the idle
/// watchdog while it wrote its closing text ended its work: its form decides,
/// as an author's `done` does, and the review is neither failed nor retried.
#[test]
fn a_review_that_records_its_form_and_is_then_killed_is_not_failed() {
    let world = World::new("review-killed");
    let ticket = world.ticket();
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Review,
        JobState::Failed,
        JobOutput::None,
        "Writing my closing text.\nyard: the harness gave no output for 300 s and was stopped\n",
    );

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Review), 1);
}

/// pipeline.md, the review node (D-640-1): a reviewer that edits a tracked
/// file and writes a stray one leaves the worktree at the head it judged,
/// clean for the next step; `worktree.reset` names both paths, and nothing of
/// the reviewer's is saved to the wip ref.
#[test]
fn a_reviewers_stray_files_are_discarded_and_named() {
    let world = World::new("review-strays");
    let ticket = world.ticket_of(TicketKind::Task);
    world.no_questions(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let (checkout, _remote) = real_worktree(&world);
    let (open, file) = (world.opener(), checkout.clone());
    world.jobs.on_start(JobKind::Review, move |key| {
        std::fs::write(file.join("lib.rs"), "fn widget() { todo!() }\n").unwrap();
        std::fs::write(file.join("review-notes.md"), "stray\n").unwrap();
        let none = json!({"findings": []}).to_string();
        open()
            .end_job_with_form(ticket, Some(key), key, "approved", &none)
            .unwrap();
    });
    let none = json!({"findings": []}).to_string();
    world.ends_with(JobKind::Behaviour, ticket, "approved", none);

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(git_in(&checkout, &["status", "--porcelain"]), "");
    assert!(!checkout.join("review-notes.md").exists());
    let lib = std::fs::read_to_string(checkout.join("lib.rs")).unwrap();
    assert_eq!(lib, "fn widget() {}\n");
    let reviews = world.named(ticket, "review.done");
    let code = reviews.iter().find(|done| done["kind"] == "code").unwrap();
    let review = code["job"].as_i64().unwrap();
    let resets = world.named(ticket, "worktree.reset");
    assert_eq!(resets.len(), 1, "{resets:?}");
    assert_eq!(resets[0]["job"], review);
    assert_eq!(resets[0]["count"], 2);
    let mut paths: Vec<_> = resets[0]["paths"].as_array().unwrap().clone();
    paths.sort_by_key(|path| path.to_string());
    assert_eq!(paths, [json!("lib.rs"), json!("review-notes.md")]);
    let discards = world.git.discards();
    assert_eq!(discards.len(), 1, "{discards:?}");
    assert_eq!(resets[0]["head"], discards[0].0.0);
    let saved = world.named(ticket, "wip.saved");
    assert!(
        !saved.iter().any(|wip| wip["after_job"] == review),
        "{saved:?}"
    );
}

/// D-640-1: whatever its end, a review, behaviour review or verify job that
/// writes a stray file leaves the worktree clean, `worktree.reset` names the
/// file, and nothing of it is saved to the wip ref. Here the job ends with no
/// result, so it fails.
fn a_failed_reviewer_leaves_a_clean_tree(kind: JobKind) {
    let world = World::new(&format!("failed-{kind}-strays"));
    let ticket = world.ticket_of(TicketKind::Task);
    world.no_questions(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let (checkout, _remote) = real_worktree(&world);
    let one = json!({"findings": [{"text": "a.rs:1: one", "cause": "implementation"}]});
    let none = json!({"findings": []}).to_string();
    match kind {
        JobKind::Review => {}
        JobKind::Behaviour => world.ends_with(JobKind::Review, ticket, "approved", none),
        _ => {
            world.ends_with(JobKind::Review, ticket, "findings", one.to_string());
            world.ends_with(JobKind::Behaviour, ticket, "approved", none);
            let claims = json!({"F-1": {"claim": "fixed", "line": "a.rs:1 one_holds"}});
            let fix = json!({
                "changed": "- One.", "check": "- `cargo test one`: passes",
                "left_out": "", "weakened": "none", "claims": claims,
            });
            world.ends_with(JobKind::Fix, ticket, "done", fix.to_string());
        }
    }
    let file = checkout.clone();
    world.jobs.on_start(kind, move |_| {
        std::fs::write(file.join("lib.rs"), "fn widget() { todo!() }\n").unwrap();
        std::fs::write(file.join("stray.md"), "stray\n").unwrap();
    });

    let mut ran = world.try_run(ticket, &world.jobs);
    for _ in 0..4 {
        let Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::Pr(PrWait::StaleHead { pushed, .. }),
                    ..
                },
            ..
        }) = &ran
        else {
            break;
        };
        let green = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PR, green).unwrap();
        ran = world.try_run(ticket, &world.jobs);
    }
    let kinds: Vec<_> = world.jobs.started().iter().map(|s| s.kind).collect();

    assert_eq!(git_in(&checkout, &["status", "--porcelain"]), "");
    let resets = world.named(ticket, "worktree.reset");
    assert!(
        !resets.is_empty(),
        "no worktree.reset for {kind:?}: {kinds:?} {ran:?}"
    );
    let reset = &resets[0];
    let mut paths: Vec<_> = reset["paths"].as_array().unwrap().clone();
    paths.sort_by_key(|path| path.to_string());
    assert_eq!(paths, [json!("lib.rs"), json!("stray.md")]);
    let saved = world.named(ticket, "wip.saved");
    assert!(
        !saved.iter().any(|wip| wip["after_job"] == reset["job"]),
        "{saved:?}"
    );
}

#[test]
fn a_failed_review_leaves_a_clean_tree() {
    a_failed_reviewer_leaves_a_clean_tree(JobKind::Review);
}

#[test]
fn a_failed_behaviour_review_leaves_a_clean_tree() {
    a_failed_reviewer_leaves_a_clean_tree(JobKind::Behaviour);
}

#[test]
fn a_failed_verify_leaves_a_clean_tree() {
    a_failed_reviewer_leaves_a_clean_tree(JobKind::Verify);
}
