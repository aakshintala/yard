//! Settings keys tests; edit when that settings behavior changes.

use super::*;

#[test]
fn a_key_not_on_the_list_is_refused_naming_the_list() {
    let (store, _) = store();
    let file = file("");
    for key in [
        "database",
        "jobs.path",
        "models.pool",
        "models.fix.huge",
        "roles.flywheel.may",
        "hosts.lane-host.lanes",
    ] {
        let why = refusal(set(&file, &store, key, Some("1"), "flywheel", "w"));
        assert!(why.contains("not an operating setting"), "{key}: {why}");
        assert!(why.contains("models.<step>") && why.contains("store.wait_days"));
    }
    assert!(store.settings().unwrap().is_empty());
}

#[test]
fn a_removed_owner_permission_key_is_refused_naming_t_1183() {
    let (store, _) = store();
    let file = file("");
    for key in ["owner.permission_wait_secs", "owner.permission_open"] {
        let why = refusal(set(&file, &store, key, Some("1"), "flywheel", "w"));
        assert!(
            why.contains("is removed") && why.contains("t-1183"),
            "{key}: {why}"
        );
    }
    assert!(store.settings().unwrap().is_empty());
}

#[test]
fn the_pool_loads_and_a_name_twice_in_it_fails_the_load() {
    let file = file(POOL);
    assert_eq!(file.models.pool.len(), 3);
    assert_eq!(file.models.pool[1].provider.as_deref(), Some("claude"));
    let text = crate::config::testing::full("yard.db")
        + "\n[[models.pool]]\nmodel = \"x\"\nfamily = \"a\"\n\n[[models.pool]]\nmodel = \"x\"\nfamily = \"b\"\n";
    let error = Config::parse(&text, Path::new("/srv")).unwrap_err();
    assert!(
        error.to_string().contains("lists model \"x\" twice"),
        "{error}"
    );
}

/// A model marked equal on one list and not on another is one entry, and
/// a set list carries no mark: it is in strict order.
#[test]
fn a_set_list_drops_the_equal_mark_and_the_mark_makes_no_second_entry() {
    let model = |name: &str, equal: bool| Model {
        model: name.to_string(),
        effort: None,
        family: "family-a".to_string(),
        provider: None,
        quota_key: None,
        display: None,
        harness: None,
        equal,
    };
    let mut file = file("");
    let step = |list: Vec<Model>| {
        Step(crate::config::Tiers {
            small: list.clone(),
            normal: list.clone(),
            deep: list,
        })
    };
    file.models.build = step(vec![model("model-a-1", false), model("model-a-2", true)]);
    file.models.fix = step(vec![model("model-a-2", false)]);
    assert_eq!(
        entry_of(&file, "model-a-2").unwrap(),
        model("model-a-2", false)
    );
    let value = entry_value(&model("model-a-2", true));
    assert!(value.get("equal").is_none(), "{value:?}");
}

#[test]
fn a_set_model_list_takes_each_entry_from_the_file() {
    let (store, _) = store();
    let file = file(POOL);
    let event = set(
        &file,
        &store,
        "models.review",
        Some("[ \"claude-x\", \"model-b\" ]"),
        "flywheel",
        "quota",
    )
    .unwrap();
    assert_eq!(event.payload["to"], "[\"claude-x\", \"model-b\"]");
    let config = in_force(&file, &store).unwrap();
    for tier in Tier::ALL {
        let list = config.models.review.get(tier);
        // From the pool, whole: the family, provider and effort are the
        // file's, never the caller's.
        assert_eq!(list[0], file.models.pool[1]);
        assert_eq!(list[1], file.models.pool[0]);
    }
    // Without a pool row, the one entry the lists give.
    set(
        &file,
        &store,
        "models.fix",
        Some("[\"model-a-large\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let config = in_force(&file, &store).unwrap();
    assert_eq!(
        config.models.fix.get(Tier::Small)[0],
        file.models.build.get(Tier::Deep)[0]
    );
}

#[test]
fn a_model_the_file_does_not_hold_or_holds_two_ways_is_refused() {
    let (store, _) = store();
    let file = file("");
    let why = refusal(set(
        &file,
        &store,
        "models.fix",
        Some("[\"gpt-9\"]"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("\"gpt-9\" is not in the file"), "{why}");
    // model-b is written with no effort and with effort high, and the
    // pool does not list it.
    let why = refusal(set(
        &file,
        &store,
        "models.review",
        Some("[\"model-b\"]"),
        "flywheel",
        "w",
    ));
    assert!(
        why.contains("differing entries") && why.contains("[[models.pool]]"),
        "{why}"
    );
    for value in ["[]", "\"model-a\"", "[1]", "[\"model-a\", \"model-a\"]"] {
        refusal(set(
            &file,
            &store,
            "models.fix",
            Some(value),
            "flywheel",
            "w",
        ));
    }
    assert!(store.settings().unwrap().is_empty());
    assert!(store.setting_events().unwrap().is_empty());
}

#[test]
fn a_list_that_leaves_review_on_the_authors_family_is_refused_with_the_load_message() {
    let (store, _) = store();
    let file = file(POOL);
    // The review lists are family-b; a build on family-b leaves none.
    for key in ["models.build", "models.build.deep"] {
        let why = refusal(set(
            &file,
            &store,
            key,
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        ));
        assert!(
            why.contains("does not load")
                && why.contains("has no entry of a family outside the build and fix lists"),
            "{key}: {why}"
        );
    }
    let why = refusal(set(
        &file,
        &store,
        "models.verify.small",
        Some("[\"model-a\"]"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("[models] verify at tier small"), "{why}");
    assert!(store.settings().unwrap().is_empty());
    assert!(store.setting_events().unwrap().is_empty());
    // One tier alone, the others kept.
    set(
        &file,
        &store,
        "models.review.deep",
        Some("[\"claude-x\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let config = in_force(&file, &store).unwrap();
    assert_eq!(names(&config, JobKind::Review, Tier::Deep), ["claude-x"]);
    assert_eq!(names(&config, JobKind::Review, Tier::Small), ["model-b"]);
}

#[test]
fn a_roles_model_is_set_from_the_file_and_only_for_a_role_with_a_table() {
    let (store, _) = store();
    let file = file("\n[roles.flywheel]\nmodel = { model = \"model-a\", family = \"family-a\" }\n");
    set(
        &file,
        &store,
        "roles.flywheel.model",
        Some("[\"model-a-small\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let config = in_force(&file, &store).unwrap();
    let model = config.role("flywheel").model.unwrap();
    assert_eq!(model.get(Tier::Normal)[0].model, "model-a-small");
    let why = refusal(set(
        &file,
        &store,
        "roles.design.model",
        Some("[\"model-a\"]"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("no [roles.design] table"), "{why}");
}

/// Every bound: the value at each edge is taken, one past it refused.
#[test]
fn each_bound_holds() {
    let file = file("\n[roles.coordinator]\n");
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "jobs.job_timeout_secs",
            &["60", "86400"],
            &["59", "86401", "\"60\""],
        ),
        (
            "jobs.check_timeout_secs",
            &["60", "86400"],
            &["59", "86401"],
        ),
        (
            "waits.alert_after_minutes",
            &["1", "500"],
            &["0", "-1", "1.5"],
        ),
        ("waits.ci_minutes", &["1"], &["0"]),
        ("parks.absent_minutes", &["1"], &["0"]),
        ("service.host_alert_secs", &["1"], &["0"]),
        (
            "service.lane_wait_move_secs",
            &["0", "300", "86400"],
            &["1", "299", "86401", "-1"],
        ),
        ("service.pages", &["true", "false"], &["1", "\"off\""]),
        ("repos.example/widgets.ci_start_minutes", &["1"], &["0"]),
        (
            "repos.example/widgets.fix_cancel_after_secs",
            &["1", "60"],
            &["0"],
        ),
        (
            "repos.example/widgets.share_percent",
            &["0", "25", "90"],
            &["-1", "91", "2.5"],
        ),
        (
            "repos.example/widgets.share_milestones",
            &["[]", "[\"app\", \"upkeep\"]"],
            &["\"app\"", "[1]", "[\"app\", \"app\"]"],
        ),
        ("alerts.owner_after_minutes", &["1"], &["0"]),
        ("alerts.present_minutes", &["1", "20"], &["0", "-1"]),
        ("store.wait_days", &["1", "90"], &["0", "91"]),
        ("store.github_call_days", &["1", "365"], &["0", "-1"]),
        ("dispatch_stop_after", &["2", "50"], &["1", "51"]),
        (
            "alerts.host",
            &["\"flywheel\"", "\"coordinator\""],
            &["\"nobody\"", "3"],
        ),
        ("alerts.github_repo", &["\"surveyor\""], &["\"owner\""]),
        ("alerts.ci_queued", &["\"switchyard\""], &["\"lane\""]),
        ("alerts.activation_failed", &["\"flywheel\""], &["\"\""]),
        ("alerts.token_cap", &["\"switchyard\""], &["\"x\""]),
        ("alerts.yardd", &["\"flywheel\""], &["\"x\""]),
    ];
    for (key, taken, refused) in cases {
        for value in *taken {
            let (store, _) = store();
            set(&file, &store, key, Some(value), "flywheel", "w")
                .unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
        }
        for value in *refused {
            let (store, _) = store();
            let why = refusal(set(&file, &store, key, Some(value), "flywheel", "w"));
            assert!(why.contains(key), "{key} = {value}: {why}");
            assert!(store.settings().unwrap().is_empty());
        }
    }
    let (store, _) = store();
    let why = refusal(set(
        &file,
        &store,
        "repos.nobody/else.ci_start_minutes",
        Some("5"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("not in the file's [repos]"), "{why}");
}

#[test]
fn a_set_value_keeps_the_loaded_templates() {
    let (store, _) = store();
    let mut file = file("");
    file.templates.pr = crate::templates::PrTemplate::parse("{link}\n\n{changed}\n").unwrap();
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("30"),
        "flywheel",
        "slow",
    )
    .unwrap();
    let config = in_force(&file, &store).unwrap();
    assert_eq!(config.waits.ci_minutes, 30);
    assert_eq!(config.templates, file.templates);
    assert_ne!(config.templates, crate::templates::Templates::default());
}
