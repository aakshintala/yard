//! `yard unpark <ticket> --model <model>[:<effort>]` (models.md, section 3).

use super::*;
use crate::ports::job_runner::live;
use crate::store::{ModelPin, QuotaReading};

/// One step's lists: `entries` at every tier.
fn step(entries: &[crate::config::Model]) -> crate::config::Step {
    crate::config::Step(crate::config::Tiers {
        small: entries.to_vec(),
        normal: entries.to_vec(),
        deep: entries.to_vec(),
    })
}

/// A config entry like `like`, of model `model` and family `family`.
fn entry(like: &crate::config::Model, model: &str, family: &str) -> crate::config::Model {
    let mut entry = like.clone();
    entry.model = model.to_string();
    entry.family = family.to_string();
    entry.provider = None;
    entry.effort = None;
    entry
}

/// A ticket parked `job_failed` on its first fix, with fix lists
/// `model-a` then `model-c`, configured and on the runner alike.
fn parked_on_fix(name: &str) -> World {
    let mut world = World::new(name);
    let like = world.config.models.fix.get(Tier::Normal)[0].clone();
    let list = [
        entry(&like, "model-a", "family-a"),
        entry(&like, "model-c", "family-c"),
    ];
    world.config.models.fix = step(&list);
    let runner: Vec<live::Model> = list
        .iter()
        .map(|entry| live::Model {
            harness: None,
            model: entry.model.clone(),
            effort: None,
            family: entry.family.clone(),
            provider: entry.provider(),
        })
        .collect();
    for tier in Tier::ALL {
        world.jobs.use_list(JobKind::Fix, tier, runner.clone());
    }
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        findings: vec![(
            "src/a.rs:3: a wrong name".to_string(),
            Cause::Implementation,
        )],
        blocks_main: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    world
}

/// Every `job.model_picked` on t-1: its model and `chosen_by`.
fn picks(world: &World) -> Vec<(String, Option<String>)> {
    world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .filter(|e| e.name == "job.model_picked")
        .map(|e| {
            let by = e.payload["chosen_by"].as_str().map(str::to_string);
            (e.payload["model"].as_str().unwrap().to_string(), by)
        })
        .collect()
}

fn move_to(world: &World, model: &str) -> Result<Output, String> {
    let args = ["unpark", "t-1", "--model", model, "--by", "surveyor"];
    world.yard(&args).map_err(|error| error.to_string())
}

/// A refused move names its rule and writes nothing.
fn refused(world: &World, model: &str, rule: &str) {
    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = move_to(world, model).unwrap_err();
    assert!(error.contains(rule), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
}

#[test]
fn a_model_on_no_list_of_the_parked_step_is_refused() {
    let world = parked_on_failed("model-off-list", JobKind::Build);
    refused(
        &world,
        "model-z",
        "the list rule: model-z is on no tier's build list",
    );
    // An entry of another step's list is off this one's too.
    refused(&world, "model-b", "the list rule");
}

#[test]
fn a_model_at_two_efforts_takes_the_effort_and_a_bare_name_is_ambiguous() {
    // The example config's review lists hold model-b bare and at `high`.
    let world = parked_on_failed("model-two-efforts", JobKind::Review);
    refused(&world, "model-b", "model-b is ambiguous");
    move_to(&world, "model-b:high").unwrap();
    let pin = world.store.model_pin(TicketId(1), JobKind::Review).unwrap();
    let expected = ModelPin {
        model: "model-b:high".to_string(),
        by: "surveyor".to_string(),
    };
    assert_eq!(pin, Some(expected));
}

#[test]
fn a_review_is_refused_an_entry_of_the_builds_family() {
    let world = World::new("model-family");
    world.jobs.use_model(JobKind::Build, "model-a", "family-a");
    world.new_ticket("Work", &[]);
    world
        .jobs
        .script(JobKind::Review, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    let mut world = world;
    let like = world.config.models.review.get(Tier::Normal)[0].clone();
    world.config.models.review = step(&[like.clone(), entry(&like, "model-a", "family-a")]);
    refused(
        &world,
        "model-a",
        "the family rule: model-a is of family family-a",
    );
}

#[test]
fn after_a_move_the_next_two_fix_jobs_run_on_the_chosen_entry() {
    let world = parked_on_fix("model-pin-fix");
    assert_eq!(picks(&world), [("model-a".to_string(), None)]);
    move_to(&world, "model-c").unwrap();
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(
        park.value["report"]["reason"], "job_failed",
        "{}",
        park.text
    );
    world.yard(&["unpark", "t-1", "--by", "surveyor"]).unwrap();
    drive(&world);
    let fixes = world
        .jobs
        .started()
        .iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .count();
    assert_eq!(fixes, 3);
    let pinned = ("model-c".to_string(), Some("surveyor".to_string()));
    assert_eq!(picks(&world)[1..], [pinned.clone(), pinned]);
}

/// D-185-1: a pin whose provider is depleted waits on quota, naming the
/// pin, and never runs on another entry of the list.
#[test]
fn a_pinned_step_whose_provider_is_out_waits_and_runs_on_no_other_entry() {
    let world = parked_on_fix("model-pin-quota");
    move_to(&world, "model-c").unwrap();
    let reading = QuotaReading {
        provider: "model:model-c".to_string(),
        status: "depleted".to_string(),
        left: Some(0),
        resets_at: None,
        at: world.store.now(),
        source: "feed".to_string(),
    };
    world.store.set_quota_reading(&reading).unwrap();
    let started = world.jobs.started().len();
    let wait = drive(&world);
    assert_eq!(wait.code, EXIT_WAIT, "{}", wait.text);
    assert!(
        wait.text.contains("surveyor pinned the step to model-c"),
        "{}",
        wait.text
    );
    assert_eq!(world.jobs.started().len(), started);
    assert_eq!(picks(&world).len(), 1);
}
