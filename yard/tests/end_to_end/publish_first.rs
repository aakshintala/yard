//! The order before review moved ahead of the first push, for tests whose subject is another mechanism.

/// The order before review moved ahead of the first push: check, publish,
/// CI, then the reviews and the merge. Tests whose subject is another
/// mechanism (merge repairs, adoptions, receipts) were written against it.
pub const PUBLISH_FIRST: &str = r#"
[pipeline.publish_first]
rounds_node = "fix"

[pipeline.publish_first.questions]
type = "job"
brief = "questions"
session = "fresh"
done = "diagnose"

[pipeline.publish_first.diagnose]
type = "job"
brief = "diagnose"
when = "diagnose_first"
done = "build"

[pipeline.publish_first.build]
type = "job"
brief = "build"
done = "check"

[pipeline.publish_first.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.publish_first.repair]
type = "job"
brief = "repair"
session = "continue"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.publish_first.publish]
type = "publish"
done = "wait_ci"

[pipeline.publish_first.wait_ci]
type = "wait_ci"
pass = "code_review"

[pipeline.publish_first.code_review]
type = "review"
kind = "code"
approved = "behaviour_review"
findings = "behaviour_review"

[pipeline.publish_first.behaviour_review]
type = "review"
kind = "behaviour"
approved = "merge"
findings = "fix"

[pipeline.publish_first.fix]
type = "job"
brief = "fix"
session = "continue"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.publish_first.merge]
type = "merge"
"#;
