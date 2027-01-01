//! Yard's shipped reviews-first pipeline and its switch from the built-in graph.

use super::*;
use crate::conductor::{Facts, Shape, Step, event::Event};
use crate::store::testing::FactsFold;
use crate::types::{JobId, ReviewId};
use crate::values::ticket::ReviewKind;

const YARD: &str = include_str!("../../../deploy/pipelines/yard.toml");
const ONE_REVIEW: &str = include_str!("../../../deploy/pipelines/yard-one-review.toml");

#[test]
fn one_review_pipeline_is_the_default_without_behaviour_review() {
    let loaded = load(ONE_REVIEW).unwrap();
    let pipeline = loaded.get("yard").unwrap();
    let default = Pipeline::default_pipeline();
    assert_eq!(pipeline.nodes.len() + 1, default.nodes.len());
    assert_eq!(pipeline.rounds_node, default.rounds_node);
    assert_eq!(pipeline.unreviewed, default.unreviewed);
    for node in &default.nodes {
        if node.name == "behaviour_review" {
            assert!(pipeline.node(&node.name).is_none());
            continue;
        }
        let mut expected = node.clone();
        if node.name == "code_review" {
            expected.edges = vec![
                ("approved".into(), "second_review".into()),
                ("findings".into(), "fix".into()),
            ];
        }
        assert_eq!(pipeline.node(&node.name), Some(&expected), "{}", node.name);
    }
}

fn yard() -> &'static Pipeline {
    load(YARD).unwrap().get("yard").unwrap()
}

#[test]
fn yard_pipeline_preserves_the_builtin_except_for_the_trial_edges() {
    let pipeline = yard();
    let default = Pipeline::default_pipeline();
    assert_eq!(pipeline.nodes.len(), default.nodes.len());
    assert_eq!(pipeline.rounds_node, default.rounds_node);
    assert_eq!(pipeline.unreviewed, default.unreviewed);
    for original in &default.nodes {
        let mut expected = original.clone();
        for (outcome, to) in &mut expected.edges {
            match (original.name.as_str(), outcome.as_str()) {
                ("build" | "fix" | "fix_ci" | "repair", "done") => *to = "code_review".into(),
                ("second_review", "approved") => *to = "check".into(),
                ("check", "pass") => *to = "publish".into(),
                _ => {}
            }
        }
        assert_eq!(
            pipeline.node(&expected.name),
            Some(&expected),
            "{}",
            expected.name
        );
    }
}

#[test]
fn second_review_condition_is_only_for_the_named_code_review() {
    for changed in [
        YARD.replace(
            "[pipeline.yard.second_review]",
            "[pipeline.yard.other_review]",
        ),
        YARD.replace(
            "kind = \"code\"\nwhen = \"second_review\"",
            "kind = \"behaviour\"\nwhen = \"second_review\"",
        ),
        YARD.replace("when = \"diagnose_first\"", "when = \"second_review\""),
    ] {
        let faults = load(&changed).unwrap_err();
        assert!(
            faults
                .iter()
                .any(|s| s.contains("only a code review named second_review")),
            "{faults:?}"
        );
    }
}

#[test]
fn other_conditions_are_refused_on_reviews() {
    for condition in [
        "\"bug\"",
        "\"diagnose_first\"",
        "{ label = \"needs-review\" }",
    ] {
        let text = YARD.replace(
            "kind = \"code\"\napproved = \"behaviour_review\"",
            &format!("kind = \"code\"\nwhen = {condition}\napproved = \"behaviour_review\""),
        );
        let faults = load(&text).unwrap_err();
        assert!(
            faults
                .iter()
                .any(|s| s.contains("when: a review only takes second_review")),
            "{faults:?}"
        );
    }
}

#[test]
fn path_gated_review_alone_cannot_satisfy_the_required_review() {
    let text = super::tests::DEFAULT
        .replace("pass = \"code_review\"", "pass = \"second_review\"")
        .replace("[pipeline.p.code_review]\ntype = \"review\"\nkind = \"code\"\napproved = \"behaviour_review\"\nfindings = \"behaviour_review\"\n\n", "")
        .replace("[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\napproved = \"publish\"\nfindings = \"fix\"\n\n", "")
        .replace("[pipeline.p.fix]", "[pipeline.p.second_review]\ntype = \"review\"\nkind = \"code\"\nwhen = \"second_review\"\napproved = \"publish\"\nfindings = \"fix\"\n\n[pipeline.p.fix]");
    let faults = load(&text).unwrap_err();
    assert!(
        faults
            .iter()
            .any(|s| s.contains("no review node that always runs")),
        "{faults:?}"
    );
    assert!(load(&text.replace("[pipeline.p]\n", "[pipeline.p]\nunreviewed = true\n")).is_ok());
}

#[test]
fn path_gated_review_cannot_join_a_group() {
    let text = YARD
        .replace("done = \"code_review\"", "done = \"verdicts\"")
        .replace("pass = \"publish\"\nfail = \"repair\"", "")
        .replace(
            "approved = \"behaviour_review\"\nfindings = \"behaviour_review\"",
            "",
        )
        .replace("approved = \"second_review\"\nfindings = \"fix\"", "")
        .replace(
            "when = \"second_review\"\napproved = \"check\"\nfindings = \"fix\"",
            "when = \"second_review\"",
        )
        + "\n[pipeline.yard.verdicts]\ntype = \"group\"\nmembers = [\"check\", \"code_review\", \"behaviour_review\", \"second_review\"]\npass = \"publish\"\nfail = \"fix\"\n";
    let faults = load(&text).unwrap_err();
    assert!(
        faults
            .iter()
            .any(|s| s.contains("path-gated second_review cannot be a group member")),
        "{faults:?}"
    );
}

#[test]
fn repair_from_the_builtin_keeps_its_node_at_the_switch() {
    let events = vec![
        Event::Claimed {
            holder: "lane".into(),
            worktree: crate::ports::git::Worktree {
                path: "worktrees/t-1".into(),
                branch: "yard/t-1".into(),
            },
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: vec![],
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: crate::types::CommitSha("before".into()),
            node: None,
        },
        Event::CheckRepaired {
            job: JobId(3),
            commit: crate::types::CommitSha("after".into()),
            node: None,
        },
    ];
    let facts = Facts::fold(&events);
    assert_eq!(yard().gone(&facts), None);
    assert_eq!(
        yard().walk(Shape::from(TicketKind::Task).on(yard()), &facts),
        Step::Review
    );
    let named = Facts::fold(&[Event::CheckRepaired {
        job: JobId(3),
        commit: crate::types::CommitSha("after".into()),
        node: Some("repair".into()),
    }]);
    assert_eq!(yard().gone(&named), None);
}

#[test]
fn path_gated_second_review_runs_before_the_check() {
    let head = crate::types::CommitSha("abc".into());
    let mut events = vec![
        Event::Claimed {
            holder: "lane".into(),
            worktree: crate::ports::git::Worktree {
                path: "worktrees/t-1".into(),
                branch: "yard/t-1".into(),
            },
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: vec![],
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: head.clone(),
            node: None,
        },
        Event::Checked {
            job: JobId(3),
            commit: head.clone(),
            receipt: None,
        },
    ];
    for (id, kind, node) in [
        (4, ReviewKind::Code, "code_review"),
        (5, ReviewKind::Behaviour, "behaviour_review"),
    ] {
        events.push(Event::Reviewed {
            job: JobId(id),
            review: ReviewId(id),
            commit: head.clone(),
            findings: vec![],
            kind,
            causes: vec![],
            node: Some(node.into()),
        });
    }
    let shape = Shape::from(TicketKind::Task).on(yard());
    assert_eq!(yard().walk(shape, &Facts::fold(&events)), Step::Push);
    events.push(Event::SecondReviewDue {
        head,
        paths: vec!["sensitive/file".into()],
        check: vec![],
        role: "reviewer".into(),
    });
    assert_eq!(yard().walk(shape, &Facts::fold(&events)), Step::Review);
}
