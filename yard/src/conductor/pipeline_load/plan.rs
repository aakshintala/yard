//! Configured model-family validation for planning pipelines.

use super::tests::has;
use super::*;
use crate::config::Models;
pub(crate) use crate::values::pipeline_load::fixtures::PLANNED;

/// `[models]` with the build list on family `a` and the verify list `verify`.
fn models(verify: &str) -> Models {
    let one = |family: &str| format!("{{ model = \"m-{family}\", family = \"{family}\" }}");
    toml::from_str(&format!(
        "diagnose = {a}\nbuild = {a}\nreview = {b}\nbehaviour = {b}\nquestions = {a}\n\
         fix = {a}\nverify = {verify}\n",
        a = one("a"),
        b = one("b"),
    ))
    .unwrap()
}

/// A verify list is refused only when it holds no entry of another family
/// than one the planner's list can pick; where the planner's family sits in
/// it does not matter (D-1431-1).
#[test]
fn plan_verify_needs_another_family_for_each_the_planner_can_pick() {
    let loaded = load(PLANNED).unwrap();
    let entry = |family: &str| format!("{{ model = \"v-{family}\", family = \"{family}\" }}");
    let list = |families: &[&str]| {
        let entries: Vec<String> = families.iter().map(|family| entry(family)).collect();
        format!("[{}]", entries.join(", "))
    };
    // The build list, which the plan walks, is family a alone.
    for fine in [&["b"][..], &["b", "a"], &["a", "b"]] {
        let faults = loaded.plan_family_refusals(&models(&list(fine)));
        assert_eq!(faults, Vec::<String>::new(), "{fine:?}");
    }
    let alone = loaded.plan_family_refusals(&models(&list(&["a"])));
    // Under `prefer_different` a list of the planner's family alone loads.
    let mut preferred = models(&list(&["a"]));
    preferred.review_family = crate::config::ReviewFamily::PreferDifferent;
    assert_eq!(
        loaded.plan_family_refusals(&preferred),
        Vec::<String>::new()
    );
    has(&alone, "[pipeline.p.plan_verify] at tier small");
    has(
        &alone,
        "no entry of a family other than a, which the plan node",
    );
    // One tier is enough to refuse, and the message names it.
    let deep = format!(
        "{{ small = {0}, normal = {0}, deep = {1} }}",
        list(&["b"]),
        list(&["a"])
    );
    let faults = loaded.plan_family_refusals(&models(&deep));
    assert_eq!(faults.len(), 1, "{faults:#?}");
    has(&faults, "at tier deep");
    // A node's `models` names the list it walks. A plan on a list of
    // families a and b takes a verify list that starts on family b, and
    // refuses one of family b alone.
    let on_review = PLANNED.replace(
        "brief = \"plan\"\n",
        "brief = \"plan\"\nmodels = \"review\"\n",
    );
    let loaded = load(&on_review).unwrap();
    let mut two = models(&list(&["b", "c", "d"]));
    two.review = models(&list(&["a", "b"])).verify;
    assert_eq!(loaded.plan_family_refusals(&two), Vec::<String>::new());
    two.verify = models(&list(&["b"])).verify;
    let faults = loaded.plan_family_refusals(&two);
    has(&faults, "no entry of a family other than b");
    assert!(!faults.iter().any(|fault| fault.contains("other than a")));
}
