//! Shared pipeline examples for lower and application-owned tests.

pub const DEFAULT: &str = r#"
[pipeline.p]
rounds_node = "fix"

[pipeline.p.questions]
type = "job"
brief = "questions"
session = "fresh"
done = "diagnose"

[pipeline.p.diagnose]
type = "job"
brief = "diagnose"
when = "diagnose_first"
done = "build"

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
session = "continue"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.p.code_review]
type = "review"
kind = "code"
approved = "behaviour_review"
findings = "behaviour_review"

[pipeline.p.behaviour_review]
type = "review"
kind = "behaviour"
approved = "publish"
findings = "fix"

[pipeline.p.fix]
type = "job"
brief = "fix"
session = "continue"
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

pub const PLANNED: &str = r#"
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

pub fn has(faults: &[String], part: &str) {
    assert!(
        faults.iter().any(|fault| fault.contains(part)),
        "no refusal holds {part:?}: {faults:#?}"
    );
}
