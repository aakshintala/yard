//! A `group` node: what config load refuses in one, and what its `pass`
//! counts for on a path to a merge (pipeline.md section 1, "Groups").

use super::tests::DEFAULT;
use super::*;

/// Its check and reviews as one group: the edges into the check lead to the
/// group, and no node is a repair of the check.
fn grouped() -> String {
    let start = DEFAULT.find("[pipeline.p.repair]").unwrap();
    let end = DEFAULT.find("[pipeline.p.code_review]").unwrap();
    let text = format!("{}{}", &DEFAULT[..start], &DEFAULT[end..]);
    let mut out = String::new();
    let mut section = "";
    for line in text.lines() {
        if line.starts_with('[') {
            section = line;
        }
        let member = ["check]", "code_review]", "behaviour_review]"]
            .iter()
            .any(|name| section == format!("[pipeline.p.{name}"));
        let edge = ["pass =", "fail =", "approved =", "findings ="]
            .iter()
            .any(|key| line.starts_with(key));
        if !(member && edge) {
            out += &line.replace("done = \"check\"", "done = \"verdicts\"");
            out.push('\n');
        }
    }
    out + r#"
[pipeline.p.verdicts]
type = "group"
members = ["check", "code_review", "behaviour_review"]
pass = "publish"
fail = "fix"
"#
}

/// [`grouped`] with `from` replaced, which it must hold.
fn changed(from: &str, to: &str) -> String {
    let text = grouped();
    assert!(text.contains(from), "no {from:?} in {text}");
    text.replace(from, to)
}

/// The one refusal of `text` that holds `part`.
#[track_caller]
fn refused(text: &str, part: &str) {
    match load(text) {
        Ok(_) => panic!("loaded, not refused with {part:?}"),
        Err(faults) => assert!(
            faults.iter().any(|fault| fault.contains(part)),
            "no {part:?} in {faults:#?}"
        ),
    }
}

const MEMBERS: &str = r#"members = ["check", "code_review", "behaviour_review"]"#;

#[test]
fn a_group_of_the_check_and_both_reviews_loads_without_a_repair_node() {
    let loaded = load(&grouped()).unwrap();
    let pipeline = loaded.get("p").unwrap();
    let group = pipeline.node("verdicts").unwrap();
    assert_eq!(group.kind, NodeType::Group);
    assert_eq!(group.members, ["check", "code_review", "behaviour_review"]);
    assert_eq!(pipeline.group_of("check").unwrap().name, "verdicts");
    assert!(pipeline.group_of("fix").is_none());
}

#[test]
fn a_member_that_is_not_a_check_or_review_is_refused() {
    refused(
        &changed(
            MEMBERS,
            r#"members = ["check", "code_review", "behaviour_review", "publish"]"#,
        ),
        "verdicts: member publish is a publish node; a group's members are check and review nodes",
    );
    refused(
        &changed(
            MEMBERS,
            r#"members = ["check", "code_review", "behaviour_review", "nowhere"]"#,
        ),
        "verdicts: member nowhere is no node",
    );
}

#[test]
fn a_member_with_an_edge_is_refused() {
    refused(
        &changed(
            "[pipeline.p.check]\ntype = \"check\"\n",
            "[pipeline.p.check]\ntype = \"check\"\npass = \"publish\"\n",
        ),
        "check: `pass` → publish: a member of group verdicts has no edge of its own",
    );
}

#[test]
fn a_node_in_two_groups_is_refused() {
    let second = "\n[pipeline.p.again]\ntype = \"group\"\n\
                  members = [\"check\", \"code_review\"]\npass = \"publish\"\nfail = \"fix\"\n";
    refused(
        &(grouped() + second),
        "code_review: in two groups, verdicts and again",
    );
    refused(
        &changed(
            MEMBERS,
            r#"members = ["check", "code_review", "behaviour_review", "check"]"#,
        ),
        "verdicts: lists check twice",
    );
}

#[test]
fn an_edge_into_a_member_is_refused() {
    refused(
        &changed("done = \"verdicts\"", "done = \"check\""),
        "build `done` → check: check is a member of group verdicts; an edge leads to the group",
    );
}

#[test]
fn a_pipeline_that_starts_at_a_member_is_refused() {
    let text = grouped();
    let check = "[pipeline.p.check]\ntype = \"check\"\n";
    let text = text.replace(check, "").replace(
        "[pipeline.p.questions]",
        &format!("{check}\n[pipeline.p.questions]"),
    );
    refused(&text, "starts at check, a member of group verdicts");
}

#[test]
fn a_group_of_fewer_than_two_is_refused() {
    refused(
        &changed(MEMBERS, r#"members = ["check"]"#),
        "verdicts: a group has two members or more, not 1",
    );
    refused(
        &changed(MEMBERS, ""),
        "verdicts: a group has two members or more, not 0",
    );
}

#[test]
fn a_group_without_a_pass_or_a_fail_edge_is_refused() {
    let edges = "pass = \"publish\"\nfail = \"fix\"\n";
    refused(
        &changed(edges, "fail = \"fix\"\n"),
        "verdicts: outcome `pass` has no edge",
    );
    refused(
        &changed(edges, "pass = \"publish\"\n"),
        "verdicts: outcome `fail` has no edge",
    );
}

#[test]
fn members_is_a_groups_own_setting() {
    refused(
        &changed(
            "[pipeline.p.publish]\n",
            "[pipeline.p.publish]\nmembers = [\"check\"]\n",
        ),
        "members: a publish node takes no members",
    );
    refused(
        &changed(MEMBERS, "members = \"check\""),
        "members: a list of nodes' names",
    );
}

/// A group's `pass` is the approval of the reviews it lists, and of no
/// other.
#[test]
fn a_groups_pass_counts_as_the_approval_of_its_own_reviews_only() {
    // `grouped` loads: both reviews are approved by the group's `pass` alone.
    // With one beside the group, on no path to the merge, it is refused.
    let outside = changed(MEMBERS, r#"members = ["check", "code_review"]"#).replace(
        "[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\n",
        "[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\n\
         approved = \"publish\"\nfindings = \"fix\"\n",
    );
    refused(&outside, "behaviour_review");
    // On the path after the group's `pass`, it is approved there.
    let after = outside.replace(
        "members = [\"check\", \"code_review\"]\npass = \"publish\"",
        "members = [\"check\", \"code_review\"]\npass = \"behaviour_review\"",
    );
    load(&after).unwrap();
    // A group that merges on its `fail` passes no review.
    refused(
        &changed("fail = \"fix\"\n", "fail = \"publish\"\n"),
        "code_review",
    );
}

/// A pipeline that publishes first merges on the group's `pass`.
#[test]
fn a_merge_edge_may_come_from_a_groups_pass() {
    let text = changed("done = \"verdicts\"", "done = \"publish\"")
        .replace("pass = \"publish\"", "pass = \"merge\"");
    let text = text.replace(
        "type = \"wait_ci\"\npass = \"merge\"",
        "type = \"wait_ci\"\npass = \"verdicts\"",
    );
    load(&text).unwrap();
    // Its `fail` may not.
    let failed = text.replace("fail = \"fix\"\n", "fail = \"merge\"\n");
    refused(&failed, "verdicts `fail` → merge");
}
