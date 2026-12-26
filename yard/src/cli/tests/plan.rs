//! A ticket through `plan`, `plan_verify` and `build` on the fakes
//! (pipeline.md section 1, models.md section 3, t-1198).

use super::*;
use crate::ports::job_runner::live;

/// A runner entry of `model` and `family`.
fn entry(model: &str, family: &str) -> live::Model {
    live::Model {
        harness: None,
        model: model.to_string(),
        effort: None,
        family: family.to_string(),
        provider: format!("model:{model}"),
        quota_key: None,
        equal: false,
    }
}

/// A world on the planned pipeline, planning on family `a` and verifying
/// from `verify`.
fn planned(name: &str, verify: Vec<live::Model>) -> World {
    let mut world = World::new(name);
    let text =
        crate::conductor::pipeline_load::plan::PLANNED.replace("pipeline.p", "pipeline.default");
    world.config.pipelines = crate::conductor::pipeline_load::load(&text).unwrap();
    for tier in Tier::ALL {
        world
            .jobs
            .use_list(JobKind::Plan, tier, vec![entry("model-plan", "family-a")]);
        world
            .jobs
            .use_list(JobKind::PlanVerify, tier, verify.clone());
    }
    world.new_ticket("Work", &[]);
    world
}

/// Each `job.model_picked` on t-1: the job's kind, by its job row, and the
/// model.
fn picked(world: &World) -> Vec<(JobKind, String)> {
    let jobs = world.store.jobs(TicketId(1)).unwrap();
    world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .filter(|e| e.name == "job.model_picked")
        .map(|e| {
            let id = e.payload["job"].as_i64().unwrap();
            let job = jobs.iter().find(|job| job.id.0 == id).unwrap();
            (job.kind, e.payload["model"].as_str().unwrap().to_string())
        })
        .collect()
}

/// The plan verify sends the plan back once; the planner revises it with
/// the findings, verify passes it, and the build reads the plan.
#[test]
fn a_ticket_runs_plan_then_plan_verify_then_build() {
    let world = planned("plan-runs", vec![entry("model-verify", "family-b")]);
    let back = JobOutput::PlanVerify {
        findings: vec!["the plan names no test".to_string()],
    };
    world
        .jobs
        .script(JobKind::PlanVerify, JobState::Succeeded, back);
    for plan in ["PLAN-ORIGINAL", "PLAN-REVISED"] {
        let output = JobOutput::Plan {
            plan: plan.to_string(),
        };
        world
            .jobs
            .script(JobKind::Plan, JobState::Succeeded, output);
    }
    drive(&world);
    let kinds: Vec<JobKind> = world.jobs.started().iter().map(|spec| spec.kind).collect();
    assert_eq!(
        kinds[..5],
        [
            JobKind::Plan,
            JobKind::PlanVerify,
            JobKind::Plan,
            JobKind::PlanVerify,
            JobKind::Build
        ],
        "{kinds:?}"
    );
    let specs = world.jobs.started();
    assert!(
        specs[2].brief.contains("the plan names no test"),
        "{}",
        specs[2].brief
    );
    // The first verify reads the original plan; the second and the build the
    // revision, never the original.
    for (at, plan, other) in [
        (1, "PLAN-ORIGINAL", "PLAN-REVISED"),
        (3, "PLAN-REVISED", "PLAN-ORIGINAL"),
        (4, "PLAN-REVISED", "PLAN-ORIGINAL"),
    ] {
        let brief = &specs[at].brief;
        assert!(
            brief.contains(&format!("## Plan\n\n{plan}")),
            "{at}: {brief}"
        );
        assert!(!brief.contains(other), "{at}: {brief}");
    }
    // Each plan is posted on the ticket.
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    for plan in ["PLAN-ORIGINAL", "PLAN-REVISED"] {
        assert_eq!(
            posts
                .iter()
                .filter(|post| post.ticket == Some(TicketId(1)) && post.body.contains(plan))
                .count(),
            1,
            "{plan}: {posts:?}"
        );
    }
    let names: Vec<String> = world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .filter(|name| name.starts_with("plan"))
        .collect();
    assert_eq!(
        names,
        [
            "plan.done",
            "plan_verify.done",
            "plan.done",
            "plan_verify.done"
        ]
    );
}

/// The verify list's first entry is the planner's family: the plan verify
/// passes it over for another family's, and takes the planner's family
/// only at the list's last entry, its fallback.
#[test]
fn plan_verify_runs_on_another_family_than_the_plan() {
    let world = planned(
        "plan-family",
        vec![
            entry("model-verify-a", "family-a"),
            entry("model-verify-b", "family-b"),
        ],
    );
    drive(&world);
    let picks = picked(&world);
    assert_eq!(picks[0], (JobKind::Plan, "model-plan".to_string()));
    assert_eq!(
        picks[1],
        (JobKind::PlanVerify, "model-verify-b".to_string()),
        "{picks:?}"
    );
    assert_eq!(
        world.store.planner_families(TicketId(1)).unwrap(),
        ["family-a"]
    );
    // With only the planner's family on the list, its last entry is the
    // fallback, and the plan verify runs there.
    let world = planned("plan-fallback", vec![entry("model-verify-a", "family-a")]);
    drive(&world);
    let picks = picked(&world);
    assert_eq!(
        picks[1],
        (JobKind::PlanVerify, "model-verify-a".to_string()),
        "{picks:?}"
    );
}

/// The planner's own model is on the verify list, the lane's session is the
/// planner's, and the plan verify node leaves `session` at its default: the
/// plan is still checked on the other family, in a session of its own,
/// wherever the planner's model sits.
#[test]
fn plan_verify_does_not_run_in_the_planner_s_session() {
    let planner = entry("model-plan", "family-a");
    let other = entry("model-verify-b", "family-b");
    for (name, list) in [
        ("plan-session-first", vec![planner.clone(), other.clone()]),
        ("plan-session-last", vec![other, planner]),
    ] {
        let world = planned(name, list);
        drive(&world);
        let picks = picked(&world);
        assert_eq!(
            picks[..2],
            [
                (JobKind::Plan, "model-plan".to_string()),
                (JobKind::PlanVerify, "model-verify-b".to_string())
            ],
            "{name}: {picks:?}"
        );
        // The lane did hold the planner's session; the check was not in it.
        assert!(world.store.lane_session(TicketId(1)).unwrap().is_some());
        let specs = world.jobs.started();
        assert_eq!(specs[1].kind, JobKind::PlanVerify);
        assert_eq!(specs[1].lane.session_model, None, "{name}");
        assert_eq!(specs[1].lane.resume, None, "{name}");
    }
}

/// A plan verify that leaves a file in the worktree has it discarded, not
/// saved as WIP for the build to carry (t-1198).
#[test]
fn a_plan_verify_s_stray_files_are_discarded() {
    let world = planned("plan-strays", vec![entry("model-verify", "family-b")]);
    // The plan verify runs before any build: give the branch a head.
    world
        .git
        .set_head(crate::types::CommitSha("c0".to_string()));
    world.git.set_strays(&["stray.txt"]);
    drive(&world);
    let jobs = world.store.jobs(TicketId(1)).unwrap();
    let verify = jobs
        .iter()
        .find(|job| job.kind == JobKind::PlanVerify)
        .unwrap();
    let resets: Vec<i64> = world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .filter(|e| e.name == "worktree.reset")
        .filter_map(|e| e.payload["job"].as_i64())
        .collect();
    let names: Vec<_> = world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(resets.first(), Some(&verify.id.0), "{resets:?} {names:?}");
}

/// Under `prefer_different` a plan verify list of the planner's family alone
/// runs there, and `ticket show` names that job; a plan verify on another
/// family adds no line.
#[test]
fn ticket_show_names_a_job_that_ran_on_an_author_s_family() {
    for (name, verify, on_author) in [
        ("show-one-family", "family-a", true),
        ("show-two-families", "family-b", false),
    ] {
        let mut world = planned(name, vec![entry("model-verify", verify)]);
        world.config.models.review_family = crate::config::ReviewFamily::PreferDifferent;
        drive(&world);
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
        let line = "ran on model-verify, a family that wrote the plan";
        assert_eq!(shown.contains(line), on_author, "{shown}");
        let value = world.value(&["ticket", "show", "t-1", "--json"]);
        let listed = value["author_family_jobs"].as_array();
        assert_eq!(listed.is_some(), on_author, "{value}");
        if let Some(listed) = listed {
            assert_eq!(listed[0]["kind"], "plan-verify", "{listed:?}");
            assert_eq!(listed[0]["model"], "model-verify");
            assert_eq!(listed[0]["wrote"], "plan");
        }
    }
}
