//! Picking a job's model from its list: families, marks, refusals and quota
//! retries (`docs/design/models.md`).

use super::*;

/// The family rules read the families recorded on the ticket's build and
/// fix jobs, not the config's build list now: a config changed since the
/// build neither blocks a review on another family nor lets one through on
/// the family that wrote the change.
#[test]
fn the_family_rules_are_against_the_recorded_authors() {
    let setup = Setup::new("authors");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Build, Tier::Normal), reviewer.clone());
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors = vec!["example/builder".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "example/reviewer:medium");

    let runner = LiveJobRunner::new(setup.config());
    let mut spec = setup.spec(JobKind::Verify);
    spec.authors = vec![reviewer[0].family.clone()];
    let error = runner.prepare(&spec).unwrap_err();
    assert!(
        error.to_string().contains(
            "no entry of the verify list at tier normal is usable: \
             example/reviewer:medium (family example/reviewer wrote the change)"
        ),
        "{error}"
    );

    // Every tier holds the rule: a deep verify on the builder's family is refused.
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Verify, Tier::Deep), builder.clone());
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Verify);
    (spec.tier, spec.authors) = (Tier::Deep, vec![builder[0].family.clone()]);
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen, None);
}

/// An entry of `family` named `model` whose `harness` is `harness`.
fn harnessed_entry(model: &str, family: &str, harness: &str) -> Model {
    Model {
        harness: Some(harness.to_string()),
        ..entry(model, family)
    }
}

/// Model names identify their serving harness, even with no entry label or
/// a stale label that names a different harness.
fn two_serving_harnesses(config: &mut LiveConfig) {
    let mut fiber = config.harness.table.remove("claude").unwrap();
    let mut codex = fiber.clone();
    fiber.models = vec!["example/a-".to_string()];
    codex.models = vec!["example/b-".to_string()];
    config.harness.table.insert("fiber".to_string(), fiber);
    config.harness.table.insert("codex".to_string(), codex);
}

/// move.md section 9: a ticket marked `not-harness:<name>` skips each entry
/// whose `harness` is that name, for every job kind, reviews and verifies
/// included, and the job starts on the entry the pick took. With every
/// entry skipped nothing is chosen, and that is no host's harness gap.
#[test]
fn a_not_harness_mark_skips_that_harnesses_entries_for_every_kind() {
    let setup = Setup::new("not-harness");
    let mut config = setup.config();
    two_serving_harnesses(&mut config);
    let list = vec![
        harnessed_entry("example/a-1", "a", "codex"),
        entry("example/b-1", "b"),
    ];
    for kind in [JobKind::Build, JobKind::Review, JobKind::Verify] {
        config.models.insert((kind, Tier::Normal), list.clone());
    }
    let runner = LiveJobRunner::new(config);
    for kind in [JobKind::Build, JobKind::Review, JobKind::Verify] {
        let mut spec = setup.spec(kind);
        spec.authors.clear();
        assert_eq!(
            runner.pick(&spec).unwrap().chosen.unwrap().model,
            "example/a-1"
        );
        spec.not_harness = vec!["fiber".to_string()];
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen.unwrap().model, "example/b-1", "{kind}");
        assert_eq!(
            pick.skipped,
            [(
                "example/a-1".to_string(),
                "the ticket is marked not-harness:fiber".to_string()
            )]
        );
        assert!(!pick.harness_gap);
        assert_eq!(
            runner.prepare(&spec).unwrap().model.as_deref(),
            Some("example/b-1")
        );
        spec.not_harness = vec!["codex".to_string(), "fiber".to_string()];
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen, None);
        assert_eq!(pick.skipped.len(), 2);
        // The marks leave nothing, and the host refused none: still a gap
        // for a ticket marked for a host (D-164-1).
        assert!(pick.harness_gap);
    }
}

/// A job node's `models` names the step whose list the job walks, in place
/// of the list of its kind.
#[test]
fn a_node_that_names_a_models_list_takes_that_steps_list() {
    let setup = Setup::new("node-models");
    let mut config = setup.config();
    config.models.insert(
        (JobKind::Diagnose, Tier::Normal),
        vec![entry("example/diagnoser", "d")],
    );
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.authors.clear();
    let own = runner.pick(&spec).unwrap().chosen.unwrap().model;
    assert_eq!(own, "example/builder");
    spec.models = Some(JobKind::Diagnose);
    assert_eq!(
        runner.pick(&spec).unwrap().chosen.unwrap().model,
        "example/diagnoser"
    );
}

/// A fix whose build's family has an entry the ticket's marks pass over takes
/// the next entry of another family instead of waiting for the first.
#[test]
fn a_fix_does_not_wait_for_a_build_family_entry_the_marks_pass_over() {
    let setup = Setup::new("not-harness-fix");
    let mut config = setup.config();
    two_serving_harnesses(&mut config);
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "codex"),
    ];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.authors.clear();
    spec.builder = Some("a".to_string());
    assert_eq!(
        runner.pick(&spec).unwrap().chosen.unwrap().model,
        "example/a-1"
    );
    spec.not_harness = vec!["fiber".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "example/b-1");
    assert!(!pick.harness_gap);
}

/// D-164-1: a host that refuses a harness, with the ticket's marks taking
/// the rest, can run no harness entry of the step; an entry left for
/// another reason (a family rule) is no harness gap.
#[test]
fn a_host_refusal_with_the_marks_taking_the_rest_is_a_harness_gap() {
    let setup = Setup::new("harness-gap");
    let mut config = setup.harnessed(&["claude"]);
    let mut fiber = config.harness.table["claude"].clone();
    fiber.models = vec!["other/".to_string()];
    config.harness.table.insert("fiber".to_string(), fiber);
    // `example/` is served by `claude`, which this host refuses.
    let list = vec![
        entry("example/a-1", "a"),
        harnessed_entry("other/b-1", "b", "fiber"),
    ];
    config.models.insert((JobKind::Review, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors.clear();
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "other/b-1");
    assert!(!pick.harness_gap);
    spec.not_harness = vec!["fiber".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert!(pick.harness_gap);
    // The family rule, not the harness, takes the entry left.
    spec.not_harness.clear();
    spec.authors = vec!["b".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert!(!pick.harness_gap);
}

/// A review skips an entry of the build's family and takes the next; the
/// pick names what it passed over and why.
#[test]
fn a_review_skips_an_entry_of_the_builds_family_and_takes_the_next() {
    let setup = Setup::new("pick-review");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b"), entry("c-1", "c")];
    config.models.insert((JobKind::Review, Tier::Normal), list);
    // The stand-in serves these models too.
    let claude = config.harness.table.get_mut("claude").unwrap();
    claude.models.extend(["a-", "b-", "c-"].map(String::from));
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors = vec!["a".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    let chosen = pick.chosen.unwrap();
    assert_eq!(
        (&*chosen.model, &*chosen.provider, chosen.harness.as_deref()),
        ("b-1", "p-b", Some("claude"))
    );
    assert_eq!(
        pick.skipped,
        [("a-1".to_string(), "family a wrote the change".to_string())]
    );
    assert_eq!(runner.prepare(&spec).unwrap().model.as_deref(), Some("b-1"));
    // With no author recorded the first entry is taken.
    spec.authors.clear();
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "a-1"
    );
}

/// A fix takes the build's family when it is second on the list, and the
/// first entry when the list has none of it.
#[test]
fn a_fix_takes_the_builds_family_when_it_is_second_on_the_list() {
    let setup = Setup::new("pick-fix");
    let mut config = setup.config();
    let list = vec![entry("b-1", "b"), entry("a-1", "a")];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.builder = Some("a".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "a-1");
    assert_eq!(
        pick.skipped,
        [("b-1".to_string(), "not the build's family a".to_string())]
    );
    spec.builder = Some("z".to_string());
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "b-1"
    );
    spec.builder = None;
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "b-1"
    );
}

/// F-1208, F-1212: the build's family is a preference only while the list
/// has an entry of it that may run. With every entry of it out (or already
/// tried by this job), a fix takes another family's entry that may run.
#[test]
fn a_fix_takes_another_family_when_every_entry_of_the_builds_is_out() {
    let setup = Setup::new("pick-fix-out");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.builder = Some("a".to_string());
    let pick = |spec: &JobSpec| {
        JobRunner::pick(&runner, spec)
            .unwrap()
            .chosen
            .map(|chosen| chosen.model)
    };
    // The build's family has room: it is taken, though it is not alone.
    assert_eq!(pick(&spec).as_deref(), Some("a-1"));
    // Its provider is out: the other family runs.
    spec.quota
        .out
        .insert("p-a".to_string(), "p-a depleted".to_string());
    assert_eq!(pick(&spec).as_deref(), Some("b-1"));
    // The same when its entry failed on a limit in this pass, whatever the
    // reading says.
    spec.quota.out.clear();
    spec.quota.tried.insert("a-1".to_string());
    assert_eq!(pick(&spec).as_deref(), Some("b-1"));
    // Both out: no entry, and each says why.
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let none = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(none.chosen, None);
    assert_eq!(
        none.skipped,
        [
            (
                "a-1".to_string(),
                "a-1 hit its limit on this job".to_string()
            ),
            ("b-1".to_string(), "p-b depleted".to_string()),
        ]
    );
}

/// F-1209, F-1213: an entry this job already hit a limit on is not taken
/// again, though its reading no longer says it is out.
#[test]
fn a_quota_retry_never_takes_an_entry_it_has_tried() {
    let setup = Setup::new("pick-tried");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    config.models.insert((JobKind::Build, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.tried.insert("a-1".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "b-1");
    spec.quota.tried.insert("b-1".to_string());
    assert_eq!(JobRunner::pick(&runner, &spec).unwrap().chosen, None);
}

/// models.md section 3: the entry that quit a ticket's build with nothing
/// changed is passed over. With the rest only out of quota nothing runs,
/// and the job waits rather than going back to it.
#[test]
fn a_build_pick_skips_the_entry_that_gave_up() {
    let setup = Setup::new("pick-gave-up");
    let list = [entry("a-1", "a"), entry("b-1", "b")];
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.gave_up = Some("a-1".to_string());
    assert_eq!(pick_from(&list, &spec).chosen.unwrap().model, "b-1");
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let none = pick_from(&list, &spec);
    assert_eq!(none.chosen, None);
    assert_eq!(
        none.skipped,
        [
            (
                "a-1".to_string(),
                "a-1 gave up on this ticket's build".to_string()
            ),
            ("b-1".to_string(), "p-b depleted".to_string()),
        ]
    );
}

/// F-1240, F-1243: the retry of a job that never reached a model stays on
/// the entry that job ran on, though its provider has since been marked
/// out and an entry before it has come back; an entry the ticket's marks
/// pass over is not kept.
#[test]
fn a_retry_that_never_reached_a_model_stays_on_its_entry() {
    let setup = Setup::new("pick-same");
    let mut config = setup.config();
    config
        .harness
        .table
        .get_mut("claude")
        .unwrap()
        .models
        .push("a-1".to_string());
    let marked = entry("a-1", "a");
    let list = vec![entry("a-0", "a"), marked, entry("b-1", "b")];
    config.models.insert((JobKind::Build, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.same = Some("b-1".to_string());
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "b-1");
    // Its own rules still apply: a mark set since moves it along.
    spec.quota.same = Some("a-1".to_string());
    spec.not_harness = vec!["claude".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "a-0");
}

/// A review or verify job never runs on the family that writes the change.
#[test]
fn a_review_on_the_builder_family_does_not_start() {
    let setup = Setup::new("family");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), builder);
    let runner = LiveJobRunner::new(config);
    let error = runner
        .start("t-3-behaviour-1-1", &setup.spec(JobKind::Behaviour))
        .unwrap_err();
    assert!(error.to_string().contains("wrote the change"), "{error}");
    assert!(!setup.root.join("state/t-3-behaviour-1-1").exists());
}

/// pipeline.md section 4: a `continue` node's pick takes the session's
/// model ahead of the list's order while it may run, at any effort, and
/// gives the session up only when quota bars it.
#[test]
fn a_continue_node_prefers_the_sessions_model_while_it_has_quota() {
    let setup = Setup::new("session-pick");
    let list = vec![entry("example/a-1", "a"), entry("example/b-1", "b")];
    let mut spec = setup.spec(JobKind::Fix);
    spec.lane.session_model = Some("example/b-1:high".to_string());
    let pick = pick_from(&list, &spec);
    let chosen = pick.chosen.unwrap();
    assert_eq!(chosen.model, "example/b-1");
    assert_eq!(
        pick.skipped,
        [(
            "example/a-1".to_string(),
            "the lane's session runs on example/b-1".to_string()
        )]
    );

    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted until 12:00".to_string());
    let pick = pick_from(&list, &spec);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");

    // A session whose model the list does not hold: the list's order.
    spec.quota.out.clear();
    spec.lane.session_model = Some("example/c-1".to_string());
    assert_eq!(pick_from(&list, &spec).chosen.unwrap().model, "example/a-1");
}

/// A first pick is no fallback because a later entry's harness is refused:
/// only an entry before the one chosen is passed over (models.md, section 3).
#[test]
fn a_refused_entry_after_the_one_chosen_is_not_passed_over() {
    let setup = Setup::new("refused-after");
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "claude"),
    ];
    let spec = setup.spec(JobKind::Build);
    let refuses =
        |e: &Model| (e.harness.as_deref() == Some("claude")).then(|| "claude".to_string());
    let pick = pick_refused(&list, &spec, refuses);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
    assert_eq!(pick.skipped, vec![]);

    // The refused entry first is a fallback.
    let list = vec![list[1].clone(), list[0].clone()];
    let pick = pick_refused(&list, &spec, refuses);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
    assert_eq!(pick.skipped.len(), 1);
}

/// A role's pin reduces the walked list to one entry, which is no fallback
/// for that: the configured list's last entry is (t-1198, models.md
/// section 3).
#[test]
fn a_pinned_plan_verify_entry_of_the_planner_s_family_is_no_fallback() {
    let setup = Setup::new("pinned-plan-verify");
    let configured = [entry("example/a-1", "a"), entry("example/b-1", "b")];
    let mut spec = setup.spec(JobKind::PlanVerify);
    spec.authors = vec!["a".to_string()];
    let fallback = configured.last().map(Model::name);
    // Pinned to the first entry, of the planner's family: barred.
    let pinned = &configured[..1];
    let pick = pick_refused_with(pinned, &spec, fallback.clone(), |_| None);
    assert!(pick.chosen.is_none(), "{:?}", pick.chosen);
    // Pinned to the fallback itself, it may run.
    let pick = pick_refused_with(&configured[1..], &spec, fallback, |_| None);
    assert_eq!(pick.chosen.unwrap().model, "example/b-1");
    // A fallback of the planner's family runs when it is the last entry.
    let list = [entry("example/b-1", "b"), entry("example/a-1", "a")];
    let fallback = list.last().map(Model::name);
    let pick = pick_refused_with(&list[1..], &spec, fallback, |_| None);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
}

/// A list that shares the planner's families is walked past the family that
/// wrote this ticket's plan (t-1431, models.md section 3).
#[test]
fn a_plan_verify_passes_over_the_family_that_wrote_the_plan() {
    let setup = Setup::new("plan-verify-shared");
    let list = [
        entry("example/b-1", "b"),
        entry("example/c-1", "c"),
        entry("example/d-1", "d"),
    ];
    let mut spec = setup.spec(JobKind::PlanVerify);
    for (planner, checker) in [("b", "example/c-1"), ("a", "example/b-1")] {
        spec.authors = vec![planner.to_string()];
        let pick = pick_from(&list, &spec);
        assert_eq!(pick.chosen.unwrap().model, checker, "planned by {planner}");
    }
}

/// `prefer_different` (models.md, section 3): a review, behaviour, verify or
/// plan verify takes the first usable entry of another family than the
/// authors', and an author's only when no other is usable.
#[test]
fn under_prefer_different_an_author_family_only_ranks_last() {
    let setup = Setup::new("prefer-different");
    let kinds = [
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Verify,
        JobKind::PlanVerify,
    ];
    for kind in kinds {
        let mut spec = setup.spec(kind);
        spec.authors = vec!["a".to_string()];
        spec.family_preference = Some(Box::default());
        // One family.
        let one = [entry("example/a-1", "a")];
        let pick = pick_from(&one, &spec);
        assert_eq!(pick.chosen.unwrap().model, "example/a-1", "{kind:?}");
        assert_eq!(pick.skipped, vec![], "{kind:?}");
        // Two: the other family, though it comes second.
        let two = [entry("example/a-1", "a"), entry("example/b-1", "b")];
        let pick = pick_from(&two, &spec);
        assert_eq!(pick.chosen.unwrap().model, "example/b-1", "{kind:?}");
        assert_eq!(
            pick.skipped,
            [("example/a-1".to_string(), family_why("a"))],
            "{kind:?}"
        );
        // The other family out: the author's.
        spec.quota
            .out
            .insert("p-b".to_string(), "p-b depleted".to_string());
        let pick = pick_from(&two, &spec);
        assert_eq!(pick.chosen.unwrap().model, "example/a-1", "{kind:?}");
        // Under `different` the author's family never runs.
        spec.family_preference = None;
        let pick = pick_from(&two, &spec);
        assert_eq!(pick.chosen, None, "{kind:?}");
    }
}
