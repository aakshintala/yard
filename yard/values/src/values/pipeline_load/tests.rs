//! Pipeline loading and validation expectations.

use super::*;

/// The built-in default written as config: the base each test changes.
pub use super::fixtures::DEFAULT;

/// The order before review moved ahead of the first push: CI, then the
/// reviews, then the merge. It still loads.
fn publish_first() -> String {
    DEFAULT
        .replace("pass = \"code_review\"", "pass = \"publish\"")
        .replace("approved = \"publish\"", "approved = \"merge\"")
        .replace("pass = \"merge\"", "pass = \"code_review\"")
}

fn refused(text: &str) -> Vec<String> {
    match load(text) {
        Ok(loaded) => panic!("loaded: {loaded:?}"),
        Err(faults) => faults,
    }
}

pub use super::fixtures::has;

#[test]
fn compaction_window_rejects_bad_values_with_the_key() {
    for value in ["99999", "-1", "\"large\""] {
        let text = DEFAULT.replacen(
            "[pipeline.p.fix]\ntype = \"job\"",
            &format!("[pipeline.p.fix]\ntype = \"job\"\ncompact_window_tokens = {value}"),
            1,
        );
        has(&refused(&text), "compact_window_tokens");
    }
}

#[test]
fn a_removed_verify_brief_is_an_unknown_review_key() {
    let text = DEFAULT.replacen(
        "[pipeline.p.code_review]\ntype = \"review\"",
        "[pipeline.p.code_review]\ntype = \"review\"\nverify_brief = \"verify\"",
        1,
    );
    has(&refused(&text), "verify_brief");
}

#[test]
fn the_default_written_as_config_loads_as_the_built_in_order() {
    let default = Pipeline::default_pipeline();
    // The built-in's path-gated second review can also be written in config.
    let text = DEFAULT.replace(
            "[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\napproved = \"publish\"",
            "[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\napproved = \"second_review\"",
        ).replace(
            "[pipeline.p.fix]",
            "[pipeline.p.second_review]\ntype = \"review\"\nkind = \"code\"\nwhen = \"second_review\"\napproved = \"publish\"\nfindings = \"fix\"\n\n[pipeline.p.fix]",
        );
    let loaded = load(&text).unwrap();
    let pipeline = loaded.get("p").unwrap();
    let built: Vec<&Node> = default.nodes.iter().collect();
    let names: Vec<&str> = built.iter().map(|n| n.name.as_str()).collect();
    let ours_names: Vec<&str> = pipeline.nodes.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(ours_names, names);
    for (ours, built) in pipeline.nodes.iter().zip(built) {
        assert_eq!(ours.kind, built.kind, "{}", ours.name);
        assert_eq!(ours.edges, built.edges, "{}", ours.name);
        assert_eq!(ours.limit, built.limit, "{}", ours.name);
        assert_eq!(ours.when, built.when, "{}", ours.name);
    }
    assert!(!pipeline.unreviewed);
    assert_eq!(pipeline.rounds_limit(), Limit::ROUNDS);
    assert!(pipeline.fixes_ci());
}

#[test]
fn wait_ci_fail_leads_only_to_a_fix_ci_job_named_fix_ci() {
    let text = DEFAULT.replace("fail = \"fix_ci\"", "fail = \"fix\"");
    has(
        &refused(&text),
        "wait_ci: `fail` leads to fix, which is no fix-ci job",
    );
    let text = DEFAULT
        .replace("fail = \"fix_ci\"", "fail = \"mend\"")
        .replace("[pipeline.p.fix_ci]", "[pipeline.p.mend]");
    has(&refused(&text), "mend: a fix-ci job node is named fix_ci");
    // With no `fail` edge, a CI failure parks `ci_failed` as before.
    let without_node = DEFAULT.replace(
            "[pipeline.p.fix_ci]\ntype = \"job\"\nbrief = \"fix-ci\"\nlimit = { alert = 3, park = 5, reason = \"ci_failed\" }\ndone = \"check\"\n\n",
            "",
        );
    let loaded = load(&without_node.replace("fail = \"fix_ci\"\n", "")).unwrap();
    assert!(!loaded.get("p").unwrap().fixes_ci());
}

/// `when = { label = ... }` loads as a label gate; an empty label, an
/// unknown key or another word is refused (t-1150).
#[test]
fn when_takes_a_label_and_refuses_an_empty_one() {
    let gated = DEFAULT.replace(
        "when = \"diagnose_first\"",
        "when = { label = \"needs-plan\" }",
    );
    let pipeline = load(&gated).unwrap().get("p").unwrap();
    assert_eq!(
        pipeline.node("diagnose").unwrap().when,
        Some(When::Label("needs-plan"))
    );
    let empty = gated.replace("\"needs-plan\"", "\"\"");
    has(&refused(&empty), "diagnose] when: label is empty");
    let blank = gated.replace("\"needs-plan\"", "\"  \"");
    has(&refused(&blank), "label is empty");
    let odd = gated.replace("label =", "tag =");
    has(&refused(&odd), "diagnose] when: bug, diagnose_first or");
    let word = DEFAULT.replace("when = \"diagnose_first\"", "when = \"plan\"");
    has(&refused(&word), "when \"plan\": bug, diagnose_first or");
}

/// A refused config, however many labels it names, keeps none of the
/// room a later config needs: a label read before a refusal is only
/// text (t-1150).
#[test]
fn a_refused_load_leaves_a_later_valid_load_its_labels() {
    let gated = |label: &str| {
        DEFAULT.replace(
            "when = \"diagnose_first\"",
            &format!("when = {{ label = \"{label}\" }}"),
        )
    };
    for n in 0..200 {
        // The pipeline is whole; the file is refused for another table.
        let text = gated(&format!("t-1150-refused-{n}")) + "\n[pipeline.bad]\nunreviewed = \"x\"\n";
        has(&refused(&text), "[pipeline.bad] unreviewed");
    }
    let loaded = load(&gated("t-1150-after")).unwrap();
    assert_eq!(
        loaded.get("p").unwrap().node("diagnose").unwrap().when,
        Some(When::Label("t-1150-after"))
    );
}

/// A formatter's check, as a `command` node before the check, whose
/// `fail` goes to the repair.
const FORMAT: &str = r#"
[pipeline.p.format]
type = "command"
run = "cargo fmt --check"
pass = "check"
fail = "repair"
"#;

#[test]
fn a_command_node_before_the_check_loads() {
    let text = DEFAULT.replace(
        "brief = \"build\"\ndone = \"check\"",
        "brief = \"build\"\ndone = \"format\"",
    ) + FORMAT;
    let pipeline = load(&text).unwrap().get("p").unwrap();
    let format = pipeline.node("format").unwrap();
    assert_eq!(format.kind, NodeType::Command);
    assert_eq!(format.command.as_ref().unwrap().run, "cargo fmt --check");
    assert!(!format.command.as_ref().unwrap().receipt);
    assert_eq!(pipeline.node("build").unwrap().edge("done"), Some("format"));
}

/// A `park` node loads with its reason and its `released` edge; a
/// reason yard has not, or none, is refused.
#[test]
fn a_park_node_loads_with_its_reason_and_released_edge() {
    let park =
        "\n[pipeline.p.hold]\ntype = \"park\"\nreason = \"environment\"\nreleased = \"check\"\n";
    let text = DEFAULT.replace(
        "brief = \"build\"\ndone = \"check\"",
        "brief = \"build\"\ndone = \"hold\"",
    ) + park;
    let pipeline = load(&text).unwrap().get("p").unwrap();
    let hold = pipeline.node("hold").unwrap();
    assert_eq!(hold.kind, NodeType::Park);
    assert_eq!(hold.reason, Some(ParkReason::Environment));
    assert_eq!(hold.edge("released"), Some("check"));
    let odd = text.replace("environment", "no_such_reason");
    has(&refused(&odd), "not a park reason yard has");
    let bare = text.replace("reason = \"environment\"\n", "");
    has(&refused(&bare), "a park node names its reason");
}

/// Fiber's fix limit (D-1199-1): a park before round 3, one round per
/// unpark, none past round 4. A zero `per_unpark`, a `max_round` below
/// `park`, and either key on another node are refused.
#[test]
fn a_fix_limit_takes_per_unpark_and_max_round() {
    let today = "limit = { alert = 4, park = 6, reason = \"round_limit\" }";
    let fiber = "limit = { park = 3, per_unpark = 1, max_round = 4, reason = \"round_limit\" }";
    assert!(DEFAULT.contains(today));
    let text = DEFAULT.replace(today, fiber);
    let pipeline = load(&text).unwrap().get("p").unwrap();
    let limit = pipeline.rounds_limit();
    assert_eq!(
        (limit.park, limit.per_unpark, limit.max_round),
        (3, Some(1), Some(4))
    );
    let unset = load(DEFAULT).unwrap().get("p").unwrap().rounds_limit();
    assert_eq!((unset.per_unpark, unset.max_round), (None, None));
    has(
        &refused(&text.replace("per_unpark = 1", "per_unpark = 0")),
        "1 or more",
    );
    has(
        &refused(&text.replace("max_round = 4", "max_round = 2")),
        "below park 3",
    );
    let on_ci = text.replace(
        "reason = \"ci_failed\" }",
        "reason = \"ci_failed\", max_round = 9 }",
    );
    has(&refused(&on_ci), "the fix job's rounds only");
}

/// A job node's `models` names a `[models]` step.
#[test]
fn a_job_nodes_models_names_a_models_step() {
    let text = DEFAULT.replace(
        "brief = \"build\"\ndone = \"check\"",
        "brief = \"build\"\nmodels = \"fix\"\ndone = \"check\"",
    );
    let pipeline = load(&text).unwrap().get("p").unwrap();
    assert_eq!(
        pipeline.node("build").unwrap().models.as_deref(),
        Some("fix")
    );
    let odd = text.replace("models = \"fix\"", "models = \"nope\"");
    has(&refused(&odd), "not a [models] step");
}

#[test]
fn an_unbounded_cycle_is_refused() {
    let text = DEFAULT.replace(
        "limit = { alert = 4, park = 6, reason = \"round_limit\" }\n",
        "",
    );
    let faults = refused(&text.replace("rounds_node = \"fix\"\n", ""));
    has(&faults, "has no node with a limit");
    has(&faults, "fix");
}

#[test]
fn a_pipeline_with_no_review_is_refused_without_unreviewed() {
    // The check passes straight to the push; the reviews and fix are
    // gone, and wait_ci's `pass` leads to the merge.
    let cut = DEFAULT
        .split("[pipeline.p.code_review]")
        .next()
        .unwrap()
        .to_string()
        + "[pipeline.p.publish]\ntype = \"publish\"\ndone = \"wait_ci\"\n\n\
               [pipeline.p.wait_ci]\ntype = \"wait_ci\"\npass = \"merge\"\n\n\
               [pipeline.p.merge]\ntype = \"merge\"\n";
    let text = cut
        .replace("rounds_node = \"fix\"\n", "")
        .replace("pass = \"code_review\"", "pass = \"publish\"");
    assert_eq!(
        refused(&text),
        [
            "[pipeline.p]: no review node; a pipeline merges only after a review, unless the \
              owner sets unreviewed = true"
        ]
    );
    // The owner's setting, and only it, lets it load. This is the one
    // test that sets it.
    let owners = text.replace("[pipeline.p]\n", "[pipeline.p]\nunreviewed = true\n");
    assert!(load(&owners).unwrap().get("p").unwrap().unreviewed);
}

#[test]
fn a_review_s_findings_edge_into_the_merge_is_refused() {
    let text = DEFAULT.replace(
        "approved = \"publish\"\nfindings = \"fix\"",
        "approved = \"publish\"\nfindings = \"merge\"",
    );
    has(
        &refused(&text),
        "behaviour_review `findings` → merge: only a review's `approved` or a wait_ci's \
             `pass` leads to a merge",
    );
}

/// A pipeline that starts at a review reaches the merge with no CI
/// passed after the fix; one that starts at the merge has nothing.
#[test]
fn a_pipeline_starting_at_a_review_or_a_merge_is_refused() {
    let review = r#"
[pipeline.p]
rounds_node = "fix"

[pipeline.p.review]
type = "review"
kind = "code"
approved = "merge"
findings = "fix"

[pipeline.p.fix]
type = "job"
brief = "fix"
session = "continue"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "wait_ci"

[pipeline.p.wait_ci]
type = "wait_ci"
pass = "review"

[pipeline.p.merge]
type = "merge"
"#;
    has(
        &refused(review),
        "review `approved` → merge: a path reaches the merge without wait_ci `pass` after \
             the last job node",
    );
    let merge = "[pipeline.p.merge]\ntype = \"merge\"\n";
    has(&refused(merge), "starts at the merge node merge");
}

/// `build → wait_ci → review → fix → merge` is refused at its last edge.
#[test]
fn a_fix_that_leads_to_the_merge_is_refused() {
    let text = DEFAULT.replace(
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"check\"",
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"merge\"",
        );
    has(
        &refused(&text),
        "fix `done` → merge: only a review's `approved` or a wait_ci's `pass`",
    );
}

/// The old order, CI before the reviews, still loads under the new
/// rule; the old rule's refusal of an edge into a review with no CI
/// after a change is gone, and the default, which the old rule refused
/// at `check` `pass` → code_review, loads.
#[test]
fn the_old_order_loads_and_the_edge_into_a_review_is_no_longer_refused() {
    let old = load(&publish_first()).unwrap();
    let old = old.get("p").unwrap();
    assert_eq!(
        old.node("wait_ci").unwrap().edge("pass"),
        Some("code_review")
    );
    assert_eq!(
        old.node("behaviour_review").unwrap().edge("approved"),
        Some("merge")
    );
    let ours = load(DEFAULT).unwrap();
    assert_eq!(
        ours.get("p").unwrap().node("check").unwrap().edge("pass"),
        Some("code_review")
    );
}

/// A fix that goes straight back to the reviews, in the old order,
/// reaches the merge with no CI after its change.
#[test]
fn a_path_with_no_wait_ci_pass_after_the_last_job_is_refused() {
    let text = publish_first().replace(
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"check\"",
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"code_review\"",
        );
    has(
        &refused(&text),
        "behaviour_review `approved` → merge: a path reaches the merge without wait_ci \
             `pass` after the last job node",
    );
    // The same in the new order: the check skips the push.
    let skipped = DEFAULT.replace("approved = \"publish\"", "approved = \"merge\"");
    has(
        &refused(&skipped),
        "behaviour_review `approved` → merge: a path reaches the merge without wait_ci \
             `pass`",
    );
}

/// A review a path into the merge skips after the last job node, its
/// `approved` going straight to the push, is refused. One reached by
/// another review's `findings` is not skipped: it passes them on.
#[test]
fn a_path_that_skips_a_review_after_the_last_job_is_refused() {
    let text = DEFAULT.replace(
        "approved = \"behaviour_review\"\nfindings = \"behaviour_review\"",
        "approved = \"publish\"\nfindings = \"behaviour_review\"",
    );
    has(
        &refused(&text),
        "wait_ci `pass` → merge: a path reaches the merge without behaviour_review \
             `approved` after the last job node",
    );
}

#[test]
fn each_load_rule_names_what_it_refuses() {
    // An outcome with no edge.
    has(
        &refused(&DEFAULT.replace(
            "pass = \"code_review\"\nfail = \"repair\"",
            "pass = \"code_review\"",
        )),
        "check: outcome `fail` has no edge",
    );
    // An edge to no node.
    has(
        &refused(&DEFAULT.replace("done = \"wait_ci\"", "done = \"wait\"")),
        "leads to wait, which is no node",
    );
    // A node no path reaches.
    let lone = format!("{DEFAULT}\n{FORMAT}");
    has(&refused(&lone), "format: no path from questions reaches it");
    // A limit whose park is not above its alert.
    has(
        &refused(&DEFAULT.replace("alert = 4, park = 6", "alert = 6, park = 6")),
        "park 6 is not above alert 6",
    );
    // `session = "continue"` off a job node.
    has(
        &refused(&DEFAULT.replace(
            "type = \"publish\"\n",
            "type = \"publish\"\nsession = \"continue\"\n",
        )),
        "publish: session = \"continue\" is for a job node only",
    );
    // A command whose run is empty.
    let empty = DEFAULT.replace(
        "done = \"check\"\n\n[pipeline.p.check]",
        "done = \"format\"\n\n[pipeline.p.check]",
    ) + &FORMAT.replace("cargo fmt --check", " ");
    has(&refused(&empty), "format: a command node's run is empty");
    // A type yard does not have, and a key no type takes.
    has(
        &refused(&DEFAULT.replace("type = \"publish\"", "type = \"deploy\"")),
        "type \"deploy\": not a node type",
    );
    has(
        &refused(&DEFAULT.replace("type = \"publish\"\n", "type = \"publish\"\nrun = \"x\"\n")),
        "publish] run: a publish node takes no run",
    );
    // A form neither shipped nor configured.
    has(
        &refused(&DEFAULT.replace(
            "brief = \"build\"\n",
            "brief = \"build\"\nform = \"mine\"\n",
        )),
        "form \"mine\" is neither shipped nor a [forms.mine]",
    );
}

/// A `limit` is taken only on a node whose limit the engine applies.
#[test]
fn a_limit_is_refused_on_a_node_that_does_not_apply_it() {
    let limit = "limit = { alert = 4, park = 6, reason = \"round_limit\" }";
    let faults = refused(&DEFAULT.replace(
        "[pipeline.p.merge]\ntype = \"merge\"",
        &format!("[pipeline.p.merge]\ntype = \"merge\"\n{limit}"),
    ));
    has(&faults, "a merge node's limit is never applied");
    let faults = refused(&DEFAULT.replace(
        "limit = { park = 2, reason = \"job_failed\" }",
        "limit = { park = 3, reason = \"job_failed\" }",
    ));
    has(&faults, "a repair job's limit is one repair per head");
    let faults = refused(&DEFAULT.replace("rounds_node = \"fix\"", "rounds_node = \"repair\""));
    has(&faults, "names no fix job node with a limit");
}

#[test]
fn forms_load_with_their_fields_and_refuse_a_shipped_name_or_an_unknown_reader() {
    let text = format!(
        "{}\n[forms.mine.summary]\nrequired = true\nmax_lines = 3\nreaders = [\"pr\", \"reviewer\"]\n",
        DEFAULT.replace(
            "brief = \"build\"\n",
            "brief = \"build\"\nform = \"mine\"\n"
        )
    );
    let loaded = load(&text).unwrap();
    let field = &loaded.forms["mine"]["summary"];
    assert!(field.required);
    assert_eq!(field.max_lines, Some(3));
    has(
        &refused("[forms.build.summary]\nreaders = [\"pr\"]\n"),
        "[forms.build]: build is a shipped form",
    );
    has(
        &refused("[forms.mine.summary]\nreaders = [\"everyone\"]\n"),
        "reader \"everyone\" is not one of pr, reviewer, author, role",
    );
}

#[test]
fn skills_alone_add_to_a_built_in_node_and_change_nothing_else() {
    let loaded = load(
        "[pipeline.default.build]\nskills = { tdd = \"always\", design = \"useful\" }\n\
         [pipeline.default.code_review]\nskills = { review = \"useful\" }\n",
    )
    .unwrap();
    let pipeline = loaded.get("default").unwrap();
    let mut plain = pipeline.clone();
    let mut named = Vec::new();
    for node in &mut plain.nodes {
        for (skill, how) in node.skills.take().unwrap_or_default() {
            named.push((node.name.clone(), skill, how));
        }
    }
    assert_eq!(&plain, Pipeline::default_pipeline());
    let expected = [
        ("build", "design", SkillUse::Useful),
        ("build", "tdd", SkillUse::Always),
        ("code_review", "review", SkillUse::Useful),
    ]
    .map(|(node, skill, how)| (node.to_string(), skill.to_string(), how));
    named.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    assert_eq!(named, expected);
}

#[test]
fn skills_are_refused_off_a_job_or_review_and_for_another_value() {
    for (text, fault) in [
        (
            "[pipeline.default.publish]\nskills = { tdd = \"always\" }",
            "no job or review node of that name",
        ),
        (
            "[pipeline.default.build]\nskills = { tdd = \"never\" }",
            "skills.tdd: \"always\" or \"useful\"",
        ),
        (
            "[pipeline.default.build]\nskills = \"tdd\"",
            "a table of skill names",
        ),
    ] {
        has(&refused(text), fault);
    }
}
