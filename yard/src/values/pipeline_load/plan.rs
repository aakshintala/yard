//! The load rules of the `plan` and `plan_verify` nodes (pipeline.md
//! section 1, models.md sections 1 and 3, D-1198-1, D-1431-1).

use super::*;

/// A pipeline that plans, verifies the plan on another family, then builds.
pub(crate) const PLANNED: &str = r#"
[pipeline.p]

[pipeline.p.plan]
type = "job"
brief = "plan"
done = "plan_verify"

[pipeline.p.plan_verify]
type = "job"
brief = "plan-verify"
limit = { park = 3, reason = "round_limit" }
done = "build"
findings = "plan"

[pipeline.p.build]
type = "job"
brief = "build"
done = "check"

[pipeline.p.check]
type = "check"
pass = "code_review"
fail = "repair"

[pipeline.p.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.p.code_review]
type = "review"
kind = "code"
approved = "publish"
findings = "fix"

[pipeline.p.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.p.fix_ci]
type = "job"
brief = "fix-ci"
limit = { alert = 3, park = 5, reason = "ci_failed" }
done = "check"

[pipeline.p.publish]
type = "publish"
done = "wait_ci"

[pipeline.p.wait_ci]
type = "wait_ci"
pass = "merge"
fail = "fix_ci"

[pipeline.p.merge]
type = "merge"
"#;

fn refused(text: &str) -> Vec<String> {
    match load(text) {
        Ok(loaded) => panic!("loaded: {loaded:?}"),
        Err(faults) => faults,
    }
}

fn has(faults: &[String], part: &str) {
    assert!(
        faults.iter().any(|fault| fault.contains(part)),
        "no refusal holds {part:?}: {faults:#?}"
    );
}

#[test]
fn a_pipeline_with_plan_and_plan_verify_loads() {
    let loaded = load(PLANNED).unwrap();
    let pipeline = loaded.get("p").unwrap();
    assert_eq!(
        pipeline.node("plan").unwrap().kind,
        NodeType::Job(Brief::Plan)
    );
    let verify = pipeline.node("plan_verify").unwrap();
    assert_eq!(verify.kind, NodeType::Job(Brief::PlanVerify));
    assert_eq!(verify.edge("findings"), Some("plan"));
    assert_eq!(verify.limit.map(|limit| limit.park), Some(3));
}

/// The findings go back to the planner: no edge, or one elsewhere, is
/// refused; and the loop needs a limit like any other.
#[test]
fn plan_verify_s_findings_lead_back_to_the_plan_node() {
    let none = PLANNED.replace("findings = \"plan\"\n", "");
    has(
        &refused(&none),
        "plan_verify: outcome `findings` has no edge",
    );
    let elsewhere = PLANNED.replace("findings = \"plan\"", "findings = \"build\"");
    has(
        &refused(&elsewhere),
        "plan_verify: `findings` leads to build, which is no plan job",
    );
    let unbounded = PLANNED.replace("limit = { park = 3, reason = \"round_limit\" }\n", "");
    has(&refused(&unbounded), "has no node with a limit");
}

/// `PLANNED` with a `plan_review` park between `plan_verify` and `build`,
/// for needs-plan tickets (t-1260).
fn reviewed() -> String {
    PLANNED
        .replace(
            "limit = { park = 3, reason = \"round_limit\" }\ndone = \"build\"",
            "limit = { park = 3, reason = \"round_limit\" }\ndone = \"plan_review\"",
        )
        .replace(
            "[pipeline.p.build]",
            "[pipeline.p.plan_review]\ntype = \"park\"\nreason = \"plan_review\"\n\
             when = { label = \"needs-plan\" }\nreleased = \"build\"\n\n[pipeline.p.build]",
        )
}

/// A `plan_review` park after the plan nodes loads, with its `when`.
#[test]
fn a_plan_review_park_after_plan_verify_loads_with_its_when() {
    let loaded = load(&reviewed()).unwrap();
    let review = loaded.get("p").unwrap().node("plan_review").unwrap();
    assert_eq!(review.kind, NodeType::Park);
    assert_eq!(review.reason, Some(ParkReason::PlanReview));
    assert!(
        matches!(review.when, Some(When::Label(label)) if label == "needs-plan"),
        "{:?}",
        review.when
    );
    assert_eq!(review.edge("released"), Some("build"));
}

/// Load refuses a `plan_review` park a path from the start reaches with no
/// plan node before it.
#[test]
fn load_refuses_a_plan_review_park_with_no_plan_node_before_it() {
    let first = PLANNED.replace(
        "[pipeline.p.plan]",
        "[pipeline.p.plan_review]\ntype = \"park\"\nreason = \"plan_review\"\n\
         released = \"plan\"\n\n[pipeline.p.plan]",
    );
    has(
        &refused(&first),
        "plan_review: a plan_review park comes after a plan node on every path",
    );
}
