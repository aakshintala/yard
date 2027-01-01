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
    parked_on_fix_of(name, None)
}

/// [`parked_on_fix`] after a build of family `built`, when it is given.
fn parked_on_fix_of(name: &str, built: Option<&str>) -> World {
    let mut world = World::new(name);
    if let Some(family) = built {
        world.jobs.use_model(JobKind::Build, "model-build", family);
    }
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
            quota_key: entry.quota_key.clone(),
            equal: false,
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
        notes: Vec::new(),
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
    let args = [
        "unpark", "t-1", "--model", model, "--by", "surveyor", "--why", "go on",
    ];
    world.yard(&args).map_err(|error| error.to_string())
}

/// The same move, with a ruling given instead of a reason.
fn move_ruled(world: &World, model: &str) -> Result<Output, String> {
    let args = [
        "unpark", "t-1", "--model", model, "--by", "surveyor", "--ruling", "go on",
    ];
    world.yard(&args).map_err(|error| error.to_string())
}

/// A refused move names its rule and writes nothing.
fn refused(world: &World, model: &str, rule: &str) {
    refused_by(world, move_to, model, rule);
}

/// [`refused`] for the move `mover` makes.
fn refused_by(
    world: &World,
    mover: fn(&World, &str) -> Result<Output, String>,
    model: &str,
    rule: &str,
) {
    let before = world.store.events(TicketId(1)).unwrap().len();
    let decisions = world.store.decisions(TicketId(1)).unwrap().len();
    let error = mover(world, model).unwrap_err();
    assert!(error.contains(rule), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert_eq!(world.store.decisions(TicketId(1)).unwrap().len(), decisions);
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
    // The refusal names the entries of the list that would run.
    let works = format!("the entries that would work: {}", like.recorded());
    refused(
        &world,
        "model-a",
        "the family rule: model-a is of family family-a",
    );
    refused(&world, "model-a", &works);
    // With a ruling the same refusal holds, and nothing is written.
    refused_by(&world, move_ruled, "model-a", &works);
}

/// Under `prefer_different` a role may pin a review to an entry of the
/// build's family, though another family's is usable, and it runs there.
#[test]
fn under_prefer_different_a_review_may_be_pinned_to_the_builds_family() {
    let mut world = World::new("model-family-preferred");
    world.config.models.review_family = crate::config::ReviewFamily::PreferDifferent;
    world.jobs.use_model(JobKind::Build, "model-a", "family-a");
    let like = world.config.models.review.get(Tier::Normal)[0].clone();
    world.config.models.review = step(&[like.clone(), entry(&like, "model-a", "family-a")]);
    let runner = |entry: &crate::config::Model| live::Model {
        harness: None,
        model: entry.model.clone(),
        effort: None,
        family: entry.family.clone(),
        provider: entry.provider(),
        quota_key: entry.quota_key.clone(),
        equal: false,
    };
    let list: Vec<live::Model> = world
        .config
        .models
        .review
        .get(Tier::Normal)
        .iter()
        .map(runner)
        .collect();
    for tier in Tier::ALL {
        world.jobs.use_list(JobKind::Review, tier, list.clone());
    }
    world.new_ticket("Work", &[]);
    world
        .jobs
        .script(JobKind::Review, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    move_to(&world, "model-a").unwrap();
    drive(&world);
    let pinned = ("model-a".to_string(), Some("surveyor".to_string()));
    assert!(picks(&world).contains(&pinned), "{:?}", picks(&world));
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
    world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--why", "go on"])
        .unwrap();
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
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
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

/// A ruled move pins the model and records the ruling as a role decision in
/// the same `unparked` event, which the next job's brief carries.
#[test]
fn a_ruled_move_pins_the_model_and_records_the_ruling_in_one_event() {
    let world = parked_on_fix("model-ruled-pin");
    let before = world.store.decisions(TicketId(1)).unwrap().len();
    move_ruled(&world, "model-a").unwrap();
    let decisions = world.store.decisions(TicketId(1)).unwrap();
    assert_eq!(decisions.len(), before + 1);
    let decision = decisions.last().unwrap();
    assert_eq!(decision.kind, crate::store::DecisionKind::Role);
    assert_eq!(decision.text, "go on");
    let row = world.store.events(TicketId(1)).unwrap().pop().unwrap();
    assert_eq!(row.name, "unparked");
    assert_eq!(row.payload["ruling"], decision.name());
    assert_eq!(row.payload["by"], "surveyor");
    assert_eq!(
        row.payload["step"],
        serde_json::to_value(JobKind::Fix).unwrap()
    );
    assert_eq!(row.payload["model"], "model-a");
    let pin = world.store.model_pin(TicketId(1), JobKind::Fix).unwrap();
    assert_eq!(
        pin,
        Some(ModelPin {
            model: "model-a".to_string(),
            by: "surveyor".to_string(),
        })
    );
}

/// A ruled move to an entry off the parked step's list is refused with the
/// entries allowed, and writes no event and no decision.
#[test]
fn a_ruled_move_off_the_parked_list_is_refused() {
    let world = parked_on_fix("model-ruled-list");
    refused_by(
        &world,
        move_ruled,
        "model-z",
        "the list rule: model-z is on no tier's fix list, which holds model-a, model-c",
    );
    refused_by(
        &world,
        move_ruled,
        "model-b",
        "the list rule: model-b is on no tier's fix list, which holds model-a, model-c",
    );
}

/// `--ruling-file` gives the same move as `--ruling`: the file's text, trimmed,
/// is the decision, and the model is pinned in the same event.
#[test]
fn a_ruled_move_takes_its_ruling_from_a_file() {
    let world = parked_on_fix("model-ruled-file");
    let path = crate::testing::temp_path("model-ruled-file-ruling.txt");
    std::fs::write(&path, "  use the stronger model\n").unwrap();
    let path_text = path.to_str().unwrap().to_string();
    let args = [
        "unpark",
        "t-1",
        "--model",
        "model-a",
        "--by",
        "surveyor",
        "--ruling-file",
        path_text.as_str(),
    ];
    let before = world.store.decisions(TicketId(1)).unwrap().len();
    world.yard(&args).unwrap();
    let _ = std::fs::remove_file(&path);
    let decisions = world.store.decisions(TicketId(1)).unwrap();
    assert_eq!(decisions.len(), before + 1);
    assert_eq!(decisions.last().unwrap().text, "use the stronger model");
    let row = world.store.events(TicketId(1)).unwrap().pop().unwrap();
    assert_eq!(row.payload["model"], "model-a");
    assert_eq!(row.payload["ruling"], decisions.last().unwrap().name());
}

/// A ruled move to a fix entry of the build's family is refused while
/// another family's entry is usable, and writes nothing.
#[test]
fn a_ruled_fix_move_across_the_build_family_is_refused() {
    let world = parked_on_fix_of("model-ruled-fix-family", Some("family-a"));
    refused_by(
        &world,
        move_ruled,
        "model-c",
        "the family rule: model-c is of family family-c, but the build is of family family-a",
    );
    move_ruled(&world, "model-a").unwrap();
}

/// A runner list for `list`, by the live runner's own entry type.
fn live_list(list: &[crate::config::Model]) -> Vec<live::Model> {
    list.iter()
        .map(|entry| live::Model {
            harness: None,
            model: entry.model.clone(),
            effort: None,
            family: entry.family.clone(),
            provider: entry.provider(),
            quota_key: entry.quota_key.clone(),
            equal: false,
        })
        .collect()
}

/// A ticket parked `job_failed` on its behaviour review, whose list holds
/// `model-bh` and no entry of the review list.
fn parked_on_behaviour(name: &str) -> World {
    let mut world = World::new(name);
    let like = world.config.models.behaviour.get(Tier::Normal)[0].clone();
    let list = [entry(&like, "model-bh", "family-bh")];
    world.config.models.behaviour = step(&list);
    for tier in Tier::ALL {
        world
            .jobs
            .use_list(JobKind::Behaviour, tier, live_list(&list));
    }
    world.new_ticket("Work", &[]);
    let approved = JobOutput::Review {
        findings: Vec::new(),
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, approved);
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    assert_eq!(park.value["report"]["step"], "review");
    world
}

/// F-3235, F-3239: a behaviour review parks at the review step, and the
/// move takes its list and the pin its job, not the code review's.
#[test]
fn a_failed_behaviour_review_moves_on_the_behaviour_list() {
    let world = parked_on_behaviour("model-behaviour");
    refused(&world, "model-b", "the list rule");
    move_to(&world, "model-bh").unwrap();
    let pin = |kind| world.store.model_pin(TicketId(1), kind).unwrap();
    assert_eq!(pin(JobKind::Review), None);
    let expected = ModelPin {
        model: "model-bh".to_string(),
        by: "surveyor".to_string(),
    };
    assert_eq!(pin(JobKind::Behaviour), Some(expected));
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Failed, JobOutput::None);
    drive(&world);
    let last = picks(&world).pop().unwrap();
    assert_eq!(last, ("model-bh".to_string(), Some("surveyor".to_string())));
}

/// F-3235: a check repair that fails parks at the check step, `job_failed`:
/// the repair runs a model, so the ticket moves on that step's list.
#[test]
fn a_failed_check_repair_moves_on_the_builds_list() {
    let mut world = World::new("model-check-repair");
    let like = world.config.models.build.get(Tier::Normal)[0].clone();
    let list = [
        entry(&like, "model-a", "family-a"),
        entry(&like, "model-c", "family-c"),
    ];
    world.config.models.build = step(&list);
    for tier in Tier::ALL {
        world.jobs.use_list(JobKind::Build, tier, live_list(&list));
    }
    world.new_ticket("Work", &[]);
    let red = JobOutput::Check {
        failed: vec!["a_test".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 1".to_string(),
        flaky: Vec::new(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, red);
    world
        .jobs
        .script(JobKind::Build, JobState::Succeeded, JobOutput::None);
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    assert_eq!(park.value["report"]["step"], "check");
    move_to(&world, "model-c").unwrap();
    let pin = world.store.model_pin(TicketId(1), JobKind::Build).unwrap();
    assert_eq!(pin.map(|pin| pin.model), Some("model-c".to_string()));
}

/// A pipeline whose build node takes its models from the fix list
/// (`models = "fix"`), a code review and a merge.
const BUILD_ON_FIX_LIST: &str = r#"
[pipeline.default.build]
type = "job"
brief = "build"
models = "fix"
done = "check"

[pipeline.default.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.default.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.default.publish]
type = "publish"
done = "wait_ci"

[pipeline.default.wait_ci]
type = "wait_ci"
pass = "review"

[pipeline.default.review]
type = "review"
kind = "code"
approved = "merge"
findings = "fix"

[pipeline.default.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.default.merge]
type = "merge"
"#;

/// F-3240: a node's `models` setting names the list its job picks from,
/// so the move takes that list and the pin is the one the job reads.
#[test]
fn a_node_that_takes_another_steps_models_moves_on_that_steps_list() {
    let mut world = World::new("model-node-models");
    world.config.pipelines = crate::conductor::pipeline_load::load(BUILD_ON_FIX_LIST).unwrap();
    let like = world.config.models.fix.get(Tier::Normal)[0].clone();
    let fix = [
        entry(&like, "model-a", "family-a"),
        entry(&like, "model-c", "family-c"),
    ];
    world.config.models.fix = step(&fix);
    world.config.models.build = step(&[entry(&like, "model-only-build", "family-d")]);
    for tier in Tier::ALL {
        world.jobs.use_list(JobKind::Build, tier, live_list(&fix));
    }
    world.new_ticket("Work", &[]);
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.value["report"]["step"], "build", "{}", park.text);
    refused(&world, "model-only-build", "the list rule");
    move_to(&world, "model-c").unwrap();
    let pin = |kind| world.store.model_pin(TicketId(1), kind).unwrap();
    assert_eq!(pin(JobKind::Build), None);
    assert_eq!(
        pin(JobKind::Fix).map(|pin| pin.model),
        Some("model-c".to_string())
    );
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    drive(&world);
    let last = picks(&world).pop().unwrap();
    assert_eq!(last, ("model-c".to_string(), Some("surveyor".to_string())));
}

/// F-3236: a fix is refused an entry of another family than the build's
/// while the list holds a usable entry of the build's own.
#[test]
fn a_fix_is_refused_another_family_while_the_builds_family_is_usable() {
    let world = parked_on_fix_of("model-fix-family", Some("family-a"));
    refused(
        &world,
        "model-c",
        "the family rule: model-c is of family family-c, but the build is of family family-a",
    );
    // The build's family is the same family: allowed.
    move_to(&world, "model-a").unwrap();
}

/// F-3236: with no entry of the build's family usable, another family is
/// the last resort and the move is allowed.
#[test]
fn a_fix_may_take_another_family_when_the_builds_family_is_out() {
    let world = parked_on_fix_of("model-fix-family-out", Some("family-a"));
    let reading = QuotaReading {
        provider: "model:model-a".to_string(),
        status: "depleted".to_string(),
        left: Some(0),
        resets_at: None,
        at: world.store.now(),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
    };
    world.store.set_quota_reading(&reading).unwrap();
    move_to(&world, "model-c").unwrap();
}

/// F-3289: a job's own depletion of a provider keeps an entry out of a
/// move, and out of the build's usable family, as the pick reads it.
#[test]
fn a_job_depleted_provider_bars_a_move_and_frees_another_family() {
    let world = parked_on_fix_of("model-fix-job-out", Some("family-a"));
    let until = crate::types::Timestamp(world.store.now().0 + 3 * 60 * 60_000);
    world.store.quota_depleted("model:model-a", until).unwrap();
    refused(&world, "model-a", "the quota rule");
    move_to(&world, "model-c").unwrap();
}

/// F-3289: an entry with a `quota_key` is barred by that quota's reading,
/// not by its provider's, and its family is out of the usable set by the
/// same reading.
#[test]
fn a_keyed_entry_is_barred_by_its_own_quota_reading() {
    let mut world = World::new("model-fix-keyed-out");
    world
        .jobs
        .use_model(JobKind::Build, "model-build", "family-a");
    let like = world.config.models.fix.get(Tier::Normal)[0].clone();
    let mut keyed = entry(&like, "model-a", "family-a");
    keyed.quota_key = Some("weekly".to_string());
    let list = [keyed, entry(&like, "model-c", "family-c")];
    world.config.models.fix = step(&list);
    for tier in Tier::ALL {
        world.jobs.use_list(JobKind::Fix, tier, live_list(&list));
    }
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        findings: vec![(
            "src/a.rs:3: a wrong name".to_string(),
            Cause::Implementation,
        )],
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    assert_eq!(drive(&world).code, EXIT_PARK);
    let reading = |provider: &str| QuotaReading {
        provider: provider.to_string(),
        status: "depleted".to_string(),
        left: Some(0),
        resets_at: None,
        at: world.store.now(),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
    };
    // Another quota of the provider is out: this entry still runs, so the
    // build's family is usable and the other family is refused.
    world
        .store
        .set_quota_reading(&reading("model:model-a#session"))
        .unwrap();
    refused(&world, "model-c", "the family rule");
    // Its own quota is out: it is barred, and the other family is free.
    world
        .store
        .set_quota_reading(&reading("model:model-a#weekly"))
        .unwrap();
    refused(&world, "model-a", "the quota rule");
    move_to(&world, "model-c").unwrap();
}

/// F-3238: a ticket closed quietly and opened again by `reopen_quiet` starts
/// over: the pin of its earlier life does not carry into the new one, and a
/// move made after the reopen holds.
#[test]
fn a_pin_does_not_outlive_a_close_and_reopen() {
    let world = parked_on_fix("model-pin-reopen");
    move_to(&world, "model-c").unwrap();
    let pinned = world.store.model_pin(TicketId(1), JobKind::Fix).unwrap();
    assert_eq!(pinned.map(|pin| pin.model), Some("model-c".to_string()));
    world.store.close_ticket(TicketId(1)).unwrap();
    let close = serde_json::json!({ "reason": "quiet" });
    world
        .store
        .append_event(TicketId(1), "close.requested", &close)
        .unwrap();
    assert!(world.store.reopen_quiet(TicketId(1), "test").unwrap());
    let after = world.store.model_pin(TicketId(1), JobKind::Fix).unwrap();
    assert_eq!(after, None);
}

/// F-3237, F-3241: a pin whose entry config no longer lists keeps the step
/// pinned: the job waits and names the pin, and runs on no other entry.
#[test]
fn a_pin_whose_entry_left_the_config_waits_and_runs_on_no_other_entry() {
    let mut world = parked_on_fix("model-pin-gone");
    move_to(&world, "model-c").unwrap();
    let like = world.config.models.fix.get(Tier::Normal)[0].clone();
    let list = [entry(&like, "model-a", "family-a")];
    world.config.models.fix = step(&list);
    for tier in Tier::ALL {
        world.jobs.use_list(JobKind::Fix, tier, live_list(&list));
    }
    let started = world.jobs.started().len();
    let wait = drive(&world);
    assert_eq!(wait.code, EXIT_WAIT, "{}", wait.text);
    assert!(
        wait.text.contains("surveyor pinned the step to model-c"),
        "{}",
        wait.text
    );
    assert!(wait.text.contains("no tier's list holds"), "{}", wait.text);
    assert_eq!(world.jobs.started().len(), started);
    assert_eq!(picks(&world).len(), 1);
}

/// F-3242: a pinned job that fails on its provider's limit is retried once
/// in a pass at most, whatever `backoff_minutes`: the pass waits, and the
/// next one runs on the same entry again.
#[test]
fn a_pinned_limit_failure_is_retried_on_a_later_pass_not_in_a_loop() {
    let mut world = parked_on_fix("model-pin-limit");
    move_to(&world, "model-c").unwrap();
    world.config.quota.backoff_minutes = 0;
    world.config.quota.limit_patterns = vec!["rate limit".to_string()];
    for _ in 0..4 {
        world.jobs.script_text(
            JobKind::Fix,
            JobState::Failed,
            JobOutput::None,
            "rate limit hit",
        );
    }
    let fixes = |world: &World| {
        let started = world.jobs.started();
        started
            .iter()
            .filter(|spec| spec.kind == JobKind::Fix)
            .count()
    };
    let before = fixes(&world);
    let wait = drive(&world);
    assert_eq!(wait.code, EXIT_WAIT, "{}", wait.text);
    assert_eq!(fixes(&world), before + 1);
    // The next pass starts with no entry tried: the same entry runs again.
    drive(&world);
    assert_eq!(fixes(&world), before + 2);
    let pinned = ("model-c".to_string(), Some("surveyor".to_string()));
    assert_eq!(picks(&world)[1..3], [pinned.clone(), pinned]);
}
